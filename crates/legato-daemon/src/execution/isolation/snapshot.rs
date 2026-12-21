use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

use imara_diff::{Algorithm, Diff, InternedInput, Interner, Token, UnifiedDiffConfig, UnifiedDiffPrinter};
use legato_db::Store;
use legato_protocol::{ErrorCode, PatchFileSummary, RpcError, SnapshotRestoreResult};
use serde::{Deserialize, Serialize};

use super::worktree::git_head_sha;
use crate::infra::sandbox::{is_safe_workspace_rel_path, list_safe_workspace_files_for_snapshot};

pub(super) const MAX_SNAPSHOT_FILE_BYTES: u64 = 1024 * 1024;
pub(super) const SNAPSHOT_MAX_FILES: usize = 10_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotManifest {
    pub root_path: String,
    /// Relative safe file path -> SHA-256 hash in `blob_store`.
    pub files: BTreeMap<String, String>,
    /// Files exceeding `MAX_SNAPSHOT_FILE_BYTES` recorded at snapshot time so restore/diff NEVER delete or misreport them.
    #[serde(default)]
    pub skipped_large_files: BTreeSet<String>,
    /// Set to `true` when the workspace exceeded `SNAPSHOT_MAX_FILES`, instructing restore NOT to delete uncaptured files.
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Debug, Clone)]
pub struct ComputedPatch {
    pub diff_text: String,
    pub files_changed: Vec<PatchFileSummary>,
}

pub fn capture_snapshot(
    store: &Store,
    root: &Path,
    thread_id: &str,
    run_id: Option<&str>,
    kind: &str,
) -> Result<(String, SnapshotManifest), RpcError> {
    let (rel_files, truncated) = list_safe_workspace_files_for_snapshot(root, SNAPSHOT_MAX_FILES);
    let mut files = BTreeMap::new();
    let mut skipped_large_files = BTreeSet::new();
    let mut staged_paths: Vec<String> = Vec::with_capacity(rel_files.len());
    let mut staged_blobs: Vec<Vec<u8>> = Vec::with_capacity(rel_files.len());

    for rel in rel_files {
        let full = root.join(&rel);
        let Ok(meta) = std::fs::metadata(&full) else {
            continue;
        };
        if meta.len() > MAX_SNAPSHOT_FILE_BYTES {
            skipped_large_files.insert(rel);
            continue;
        }
        let Ok(bytes) = std::fs::read(&full) else {
            continue;
        };
        staged_paths.push(rel);
        staged_blobs.push(bytes);
    }

    let hashes = store
        .put_blobs_batch(&staged_blobs)
        .map_err(RpcError::from)?;
    for (rel, hash) in staged_paths.into_iter().zip(hashes) {
        files.insert(rel, hash);
    }

    let manifest = SnapshotManifest {
        root_path: root.display().to_string(),
        files,
        skipped_large_files,
        truncated,
    };
    let manifest_json = serde_json::to_string(&manifest)
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?;
    let git_head = git_head_sha(root);
    let snap_id = store
        .create_snapshot(thread_id, run_id, kind, git_head.as_deref(), &manifest_json)
        .map_err(RpcError::from)?;

    Ok((snap_id, manifest))
}

