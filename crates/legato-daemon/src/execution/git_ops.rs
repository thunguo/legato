pub mod coordinator;

use std::path::Path;
use std::process::Command;

use legato_protocol::{
    ErrorCode, ForgeContextItem, ForgeKind, GitCommitResult, GitDiffResult, GitFileEntry,
    GitGenerateCommitResult, GitPushResult, GitStatusSummary, GitWorktreeEntry, RpcError,
};

use crate::execution::isolation::git_head_sha;
use crate::infra::sandbox::is_safe_workspace_rel_path;
pub use coordinator::{read_git_object, shutdown_git_batch_readers, with_repo_git_write_lock};

/// Inspect minimal Git state: branch, HEAD, safe staged/unstaged files, and active worktrees.
pub fn git_status(root: &Path) -> Result<GitStatusSummary, RpcError> {
    with_repo_git_write_lock(root, || git_status_unlocked(root))
}

fn git_status_unlocked(root: &Path) -> Result<GitStatusSummary, RpcError> {
    if !root.is_dir() {
        return Err(RpcError::new(
            ErrorCode::NotFound,
            format!("workspace directory not found: {}", root.display()),
        ));
    }

    let check = Command::new("git")
        .args(["rev-parse", "--is-inside-work-tree"])
        .current_dir(root)
        .output();
    let is_repo = check
        .ok()
        .is_some_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "true");
    if !is_repo {
        return Ok(GitStatusSummary {
            is_repo: false,
            branch: None,
            head_sha: None,
            files: Vec::new(),
            worktrees: Vec::new(),
        });
    }

    let branch = Command::new("git")
        .args(["branch", "--show-current"])
        .current_dir(root)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .filter(|s| !s.is_empty());
    let head_sha = git_head_sha(root);

    let mut files = Vec::new();
    if let Ok(out) = Command::new("git")
        .args(["status", "--porcelain", "-z", "-uall"])
        .current_dir(root)
        .output()
        && out.status.success()
    {
        let mut records = out.stdout.split(|&b| b == 0).peekable();
        while let Some(rec) = records.next() {
            if rec.len() < 4 {
                continue;
            }
            let index_ch = rec[0] as char;
            let worktree_ch = rec[1] as char;
            // For renames/copies (`R` or `C` in either column), `-z` emits `XY new_path\0old_path\0`.
            if matches!(index_ch, 'R' | 'C') || matches!(worktree_ch, 'R' | 'C') {
                let _old_path = records.next();
            }
            let path = String::from_utf8_lossy(&rec[3..]).into_owned();
            if !is_safe_workspace_rel_path(Path::new(&path)) {
                continue;
            }
            // Unmerged / conflict states (`UU`, `AA`, `DD`, `AU`, `UA`, `DU`, `UD`).
            let is_conflict = matches!(
                (index_ch, worktree_ch),
                ('U', _) | (_, 'U') | ('A', 'A') | ('D', 'D')
            );
            if is_conflict {
                files.push(GitFileEntry {
                    path,
                    staged: false,
                    status: "conflicted".to_owned(),
                });
                continue;
            }
            if index_ch == '?' && worktree_ch == '?' {
                files.push(GitFileEntry {
                    path,
                    staged: false,
                    status: "untracked".to_owned(),
                });
                continue;
            }
            let map_code = |ch: char| -> &'static str {
                match ch {
                    'A' => "added",
                    'D' => "deleted",
                    'R' => "renamed",
                    'C' => "copied",
                    _ => "modified",
                }
            };
            // Emit both staged and unstaged entries when a file has changes in BOTH index and worktree (`MM`, `AM`, `MD`).
            if index_ch != ' ' {
                files.push(GitFileEntry {
                    path: path.clone(),
                    staged: true,
                    status: map_code(index_ch).to_owned(),
                });
            }
            if worktree_ch != ' ' {
                files.push(GitFileEntry {
                    path,
                    staged: false,
                    status: map_code(worktree_ch).to_owned(),
                });
            }
        }
    }

    let worktrees = list_git_worktrees(root);

    Ok(GitStatusSummary {
        is_repo: true,
        branch,
        head_sha,
        files,
        worktrees,
    })
}

