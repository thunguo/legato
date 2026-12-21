use std::path::Path;
use std::process::Command;

use legato_protocol::{ErrorCode, GitTurnDiffResult, RpcError, TurnDiffScope};
use uuid::Uuid;

use crate::execution::diff_hunks::parse_unified_diff;
use crate::execution::git_ops::with_repo_git_write_lock;
use crate::execution::isolation::worktree::git_head_sha;

const LEGATO_TURN_REF_PREFIX: &str = "refs/legato/turns/";
const MAX_RETAINED_TURN_REFS: usize = 40;

fn sanitize_ref_segment(raw: &str) -> String {
    let clean: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-' || *c == '/')
        .take(96)
        .collect();
    if clean.is_empty() {
        "turn".to_owned()
    } else {
        clean
    }
}

/// Capture an exact working-tree snapshot (tracked + untracked, excluding `.gitignore`d files)
/// into a private Git ref (`refs/legato/turns/<ref_suffix>`) using a temporary `GIT_INDEX_FILE`.
///
/// Guarantees:
/// - NEVER modifies the user's real `.git/index` or staged changes
/// - NEVER pollutes `git branch`, `git tag`, `git status`, or worktree root
/// - Produces a pure commit OID suitable for `git diff <base_ref> <head_ref>` (Turn Diff)
#[must_use]
pub fn capture_private_turn_ref(repo_root: &Path, ref_suffix: &str) -> Option<String> {
    if !repo_root.is_dir() || git_head_sha(repo_root).is_none() {
        return None;
    }
    let full_ref = format!("{LEGATO_TURN_REF_PREFIX}{}", sanitize_ref_segment(ref_suffix));
    with_repo_git_write_lock(repo_root, || {
        let tmp_index = std::env::temp_dir()
            .join(format!("legato-turn-idx-{}.idx", Uuid::new_v4().simple()));

        let res = (|| -> Option<String> {
            // Seed temp index from HEAD when available so deleted/modified tracked files diff cleanly.
            let _ = Command::new("git")
                .args(["read-tree", "HEAD"])
                .env("GIT_INDEX_FILE", &tmp_index)
                .env("GIT_TERMINAL_PROMPT", "0")
                .current_dir(repo_root)
                .output();

            let add_out = Command::new("git")
                .args(["add", "-A", "--", "."])
                .env("GIT_INDEX_FILE", &tmp_index)
                .env("GIT_TERMINAL_PROMPT", "0")
                .current_dir(repo_root)
                .output()
                .ok()?;
            if !add_out.status.success() {
                return None;
            }

            let tree_out = Command::new("git")
                .args(["write-tree"])
                .env("GIT_INDEX_FILE", &tmp_index)
                .env("GIT_TERMINAL_PROMPT", "0")
                .current_dir(repo_root)
                .output()
                .ok()?;
            if !tree_out.status.success() {
                return None;
            }
            let tree_oid = String::from_utf8_lossy(&tree_out.stdout).trim().to_owned();
            if tree_oid.is_empty() {
                return None;
            }

            let mut commit_cmd = Command::new("git");
            commit_cmd
                .args(["commit-tree", &tree_oid, "-m", "legato private turn snapshot"])
                .env("GIT_AUTHOR_NAME", "Legato")
                .env("GIT_AUTHOR_EMAIL", "legato@local")
                .env("GIT_COMMITTER_NAME", "Legato")
                .env("GIT_COMMITTER_EMAIL", "legato@local")
                .env("GIT_TERMINAL_PROMPT", "0")
                .current_dir(repo_root);
            if let Some(head) = git_head_sha(repo_root) {
                commit_cmd.args(["-p", &head]);
            }
            let commit_out = commit_cmd.output().ok()?;
            if !commit_out.status.success() {
                return None;
            }
            let commit_oid = String::from_utf8_lossy(&commit_out.stdout).trim().to_owned();
            if commit_oid.is_empty() {
                return None;
            }

            let upd = Command::new("git")
                .args(["update-ref", &full_ref, &commit_oid])
                .env("GIT_TERMINAL_PROMPT", "0")
                .current_dir(repo_root)
                .output()
                .ok()?;
            upd.status.success().then_some(full_ref)
        })();

        let _ = std::fs::remove_file(&tmp_index);
        prune_old_turn_refs_locked(repo_root, MAX_RETAINED_TURN_REFS);
        res
    })
}

fn prune_old_turn_refs_locked(repo_root: &Path, keep: usize) {
    let Ok(out) = Command::new("git")
        .args([
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname)",
            LEGATO_TURN_REF_PREFIX,
        ])
        .env("GIT_TERMINAL_PROMPT", "0")
        .current_dir(repo_root)
        .output()
    else {
        return;
    };
    if !out.status.success() {
        return;
    }
    let refs: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|s| s.starts_with(LEGATO_TURN_REF_PREFIX))
        .map(str::to_owned)
        .collect();
    for stale in refs.into_iter().skip(keep) {
        let _ = Command::new("git")
            .args(["update-ref", "-d", &stale])
            .env("GIT_TERMINAL_PROMPT", "0")
            .current_dir(repo_root)
            .output();
    }
}