/// Losslessly restore a workspace to a previously captured atomic snapshot without ever deleting
/// large files (`>1 MiB`) or uncaptured files in truncated snapshots.
pub fn restore_snapshot(
    store: &Store,
    snapshot_id: &str,
) -> Result<SnapshotRestoreResult, RpcError> {
    let (_summary, manifest_json) = store
        .get_snapshot_manifest(snapshot_id)
        .map_err(RpcError::from)?;
    let manifest: SnapshotManifest = serde_json::from_str(&manifest_json)
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?;
    let root = PathBuf::from(&manifest.root_path);
    if !root.is_dir() {
        return Err(RpcError::new(
            ErrorCode::NotFound,
            format!("workspace directory not found: {}", root.display()),
        ));
    }

    // Remove safe files created after the snapshot ONLY when manifest wasn't truncated
    // and the file is not a large (>1 MiB) asset skipped during capture.
    let mut removed_files = 0usize;
    if !manifest.truncated {
        let (current_files, _) = list_safe_workspace_files_for_snapshot(&root, SNAPSHOT_MAX_FILES);
        for rel in current_files {
            if manifest.files.contains_key(&rel)
                || manifest.skipped_large_files.contains(&rel)
                || !is_safe_workspace_rel_path(Path::new(&rel))
            {
                continue;
            }
            let full = root.join(&rel);
            if std::fs::metadata(&full).is_ok_and(|m| m.len() > MAX_SNAPSHOT_FILE_BYTES) {
                continue;
            }
            if std::fs::remove_file(&full).is_ok() {
                removed_files += 1;
            }
        }
    }

    // Restore every file captured in the snapshot from blob_store.
    let mut restored_files = 0usize;
    for (rel, hash) in &manifest.files {
        if !is_safe_workspace_rel_path(Path::new(rel)) {
            continue;
        }
        let bytes = store.get_blob(hash).map_err(RpcError::from)?;
        let full = root.join(rel);
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;
        }
        std::fs::write(&full, &bytes)
            .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;
        restored_files += 1;
    }

    Ok(SnapshotRestoreResult {
        snapshot_id: snapshot_id.to_owned(),
        restored_files,
        removed_files,
    })
}

/// Compute a pure-Rust multi-hunk unified diff between a pre-run `SnapshotManifest` and the
/// current filesystem state at `root` using `imara-diff` (Histogram algorithm).
pub fn diff_workspace_against_manifest(
    store: &Store,
    root: &Path,
    before: &SnapshotManifest,
) -> Result<ComputedPatch, RpcError> {
    let (after_rel, _) = list_safe_workspace_files_for_snapshot(root, SNAPSHOT_MAX_FILES);
    let mut all_paths: BTreeSet<String> = before.files.keys().cloned().collect();
    for rel in &after_rel {
        all_paths.insert(rel.clone());
    }

    let mut diff_text = String::new();
    let mut files_changed = Vec::new();

    for rel in all_paths {
        if before.skipped_large_files.contains(&rel) {
            continue;
        }
        let old_bytes = match before.files.get(&rel) {
            Some(hash) => Some(store.get_blob(hash).map_err(RpcError::from)?),
            None => None,
        };
        let full = root.join(&rel);
        let new_bytes = if full.is_file() {
            if std::fs::metadata(&full).is_ok_and(|m| m.len() > MAX_SNAPSHOT_FILE_BYTES) {
                continue;
            }
            std::fs::read(&full).ok()
        } else {
            None
        };

        if old_bytes == new_bytes {
            continue;
        }

        let status = match (&old_bytes, &new_bytes) {
            (None, Some(_)) => "added",
            (Some(_), None) => "deleted",
            (Some(_), Some(_)) => "modified",
            (None, None) => continue,
        };

        let is_binary = old_bytes.as_deref().is_some_and(is_binary_bytes)
            || new_bytes.as_deref().is_some_and(is_binary_bytes);
        if is_binary {
            let old_hdr = if status == "added" {
                "/dev/null".to_owned()
            } else {
                format!("a/{rel}")
            };
            let new_hdr = if status == "deleted" {
                "/dev/null".to_owned()
            } else {
                format!("b/{rel}")
            };
            diff_text.push_str(&format!(
                "diff --git a/{rel} b/{rel}\nBinary files {old_hdr} and {new_hdr} differ\n"
            ));
            files_changed.push(PatchFileSummary {
                path: rel,
                additions: 0,
                deletions: 0,
                status: status.to_owned(),
            });
            continue;
        }

        let old_str = old_bytes
            .as_deref()
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .unwrap_or_default();
        let new_str = new_bytes
            .as_deref()
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .unwrap_or_default();

        let (file_diff, additions, deletions) = unified_diff_file(&rel, &old_str, &new_str, status);
        if file_diff.is_empty() {
            continue;
        }
        diff_text.push_str(&file_diff);
        files_changed.push(PatchFileSummary {
            path: rel,
            additions,
            deletions,
            status: status.to_owned(),
        });
    }

    Ok(ComputedPatch {
        diff_text,
        files_changed,
    })
}

