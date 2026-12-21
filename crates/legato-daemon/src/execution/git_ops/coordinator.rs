use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use legato_protocol::{ErrorCode, RpcError};

const MAX_CACHED_BATCH_READERS: usize = 8;

/// Result of a worktree-less, read-only three-way merge conflict pre-check via
/// `git merge-tree --write-tree`.
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeTreeCheckResult {
    pub clean: bool,
    pub tree_oid: Option<String>,
    pub conflicted_files: Vec<String>,
    pub raw_output: String,
}

fn canonical_repo_key(repo_root: &Path) -> PathBuf {
    repo_root
        .canonicalize()
        .unwrap_or_else(|_| repo_root.to_path_buf())
}

fn repo_write_locks() -> &'static Mutex<HashMap<PathBuf, Arc<Mutex<()>>>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    LOCKS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Serialize Git index / worktree mutating operations per canonical repository path
/// so concurrent runs never collide on `.git/index.lock` while independent repositories
/// continue running at full concurrency.
pub fn with_repo_git_write_lock<T>(repo_root: &Path, f: impl FnOnce() -> T) -> T {
    let key = canonical_repo_key(repo_root);
    let repo_lock = {
        let mut map = repo_write_locks()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Arc::clone(map.entry(key).or_insert_with(|| Arc::new(Mutex::new(()))))
    };
    let _guard = repo_lock
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    f()
}

struct BatchReaderProcess {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    last_used: Instant,
    reads_served: u64,
}

impl std::fmt::Debug for BatchReaderProcess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BatchReaderProcess")
            .field("pid", &self.child.id())
            .field("reads_served", &self.reads_served)
            .finish()
    }
}

impl BatchReaderProcess {
    fn spawn(repo_root: &Path) -> std::io::Result<Self> {
        let mut child = Command::new("git")
            .args(["cat-file", "--batch"])
            .current_dir(repo_root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| std::io::Error::other("git cat-file stdin unavailable"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| std::io::Error::other("git cat-file stdout unavailable"))?;
        Ok(Self {
            child,
            stdin,
            stdout: BufReader::new(stdout),
            last_used: Instant::now(),
            reads_served: 0,
        })
    }

    fn read_object(&mut self, spec: &str) -> std::io::Result<Option<Vec<u8>>> {
        if spec.contains('\n') || spec.contains('\r') || spec.trim().is_empty() {
            return Ok(None);
        }
        self.stdin.write_all(spec.as_bytes())?;
        self.stdin.write_all(b"\n")?;
        self.stdin.flush()?;

        let mut header = String::new();
        let n = self.stdout.read_line(&mut header)?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "git cat-file --batch closed stdout",
            ));
        }
        let trimmed = header.trim_end_matches(['\r', '\n']);
        if trimmed.ends_with(" missing") || trimmed.ends_with(" ambiguous") {
            self.last_used = Instant::now();
            self.reads_served = self.reads_served.saturating_add(1);
            return Ok(None);
        }
        let size_str = trimmed.rsplit(' ').next().unwrap_or("");
        let size: usize = size_str.parse().map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("unexpected git cat-file header: {trimmed}"),
            )
        })?;
        // Guard against absurdly huge blobs (>32 MiB) consuming daemon RAM.
        if size > 32 * 1024 * 1024 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("git object exceeds 32 MiB safety limit ({size} bytes)"),
            ));
        }
        let mut buf = vec![0u8; size];
        self.stdout.read_exact(&mut buf)?;
        let mut trailing = [0u8; 1];
        self.stdout.read_exact(&mut trailing)?;
        self.last_used = Instant::now();
        self.reads_served = self.reads_served.saturating_add(1);
        Ok(Some(buf))
    }

    fn terminate(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for BatchReaderProcess {
    fn drop(&mut self) {
        self.terminate();
    }
}

fn batch_reader_pool() -> &'static Mutex<HashMap<PathBuf, Arc<Mutex<BatchReaderProcess>>>> {
    static POOL: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<BatchReaderProcess>>>>> =
        OnceLock::new();
    POOL.get_or_init(|| Mutex::new(HashMap::new()))
}

fn acquire_batch_reader(repo_root: &Path) -> Option<Arc<Mutex<BatchReaderProcess>>> {
    let key = canonical_repo_key(repo_root);
    let mut pool = batch_reader_pool()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(existing) = pool.get(&key) {
        return Some(Arc::clone(existing));
    }
    if pool.len() >= MAX_CACHED_BATCH_READERS {
        let oldest_key = pool
            .iter()
            .filter_map(|(k, v)| v.try_lock().ok().map(|g| (k.clone(), g.last_used)))
            .min_by_key(|(_, ts)| *ts)
            .map(|(k, _)| k);
        if let Some(evict) = oldest_key {
            pool.remove(&evict);
        }
    }
    let proc = BatchReaderProcess::spawn(&key).ok()?;
    let handle = Arc::new(Mutex::new(proc));
    pool.insert(key, Arc::clone(&handle));
    Some(handle)
}

