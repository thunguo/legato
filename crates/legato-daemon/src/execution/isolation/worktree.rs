use std::path::{Path, PathBuf};
use std::process::Command;

use legato_protocol::{ErrorCode, RpcError};

use crate::infra::sandbox::{is_safe_workspace_rel_path, list_safe_workspace_files};

#[derive(Debug, Clone)]
pub struct WorktreeLease {
    #[cfg_attr(not(test), allow(dead_code))]
    pub repo_root: PathBuf,
    pub worktree_path: PathBuf,
    pub base_ref: Option<String>,
    #[cfg_attr(not(test), allow(dead_code))]
    pub is_git_worktree: bool,
}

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
#[cfg(test)]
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
