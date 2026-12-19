use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use legato_db::Store;
use legato_protocol::{
    ErrorCode, ExternalEditor, Patch, PatchApplyStatus, PatchFileSummary, RpcError,
    SnapshotRestoreResult, VerificationStatus,
};
use serde::{Deserialize, Serialize};

use crate::diff_hunks::filter_unified_diff_by_hunks;
use crate::sandbox::{
    is_safe_workspace_rel_path, list_safe_workspace_files, stays_within_workspace,
};

const MAX_SNAPSHOT_FILE_BYTES: u64 = 1024 * 1024; // 1 MiB per file cap for snapshots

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

#[derive(Debug, Clone)]
pub struct WorktreeLease {
    pub repo_root: PathBuf,
    pub worktree_path: PathBuf,
    pub base_ref: Option<String>,
    pub is_git_worktree: bool,
}

/// Capture an atomic SHA-256 content-addressed snapshot of safe workspace files.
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
/// copying over safe uncommitted files so the agent starts from the user's exact working state.
pub fn prepare_worktree(
    home_dir: &Path,
    repo_root: &Path,
    run_id: &str,
) -> Result<WorktreeLease, RpcError> {
    let base_ref = git_head_sha(repo_root);
    if base_ref.is_none() {
        return Err(RpcError::new(
            ErrorCode::Conflict,
            "workspace is not a git repository with a valid HEAD commit",
        ));
    }

    let worktrees_dir = home_dir.join("worktrees");
    std::fs::create_dir_all(&worktrees_dir)
        .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;
    let worktree_path = worktrees_dir.join(run_id);

    let out = Command::new("git")
        .args(["worktree", "add", "--detach"])
        .arg(&worktree_path)
        .arg("HEAD")
        .current_dir(repo_root)
        .output()
        .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(RpcError::new(
            ErrorCode::IoError,
            format!("git worktree add failed: {stderr}"),
        ));
    }

    // Mirror safe dirty / untracked files from repo_root into the isolated worktree.
    let dirty_files = git_dirty_paths(repo_root);
    for rel in dirty_files {
        if !is_safe_workspace_rel_path(Path::new(&rel)) {
            continue;
        }
        let src = repo_root.join(&rel);
        let dst = worktree_path.join(&rel);
        if src.is_file() {
            if let Some(parent) = dst.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::copy(&src, &dst);
        } else if !src.exists() && dst.is_file() {
            let _ = std::fs::remove_file(&dst);
        }
    }

    Ok(WorktreeLease {
        repo_root: repo_root.to_path_buf(),
        worktree_path,
        base_ref,
        is_git_worktree: true,
    })
}

