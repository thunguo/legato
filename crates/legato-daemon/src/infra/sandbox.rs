use std::path::{Component, Path, PathBuf};

use ignore::WalkBuilder;

const BLOCKED_EXTENSIONS: &[&str] = &["pem", "key", "p12", "pfx", "jks", "keystore"];
const BLOCKED_FILENAMES: &[&str] = &[
    "id_rsa",
    "id_ed25519",
    "id_ecdsa",
    "credentials.json",
    ".npmrc",
    ".pypirc",
    ".netrc",
];
const ALLOWED_ENV_EXAMPLES: &[&str] = &[".env.example", ".env.sample", ".env.template"];
const BLOCKED_HOME_DIRS: &[&str] = &[".ssh", ".aws", ".gnupg", ".kube"];

/// Evaluate whether a workspace-relative path is safe for Legato file access,
/// snapshots, diffs, and `@` references.
///
/// Explicitly ALLOWS non-secret engineering dotfiles such as `.github/**`,
/// `.gitignore`, `.eslintrc*`, `.prettierrc*`, `.cargo/**`, `.legato/**`, and
/// `.env.example`, while blocking `.git/**`, secret `.env*` files, private keys,
/// and parent-directory traversal.
#[must_use]
pub fn is_safe_workspace_rel_path(rel: &Path) -> bool {
    let mut components = Vec::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(os) => {
                let Some(s) = os.to_str() else {
                    return false;
                };
                components.push(s);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return false,
        }
    }

    if components.is_empty() {
        return false;
    }

    // Block internal `.git/` metadata directory and heavy build artifacts.
    if components.first().copied() == Some(".git")
        || components.contains(&"node_modules")
        || components.contains(&"target")
    {
        return false;
    }

    // Block known sensitive credential directory names anywhere in path.
    if components.iter().any(|c| BLOCKED_HOME_DIRS.contains(c)) {
        return false;
    }

    let Some(&file_name) = components.last() else {
        return false;
    };
    let lower_name = file_name.to_ascii_lowercase();

    // Allow `.env.example` / `.env.sample` / `.env.template`, block real `.env*` secrets.
    if (lower_name == ".env" || lower_name.starts_with(".env."))
        && !ALLOWED_ENV_EXAMPLES.contains(&lower_name.as_str())
    {
        return false;
    }

    if BLOCKED_FILENAMES.contains(&lower_name.as_str()) {
        return false;
    }

    if let Some(ext) = Path::new(&lower_name).extension().and_then(|e| e.to_str())
        && BLOCKED_EXTENSIONS.contains(&ext)
    {
        return false;
    }

    true
}

/// Verify that `candidate` (even if a symlink) resolves strictly inside `workspace_root`.
#[must_use]
pub fn stays_within_workspace(workspace_root: &Path, candidate: &Path) -> bool {
    let Ok(canon_root) = workspace_root.canonicalize() else {
        return false;
    };
    let Ok(canon_target) = candidate.canonicalize() else {
        return false;
    };
    canon_target.starts_with(&canon_root)
}

/// List safe, `.gitignore`-respecting workspace files (including `.github/**`, `.gitignore`, etc.).
#[must_use]
pub fn list_safe_workspace_files(
    workspace_root: &Path,
    query: Option<&str>,
    limit: usize,
) -> Vec<String> {
    let max_items = limit.clamp(1, 2000);
    let (files, _) = list_safe_workspace_files_bounded(workspace_root, query, max_items);
    files
}

/// List safe workspace files for snapshots/diffs up to `max_items` (up to 10,000),
/// returning `(sorted_relative_paths, truncated)` so callers never delete uncaptured files
/// when a large repository exceeds the snapshot cap.
#[must_use]
pub fn list_safe_workspace_files_for_snapshot(
    workspace_root: &Path,
    max_items: usize,
) -> (Vec<String>, bool) {
    list_safe_workspace_files_bounded(workspace_root, None, max_items.clamp(1, 10_000))
}

fn list_safe_workspace_files_bounded(
    workspace_root: &Path,
    query: Option<&str>,
    max_items: usize,
) -> (Vec<String>, bool) {
    if !workspace_root.is_dir() {
        return (Vec::new(), false);
    }
    let needle = query.unwrap_or("").trim().to_ascii_lowercase();

    let mut builder = WalkBuilder::new(workspace_root);
    builder
        .hidden(false) // Let `.github/`, `.gitignore`, `.cargo/`, `.legato/` pass through
        .require_git(false) // Respect `.gitignore` even in non-git folders & sandboxes
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .max_depth(Some(10));

    let mut out = Vec::new();
    let mut truncated = false;
    for entry in builder.build().flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Ok(rel) = path.strip_prefix(workspace_root) else {
            continue;
        };
        if !is_safe_workspace_rel_path(rel) {
            continue;
        }
        if !stays_within_workspace(workspace_root, path) {
            continue;
        }
        let rel_str = normalize_rel_path(rel);
        if !needle.is_empty() && !rel_str.to_ascii_lowercase().contains(&needle) {
            continue;
        }
        if out.len() >= max_items {
            truncated = true;
            break;
        }
        out.push(rel_str);
    }
    out.sort();
    (out, truncated)
}

