use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use legato_db::Store;
use legato_protocol::{ErrorCode, RpcError};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::pool::global_worktree_pool;
use super::snapshot::{MAX_SNAPSHOT_FILE_BYTES, SNAPSHOT_MAX_FILES, SnapshotManifest};
use crate::execution::git_ops::coordinator::with_repo_git_write_lock;
use crate::execution::harness::process_group::run_std_command_with_timeout;
use crate::infra::sandbox::{
    is_safe_workspace_rel_path, list_safe_workspace_files_for_snapshot,
    safe_remove_managed_worktree_dir,
};

const KNOWN_LOCKFILES: &[&str] = &[
    "Cargo.lock",
    "pnpm-lock.yaml",
    "package-lock.json",
    "yarn.lock",
    "bun.lockb",
    "bun.lock",
    "uv.lock",
    "poetry.lock",
];

const DEFAULT_SYMLINK_DIRS: &[&str] = &[
    "node_modules",
    ".venv",
    "venv",
    ".pnpm-store",
    ".yarn/cache",
    ".nsh/rust",
    ".nsh/rust-describe",
];
const DEFAULT_COPY_ENV_FILES: &[&str] = &[".env", ".env.local", ".env.development.local"];

#[derive(Debug, Clone, Default, Deserialize)]
pub struct WorktreeRecipe {
    #[serde(default)]
    pub symlink_dirs: Vec<String>,
    #[serde(default)]
    pub copy_files: Vec<String>,
    #[serde(default)]
    pub shared_env: Vec<(String, String)>,
    #[serde(default)]
    pub setup_command: Option<String>,
    #[serde(default)]
    pub merge_verify_enabled: Option<bool>,
    #[serde(default)]
    pub merge_verify_timeout_secs: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct WorktreeLease {
    pub repo_root: PathBuf,
    pub worktree_path: PathBuf,
    pub base_ref: Option<String>,
    pub is_git_worktree: bool,
}

/// Load optional project `.legato/worktree.json` recipe merged with safe built-in defaults.
#[must_use]
pub fn load_worktree_recipe(repo_root: &Path) -> WorktreeRecipe {
    let custom_path = repo_root.join(".legato").join("worktree.json");
    if let Ok(raw) = std::fs::read_to_string(&custom_path)
        && let Ok(parsed) = serde_json::from_str::<WorktreeRecipe>(&raw)
    {
        return parsed;
    }
    WorktreeRecipe::default()
}

/// Deterministic per-worktree port block allocator (`20000..=59900`, stride `100`) so parallel
/// dev servers and test runners in Compare / Workflow slots never collide on port 3000/5173/8080.
#[must_use]
pub fn allocate_worktree_port_base(slot_id: &str) -> u16 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in slot_id.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    let bucket = (hash % 400) as u16;
    20_000 + bucket * 100
}

/// Environment variables injected into isolated worktree runs so compiled dependency caches
/// (e.g. Rust `CARGO_TARGET_DIR`) are shared with the main repo instead of rebuilding from scratch.
#[must_use]
pub fn shared_worktree_env(repo_root: &Path) -> Vec<(String, String)> {
    let mut env = Vec::new();
    if repo_root.join("Cargo.toml").is_file() {
        let target_dir = repo_root.join("target");
        env.push((
            "CARGO_TARGET_DIR".to_owned(),
            target_dir.display().to_string(),
        ));
    }
    let recipe = load_worktree_recipe(repo_root);
    for (k, v) in recipe.shared_env {
        if !k.trim().is_empty() {
            env.push((k, v));
        }
    }
    env
}

/// Slot-scoped variant of `shared_worktree_env` adding a deterministic `LEGATO_PORT_BASE`
/// (`20000..=59900`, stride 100) unless explicitly overridden by `.legato/worktree.json`.
#[must_use]
pub fn shared_worktree_env_for_slot(repo_root: &Path, slot_id: &str) -> Vec<(String, String)> {
    let mut env = shared_worktree_env(repo_root);
    if !env.iter().any(|(k, _)| k == "LEGATO_PORT_BASE") {
        env.push((
            "LEGATO_PORT_BASE".to_owned(),
            allocate_worktree_port_base(slot_id).to_string(),
        ));
    }
    env
}

fn worktreeinclude_pattern_matches(pattern: &str, rel_path: &str) -> bool {
    let pat = pattern.trim().trim_start_matches("./").trim_end_matches('/');
    let rel = rel_path.trim().trim_start_matches("./").trim_end_matches('/');
    if pat.is_empty() || rel.is_empty() {
        return false;
    }
    if rel == pat || rel.starts_with(&format!("{pat}/")) {
        return true;
    }
    glob_match_path(pat, rel)
}