/// Prepare an isolated execution slot:
/// - Git repos: managed `git worktree` (preserving safe dirty files)
/// - Non-Git folders: APFS zero-copy CoW clone (`cp -Rc` on macOS) or safe file copy
pub fn prepare_isolated_slot(
    home_dir: &Path,
    workspace_root: &Path,
    slot_id: &str,
) -> Result<WorktreeLease, RpcError> {
    if git_head_sha(workspace_root).is_some() {
        return prepare_worktree(home_dir, workspace_root, slot_id);
    }

    let clones_dir = home_dir.join("sandboxes");
    std::fs::create_dir_all(&clones_dir)
        .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;
    let sandbox_path = clones_dir.join(slot_id);
    if sandbox_path.exists() {
        let _ = std::fs::remove_dir_all(&sandbox_path);
    }
    std::fs::create_dir_all(&sandbox_path)
        .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;

    let safe_files = list_safe_workspace_files(workspace_root, None, 500);
    for rel in safe_files {
        let src = workspace_root.join(&rel);
        let dst = sandbox_path.join(&rel);
        if let Some(parent) = dst.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        #[cfg(target_os = "macos")]
        {
            // Try APFS zero-copy clonefile (`cp -c`), falling back to regular copy.
            let cloned = Command::new("cp")
                .args(["-c"])
                .arg(&src)
                .arg(&dst)
                .status()
                .is_ok_and(|s| s.success());
            if !cloned {
                let _ = std::fs::copy(&src, &dst);
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = std::fs::copy(&src, &dst);
        }
    }

    Ok(WorktreeLease {
        repo_root: workspace_root.to_path_buf(),
        worktree_path: sandbox_path,
        base_ref: None,
        is_git_worktree: false,
    })
}

/// Remove a managed Git Worktree or APFS CoW sandbox cleanly.
pub fn cleanup_worktree(lease: &WorktreeLease) {
    if lease.is_git_worktree {
        let _ = Command::new("git")
            .args(["worktree", "remove", "--force"])
            .arg(&lease.worktree_path)
            .current_dir(&lease.repo_root)
            .output();
    } else {
        let _ = std::fs::remove_dir_all(&lease.worktree_path);
    }
}

/// Apply ONLY selected hunks (`hunk_ids`) of a stored `Patch` into the workspace.
pub fn apply_patch_hunks_to_workspace(
    store: &Store,
    patch_id: &str,
    hunk_ids: &[String],
    workspace_root: &Path,
) -> Result<Patch, RpcError> {
    let patch = store.get_patch(patch_id).map_err(RpcError::from)?;
    let diff_bytes = store
        .get_blob(&patch.diff_blob_hash)
        .map_err(RpcError::from)?;
    let full_diff = String::from_utf8_lossy(&diff_bytes);
    let filtered = filter_unified_diff_by_hunks(&full_diff, hunk_ids);
    if filtered.trim().is_empty() {
        return Err(RpcError::new(
            ErrorCode::InvalidParams,
            "no matching hunks selected for apply",
        ));
    }

    apply_raw_diff_to_workspace(patch_id, filtered.as_bytes(), workspace_root)?;
    store
        .update_patch_apply_status(patch_id, PatchApplyStatus::Applied)
        .map_err(RpcError::from)
}

/// Read a workspace (or worktree) file after strict sandbox validation.
pub fn read_safe_workspace_file(base_root: &Path, rel_path: &str) -> Result<String, RpcError> {
    let rel = Path::new(rel_path);
    if !is_safe_workspace_rel_path(rel) {
        return Err(RpcError::new(
            ErrorCode::Unauthorized,
            format!("path '{rel_path}' is blocked by workspace safety policy"),
        ));
    }
    let full = base_root.join(rel);
    if !full.is_file() {
        return Err(RpcError::new(
            ErrorCode::NotFound,
            format!("file not found: {rel_path}"),
        ));
    }
    if !stays_within_workspace(base_root, &full) {
        return Err(RpcError::new(
            ErrorCode::Unauthorized,
            format!("path '{rel_path}' escapes workspace boundary"),
        ));
    }
    std::fs::read_to_string(&full).map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))
}

/// Write a workspace (or worktree) file after strict sandbox validation (for light inline edit + Cmd+S).
pub fn write_safe_workspace_file(
    base_root: &Path,
    rel_path: &str,
    content: &str,
) -> Result<usize, RpcError> {
    let rel = Path::new(rel_path);
    if !is_safe_workspace_rel_path(rel) {
        return Err(RpcError::new(
            ErrorCode::Unauthorized,
            format!("path '{rel_path}' is blocked by workspace safety policy"),
        ));
    }
    let full = base_root.join(rel);
    if let Some(parent) = full.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;
    }
    // Verify parent stays inside workspace before writing.
    if let Some(parent) = full.parent()
        && !stays_within_workspace(base_root, parent)
    {
        return Err(RpcError::new(
            ErrorCode::Unauthorized,
            format!("path '{rel_path}' escapes workspace boundary"),
        ));
    }
    std::fs::write(&full, content.as_bytes())
        .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;
    Ok(content.len())
}

/// Open a workspace or worktree file in Cursor, VS Code, Zed, or Finder at an optional line number.
pub fn open_in_external_editor(
    editor: ExternalEditor,
    target_path: &Path,
    line: Option<u32>,
) -> Result<bool, RpcError> {
    let path_str = target_path.display().to_string();
    let with_line = match line {
        Some(ln) if ln > 0 => format!("{path_str}:{ln}"),
        _ => path_str.clone(),
    };

    let launched = match editor {
        ExternalEditor::Cursor => Command::new("cursor")
            .args(["-g", &with_line])
            .spawn()
            .or_else(|_| {
                Command::new("open")
                    .args(["-a", "Cursor", &path_str])
                    .spawn()
            })
            .is_ok(),
        ExternalEditor::Vscode => Command::new("code")
            .args(["-g", &with_line])
            .spawn()
            .or_else(|_| {
                Command::new("open")
                    .args(["-a", "Visual Studio Code", &path_str])
                    .spawn()
            })
            .is_ok(),
        ExternalEditor::Zed => Command::new("zed")
            .arg(&with_line)
            .spawn()
            .or_else(|_| Command::new("open").args(["-a", "Zed", &path_str]).spawn())
            .is_ok(),
        ExternalEditor::Finder => Command::new("open").args(["-R", &path_str]).spawn().is_ok(),
    };

    Ok(launched)
}