/// Read-only unified diff for a single safe workspace file (supports staged, unstaged, and untracked).
pub fn git_diff_file(root: &Path, path: &str, staged: bool) -> Result<GitDiffResult, RpcError> {
    if !is_safe_workspace_rel_path(Path::new(path)) {
        return Err(RpcError::new(
            ErrorCode::InvalidParams,
            format!("unsafe workspace path: {path}"),
        ));
    }
    let mut cmd = Command::new("git");
    cmd.args(["diff", "--no-color", "--no-ext-diff"]);
    if staged {
        cmd.arg("--cached");
    }
    cmd.arg("--").arg(path);
    let out = cmd
        .current_dir(root)
        .output()
        .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;

    let mut patch = String::from_utf8_lossy(&out.stdout).into_owned();
    // Only synthesize a `/dev/null` diff when the file is genuinely untracked (NOT clean tracked!).
    // Fast path: check persistent `git cat-file --batch` reader before falling back to `git ls-files`.
    if patch.trim().is_empty() && !staged && root.join(path).is_file() {
        let is_tracked = read_git_object(root, &format!("HEAD:{path}")).is_some()
            || Command::new("git")
                .args(["ls-files", "--error-unmatch", "--", path])
                .current_dir(root)
                .output()
                .is_ok_and(|o| o.status.success());
        if !is_tracked {
            let untracked = Command::new("git")
                .args(["diff", "--no-color", "--no-index", "--", "/dev/null", path])
                .current_dir(root)
                .output()
                .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;
            let candidate = String::from_utf8_lossy(&untracked.stdout).into_owned();
            if !candidate.trim().is_empty() {
                patch = candidate;
            }
        }
    }

    const MAX_DIFF_BYTES: usize = 256 * 1024;
    if patch.len() > MAX_DIFF_BYTES {
        let mut end = MAX_DIFF_BYTES;
        while end > 0 && !patch.is_char_boundary(end) {
            end -= 1;
        }
        patch.truncate(end);
        patch.push_str("\n... (diff truncated at 256 KiB)\n");
    }

    Ok(GitDiffResult {
        path: path.to_owned(),
        staged,
        patch,
    })
}

/// Stage or unstage safe workspace files cleanly.
pub fn git_stage_paths(
    root: &Path,
    paths: &[String],
    stage: bool,
) -> Result<GitStatusSummary, RpcError> {
    let safe_paths: Vec<&str> = paths
        .iter()
        .map(String::as_str)
        .filter(|p| is_safe_workspace_rel_path(Path::new(p)))
        .collect();
    if safe_paths.is_empty() {
        return Err(RpcError::new(
            ErrorCode::InvalidParams,
            "no safe workspace paths provided",
        ));
    }

    with_repo_git_write_lock(root, || {
        let mut cmd = Command::new("git");
        if stage {
            cmd.arg("add").arg("--");
        } else {
            cmd.args(["reset", "HEAD", "--"]);
        }
        for p in &safe_paths {
            cmd.arg(p);
        }
        let out = cmd
            .current_dir(root)
            .output()
            .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;
        if !out.status.success() {
            return Err(RpcError::new(
                ErrorCode::Conflict,
                String::from_utf8_lossy(&out.stderr).into_owned(),
            ));
        }
        git_status_unlocked(root)
    })
}

/// Silently synthesize a conventional commit message from staged changes
/// without polluting the user's main chat thread.
pub fn git_generate_commit_message(root: &Path) -> Result<GitGenerateCommitResult, RpcError> {
    let out = Command::new("git")
        .args(["diff", "--cached", "--name-status"])
        .current_dir(root)
        .output()
        .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;
    if !out.status.success() {
        return Err(RpcError::new(
            ErrorCode::IoError,
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ));
    }

    let entries: Vec<(String, String)> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let status = parts.next()?.to_owned();
            let path = parts.next()?.to_owned();
            Some((status, path))
        })
        .collect();

    if entries.is_empty() {
        return Err(RpcError::new(
            ErrorCode::Conflict,
            "no staged changes to generate a commit message for",
        ));
    }

    let kind = if entries
        .iter()
        .all(|(_, p)| p.starts_with("docs/") || p.ends_with(".md"))
    {
        "docs"
    } else if entries
        .iter()
        .all(|(_, p)| p.starts_with("tests/") || p.contains("test"))
    {
        "test"
    } else if entries.iter().all(|(_, p)| p.starts_with(".github/")) {
        "ci"
    } else if entries.iter().any(|(s, _)| s == "A") {
        "feat"
    } else {
        "chore"
    };

    let scope = entries
        .first()
        .and_then(|(_, p)| p.split('/').next())
        .filter(|s| !s.is_empty() && !s.contains('.'))
        .unwrap_or("workspace");

    let summary_files: Vec<&str> = entries
        .iter()
        .take(3)
        .map(|(_, p)| p.rsplit('/').next().unwrap_or(p.as_str()))
        .collect();
    let suffix = if entries.len() > 3 {
        format!(" (+{} more)", entries.len() - 3)
    } else {
        String::new()
    };

    let message = format!(
        "{kind}({scope}): update {}{suffix}",
        summary_files.join(", ")
    );

    Ok(GitGenerateCommitResult {
        message,
        staged_files: entries.len(),
    })
}