fn glob_match_path(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_p, mut star_t) = (None, 0usize);

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            // Collapse consecutive `*` (including `**`) into wildcard matching across segments.
            while pi < p.len() && p[pi] == '*' {
                pi += 1;
            }
            star_p = Some(pi);
            star_t = ti;
        } else if let Some(sp) = star_p {
            pi = sp;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Two-step `.worktreeinclude` intersection:
///
/// 1. Read user-declared patterns from `<repo_root>/.worktreeinclude`
/// 2. Query Git's ignored entries (`git status --ignored --porcelain -z`)
///
/// Only copy entries that are BOTH gitignored AND matched by `.worktreeinclude` (never tracked
/// source files and never unmatched local secrets).
fn hydrate_worktreeinclude_entries(repo_root: &Path, worktree_path: &Path) {
    let include_file = repo_root.join(".worktreeinclude");
    let Ok(raw) = std::fs::read_to_string(&include_file) else {
        return;
    };
    let patterns: Vec<String> = raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with('!'))
        .map(str::to_owned)
        .collect();
    if patterns.is_empty() {
        return;
    }

    let Ok(out) = with_repo_git_write_lock(repo_root, || {
        Command::new("git")
            .args(["status", "--ignored", "--porcelain", "-z"])
            .current_dir(repo_root)
            .output()
    }) else {
        return;
    };
    if !out.status.success() {
        return;
    }

    for rec in out.stdout.split(|&b| b == 0) {
        if rec.len() < 4 || rec[0] != b'!' || rec[1] != b'!' || rec[2] != b' ' {
            continue;
        }
        let rel_raw = String::from_utf8_lossy(&rec[3..]).into_owned();
        let rel = rel_raw.trim_end_matches('/');
        if rel.is_empty() {
            continue;
        }
        let rel_path = Path::new(rel);
        if rel_path.is_absolute()
            || rel_path
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            continue;
        }
        if !patterns
            .iter()
            .any(|pat| worktreeinclude_pattern_matches(pat, rel))
        {
            continue;
        }

        let src = repo_root.join(rel_path);
        let dst = worktree_path.join(rel_path);
        if src.is_dir() {
            if !dst.exists() && dst.symlink_metadata().is_err() {
                if let Some(parent) = dst.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                clone_or_copy_dir_isolated(&src, &dst);
            }
        } else if src.is_file() && !dst.exists() {
            if let Some(parent) = dst.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::copy(&src, &dst);
        }
    }
}

fn compute_lockfile_setup_fingerprint(repo_root: &Path, setup_cmd: &str) -> Option<String> {
    let mut hasher = Sha256::new();
    hasher.update(b"setup_cmd:");
    hasher.update(setup_cmd.as_bytes());
    let mut found_lockfile = false;
    for name in KNOWN_LOCKFILES {
        let p = repo_root.join(name);
        if let Ok(bytes) = std::fs::read(&p) {
            found_lockfile = true;
            hasher.update(b"\0lockfile:");
            hasher.update(name.as_bytes());
            hasher.update(b":");
            hasher.update(&bytes);
        }
    }
    if !found_lockfile {
        return None;
    }
    let digest = hasher.finalize();
    Some(digest.iter().map(|b| format!("{b:02x}")).collect())
}

fn lockfile_cache_marker_path(home_dir: &Path, repo_root: &Path) -> PathBuf {
    let canon = repo_root
        .canonicalize()
        .unwrap_or_else(|_| repo_root.to_path_buf());
    let mut hasher = Sha256::new();
    hasher.update(canon.to_string_lossy().as_bytes());
    let repo_hash: String = hasher
        .finalize()
        .iter()
        .take(12)
        .map(|b| format!("{b:02x}"))
        .collect();
    home_dir
        .join("worktree-dep-cache")
        .join(format!("{repo_hash}.sha256"))
}