fn is_binary_bytes(bytes: &[u8]) -> bool {
    let probe = &bytes[..bytes.len().min(8192)];
    probe.contains(&0u8)
}

/// Git-compatible unified diff printer for `imara-diff`:
/// - Uses 0-start when hunk length is 0 (`@@ -0,0 +1,N @@` for added files, `@@ -1,N +0,0 @@` for deleted)
/// - Emits `\ No newline at end of file` when trailing line lacks `\n`
/// - Preserves `\r\n` (CRLF) intact
struct GitUnifiedDiffPrinter<'a>(&'a Interner<&'a str>);

impl UnifiedDiffPrinter for GitUnifiedDiffPrinter<'_> {
    fn display_header(
        &self,
        mut f: impl fmt::Write,
        start_before: u32,
        start_after: u32,
        len_before: u32,
        len_after: u32,
    ) -> fmt::Result {
        let old_start = if len_before == 0 {
            start_before
        } else {
            start_before + 1
        };
        let new_start = if len_after == 0 {
            start_after
        } else {
            start_after + 1
        };
        writeln!(
            f,
            "@@ -{old_start},{len_before} +{new_start},{len_after} @@"
        )
    }

    fn display_context_token(&self, mut f: impl fmt::Write, token: Token) -> fmt::Result {
        let line = self.0[token];
        write!(f, " {line}")?;
        if !line.ends_with('\n') {
            writeln!(f)?;
            writeln!(f, "\\ No newline at end of file")?;
        }
        Ok(())
    }

    fn display_hunk(
        &self,
        mut f: impl fmt::Write,
        before: &[Token],
        after: &[Token],
    ) -> fmt::Result {
        if let Some(&last) = before.last() {
            for &token in before {
                let line = self.0[token];
                write!(f, "-{line}")?;
            }
            if !self.0[last].ends_with('\n') {
                writeln!(f)?;
                writeln!(f, "\\ No newline at end of file")?;
            }
        }
        if let Some(&last) = after.last() {
            for &token in after {
                let line = self.0[token];
                write!(f, "+{line}")?;
            }
            if !self.0[last].ends_with('\n') {
                writeln!(f)?;
                writeln!(f, "\\ No newline at end of file")?;
            }
        }
        Ok(())
    }
}

pub fn unified_diff_file(
    rel_path: &str,
    old_text: &str,
    new_text: &str,
    status: &str,
) -> (String, u32, u32) {
    let input = InternedInput::new(old_text, new_text);
    let mut diff = Diff::compute(Algorithm::Histogram, &input);
    diff.postprocess_lines(&input);

    let additions = diff.count_additions();
    let deletions = diff.count_removals();
    if additions == 0 && deletions == 0 {
        return (String::new(), 0, 0);
    }

    let mut out = String::new();
    let old_header = if status == "added" {
        "/dev/null".to_owned()
    } else {
        format!("a/{rel_path}")
    };
    let new_header = if status == "deleted" {
        "/dev/null".to_owned()
    } else {
        format!("b/{rel_path}")
    };
    out.push_str(&format!("diff --git a/{rel_path} b/{rel_path}\n"));
    if status == "added" {
        out.push_str("new file mode 100644\n");
    } else if status == "deleted" {
        out.push_str("deleted file mode 100644\n");
    }
    out.push_str(&format!("--- {old_header}\n"));
    out.push_str(&format!("+++ {new_header}\n"));

    let printer = GitUnifiedDiffPrinter(&input.interner);
    let body = diff
        .unified_diff(&printer, UnifiedDiffConfig::default(), &input)
        .to_string();
    out.push_str(&body);

    (out, additions, deletions)
}