/// Create a local Git commit with the provided message.
pub fn git_commit(root: &Path, message: &str) -> Result<GitCommitResult, RpcError> {
    let trimmed = message.trim();
    if trimmed.is_empty() {
        return Err(RpcError::new(
            ErrorCode::InvalidParams,
            "commit message must not be empty",
        ));
    }
    with_repo_git_write_lock(root, || {
        let out = Command::new("git")
            .args(["commit", "-m", trimmed])
            .current_dir(root)
            .output()
            .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;
        if !out.status.success() {
            return Err(RpcError::new(
                ErrorCode::Conflict,
                String::from_utf8_lossy(&out.stderr).into_owned(),
            ));
        }
        let sha = git_head_sha(root).unwrap_or_else(|| "HEAD".to_owned());
        Ok(GitCommitResult {
            commit_sha: sha,
            summary: trimmed.to_owned(),
        })
    })
}

/// Push current branch to remote.
pub fn git_push(
    root: &Path,
    remote: Option<&str>,
    branch: Option<&str>,
    key: &str,
) -> Result<GitPushResult, RpcError> {
    with_repo_git_write_lock(root, || {
        let mut cmd = Command::new("git");
        cmd.arg("-c")
            .arg(format!("http.extraHeader=Idempotency-Key: {key}"))
            .arg("push");
        if let Some(r) = remote {
            cmd.arg(r);
            if let Some(b) = branch {
                cmd.arg(b);
            }
        }
        let out = cmd
            .current_dir(root)
            .output()
            .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;
        let combined = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        if !out.status.success() {
            return Err(RpcError::new(ErrorCode::Conflict, combined));
        }
        Ok(GitPushResult {
            pushed: true,
            output: combined.trim().to_owned(),
        })
    })
}

/// Reuse user's locally authenticated `gh` (GitHub) or `glab` (GitLab) CLI to pull Issue/PR context.
pub fn git_fetch_forge_context(
    root: &Path,
    kind: ForgeKind,
    number: &str,
) -> Result<ForgeContextItem, RpcError> {
    let clean_num = number.trim().trim_start_matches('#');
    if clean_num.is_empty() || !clean_num.chars().all(|c| c.is_ascii_digit()) {
        return Err(RpcError::new(
            ErrorCode::InvalidParams,
            "issue/PR number must be numeric",
        ));
    }

    let sub = match kind {
        ForgeKind::Issue => "issue",
        ForgeKind::Pr => "pr",
    };

    // Try `gh` first, falling back to `glab`.
    if let Ok(out) = Command::new("gh")
        .args([sub, "view", clean_num, "--json", "title,body,url"])
        .current_dir(root)
        .output()
        && out.status.success()
        && let Ok(val) = serde_json::from_slice::<serde_json::Value>(&out.stdout)
    {
        return Ok(ForgeContextItem {
            provider: "gh".to_owned(),
            kind,
            number: clean_num.to_owned(),
            title: val
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("Untitled")
                .to_owned(),
            body_md: val
                .get("body")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_owned(),
            url: val.get("url").and_then(|v| v.as_str()).map(str::to_owned),
        });
    }

    let glab_sub = match kind {
        ForgeKind::Issue => "issue",
        ForgeKind::Pr => "mr",
    };
    if let Ok(out) = Command::new("glab")
        .args([glab_sub, "view", clean_num, "--output", "json"])
        .current_dir(root)
        .output()
        && out.status.success()
        && let Ok(val) = serde_json::from_slice::<serde_json::Value>(&out.stdout)
    {
        return Ok(ForgeContextItem {
            provider: "glab".to_owned(),
            kind,
            number: clean_num.to_owned(),
            title: val
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("Untitled")
                .to_owned(),
            body_md: val
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_owned(),
            url: val
                .get("web_url")
                .and_then(|v| v.as_str())
                .map(str::to_owned),
        });
    }

    Err(RpcError::new(
        ErrorCode::AgentUnavailable,
        "neither authenticated `gh` nor `glab` CLI could fetch the requested item",
    ))
}

fn list_git_worktrees(root: &Path) -> Vec<GitWorktreeEntry> {
    let Ok(out) = Command::new("git")
        .args(["worktree", "list", "--porcelain"])
        .current_dir(root)
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }

    let mut entries = Vec::new();
    let mut current: Option<GitWorktreeEntry> = None;

    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            if let Some(done) = current.take() {
                entries.push(done);
            }
            current = Some(GitWorktreeEntry {
                path: path.trim().to_owned(),
                head: None,
                branch: None,
                is_main: entries.is_empty(),
            });
        } else if let Some(head) = line.strip_prefix("HEAD ")
            && let Some(cur) = current.as_mut()
        {
            cur.head = Some(head.trim().chars().take(8).collect());
        } else if let Some(branch) = line.strip_prefix("branch ")
            && let Some(cur) = current.as_mut()
        {
            cur.branch = Some(branch.trim().trim_start_matches("refs/heads/").to_owned());
        }
    }
    if let Some(done) = current {
        entries.push(done);
    }
    entries
}