/// Safely remove a Legato-managed ephemeral worktree or sandbox directory.
///
/// Triple-locked to make deleting a user's main repository impossible:
/// 1. Refuses any directory containing a `.git` directory (real repos have `.git/` dir; linked worktrees have a `.git` file).
/// 2. Refuses `repo_root` or any ancestor of `repo_root`.
/// 3. Requires the canonical target's immediate parent directory to be `"worktrees"` or `"sandboxes"`
///    (never `"manual-worktrees"`, `$HOME`, `/`, or any arbitrary path).
pub fn safe_remove_managed_worktree_dir(
    target: &Path,
    repo_root: Option<&Path>,
) -> std::io::Result<()> {
    if !target.exists() && target.symlink_metadata().is_err() {
        return Ok(());
    }
    if target.join(".git").is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!(
                "refusing to remove main git repository checkout: {}",
                target.display()
            ),
        ));
    }
    let canon_target = target.canonicalize()?;
    if canon_target.join(".git").is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!(
                "refusing to remove canonical git repository checkout: {}",
                canon_target.display()
            ),
        ));
    }
    if let Some(rr) = repo_root
        && let Ok(canon_repo) = rr.canonicalize()
        && (canon_target == canon_repo || canon_repo.starts_with(&canon_target))
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!(
                "refusing to remove repo_root or ancestor: {}",
                canon_target.display()
            ),
        ));
    }
    if let Some(home) = home_dir()
        && let Ok(canon_home) = home.canonicalize()
        && (canon_target == canon_home || canon_home.starts_with(&canon_target))
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("refusing to remove home directory: {}", canon_target.display()),
        ));
    }
    let parent_name = canon_target
        .parent()
        .and_then(Path::file_name)
        .and_then(|n| n.to_str());
    if !matches!(parent_name, Some("worktrees" | "sandboxes")) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!(
                "refusing to remove directory outside managed worktrees/sandboxes: {}",
                canon_target.display()
            ),
        ));
    }
    std::fs::remove_dir_all(&canon_target)
}

/// Safely remove a directory strictly inside `allowed_base` (never `allowed_base` itself).
pub fn safe_remove_dir_within(allowed_base: &Path, target: &Path) -> std::io::Result<()> {
    if !target.exists() && target.symlink_metadata().is_err() {
        return Ok(());
    }
    let canon_base = allowed_base.canonicalize()?;
    let canon_target = target.canonicalize()?;
    if !canon_target.starts_with(&canon_base) || canon_target == canon_base {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!(
                "refusing to remove '{}' outside allowed base '{}'",
                canon_target.display(),
                canon_base.display()
            ),
        ));
    }
    let in_temp = std::env::temp_dir()
        .canonicalize()
        .is_ok_and(|tmp| canon_base.starts_with(&tmp));
    if !in_temp && canon_target.join(".git").is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!(
                "refusing to remove non-temp directory containing .git/: {}",
                canon_target.display()
            ),
        ));
    }
    std::fs::remove_dir_all(&canon_target)
}

/// Safely remove an ephemeral scratch directory strictly inside `std::env::temp_dir()`.
pub fn safe_remove_temp_dir(target: &Path) -> std::io::Result<()> {
    safe_remove_dir_within(&std::env::temp_dir(), target)
}

/// Safely remove a Legato-managed Skill directory or revision snapshot directory.
pub fn safe_remove_managed_skill_dir(target: &Path) -> std::io::Result<()> {
    if !target.exists() && target.symlink_metadata().is_err() {
        return Ok(());
    }
    if target.join(".git").is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!(
                "refusing to remove directory containing .git/: {}",
                target.display()
            ),
        ));
    }
    let canon_target = target.canonicalize()?;
    let in_temp = std::env::temp_dir()
        .canonicalize()
        .is_ok_and(|tmp| canon_target.starts_with(&tmp) && canon_target != tmp);
    let in_managed_skills = canon_target.ancestors().skip(1).any(|anc| {
        matches!(
            anc.file_name().and_then(|n| n.to_str()),
            Some("skills" | "skills-history" | "capabilities")
        )
    });
    if !in_temp && !in_managed_skills {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!(
                "refusing to remove directory outside managed skill store or temp dir: {}",
                canon_target.display()
            ),
        ));
    }
    std::fs::remove_dir_all(&canon_target)
}

pub fn normalize_rel_path(rel: &Path) -> String {
    rel.components()
        .filter_map(|c| match c {
            Component::Normal(s) => s.to_str(),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// Return path to the user's home directory if set.
#[must_use]
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_non_secret_dotfiles_and_blocks_secrets() {
        // Must be allowed (fixing v0.21 over-blocking!)
        assert!(is_safe_workspace_rel_path(Path::new(
            ".github/workflows/ci.yml"
        )));
        assert!(is_safe_workspace_rel_path(Path::new(".gitignore")));
        assert!(is_safe_workspace_rel_path(Path::new(".eslintrc.json")));
        assert!(is_safe_workspace_rel_path(Path::new(".prettierrc")));
        assert!(is_safe_workspace_rel_path(Path::new(".cargo/config.toml")));
        assert!(is_safe_workspace_rel_path(Path::new(
            ".legato/workflows/review.yaml"
        )));
        assert!(is_safe_workspace_rel_path(Path::new(".env.example")));

        // Must be blocked
        assert!(!is_safe_workspace_rel_path(Path::new(".git/config")));
        assert!(!is_safe_workspace_rel_path(Path::new(".env")));
        assert!(!is_safe_workspace_rel_path(Path::new(".env.local")));
        assert!(!is_safe_workspace_rel_path(Path::new(".env.production")));
        assert!(!is_safe_workspace_rel_path(Path::new("certs/server.pem")));
        assert!(!is_safe_workspace_rel_path(Path::new("secrets/app.key")));
        assert!(!is_safe_workspace_rel_path(Path::new("../outside.txt")));
        assert!(!is_safe_workspace_rel_path(Path::new(".ssh/id_rsa")));
    }
}