/// Apply dependency-ready setup inside a newly created worktree/sandbox:
/// - Safely isolate dependency directories via APFS zero-copy CoW (`cp -cR` on macOS) or recursive copy
///   instead of writable symlinks into the main repo (prevents agents from mutating main `node_modules`/`.venv`)
/// - Safe local copy of `.env`, `.env.local` + explicit `.worktreeinclude` gitignored intersection
/// - Lockfile-hash gated `.legato/worktree.json` `setup_command` under a bounded 60s process-group timeout
pub(super) fn hydrate_worktree_dependencies(
    home_dir: &Path,
    repo_root: &Path,
    worktree_path: &Path,
    slot_id: &str,
) {
    let recipe = load_worktree_recipe(repo_root);

    let mut dep_dirs: Vec<String> = DEFAULT_SYMLINK_DIRS
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    for custom in recipe.symlink_dirs {
        if !dep_dirs.contains(&custom) {
            dep_dirs.push(custom);
        }
    }

    let mut hydrated_any_dep_dir = false;
    for rel in dep_dirs {
        let rel_path = Path::new(&rel);
        if rel_path.is_absolute()
            || rel_path
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            continue;
        }
        let src = repo_root.join(rel_path);
        let dst = worktree_path.join(rel_path);
        if src.is_dir() && !dst.exists() && dst.symlink_metadata().is_err() {
            if let Some(parent) = dst.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            clone_or_copy_dir_isolated(&src, &dst);
            if dst.is_dir() {
                hydrated_any_dep_dir = true;
            }
        }
    }

    let mut copy_files: Vec<String> = DEFAULT_COPY_ENV_FILES
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    for custom in recipe.copy_files {
        if !copy_files.contains(&custom) {
            copy_files.push(custom);
        }
    }

    for rel in copy_files {
        let rel_path = Path::new(&rel);
        if rel_path.is_absolute()
            || rel_path
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            continue;
        }
        let src = repo_root.join(rel_path);
        let dst = worktree_path.join(rel_path);
        if src.is_file() && !dst.exists() {
            if let Some(parent) = dst.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::copy(&src, &dst);
        }
    }

    // Two-step `.worktreeinclude` ∩ `git status --ignored` hydration.
    hydrate_worktreeinclude_entries(repo_root, worktree_path);

    if let Some(cmd) = recipe
        .setup_command
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let fingerprint = compute_lockfile_setup_fingerprint(repo_root, cmd);
        let marker_path = lockfile_cache_marker_path(home_dir, repo_root);
        let can_skip = hydrated_any_dep_dir
            && fingerprint.as_deref().is_some_and(|fp| {
                std::fs::read_to_string(&marker_path)
                    .ok()
                    .is_some_and(|cached| cached.trim() == fp)
            });

        if !can_skip {
            let mut command = Command::new("sh");
            command.arg("-c").arg(cmd).current_dir(worktree_path);
            for (k, v) in shared_worktree_env_for_slot(repo_root, slot_id) {
                command.env(k, v);
            }
            if let Ok(out) = run_std_command_with_timeout(command, Duration::from_secs(60))
                && out.success
                && let Some(fp) = fingerprint
            {
                if let Some(parent) = marker_path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::write(&marker_path, fp);
            }
        }
    }
}

/// Clone a dependency directory into an isolated worktree without sharing mutable inodes:
/// - macOS APFS: `cp -cR` (instant zero-copy Copy-on-Write clone!)
/// - Other platforms / non-APFS fallback: safe recursive copy (skipping broken/escaping symlinks)
pub(super) fn clone_or_copy_dir_isolated(src: &Path, dst: &Path) {
    #[cfg(target_os = "macos")]
    {
        let cloned = Command::new("cp")
            .args(["-cR"])
            .arg(src)
            .arg(dst)
            .status()
            .is_ok_and(|s| s.success());
        if cloned {
            return;
        }
    }
    let _ = copy_dir_recursive_bounded(src, dst, 0);
}

fn copy_dir_recursive_bounded(src: &Path, dst: &Path, depth: usize) -> std::io::Result<()> {
    if depth > 16 {
        return Ok(());
    }
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)?.flatten() {
        let p = entry.path();
        let out = dst.join(entry.file_name());
        let Ok(meta) = std::fs::symlink_metadata(&p) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            #[cfg(unix)]
            if let Ok(target) = std::fs::read_link(&p) {
                let _ = std::os::unix::fs::symlink(&target, &out);
            }
        } else if meta.is_dir() {
            let _ = copy_dir_recursive_bounded(&p, &out, depth + 1);
        } else if meta.is_file() {
            let _ = std::fs::copy(&p, &out);
        }
    }
    Ok(())
}

pub fn prepare_worktree(
    home_dir: &Path,
    repo_root: &Path,
    run_id: &str,
) -> Result<WorktreeLease, RpcError> {
    prepare_worktree_inner(home_dir, repo_root, run_id, true, true)
}

