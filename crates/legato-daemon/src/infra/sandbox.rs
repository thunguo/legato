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
    if !workspace_root.is_dir() {
        return Vec::new();
    }
    let needle = query.unwrap_or("").trim().to_ascii_lowercase();
    let max_items = limit.clamp(1, 500);

    let mut builder = WalkBuilder::new(workspace_root);
    builder
        .hidden(false) // Let `.github/`, `.gitignore`, `.cargo/`, `.legato/` pass through
        .require_git(false) // Respect `.gitignore` even in non-git folders & sandboxes
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .max_depth(Some(10));

    let mut out = Vec::new();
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
        out.push(rel_str);
        if out.len() >= max_items {
            break;
        }
    }
    out.sort();
    out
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
