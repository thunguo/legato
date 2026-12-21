use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use legato_protocol::{ErrorCode, RpcError};
use uuid::Uuid;

use super::worktree::{cleanup_worktree_path, git_head_sha, hydrate_worktree_dependencies};
use crate::execution::git_ops::coordinator::with_repo_git_write_lock;
use crate::infra::sandbox::safe_remove_managed_worktree_dir;

/// Maximum pre-warmed detached worktrees retained per repository.
#[allow(dead_code)]
pub const MAX_WARM_WORKTREES_PER_REPO: usize = 2;

/// Idle time-to-live before a warm worktree is recycled by background maintenance.
pub const WARM_WORKTREE_TTL: Duration = Duration::from_secs(15 * 60);

#[derive(Debug, Clone)]
struct WarmWorktreeEntry {
    repo_root: PathBuf,
    worktree_path: PathBuf,
    head_sha: String,
    hydrated: bool,
    created_at: Instant,
}

/// Small bounded pool (0–2 slots per repository) of detached Git worktrees pre-created at `HEAD`
/// so Compare / WorktreeCow runs can acquire a ready slot in milliseconds instead of waiting for
/// `git worktree add` + dependency CoW hydration from scratch.
#[derive(Debug, Default)]
pub struct WorktreePool {
    entries: Mutex<HashMap<PathBuf, VecDeque<WarmWorktreeEntry>>>,
}

fn canonical_key(repo_root: &Path) -> PathBuf {
    repo_root
        .canonicalize()
        .unwrap_or_else(|_| repo_root.to_path_buf())
}

/// Process-wide singleton warm worktree pool shared by `isolation::worktree` and `app::lifecycle`.
#[must_use]
pub fn global_worktree_pool() -> &'static WorktreePool {
    static POOL: OnceLock<WorktreePool> = OnceLock::new();
    POOL.get_or_init(WorktreePool::default)
}