fn prepare_worktree_inner(
    home_dir: &Path,
    repo_root: &Path,
    run_id: &str,
    mirror_dirty: bool,
    hydrate: bool,
) -> Result<WorktreeLease, RpcError> {
    let base_ref = git_head_sha(repo_root);
    let Some(head_sha) = base_ref.as_deref() else {
        return Err(RpcError::new(
            ErrorCode::Conflict,
            "workspace is not a git repository with a valid HEAD commit",
        ));
    };

    let worktrees_dir = home_dir.join("worktrees");
    std::fs::create_dir_all(&worktrees_dir)
        .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;
    let worktree_path = worktrees_dir.join(run_id);
    if worktree_path.exists() {
        cleanup_worktree_path(repo_root, &worktree_path);
    }

    // Fast path (W1-1): acquire a pre-warmed worktree matching HEAD when available.
    let mut already_hydrated = false;
    if hydrate && let Some(was_hydrated) = global_worktree_pool().try_acquire(repo_root, &worktree_path, head_sha) {
        already_hydrated = was_hydrated;
    } else {
        let out = with_repo_git_write_lock(repo_root, || {
            Command::new("git")
                .args(["worktree", "add", "--detach"])
                .arg(&worktree_path)
                .arg("HEAD")
                .current_dir(repo_root)
                .output()
        })
        .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;

        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            return Err(RpcError::new(
                ErrorCode::IoError,
                format!("git worktree add failed: {stderr}"),
            ));
        }
    }

    if mirror_dirty {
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
    }

    if hydrate && !already_hydrated {
        hydrate_worktree_dependencies(home_dir, repo_root, &worktree_path, run_id);
    }

    Ok(WorktreeLease {
        repo_root: repo_root.to_path_buf(),
        worktree_path,
        base_ref,
        is_git_worktree: true,
    })
}

/// Prepare an isolated execution slot:
/// - Git repos: dependency-ready managed `git worktree` (preserving safe dirty files)
/// - Non-Git folders: APFS zero-copy CoW clone (`cp -c` on macOS) or safe file copy + isolated deps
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
        let _ = safe_remove_managed_worktree_dir(&sandbox_path, Some(workspace_root));
    }
    std::fs::create_dir_all(&sandbox_path)
        .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;

    let (safe_files, _) = list_safe_workspace_files_for_snapshot(workspace_root, SNAPSHOT_MAX_FILES);
    for rel in safe_files {
        let src = workspace_root.join(&rel);
        let dst = sandbox_path.join(&rel);
        if let Some(parent) = dst.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        #[cfg(target_os = "macos")]
        {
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

    hydrate_worktree_dependencies(home_dir, workspace_root, &sandbox_path, slot_id);

    Ok(WorktreeLease {
        repo_root: workspace_root.to_path_buf(),
        worktree_path: sandbox_path,
        base_ref: None,
        is_git_worktree: false,
    })
}

/// G1 (`Single -> Compare` baseline snapshot lift): create a dependency-ready worktree restored
/// byte-for-byte to `base_snapshot_id` so challenger candidates NEVER see candidate A's edits.
pub fn prepare_worktree_from_snapshot(
    home_dir: &Path,
    workspace_root: &Path,
    store: &Store,
    base_snapshot_id: &str,
    slot_id: &str,
) -> Result<WorktreeLease, RpcError> {
    let (_summary, manifest_json) = store
        .get_snapshot_manifest(base_snapshot_id)
        .map_err(RpcError::from)?;
    let manifest: SnapshotManifest = serde_json::from_str(&manifest_json)
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?;

    let lease = if git_head_sha(workspace_root).is_some() {
        prepare_worktree_inner(home_dir, workspace_root, slot_id, false, false)?
    } else {
        let clones_dir = home_dir.join("sandboxes");
        std::fs::create_dir_all(&clones_dir)
            .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;
        let sandbox_path = clones_dir.join(slot_id);
        if sandbox_path.exists() {
            let _ = safe_remove_managed_worktree_dir(&sandbox_path, Some(workspace_root));
        }
        std::fs::create_dir_all(&sandbox_path)
            .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;
        WorktreeLease {
            repo_root: workspace_root.to_path_buf(),
            worktree_path: sandbox_path,
            base_ref: None,
            is_git_worktree: false,
        }
    };

    // Remove safe files present in the freshly checked-out tree that were NOT in the snapshot,
    // while strictly preserving large files (>1 MiB) and avoiding deletions if snapshot was truncated.
    if !manifest.truncated {
        let (current_files, _) =
            list_safe_workspace_files_for_snapshot(&lease.worktree_path, SNAPSHOT_MAX_FILES);
        for rel in current_files {
            if manifest.files.contains_key(&rel)
                || manifest.skipped_large_files.contains(&rel)
                || !is_safe_workspace_rel_path(Path::new(&rel))
            {
                continue;
            }
            let full = lease.worktree_path.join(&rel);
            if std::fs::metadata(&full).is_ok_and(|m| m.len() > MAX_SNAPSHOT_FILE_BYTES) {
                continue;
            }
            let _ = std::fs::remove_file(&full);
        }
    }

    // Write every file from the exact pre-Single snapshot manifest.
    for (rel, hash) in &manifest.files {
        if !is_safe_workspace_rel_path(Path::new(rel)) {
            continue;
        }
        let bytes = store.get_blob(hash).map_err(RpcError::from)?;
        let full = lease.worktree_path.join(rel);
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;
        }
        std::fs::write(&full, &bytes)
            .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;
    }

    // Hydrate dependencies AFTER restoring snapshot files so restore never interferes with them.
    hydrate_worktree_dependencies(home_dir, workspace_root, &lease.worktree_path, slot_id);

    Ok(lease)
}