fn apply_raw_diff_to_workspace(
    patch_id: &str,
    diff_bytes: &[u8],
    workspace_root: &Path,
) -> Result<(), RpcError> {
    let tmp_patch = std::env::temp_dir().join(format!("legato_hunk_{patch_id}.patch"));
    std::fs::write(&tmp_patch, diff_bytes)
        .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;

    let check = Command::new("git")
        .args(["apply", "--check"])
        .arg(&tmp_patch)
        .current_dir(workspace_root)
        .output();

    let res = match check {
        Ok(out) if out.status.success() => {
            let applied = Command::new("git")
                .args(["apply"])
                .arg(&tmp_patch)
                .current_dir(workspace_root)
                .output();
            match applied {
                Ok(a) if a.status.success() => Ok(()),
                Ok(a) => Err(RpcError::new(
                    ErrorCode::PatchApplyConflict,
                    String::from_utf8_lossy(&a.stderr).into_owned(),
                )),
                Err(err) => Err(RpcError::new(ErrorCode::IoError, err.to_string())),
            }
        }
        Ok(out) => Err(RpcError::new(
            ErrorCode::PatchApplyConflict,
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )),
        Err(err) => Err(RpcError::new(ErrorCode::IoError, err.to_string())),
    };

    let _ = std::fs::remove_file(&tmp_patch);
    res
}

/// Apply a stored `Patch` into the workspace using `git apply --check` + `git apply`.
pub fn apply_patch_to_workspace(
    store: &Store,
    patch_id: &str,
    workspace_root: &Path,
) -> Result<Patch, RpcError> {
    let patch = store.get_patch(patch_id).map_err(RpcError::from)?;
    let diff_bytes = store
        .get_blob(&patch.diff_blob_hash)
        .map_err(RpcError::from)?;
    if diff_bytes.is_empty() {
        return store
            .update_patch_apply_status(patch_id, PatchApplyStatus::Applied)
            .map_err(RpcError::from);
    }

    let tmp_patch = std::env::temp_dir().join(format!("legato_{patch_id}.patch"));
    std::fs::write(&tmp_patch, &diff_bytes)
        .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;

    let check = Command::new("git")
        .args(["apply", "--check"])
        .arg(&tmp_patch)
        .current_dir(workspace_root)
        .output();

    let result = match check {
        Ok(out) if out.status.success() => {
            let applied = Command::new("git")
                .args(["apply"])
                .arg(&tmp_patch)
                .current_dir(workspace_root)
                .output();
            match applied {
                Ok(a) if a.status.success() => store
                    .update_patch_apply_status(patch_id, PatchApplyStatus::Applied)
                    .map_err(RpcError::from),
                Ok(a) => {
                    let _ = store.update_patch_apply_status(patch_id, PatchApplyStatus::Conflict);
                    Err(RpcError::new(
                        ErrorCode::PatchApplyConflict,
                        String::from_utf8_lossy(&a.stderr).into_owned(),
                    ))
                }
                Err(err) => Err(RpcError::new(ErrorCode::IoError, err.to_string())),
            }
        }
        Ok(out) => {
            let _ = store.update_patch_apply_status(patch_id, PatchApplyStatus::Conflict);
            Err(RpcError::new(
                ErrorCode::PatchApplyConflict,
                String::from_utf8_lossy(&out.stderr).into_owned(),
            ))
        }
        Err(err) => Err(RpcError::new(ErrorCode::IoError, err.to_string())),
    };

    let _ = std::fs::remove_file(&tmp_patch);
    result
}

/// Revert an applied `Patch` via `git apply -R` (or fallback to run's base snapshot).
pub fn revert_patch_in_workspace(
    store: &Store,
    patch_id: &str,
    workspace_root: &Path,
) -> Result<Patch, RpcError> {
    let patch = store.get_patch(patch_id).map_err(RpcError::from)?;
    let diff_bytes = store
        .get_blob(&patch.diff_blob_hash)
        .map_err(RpcError::from)?;

    let tmp_patch = std::env::temp_dir().join(format!("legato_rev_{patch_id}.patch"));
    std::fs::write(&tmp_patch, &diff_bytes)
        .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;

    let reverted = Command::new("git")
        .args(["apply", "-R"])
        .arg(&tmp_patch)
        .current_dir(workspace_root)
        .output();
    let _ = std::fs::remove_file(&tmp_patch);

    match reverted {
        Ok(out) if out.status.success() => store
            .update_patch_apply_status(patch_id, PatchApplyStatus::Reverted)
            .map_err(RpcError::from),
        _ => {
            // Fallback to run base snapshot if available.
            let run = store.get_run(&patch.run_id).map_err(RpcError::from)?;
            if let Some(snap_id) = run.base_snapshot_id {
                let _ = restore_snapshot(store, &snap_id)?;
                store
                    .update_patch_apply_status(patch_id, PatchApplyStatus::Reverted)
                    .map_err(RpcError::from)
            } else {
                Err(RpcError::new(
                    ErrorCode::PatchApplyConflict,
                    "unable to revert patch cleanly",
                ))
            }
        }
    }
}