impl WorktreePool {
    /// Number of currently pooled warm worktrees for `repo_root`.
    #[allow(dead_code)]
    #[must_use]
    pub fn warm_count(&self, repo_root: &Path) -> usize {
        let key = canonical_key(repo_root);
        self.entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&key)
            .map_or(0, VecDeque::len)
    }

    /// Pre-warm one detached worktree at `HEAD` for `repo_root` if the repo currently has fewer
    /// than `MAX_WARM_WORKTREES_PER_REPO` pooled entries.
    ///
    /// Returns `Ok(true)` if a new warm slot was created, or `Ok(false)` if already at capacity
    /// or `repo_root` is not a valid Git repository with a HEAD commit.
    #[allow(dead_code)]
    pub fn prewarm_one(&self, home_dir: &Path, repo_root: &Path) -> Result<bool, RpcError> {
        let Some(head_sha) = git_head_sha(repo_root) else {
            return Ok(false);
        };
        let key = canonical_key(repo_root);
        {
            let guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
            if guard
                .get(&key)
                .is_some_and(|q| q.len() >= MAX_WARM_WORKTREES_PER_REPO)
            {
                return Ok(false);
            }
        }

        let worktrees_dir = home_dir.join("worktrees");
        std::fs::create_dir_all(&worktrees_dir)
            .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;
        let slot_id = format!(".warm_{}", Uuid::new_v4().simple());
        let warm_path = worktrees_dir.join(&slot_id);

        let out = with_repo_git_write_lock(repo_root, || {
            Command::new("git")
                .args(["worktree", "add", "--detach"])
                .arg(&warm_path)
                .arg("HEAD")
                .current_dir(repo_root)
                .output()
        })
        .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;

        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            return Err(RpcError::new(
                ErrorCode::IoError,
                format!("git worktree prewarm failed: {stderr}"),
            ));
        }

        hydrate_worktree_dependencies(home_dir, repo_root, &warm_path, &slot_id);

        let mut guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        let queue = guard.entry(key).or_default();
        if queue.len() >= MAX_WARM_WORKTREES_PER_REPO {
            drop(guard);
            cleanup_worktree_path(repo_root, &warm_path);
            return Ok(false);
        }
        queue.push_back(WarmWorktreeEntry {
            repo_root: repo_root.to_path_buf(),
            worktree_path: warm_path,
            head_sha,
            hydrated: true,
            created_at: Instant::now(),
        });
        Ok(true)
    }

    /// Attempt to acquire a pre-warmed worktree matching `expected_head` and atomically relocate
    /// it to `target_path` via `git worktree move`.
    ///
    /// Returns `Some(hydrated)` on a warm hit (`hydrated == true` means dependencies were already
    /// CoW-cloned during prewarm), or `None` if no valid warm entry was available.
    #[must_use]
    pub fn try_acquire(
        &self,
        repo_root: &Path,
        target_path: &Path,
        expected_head: &str,
    ) -> Option<bool> {
        let key = canonical_key(repo_root);
        let mut stale_to_clean = Vec::new();
        let mut candidate: Option<WarmWorktreeEntry> = None;

        {
            let mut guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(queue) = guard.get_mut(&key) {
                while let Some(entry) = queue.pop_front() {
                    let expired = entry.created_at.elapsed() > WARM_WORKTREE_TTL;
                    let head_matches = entry.head_sha == expected_head;
                    let exists = entry.worktree_path.is_dir();
                    if !expired && head_matches && exists {
                        candidate = Some(entry);
                        break;
                    }
                    stale_to_clean.push(entry);
                }
                if queue.is_empty() {
                    guard.remove(&key);
                }
            }
        }

        for stale in stale_to_clean {
            cleanup_worktree_path(&stale.repo_root, &stale.worktree_path);
        }

        let entry = candidate?;
        if target_path.exists() {
            cleanup_worktree_path(repo_root, target_path);
        }
        if let Some(parent) = target_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }

        let moved = with_repo_git_write_lock(repo_root, || {
            Command::new("git")
                .args(["worktree", "move"])
                .arg(&entry.worktree_path)
                .arg(target_path)
                .current_dir(repo_root)
                .output()
                .is_ok_and(|o| o.status.success())
        });

        if moved && target_path.is_dir() {
            return Some(entry.hydrated);
        }

        // Move failed (e.g. external race): discard cleanly and fall back to fresh creation.
        cleanup_worktree_path(&entry.repo_root, &entry.worktree_path);
        let _ = safe_remove_managed_worktree_dir(target_path, Some(repo_root));
        None
    }

    /// Prune expired or HEAD-drifted warm worktrees across all repositories.
    pub fn prune_stale(&self) -> usize {
        let mut stale = Vec::new();
        {
            let mut guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
            let keys: Vec<PathBuf> = guard.keys().cloned().collect();
            for key in keys {
                let current_head = git_head_sha(&key);
                if let Some(queue) = guard.get_mut(&key) {
                    let mut kept = VecDeque::new();
                    while let Some(entry) = queue.pop_front() {
                        let valid = entry.created_at.elapsed() <= WARM_WORKTREE_TTL
                            && entry.worktree_path.is_dir()
                            && current_head.as_deref() == Some(entry.head_sha.as_str());
                        if valid {
                            kept.push_back(entry);
                        } else {
                            stale.push(entry);
                        }
                    }
                    if kept.is_empty() {
                        guard.remove(&key);
                    } else {
                        *queue = kept;
                    }
                }
            }
        }
        let count = stale.len();
        for entry in stale {
            cleanup_worktree_path(&entry.repo_root, &entry.worktree_path);
        }
        count
    }

    /// Remove every pooled warm worktree cleanly on daemon shutdown.
    pub fn shutdown_all(&self) {
        let drained: Vec<WarmWorktreeEntry> = {
            let mut guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
            guard
                .drain()
                .flat_map(|(_, queue)| queue.into_iter())
                .collect()
        };
        for entry in drained {
            cleanup_worktree_path(&entry.repo_root, &entry.worktree_path);
        }
    }
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    fn git(repo: &Path, args: &[&str]) -> Result<(), Box<dyn std::error::Error>> {
        let out = Command::new("git").args(args).current_dir(repo).output()?;
        if !out.status.success() {
            return Err(format!(
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            )
            .into());
        }
        Ok(())
    }

    #[test]
    fn warm_pool_acquires_on_head_match_and_invalidates_on_head_advance()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempdir()?;
        let repo = tmp.path().join("repo");
        let home = tmp.path().join("home");
        std::fs::create_dir_all(&repo)?;
        std::fs::write(repo.join("main.rs"), "fn main() {}\n")?;
        git(&repo, &["init", "-q"])?;
        git(&repo, &["config", "user.email", "test@legato.local"])?;
        git(&repo, &["config", "user.name", "Legato Test"])?;
        git(&repo, &["add", "main.rs"])?;
        git(&repo, &["commit", "-q", "-m", "v1"])?;

        let pool = WorktreePool::default();
        assert!(pool.prewarm_one(&home, &repo)?);
        assert!(pool.prewarm_one(&home, &repo)?);
        // Bounded to MAX_WARM_WORKTREES_PER_REPO = 2.
        assert!(!pool.prewarm_one(&home, &repo)?);
        assert_eq!(pool.warm_count(&repo), 2);

        let head_v1 = git_head_sha(&repo).ok_or("missing HEAD v1")?;
        let acquired_path = home.join("worktrees").join("run_slot_1");
        let hit = pool.try_acquire(&repo, &acquired_path, &head_v1);
        assert_eq!(hit, Some(true), "warm slot should hit on matching HEAD");
        assert!(acquired_path.join("main.rs").is_file());
        assert_eq!(pool.warm_count(&repo), 1);
        cleanup_worktree_path(&repo, &acquired_path);

        // Advance HEAD on main repo -> remaining warm entry MUST invalidate cleanly!
        std::fs::write(repo.join("main.rs"), "fn main() { println!(\"v2\"); }\n")?;
        git(&repo, &["commit", "-q", "-am", "v2"])?;
        let head_v2 = git_head_sha(&repo).ok_or("missing HEAD v2")?;
        assert_ne!(head_v1, head_v2);

        let miss_path = home.join("worktrees").join("run_slot_2");
        assert!(
            pool.try_acquire(&repo, &miss_path, &head_v2).is_none(),
            "stale HEAD warm slot must invalidate instead of serving outdated tree"
        );
        assert_eq!(pool.warm_count(&repo), 0);
        pool.shutdown_all();
        Ok(())
    }
}