fn git_ref_exists(repo_root: &Path, full_ref: &str) -> bool {
    Command::new("git")
        .args(["rev-parse", "--verify", "--quiet", full_ref])
        .env("GIT_TERMINAL_PROMPT", "0")
        .current_dir(repo_root)
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Compute either:
/// - `TurnDiffScope::Turn`: clean diff strictly between `refs/legato/turns/<run_id>/base` and
///   `refs/legato/turns/<run_id>/head` (or live worktree if head ref not yet sealed), isolating
///   the turn's exact edits from any pre-existing dirty files or `git pull` noise.
/// - `TurnDiffScope::Session`: full working-tree diff against `HEAD`.
pub fn compute_turn_or_session_diff(
    repo_root: &Path,
    run_id: Option<&str>,
    scope: TurnDiffScope,
) -> Result<GitTurnDiffResult, RpcError> {
    if !repo_root.is_dir() {
        return Err(RpcError::new(
            ErrorCode::NotFound,
            format!("workspace not found: {}", repo_root.display()),
        ));
    }
    if git_head_sha(repo_root).is_none() {
        return Ok(GitTurnDiffResult {
            scope,
            base_ref: None,
            head_ref: None,
            diff_text: String::new(),
            files: Vec::new(),
        });
    }

    if scope == TurnDiffScope::Turn
        && let Some(rid) = run_id.map(str::trim).filter(|s| !s.is_empty())
    {
        let seg = sanitize_ref_segment(rid);
        let base_ref = format!("{LEGATO_TURN_REF_PREFIX}{seg}/base");
        let head_ref = format!("{LEGATO_TURN_REF_PREFIX}{seg}/head");
        if git_ref_exists(repo_root, &base_ref) {
            let has_head = git_ref_exists(repo_root, &head_ref);
            let mut cmd = Command::new("git");
            cmd.args(["diff", "--no-color", "--unified=3", &base_ref]);
            if has_head {
                cmd.arg(&head_ref);
            }
            cmd.env("GIT_TERMINAL_PROMPT", "0").current_dir(repo_root);
            let out = cmd
                .output()
                .map_err(|e| RpcError::new(ErrorCode::IoError, e.to_string()))?;
            let diff_text = String::from_utf8_lossy(&out.stdout).into_owned();
            let files = parse_unified_diff(&diff_text);
            return Ok(GitTurnDiffResult {
                scope: TurnDiffScope::Turn,
                base_ref: Some(base_ref),
                head_ref: has_head.then_some(head_ref),
                diff_text,
                files,
            });
        }
    }

    // Session scope (or Turn fallback when no private ref exists yet): diff HEAD vs working tree.
    let out = Command::new("git")
        .args(["diff", "--no-color", "--unified=3", "HEAD"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .current_dir(repo_root)
        .output()
        .map_err(|e| RpcError::new(ErrorCode::IoError, e.to_string()))?;
    let diff_text = String::from_utf8_lossy(&out.stdout).into_owned();
    let files = parse_unified_diff(&diff_text);
    Ok(GitTurnDiffResult {
        scope,
        base_ref: Some("HEAD".to_owned()),
        head_ref: None,
        diff_text,
        files,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn init_temp_git_repo() -> Result<tempfile::TempDir, Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        for args in [
            &["init", "-b", "main"][..],
            &["config", "user.name", "Legato Test"],
            &["config", "user.email", "test@legato.local"],
        ] {
            let ok = Command::new("git")
                .args(args)
                .current_dir(dir.path())
                .output()?
                .status
                .success();
            assert!(ok, "git {args:?} failed");
        }
        std::fs::write(dir.path().join("a.txt"), "base-a\n")?;
        std::fs::write(dir.path().join("b.txt"), "base-b\n")?;
        let _ = Command::new("git")
            .args(["add", "-A"])
            .current_dir(dir.path())
            .output()?;
        let _ = Command::new("git")
            .args(["commit", "-m", "initial"])
            .current_dir(dir.path())
            .output()?;
        Ok(dir)
    }

    #[test]
    fn private_turn_ref_isolates_turn_edits_from_preexisting_session_noise()
    -> Result<(), Box<dyn std::error::Error>> {
        let repo = init_temp_git_repo()?;
        // Pre-existing dirty edit before the turn starts (session noise).
        std::fs::write(repo.path().join("a.txt"), "dirty-before-turn\n")?;

        let base = capture_private_turn_ref(repo.path(), "run_42/base");
        assert!(base.is_some());

        // Turn edits ONLY b.txt.
        std::fs::write(repo.path().join("b.txt"), "edited-in-turn\n")?;
        let head = capture_private_turn_ref(repo.path(), "run_42/head");
        assert!(head.is_some());

        // Turn scope MUST show ONLY b.txt (zero noise from a.txt!).
        let turn_diff =
            compute_turn_or_session_diff(repo.path(), Some("run_42"), TurnDiffScope::Turn)?;
        assert_eq!(turn_diff.files.len(), 1);
        assert_eq!(turn_diff.files[0].path, "b.txt");
        assert!(turn_diff.diff_text.contains("edited-in-turn"));
        assert!(!turn_diff.diff_text.contains("dirty-before-turn"));

        // Session scope MUST show BOTH a.txt and b.txt!
        let sess_diff =
            compute_turn_or_session_diff(repo.path(), Some("run_42"), TurnDiffScope::Session)?;
        assert_eq!(sess_diff.files.len(), 2);
        Ok(())
    }
}