/// Execute a verification command for a patch and persist verification status + log.
pub fn verify_patch_command(
    store: &Store,
    patch_id: &str,
    workspace_root: &Path,
    command: &str,
) -> Result<Patch, RpcError> {
    let patch = store.get_patch(patch_id).map_err(RpcError::from)?;
    let run_dir = patch
        .worktree_path
        .as_deref()
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| workspace_root.to_path_buf());

    let output = Command::new("sh")
        .arg("-c")
        .arg(command)
        .current_dir(&run_dir)
        .output()
        .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let log = if stderr.is_empty() {
        stdout.into_owned()
    } else if stdout.is_empty() {
        stderr.into_owned()
    } else {
        format!("{stdout}\n{stderr}")
    };

    let status = if output.status.success() {
        VerificationStatus::Passed
    } else {
        VerificationStatus::Failed
    };

    store
        .update_patch_verification(patch_id, status, Some(&log))
        .map_err(RpcError::from)
}

/// Return short git HEAD SHA if `dir` is inside a Git repo with at least one commit.
#[must_use]
pub fn git_head_sha(dir: &Path) -> Option<String> {
    if !dir.is_dir() {
        return None;
    }
    let out = Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .current_dir(dir)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let sha = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (!sha.is_empty()).then_some(sha)
}

/// Collect relative paths of modified/untracked files via `git status --porcelain`.
#[must_use]
pub fn git_dirty_paths(dir: &Path) -> Vec<String> {
    let Ok(out) = Command::new("git")
        .args(["status", "--porcelain", "-uall"])
        .current_dir(dir)
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let trimmed = line.get(3..)?.trim();
            if trimmed.is_empty() {
                None
            } else {
                // Handle renames `old -> new`
                Some(
                    trimmed
                        .rsplit(" -> ")
                        .next()
                        .unwrap_or(trimmed)
                        .trim_matches('"')
                        .to_owned(),
                )
            }
        })
        .collect()
}

/// Summarize workspace git diff for Live Context Spine handoff packets.
#[must_use]
pub fn git_diff_stat(dir: &Path) -> (usize, String) {
    let dirty = git_dirty_paths(dir)
        .into_iter()
        .filter(|p| is_safe_workspace_rel_path(Path::new(p)))
        .collect::<Vec<_>>();
    if dirty.is_empty() {
        return (0, String::new());
    }
    let stat = Command::new("git")
        .args(["diff", "--stat"])
        .current_dir(dir)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default();
    let preview = if stat.is_empty() {
        dirty.join(", ")
    } else {
        stat
    };
    (dirty.len(), preview)
}

