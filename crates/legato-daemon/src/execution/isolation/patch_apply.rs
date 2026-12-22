use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use legato_db::Store;
use legato_protocol::{
    ErrorCode, Patch, PatchApplyMode, PatchApplyStatus, RpcError, VerificationStatus,
};
use uuid::Uuid;

use super::merge_queue::{Stage, apply_candidate};
use super::worktree::{cleanup_worktree, prepare_isolated_slot, shared_worktree_env_for_slot};
use crate::execution::harness::process_group::run_std_command_with_timeout;

/// Evaluate the bytes Git will actually consume. Stored file summaries may be stale,
/// incomplete, or cover more files than a selected set of hunks.
pub(crate) fn enforce_diff_policy(
    store: &Store,
    thread_id: &str,
    run_id: &str,
    root: &Path,
    diff: &[u8],
) -> Result<(), RpcError> {
    if diff.is_empty() {
        return Ok(());
    }
    let thread = store.get_thread(thread_id).map_err(RpcError::from)?;
    let decision = crate::infra::PolicyEvaluator::new(store.clone()).evaluate_patch_paths(
        &git_patch_paths(root, diff)?,
        &crate::infra::PolicyEvalContext {
            workspace_id: Some(&thread.workspace_id),
            workspace_root: Some(root),
            thread_id: Some(thread_id),
            run_id: Some(run_id),
            ..Default::default()
        },
    );
    // Non-interactive merge paths cannot implicitly satisfy a confirmation rule.
    if decision.effect != legato_protocol::PolicyEffect::Allow {
        return Err(RpcError::new(ErrorCode::Unauthorized, decision.reason));
    }
    Ok(())
}

pub(super) fn git_patch_paths(root: &Path, diff: &[u8]) -> Result<Vec<String>, RpcError> {
    let mut paths = std::collections::BTreeSet::new();
    let mut file = tempfile::NamedTempFile::new()
        .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;
    std::io::Write::write_all(&mut file, diff)
        .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;
    // Forward numstat names the destination. Reverse numstat also covers rename sources.
    for reverse in [false, true] {
        if reverse
            && !diff
                .split(|b| *b == b'\n')
                .any(|line| line.starts_with(b"rename ") || line.starts_with(b"copy "))
        {
            break;
        }
        let mut git = Command::new("git");
        git.current_dir(root).args(["apply", "--numstat", "-z"]);
        if reverse {
            git.arg("--reverse");
        }
        let output = git
            .arg(file.path())
            .output()
            .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;
        if !output.status.success() || output.stdout.is_empty() {
            return Err(RpcError::new(
                ErrorCode::PatchApplyConflict,
                format!(
                    "Cannot determine patch paths: {}",
                    String::from_utf8_lossy(&output.stderr)
                ),
            ));
        }
        let stats = std::str::from_utf8(&output.stdout)
            .map_err(|_| RpcError::new(ErrorCode::Unauthorized, "non-UTF-8 patch path"))?;
        for record in stats.split_terminator('\0') {
            let path = record
                .splitn(3, '\t')
                .nth(2)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| RpcError::new(ErrorCode::Unauthorized, "missing patch path"))?;
            paths.insert(
                Path::new(path)
                    .components()
                    .collect::<PathBuf>()
                    .to_string_lossy()
                    .into_owned(),
            );
        }
    }
    Ok(paths.into_iter().collect())
}

pub fn apply_patch_hunks_to_workspace(
    store: &Store,
    patch_id: &str,
    hunk_ids: &[String],
    workspace_root: &Path,
) -> Result<Patch, RpcError> {
    if hunk_ids.is_empty() {
        return Err(RpcError::new(ErrorCode::InvalidParams, "no hunks selected"));
    }
    apply_candidate(store, patch_id, workspace_root, hunk_ids, false, None).map(|(patch, _)| patch)
}

/// Prepare seed patches in a private Git index before updating an isolated checkout.
pub fn apply_raw_diff_elastic(
    _patch_id: &str,
    diff_bytes: &[u8],
    workspace_root: &Path,
) -> Result<PatchApplyMode, RpcError> {
    if diff_bytes.is_empty() {
        return Ok(PatchApplyMode::Clean);
    }
    let mut stage = Stage::new(workspace_root)?;
    let mode = stage.patch(diff_bytes, None)?;
    stage.publish(None)?;
    Ok(mode)
}

/// Apply a stored patch, automatically gating Compare and disk-drift merges.
pub fn apply_patch_elastic(
    store: &Store,
    patch_id: &str,
    workspace_root: &Path,
) -> Result<(Patch, PatchApplyMode), RpcError> {
    apply_candidate(store, patch_id, workspace_root, &[], false, None)
}