/// Read any Git object (`HEAD:path`, `<oid>`, `:<path>`) via a persistent warm
/// `git cat-file --batch` reader process with zero per-call fork overhead.
#[must_use]
pub fn read_git_object(repo_root: &Path, spec: &str) -> Option<Vec<u8>> {
    for attempt in 0..2 {
        let handle = acquire_batch_reader(repo_root)?;
        let res = {
            let mut guard = handle
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.read_object(spec)
        };
        match res {
            Ok(bytes) => return bytes,
            Err(_) => {
                // Evict dead process and retry once with a fresh process.
                let key = canonical_repo_key(repo_root);
                let mut pool = batch_reader_pool()
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                pool.remove(&key);
                if attempt == 1 {
                    return None;
                }
            }
        }
    }
    None
}

/// Terminate all persistent `git cat-file --batch` helper processes cleanly on daemon shutdown.
pub fn shutdown_git_batch_readers() {
    let mut pool = batch_reader_pool()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    pool.clear();
}

/// Perform a zero-worktree, purely read-only three-way merge conflict pre-check between two
/// refs/commits using `git merge-tree --write-tree --name-only`.
#[allow(dead_code)]
pub fn git_merge_tree_check(
    repo_root: &Path,
    base_ref: Option<&str>,
    branch_a: &str,
    branch_b: &str,
) -> Result<MergeTreeCheckResult, RpcError> {
    if !repo_root.is_dir() {
        return Err(RpcError::new(
            ErrorCode::NotFound,
            format!("workspace directory not found: {}", repo_root.display()),
        ));
    }
    let a = branch_a.trim();
    let b = branch_b.trim();
    if a.is_empty() || b.is_empty() {
        return Err(RpcError::new(
            ErrorCode::InvalidParams,
            "branch_a and branch_b must not be empty",
        ));
    }

    let mut cmd = Command::new("git");
    cmd.args(["merge-tree", "--write-tree", "--name-only"]);
    if let Some(base) = base_ref.map(str::trim).filter(|s| !s.is_empty()) {
        cmd.arg(format!("--merge-base={base}"));
    }
    cmd.arg(a).arg(b).current_dir(repo_root);

    let out = cmd
        .output()
        .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;

    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let raw_output = if stderr.is_empty() {
        stdout.clone()
    } else {
        format!("{stdout}\n{stderr}")
    };

    if out.status.success() {
        let tree_oid = stdout
            .lines()
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        return Ok(MergeTreeCheckResult {
            clean: true,
            tree_oid,
            conflicted_files: Vec::new(),
            raw_output,
        });
    }

    // Exit status 1 indicates real merge conflicts; anything else is an invocation/ref error.
    if out.status.code() != Some(1) {
        return Err(RpcError::new(
            ErrorCode::Conflict,
            format!("git merge-tree failed: {}", raw_output.trim()),
        ));
    }

    let mut lines = stdout.lines();
    let tree_oid = lines
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let mut conflicted_files = Vec::new();
    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        conflicted_files.push(trimmed.to_owned());
    }
    // Fallback parse for Git versions that emit `CONFLICT (...): Merge conflict in <path>`
    if conflicted_files.is_empty() {
        for line in stdout.lines() {
            if let Some(rest) = line.split("Merge conflict in ").nth(1) {
                let p = rest.trim();
                if !p.is_empty() && !conflicted_files.iter().any(|x| x == p) {
                    conflicted_files.push(p.to_owned());
                }
            }
        }
    }

    Ok(MergeTreeCheckResult {
        clean: false,
        tree_oid,
        conflicted_files,
        raw_output,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tempfile::tempdir;

    use super::*;

    fn run_git(repo: &Path, args: &[&str]) -> Result<(), Box<dyn std::error::Error>> {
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
    fn batch_reader_reuses_persistent_process_and_reads_objects()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempdir()?;
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo)?;
        std::fs::write(repo.join("hello.txt"), "world\n")?;
        std::fs::write(repo.join("nested.txt"), "rust-2024\n")?;
        run_git(&repo, &["init", "-q"])?;
        run_git(&repo, &["config", "user.email", "test@legato.local"])?;
        run_git(&repo, &["config", "user.name", "Legato Test"])?;
        run_git(&repo, &["add", "."])?;
        run_git(&repo, &["commit", "-q", "-m", "init"])?;

        let a = read_git_object(&repo, "HEAD:hello.txt").ok_or("missing hello.txt")?;
        let b = read_git_object(&repo, "HEAD:nested.txt").ok_or("missing nested.txt")?;
        let missing = read_git_object(&repo, "HEAD:does_not_exist.txt");

        assert_eq!(a, b"world\n");
        assert_eq!(b, b"rust-2024\n");
        assert!(missing.is_none());

        // Verify the exact same cached reader served all 3 requests without respawning.
        let key = canonical_repo_key(&repo);
        let served = {
            let pool = batch_reader_pool()
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let proc = pool.get(&key).ok_or("expected cached batch reader")?;
            let guard = proc.lock().unwrap_or_else(|p| p.into_inner());
            guard.reads_served
        };
        assert!(
            served >= 3,
            "expected persistent process to serve >=3 reads, got {served}"
        );
        shutdown_git_batch_readers();
        Ok(())
    }

    #[test]
    fn merge_tree_check_detects_clean_and_conflicting_branches()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempdir()?;
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo)?;
        std::fs::write(repo.join("shared.txt"), "base\n")?;
        std::fs::write(repo.join("a.txt"), "a0\n")?;
        std::fs::write(repo.join("b.txt"), "b0\n")?;
        run_git(&repo, &["init", "-q"])?;
        run_git(&repo, &["config", "user.email", "test@legato.local"])?;
        run_git(&repo, &["config", "user.name", "Legato Test"])?;
        run_git(&repo, &["add", "."])?;
        run_git(&repo, &["commit", "-q", "-m", "base"])?;
        let base_branch = String::from_utf8(
            Command::new("git")
                .args(["branch", "--show-current"])
                .current_dir(&repo)
                .output()?
                .stdout,
        )?
        .trim()
        .to_owned();

        // Clean pair: branch_clean_a edits a.txt, branch_clean_b edits b.txt.
        run_git(&repo, &["checkout", "-q", "-b", "branch_clean_a"])?;
        std::fs::write(repo.join("a.txt"), "a1\n")?;
        run_git(&repo, &["commit", "-q", "-am", "edit a"])?;

        run_git(&repo, &["checkout", "-q", &base_branch])?;
        run_git(&repo, &["checkout", "-q", "-b", "branch_clean_b"])?;
        std::fs::write(repo.join("b.txt"), "b1\n")?;
        run_git(&repo, &["commit", "-q", "-am", "edit b"])?;

        let clean = git_merge_tree_check(&repo, None, "branch_clean_a", "branch_clean_b")?;
        assert!(clean.clean, "disjoint branches should merge cleanly");
        assert!(clean.tree_oid.is_some());
        assert!(clean.conflicted_files.is_empty());

        // Conflicting pair: branch_conflict_a & branch_conflict_b edit shared.txt differently.
        run_git(&repo, &["checkout", "-q", &base_branch])?;
        run_git(&repo, &["checkout", "-q", "-b", "branch_conflict_a"])?;
        std::fs::write(repo.join("shared.txt"), "from_a\n")?;
        run_git(&repo, &["commit", "-q", "-am", "shared a"])?;

        run_git(&repo, &["checkout", "-q", &base_branch])?;
        run_git(&repo, &["checkout", "-q", "-b", "branch_conflict_b"])?;
        std::fs::write(repo.join("shared.txt"), "from_b\n")?;
        run_git(&repo, &["commit", "-q", "-am", "shared b"])?;

        let conflict =
            git_merge_tree_check(&repo, None, "branch_conflict_a", "branch_conflict_b")?;
        assert!(!conflict.clean, "conflicting branches must report conflict");
        assert!(
            conflict.conflicted_files.iter().any(|f| f == "shared.txt"),
            "expected shared.txt in conflicted_files, got {:?}",
            conflict.conflicted_files
        );
        Ok(())
    }

    #[test]
    fn per_repo_write_lock_serializes_concurrent_writers()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempdir()?;
        let repo = tmp.path().to_path_buf();
        let active = Arc::new(AtomicUsize::new(0));
        let max_seen = Arc::new(AtomicUsize::new(0));

        let mut handles = Vec::new();
        for _ in 0..6 {
            let r = repo.clone();
            let a = Arc::clone(&active);
            let m = Arc::clone(&max_seen);
            handles.push(std::thread::spawn(move || {
                with_repo_git_write_lock(&r, || {
                    let cur = a.fetch_add(1, Ordering::SeqCst) + 1;
                    m.fetch_max(cur, Ordering::SeqCst);
                    std::thread::sleep(std::time::Duration::from_millis(8));
                    a.fetch_sub(1, Ordering::SeqCst);
                });
            }));
        }
        for h in handles {
            let _ = h.join();
        }
        assert_eq!(
            max_seen.load(Ordering::SeqCst),
            1,
            "write lock must strictly serialize same-repo mutations"
        );
        Ok(())
    }
}