// ---------------------------------------------------------------------------
// Pure-Rust Unified Diff generator (clean Myers/LCS line diff, zero subprocesses)
// ---------------------------------------------------------------------------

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

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn direct_snapshot_diff_and_lossless_rollback_including_github_dotfile()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempdir()?;
        let store = Store::open_in_memory()?;
        let ws = store.create_workspace(
            "Repo",
            &tmp.path().display().to_string(),
            legato_protocol::WorkspaceMode::Engineering,
            legato_protocol::IsolationMode::DirectSnapshot,
        )?;
        let thread = store.create_thread(
            &ws.id,
            None,
            "Snapshot test",
            legato_protocol::WorkspaceMode::Engineering,
        )?;

        // Seed files including `.github/workflows/ci.yml` and blocked `.env`
        std::fs::create_dir_all(tmp.path().join(".github/workflows"))?;
        std::fs::write(
            tmp.path().join("src.rs"),
            "fn main() {\n    println!(\"v1\");\n}\n",
        )?;
        std::fs::write(tmp.path().join(".github/workflows/ci.yml"), "name: CI\n")?;
        std::fs::write(tmp.path().join(".env"), "SECRET=do_not_capture\n")?;

        let (snap_id, manifest) =
            capture_snapshot(&store, tmp.path(), &thread.id, None, "pre_run")?;
        assert!(manifest.files.contains_key("src.rs"));
        assert!(manifest.files.contains_key(".github/workflows/ci.yml"));
        assert!(
            !manifest.files.contains_key(".env"),
            ".env must never be snapshotted"
        );

        // Mutate existing file, update `.github/workflows/ci.yml`, and create a new file
        std::fs::write(
            tmp.path().join("src.rs"),
            "fn main() {\n    println!(\"v2\");\n}\n",
        )?;
        std::fs::write(tmp.path().join(".github/workflows/ci.yml"), "name: CI v2\n")?;
        std::fs::write(tmp.path().join("extra.rs"), "pub const X: i32 = 1;\n")?;

        let computed = diff_workspace_against_manifest(&store, tmp.path(), &manifest)?;
        assert_eq!(computed.files_changed.len(), 3);
        assert!(computed.diff_text.contains("-    println!(\"v1\");"));
        assert!(computed.diff_text.contains("+    println!(\"v2\");"));
        assert!(computed.diff_text.contains(".github/workflows/ci.yml"));

        // Lossless atomic rollback restores v1 and deletes extra.rs, leaving .env untouched
        let restored = restore_snapshot(&store, &snap_id)?;
        assert_eq!(restored.restored_files, 2);
        assert_eq!(restored.removed_files, 1);
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("src.rs"))?,
            "fn main() {\n    println!(\"v1\");\n}\n"
        );
        assert!(!tmp.path().join("extra.rs").exists());
        assert_eq!(
            std::fs::read_to_string(tmp.path().join(".env"))?,
            "SECRET=do_not_capture\n"
        );
        Ok(())
    }

    #[test]
    fn worktree_isolation_and_patch_apply_revert_cycle() -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempdir()?;
        let repo = tmp.path().join("repo");
        let home = tmp.path().join("home");
        std::fs::create_dir_all(&repo)?;
        std::fs::write(repo.join("lib.rs"), "pub fn answer() -> i32 { 41 }\n")?;

        // Initialize a real temporary git repo
        for args in [
            vec!["init", "-q"],
            vec!["config", "user.email", "test@legato.local"],
            vec!["config", "user.name", "Legato Test"],
            vec!["add", "lib.rs"],
            vec!["commit", "-q", "-m", "initial"],
        ] {
            let st = Command::new("git")
                .args(&args)
                .current_dir(&repo)
                .status()?;
            assert!(st.success(), "git {:?} failed", args);
        }

        let store = Store::open_in_memory()?;
        let ws = store.create_workspace(
            "GitRepo",
            &repo.display().to_string(),
            legato_protocol::WorkspaceMode::Engineering,
            legato_protocol::IsolationMode::WorktreeCow,
        )?;
        let thread = store.create_thread(
            &ws.id,
            None,
            "Worktree test",
            legato_protocol::WorkspaceMode::Engineering,
        )?;
        let run = store.create_run(
            &thread.id,
            legato_protocol::RunShape::Single,
            legato_protocol::IsolationMode::WorktreeCow,
            "fix answer",
            Some("claude"),
            None,
        )?;

        let lease = prepare_worktree(&home, &repo, &run.id)?;
        assert!(lease.worktree_path.is_dir());

        let (_snap_id, before) = capture_snapshot(
            &store,
            &lease.worktree_path,
            &thread.id,
            Some(&run.id),
            "pre_run",
        )?;

        // Agent edits ONLY inside the isolated worktree
        std::fs::write(
            lease.worktree_path.join("lib.rs"),
            "pub fn answer() -> i32 { 42 }\n",
        )?;
        // Main repo is still untouched!
        assert!(std::fs::read_to_string(repo.join("lib.rs"))?.contains("41"));

        let computed = diff_workspace_against_manifest(&store, &lease.worktree_path, &before)?;
        let patch = store.create_patch(
            &run.id,
            None,
            &thread.id,
            "Return 42",
            "Updated answer() to return 42",
            lease.base_ref.as_deref(),
            None,
            Some(&lease.worktree_path.display().to_string()),
            &computed.diff_text,
            &computed.files_changed,
        )?;

        // Verify inside worktree
        let verified = verify_patch_command(&store, &patch.id, &repo, "grep -q '42' lib.rs")?;
        assert_eq!(verified.verification_status, VerificationStatus::Passed);

        // Apply patch cleanly to main repo
        let applied = apply_patch_to_workspace(&store, &patch.id, &repo)?;
        assert_eq!(applied.apply_status, PatchApplyStatus::Applied);
        assert!(std::fs::read_to_string(repo.join("lib.rs"))?.contains("42"));

        // Revert patch cleanly
        let reverted = revert_patch_in_workspace(&store, &patch.id, &repo)?;
        assert_eq!(reverted.apply_status, PatchApplyStatus::Reverted);
        assert!(std::fs::read_to_string(repo.join("lib.rs"))?.contains("41"));

        cleanup_worktree(&lease);
        Ok(())
    }
}