/// Apply a stored `Patch` into the workspace (backwards-compatible wrapper over `apply_patch_elastic`).
pub fn apply_patch_to_workspace(
    store: &Store,
    patch_id: &str,
    workspace_root: &Path,
) -> Result<Patch, RpcError> {
    let (patch, _mode) = apply_patch_elastic(store, patch_id, workspace_root)?;
    Ok(patch)
}

/// Stage a combined diff (e.g. Surgical Hunk/File Mix) inside an isolated dependency-ready
/// worktree, run an optional verification command (<=30s timeout), and ONLY apply to the main
/// workspace if staging verification succeeds.
pub fn verify_diff_in_staging_worktree(
    home_dir: &Path,
    workspace_root: &Path,
    slot_id: &str,
    diff_bytes: &[u8],
    verify_cmd: Option<&str>,
) -> Result<String, RpcError> {
    let lease = prepare_isolated_slot(home_dir, workspace_root, slot_id)?;
    let result = (|| -> Result<String, RpcError> {
        let _mode = apply_raw_diff_elastic(slot_id, diff_bytes, &lease.worktree_path)?;
        if let Some(cmd) = verify_cmd.map(str::trim).filter(|s| !s.is_empty()) {
            let (ok, log) = run_verify_command_in_dir(workspace_root, &lease.worktree_path, cmd)?;
            if !ok {
                return Err(RpcError::new(
                    ErrorCode::PatchApplyConflict,
                    format!("staging verification failed (main workspace untouched):\n{log}"),
                ));
            }
            Ok(log)
        } else {
            Ok("staging apply succeeded".to_owned())
        }
    })();
    cleanup_worktree(&lease);
    result
}

/// Run a verification command in `run_dir` with shared worktree env (`CARGO_TARGET_DIR`, etc.)
/// inside an isolated process group under a hard 30s timeout.
pub fn run_verify_command_in_dir(
    repo_root: &Path,
    run_dir: &Path,
    command: &str,
) -> Result<(bool, String), RpcError> {
    let mut cmd = Command::new("sh");
    cmd.arg("-c").arg(command).current_dir(run_dir);
    let slot_key = run_dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("verify");
    for (k, v) in shared_worktree_env_for_slot(repo_root, slot_key) {
        cmd.env(k, v);
    }
    let output = run_std_command_with_timeout(cmd, Duration::from_secs(30))
        .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let mut log = if stderr.is_empty() {
        stdout.into_owned()
    } else if stdout.is_empty() {
        stderr.into_owned()
    } else {
        format!("{stdout}\n{stderr}")
    };
    if output.timed_out {
        if !log.is_empty() {
            log.push('\n');
        }
        log.push_str("verification command timed out after 30s (process group terminated)");
    }
    Ok((output.success, log))
}

/// Revert an applied `Patch` via `git apply -R`.
///
/// Never silently falls back to `restore_snapshot`, because doing so would overwrite unrelated
/// manual edits made after the patch was applied; instead returns `PatchApplyConflict` so the
/// user can explicitly choose a full snapshot rollback if desired.
pub fn revert_patch_in_workspace(
    store: &Store,
    patch_id: &str,
    workspace_root: &Path,
) -> Result<Patch, RpcError> {
    let patch = store.get_patch(patch_id).map_err(RpcError::from)?;
    let diff_bytes = store
        .get_blob(&patch.diff_blob_hash)
        .map_err(RpcError::from)?;
    enforce_diff_policy(
        store,
        &patch.thread_id,
        &patch.run_id,
        workspace_root,
        &diff_bytes,
    )?;

    let tmp_patch = std::env::temp_dir().join(format!(
        "legato_rev_{}_{}.patch",
        patch_id,
        Uuid::new_v4().simple()
    ));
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
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
            Err(RpcError::new(
                ErrorCode::PatchApplyConflict,
                format!(
                    "unable to revert patch cleanly without overwriting subsequent workspace edits (use explicit Snapshot Restore if you want to discard later changes): {stderr}"
                ),
            ))
        }
        Err(err) => Err(RpcError::new(ErrorCode::IoError, err.to_string())),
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

    let (ok, log) = run_verify_command_in_dir(workspace_root, &run_dir, command)?;
    let status = if ok {
        VerificationStatus::Passed
    } else {
        VerificationStatus::Failed
    };

    store
        .update_patch_verification(patch_id, status, Some(&log))
        .map_err(RpcError::from)
}
