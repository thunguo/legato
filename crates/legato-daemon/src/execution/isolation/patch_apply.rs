use std::path::{Path, PathBuf};
use std::process::Command;

use legato_db::Store;
use legato_protocol::{ErrorCode, Patch, PatchApplyStatus, RpcError, VerificationStatus};

use super::snapshot::restore_snapshot;
use crate::execution::diff_hunks::filter_unified_diff_by_hunks;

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
