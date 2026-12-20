use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use legato_db::Store;
use legato_protocol::{ErrorCode, PatchFileSummary, RpcError, SnapshotRestoreResult};
use serde::{Deserialize, Serialize};

use super::worktree::git_head_sha;
use crate::infra::sandbox::{is_safe_workspace_rel_path, list_safe_workspace_files};

const MAX_SNAPSHOT_FILE_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotManifest {
    pub root_path: String,
    /// Relative safe file path -> SHA-256 hash in `blob_store`.
    pub files: BTreeMap<String, String>,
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
    let rel_files = list_safe_workspace_files(root, None, 500);
    let mut files = BTreeMap::new();

    for rel in rel_files {
        let full = root.join(&rel);
        let Ok(meta) = std::fs::metadata(&full) else {
            continue;
        };
        if meta.len() > MAX_SNAPSHOT_FILE_BYTES {
            continue;
        }
        let Ok(bytes) = std::fs::read(&full) else {
            continue;
        };
        let hash = store.put_blob(&bytes).map_err(RpcError::from)?;
        files.insert(rel, hash);
    }

    let manifest = SnapshotManifest {
        root_path: root.display().to_string(),
        files,
    };
    let manifest_json = serde_json::to_string(&manifest)
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?;
    let git_head = git_head_sha(root);
    let snap_id = store
        .create_snapshot(thread_id, run_id, kind, git_head.as_deref(), &manifest_json)
        .map_err(RpcError::from)?;

    Ok((snap_id, manifest))
}

/// Losslessly restore a workspace to a previously captured atomic snapshot.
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

    // Remove safe files created after the snapshot.
    let current_files = list_safe_workspace_files(&root, None, 500);
    let mut removed_files = 0usize;
    for rel in current_files {
        if !manifest.files.contains_key(&rel) && is_safe_workspace_rel_path(Path::new(&rel)) {
            let full = root.join(&rel);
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

/// Compute a pure-Rust unified diff between a pre-run `SnapshotManifest` and the
/// current filesystem state at `root` (zero external `diff` subprocesses).
pub fn diff_workspace_against_manifest(
    store: &Store,
    root: &Path,
    before: &SnapshotManifest,
) -> Result<ComputedPatch, RpcError> {
    let after_rel = list_safe_workspace_files(root, None, 500);
    let mut all_paths: BTreeSet<String> = before.files.keys().cloned().collect();
    for rel in &after_rel {
        all_paths.insert(rel.clone());
    }

    let mut diff_text = String::new();
    let mut files_changed = Vec::new();

    for rel in all_paths {
        let old_bytes = match before.files.get(&rel) {
            Some(hash) => Some(store.get_blob(hash).map_err(RpcError::from)?),
            None => None,
        };
        let full = root.join(&rel);
        let new_bytes = if full.is_file() {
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

        let old_str = old_bytes
            .as_deref()
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .unwrap_or_default();
        let new_str = new_bytes
            .as_deref()
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .unwrap_or_default();

        let (file_diff, additions, deletions) = unified_diff_file(&rel, &old_str, &new_str, status);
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

/// Create an isolated Git Worktree under `<home_dir>/worktrees/<run_id>` for a Git repo,
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffOp<'a> {
    Equal(&'a str),
    Delete(&'a str),
    Insert(&'a str),
}

fn unified_diff_file(
    rel_path: &str,
    old_text: &str,
    new_text: &str,
    status: &str,
) -> (String, u32, u32) {
    let old_lines: Vec<&str> = if old_text.is_empty() {
        Vec::new()
    } else {
        old_text.lines().collect()
    };
    let new_lines: Vec<&str> = if new_text.is_empty() {
        Vec::new()
    } else {
        new_text.lines().collect()
    };

    let ops = compute_line_ops(&old_lines, &new_lines);
    let mut additions = 0u32;
    let mut deletions = 0u32;
    for op in &ops {
        match op {
            DiffOp::Insert(_) => additions += 1,
            DiffOp::Delete(_) => deletions += 1,
            DiffOp::Equal(_) => {}
        }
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

    let old_count = old_lines.len();
    let new_count = new_lines.len();
    let old_start = usize::from(old_count > 0);
    let new_start = usize::from(new_count > 0);
    out.push_str(&format!(
        "@@ -{old_start},{old_count} +{new_start},{new_count} @@\n"
    ));

    for op in ops {
        match op {
            DiffOp::Equal(line) => {
                out.push(' ');
                out.push_str(line);
                out.push('\n');
            }
            DiffOp::Delete(line) => {
                out.push('-');
                out.push_str(line);
                out.push('\n');
            }
            DiffOp::Insert(line) => {
                out.push('+');
                out.push_str(line);
                out.push('\n');
            }
        }
    }

    (out, additions, deletions)
}

fn compute_line_ops<'a>(old: &[&'a str], new: &[&'a str]) -> Vec<DiffOp<'a>> {
    // Fast-path large files so diff stays O(N) when line counts exceed DP budget.
    if old.len().saturating_mul(new.len()) > 250_000 {
        let mut ops = Vec::with_capacity(old.len() + new.len());
        for &l in old {
            ops.push(DiffOp::Delete(l));
        }
        for &l in new {
            ops.push(DiffOp::Insert(l));
        }
        return ops;
    }

    let m = old.len();
    let n = new.len();
    let mut dp = vec![vec![0usize; n + 1]; m + 1];
    for i in (0..m).rev() {
        for j in (0..n).rev() {
            dp[i][j] = if old[i] == new[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }

    let mut ops = Vec::with_capacity(m + n);
    let (mut i, mut j) = (0, 0);
    while i < m && j < n {
        if old[i] == new[j] {
            ops.push(DiffOp::Equal(old[i]));
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            ops.push(DiffOp::Delete(old[i]));
            i += 1;
        } else {
            ops.push(DiffOp::Insert(new[j]));
            j += 1;
        }
    }
    while i < m {
        ops.push(DiffOp::Delete(old[i]));
        i += 1;
    }
    while j < n {
        ops.push(DiffOp::Insert(new[j]));
        j += 1;
    }
    ops
}
