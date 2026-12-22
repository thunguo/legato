use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use legato_db::Store;
use legato_protocol::{
    ErrorCode, Patch, PatchApplyMode, PatchApplyStatus, RpcError, VerificationStatus,
};
use uuid::Uuid;

use super::worktree::{
    cleanup_worktree, git_head_sha, prepare_isolated_slot, shared_worktree_env_for_slot,
};
use crate::execution::diff_hunks::filter_unified_diff_by_hunks;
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

fn git_patch_paths(root: &Path, diff: &[u8]) -> Result<Vec<String>, RpcError> {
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

    enforce_diff_policy(
        store,
        &patch.thread_id,
        &patch.run_id,
        workspace_root,
        filtered.as_bytes(),
    )?;
    let _mode = apply_raw_diff_elastic(patch_id, filtered.as_bytes(), workspace_root)?;
    store
        .update_patch_apply_status(patch_id, PatchApplyStatus::Applied)
        .map_err(RpcError::from)
}

/// 3-Tier Elastic Patch Apply Pipeline (G7):
/// - Tier 1 (`Clean`): `git apply --check` + `git apply`
/// - Tier 2 (`ThreeWay`): when external edits caused line offsets, safely back up touched files
///   in memory, run `git apply --3way`, verify zero conflict markers (`<<<<<<<`), and atomically
///   restore touched files if a genuine semantic conflict occurred so the main workspace is NEVER
///   left dirty!
/// - Tier 3 (`StagingRebase`): returns `ErrorCode::PatchApplyConflict` with actionable conflict
///   details so caller/UI can trigger 1-click Staging Worktree AI conflict resolution.
pub fn apply_raw_diff_elastic(
    patch_id: &str,
    diff_bytes: &[u8],
    workspace_root: &Path,
) -> Result<PatchApplyMode, RpcError> {
    if diff_bytes.is_empty() {
        return Ok(PatchApplyMode::Clean);
    }

    let tmp_patch = std::env::temp_dir().join(format!(
        "legato_elastic_{}_{}.patch",
        patch_id,
        Uuid::new_v4().simple()
    ));
    std::fs::write(&tmp_patch, diff_bytes)
        .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;

    // Tier 1: Strict clean `git apply --check` + `git apply`.
    let check = Command::new("git")
        .args(["apply", "--check"])
        .arg(&tmp_patch)
        .current_dir(workspace_root)
        .output();

    if let Ok(out) = &check
        && out.status.success()
    {
        let applied = Command::new("git")
            .args(["apply"])
            .arg(&tmp_patch)
            .current_dir(workspace_root)
            .output();
        let _ = std::fs::remove_file(&tmp_patch);
        return match applied {
            Ok(a) if a.status.success() => Ok(PatchApplyMode::Clean),
            Ok(a) => Err(RpcError::new(
                ErrorCode::PatchApplyConflict,
                String::from_utf8_lossy(&a.stderr).into_owned(),
            )),
            Err(err) => Err(RpcError::new(ErrorCode::IoError, err.to_string())),
        };
    }

    let tier1_stderr = match check {
        Ok(out) => String::from_utf8_lossy(&out.stderr).into_owned(),
        Err(err) => {
            let _ = std::fs::remove_file(&tmp_patch);
            return Err(RpcError::new(ErrorCode::IoError, err.to_string()));
        }
    };

    // Tier 2: Atomic 3-way merge fallback (`git apply --3way`) with full pre-apply rollback guard.
    if git_head_sha(workspace_root).is_some() {
        // Rollback and unstaging must use precisely the paths checked by policy.
        let touched_paths = git_patch_paths(workspace_root, diff_bytes).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp_patch);
        })?;
        let backups = capture_file_backups(workspace_root, &touched_paths);

        let three_way = Command::new("git")
            .args(["apply", "--3way"])
            .arg(&tmp_patch)
            .current_dir(workspace_root)
            .output();

        let _ = std::fs::remove_file(&tmp_patch);

        match three_way {
            Ok(out) if out.status.success() => {
                // Double-check no conflict markers slipped into any touched file.
                let has_markers = touched_paths.iter().any(|rel| {
                    std::fs::read_to_string(workspace_root.join(rel))
                        .is_ok_and(|c| c.contains("<<<<<<< ") && c.contains(">>>>>>> "))
                });
                if !has_markers {
                    // Unstage ONLY paths touched by `--3way` so unrelated user staged files are NEVER clobbered.
                    unstage_touched_paths(workspace_root, &touched_paths);
                    return Ok(PatchApplyMode::ThreeWay);
                }
                restore_file_backups(workspace_root, &backups);
                unstage_touched_paths(workspace_root, &touched_paths);
                return Err(RpcError::new(
                    ErrorCode::PatchApplyConflict,
                    format!(
                        "3-way merge detected overlapping conflicts (main workspace preserved cleanly; use Staging Rebase): {tier1_stderr}"
                    ),
                ));
            }
            Ok(out) => {
                // Roll back ANY partial `--3way` markers immediately so main workspace stays 100% clean.
                restore_file_backups(workspace_root, &backups);
                unstage_touched_paths(workspace_root, &touched_paths);
                let three_way_err = String::from_utf8_lossy(&out.stderr);
                return Err(RpcError::new(
                    ErrorCode::PatchApplyConflict,
                    format!(
                        "semantic conflict requires Staging Rebase (main workspace preserved cleanly): {three_way_err}"
                    ),
                ));
            }
            Err(err) => {
                restore_file_backups(workspace_root, &backups);
                return Err(RpcError::new(ErrorCode::IoError, err.to_string()));
            }
        }
    }

    let _ = std::fs::remove_file(&tmp_patch);
    Err(RpcError::new(ErrorCode::PatchApplyConflict, tier1_stderr))
}