/// Remove a managed Git Worktree or APFS CoW sandbox cleanly.
pub fn cleanup_worktree(lease: &WorktreeLease) {
    if lease.is_git_worktree {
        cleanup_worktree_path(&lease.repo_root, &lease.worktree_path);
    } else {
        let _ = safe_remove_managed_worktree_dir(&lease.worktree_path, Some(&lease.repo_root));
    }
}

/// Remove a managed worktree path cleanly by path, pruning git worktree metadata when applicable.
///
/// Hard-guarded against deleting `repo_root` or any real `.git/` repository checkout.
pub fn cleanup_worktree_path(repo_root: &Path, worktree_path: &Path) {
    if worktree_path == repo_root || worktree_path.join(".git").is_dir() {
        tracing::warn!(
            target = %worktree_path.display(),
            repo = %repo_root.display(),
            "refused cleanup_worktree_path on main repository checkout"
        );
        return;
    }
    if let (Ok(canon_wt), Ok(canon_repo)) = (worktree_path.canonicalize(), repo_root.canonicalize())
        && (canon_wt == canon_repo || canon_repo.starts_with(&canon_wt))
    {
        tracing::warn!(
            target = %canon_wt.display(),
            repo = %canon_repo.display(),
            "refused cleanup_worktree_path on canonical repo_root or ancestor"
        );
        return;
    }
    if repo_root.is_dir() && git_head_sha(repo_root).is_some() {
        with_repo_git_write_lock(repo_root, || {
            let _ = Command::new("git")
                .args(["worktree", "remove", "--force"])
                .arg(worktree_path)
                .current_dir(repo_root)
                .output();
            let _ = Command::new("git")
                .args(["worktree", "prune"])
                .current_dir(repo_root)
                .output();
        });
    }
    if worktree_path.exists() {
        let _ = safe_remove_managed_worktree_dir(worktree_path, Some(repo_root));
    }
}

/// Startup reconciliation (G12): remove orphan directories under `<home_dir>/worktrees` and
/// `<home_dir>/sandboxes` that are NOT backed by an active lease (`awaiting_decision` / `parked_in_discuss`).
pub fn reconcile_orphan_worktree_dirs(
    home_dir: &Path,
    retained_paths: &HashSet<PathBuf>,
) -> usize {
    let mut cleaned = 0usize;
    for sub in ["worktrees", "sandboxes"] {
        let dir = home_dir.join(sub);
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir()
                && !retained_paths.contains(&path)
                && safe_remove_managed_worktree_dir(&path, None).is_ok()
            {
                cleaned += 1;
            }
        }
    }
    cleaned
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

/// Collect relative paths of modified/untracked files via `git status --porcelain -z -uall`
/// (byte-exact for spaces, quotes, and CJK paths).
#[must_use]
pub fn git_dirty_paths(dir: &Path) -> Vec<String> {
    let Ok(out) = Command::new("git")
        .args(["status", "--porcelain", "-z", "-uall"])
        .current_dir(dir)
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let mut out_paths = Vec::new();
    let mut records = out.stdout.split(|&b| b == 0);
    while let Some(rec) = records.next() {
        if rec.len() < 4 {
            continue;
        }
        let x = rec[0] as char;
        let y = rec[1] as char;
        if matches!(x, 'R' | 'C') || matches!(y, 'R' | 'C') {
            let _orig = records.next();
        }
        let path = String::from_utf8_lossy(&rec[3..]).into_owned();
        if !path.is_empty() {
            out_paths.push(path);
        }
    }
    out_paths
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