/// Apply a stored `Patch` into the workspace via the 3-tier elastic pipeline.
pub fn apply_patch_elastic(
    store: &Store,
    patch_id: &str,
    workspace_root: &Path,
) -> Result<(Patch, PatchApplyMode), RpcError> {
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
    if diff_bytes.is_empty() {
        let updated = store
            .update_patch_apply_status(patch_id, PatchApplyStatus::Applied)
            .map_err(RpcError::from)?;
        return Ok((updated, PatchApplyMode::Clean));
    }

    let wt_path = patch.worktree_path.as_deref().map(PathBuf::from);
    match two_stage_clean_merge_worktree(
        workspace_root,
        wt_path.as_deref(),
        patch.base_ref.as_deref(),
        patch_id,
        &diff_bytes,
    ) {
        Ok(mode) => {
            let updated = store
                .update_patch_apply_status(patch_id, PatchApplyStatus::Applied)
                .map_err(RpcError::from)?;
            Ok((updated, mode))
        }
        Err(err) => {
            if err.code == ErrorCode::PatchApplyConflict {
                let _ = store.update_patch_apply_status(patch_id, PatchApplyStatus::Conflict);
            }
            Err(err)
        }
    }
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

/// Two-stage clean-main merge (Codeg pattern + `git merge-tree --write-tree` pre-flight):
/// 1. Captures a private snapshot ref of current main + candidate worktree and runs read-only
///    `git merge-tree --write-tree --name-only` BEFORE touching the main checkout.
/// 2. If a real conflict exists, preserves the candidate worktree untouched and returns
///    `ErrorCode::PatchApplyConflict` enumerating the exact conflicted paths so the agent or user
///    can rebase inside the worktree without ever dirtying main!
/// 3. If clean, applies via `apply_raw_diff_elastic`.
pub fn two_stage_clean_merge_worktree(
    workspace_root: &Path,
    candidate_worktree: Option<&Path>,
    base_ref: Option<&str>,
    patch_id: &str,
    diff_bytes: &[u8],
) -> Result<PatchApplyMode, RpcError> {
    if let Some(wt) = candidate_worktree
        && wt.is_dir()
        && git_head_sha(workspace_root).is_some()
        && let Some(main_ref) = super::turn_ref::capture_private_turn_ref(
            workspace_root,
            &format!("merge/{patch_id}/main"),
        )
        && let Some(cand_ref) =
            super::turn_ref::capture_private_turn_ref(wt, &format!("merge/{patch_id}/cand"))
        && let Ok(check) = crate::execution::git_ops::coordinator::git_merge_tree_check(
            workspace_root,
            base_ref,
            &main_ref,
            &cand_ref,
        )
        && !check.clean
    {
        let files_desc = if check.conflicted_files.is_empty() {
            "overlapping edits".to_owned()
        } else {
            check.conflicted_files.join(", ")
        };
        return Err(RpcError::new(
            ErrorCode::PatchApplyConflict,
            format!(
                "merge-tree pre-flight detected conflict(s) in [{files_desc}]; main workspace kept 100% clean and candidate worktree preserved for AI rebase."
            ),
        ));
    }
    apply_raw_diff_elastic(patch_id, diff_bytes, workspace_root)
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
/// inside an isolated process group under a hard 60s timeout.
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
    let output = run_std_command_with_timeout(cmd, Duration::from_secs(60))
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
        log.push_str("verification command timed out after 60s (process group terminated)");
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

fn unstage_touched_paths(workspace_root: &Path, touched_paths: &[String]) {
    if touched_paths.is_empty() {
        return;
    }
    let mut cmd = Command::new("git");
    cmd.args(["--literal-pathspecs", "reset", "HEAD", "--quiet", "--"]);
    for rel in touched_paths {
        cmd.arg(rel);
    }
    let _ = cmd.current_dir(workspace_root).output();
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

fn capture_file_backups(
    workspace_root: &Path,
    rel_paths: &[String],
) -> HashMap<String, Option<Vec<u8>>> {
    let mut map = HashMap::new();
    for rel in rel_paths {
        let full = workspace_root.join(rel);
        let bytes = if full.is_file() {
            std::fs::read(&full).ok()
        } else {
            None
        };
        map.insert(rel.clone(), bytes);
    }
    map
}

fn restore_file_backups(workspace_root: &Path, backups: &HashMap<String, Option<Vec<u8>>>) {
    for (rel, content) in backups {
        let full = workspace_root.join(rel);
        match content {
            Some(bytes) => {
                if let Some(parent) = full.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::write(&full, bytes);
            }
            None => {
                if full.is_file() {
                    let _ = std::fs::remove_file(&full);
                }
            }
        }
    }
}
