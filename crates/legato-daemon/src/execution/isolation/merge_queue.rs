//! Build and verify a single immutable delta. Only publication touches the destination.
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use legato_db::Store;
use legato_protocol::{
    ErrorCode, Patch, PatchApplyMode, PatchApplyStatus, PolicyEffect, RpcError, RunShape,
    VerificationStatus,
};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

use super::patch_apply::{enforce_diff_policy, git_patch_paths};
use super::worktree::load_worktree_recipe;
use crate::execution::diff_hunks::filter_unified_diff_by_hunks;
use crate::execution::engine::{detect_fastest_verify_command, verify_in_dir_blocking};
use crate::execution::git_ops::coordinator::{git_merge_tree_check, with_repo_git_write_lock};
use crate::infra::sandbox::{is_safe_workspace_rel_path, safe_remove_temp_dir};

type Result<T> = std::result::Result<T, RpcError>;
fn conflict(detail: impl Into<String>) -> RpcError {
    RpcError::new(ErrorCode::PatchApplyConflict, detail)
}
fn io(err: std::io::Error) -> RpcError {
    RpcError::new(ErrorCode::IoError, err.to_string())
}
fn git(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.autocrlf=false",
        ]);
    cmd
}
fn output(cmd: &mut Command) -> Result<Vec<u8>> {
    let out = cmd.output().map_err(io)?;
    if !out.status.success() {
        return Err(conflict(
            String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        ));
    }
    Ok(out.stdout)
}
fn oid(cmd: &mut Command) -> Result<String> {
    let id = String::from_utf8_lossy(&output(cmd)?).trim().to_owned();
    if !matches!(id.len(), 40 | 64) || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(conflict("invalid staging tree id"));
    }
    Ok(id)
}
fn patch_file(bytes: &[u8]) -> Result<NamedTempFile> {
    let mut file = NamedTempFile::new().map_err(io)?;
    file.write_all(bytes).map_err(io)?;
    Ok(file)
}

/// A disposable Git worktree with its OWN object database and index. Reading the
/// original objects through alternates permits three-way merges without ever
/// creating refs, updating the index or registering worktrees in the source.
pub(crate) struct Stage {
    pub(crate) path: PathBuf,
    root: PathBuf,
    head: Option<String>,
    baseline: String,
    pub(crate) delta: Vec<u8>,
}
impl Drop for Stage {
    fn drop(&mut self) {
        if self.path.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            let _ = safe_remove_temp_dir(&self.path);
        }
    }
}

impl Stage {
    pub(crate) fn new(root: &Path) -> Result<Self> {
        let root = root.canonicalize().map_err(io)?;
        let path = tempfile::Builder::new()
            .prefix("legato-merge-")
            .tempdir()
            .map_err(io)?
            .keep();
        let mut stage = Self {
            path,
            root,
            head: None,
            baseline: String::new(),
            delta: Vec::new(),
        };
        if stage.path.starts_with(&stage.root) {
            return Err(conflict("staging must be outside the workspace"));
        }
        let mut init = git(&stage.path);
        init.args(["init", "-q"]);
        if stage.root.join(".git").exists() {
            stage.head = oid(git(&stage.root).args(["rev-parse", "--verify", "HEAD"])).ok();
            if stage.head.as_ref().is_some_and(|h| h.len() == 64) {
                init.arg("--object-format=sha256");
            }
        }
        output(&mut init)?;
        let meta = stage.path.join(".git");
        fs::write(meta.join("info/exclude"), b"node_modules/\ntarget/\n.env\n.env.*\n!.env.example\n!.env.sample\n!.env.template\n.venv/\nvenv/\n").map_err(io)?;
        if stage.head.is_some() {
            let objects = output(git(&stage.root).args([
                "rev-parse",
                "--path-format=absolute",
                "--git-path",
                "objects",
            ]))?;
            fs::write(meta.join("objects/info/alternates"), objects).map_err(io)?;
        }
        stage.baseline = stage.disk_tree(&stage.root)?;
        Ok(stage)
    }

    fn disk_tree(&self, root: &Path) -> Result<String> {
        let mut read = git(&self.path);
        read.arg("read-tree")
            .arg(self.head.as_deref().unwrap_or("--empty"));
        output(&mut read)?;
        output(
            git(root)
                .env("GIT_DIR", self.path.join(".git"))
                .env("GIT_WORK_TREE", root)
                .args(["add", "--all", "--", "."]),
        )?;
        oid(git(&self.path).arg("write-tree"))
    }

    fn revision(&self, tree: &str, parent: Option<&str>) -> Result<String> {
        let mut cmd = git(&self.path);
        cmd.args(["commit-tree", tree, "-m", "Legato staging"])
            .env("GIT_AUTHOR_NAME", "Legato")
            .env("GIT_AUTHOR_EMAIL", "legato@local")
            .env("GIT_COMMITTER_NAME", "Legato")
            .env("GIT_COMMITTER_EMAIL", "legato@local");
        if let Some(parent) = parent {
            cmd.args(["-p", parent]);
        }
        oid(&mut cmd)
    }

    fn patched_tree(&self, base: &str, bytes: &[u8], three_way: bool) -> Result<String> {
        let file = patch_file(bytes)?;
        output(git(&self.path).args(["read-tree", base]))?;
        let mut cmd = git(&self.path);
        cmd.args(["apply", "--cached", "--whitespace=nowarn"]);
        if three_way {
            cmd.arg("--3way");
        }
        output(cmd.arg(file.path()))?;
        oid(git(&self.path).arg("write-tree"))
    }

    fn merge(&self, ancestor: &str, current: &str, next: &str) -> Result<String> {
        // Siblings share the exact dirty baseline, including untracked files. The
        // implicit merge base works on versions without `--merge-base` support.
        let left = self.revision(current, Some(ancestor))?;
        let right = self.revision(next, Some(ancestor))?;
        let checked = git_merge_tree_check(&self.path, None, &left, &right)?;
        if !checked.clean {
            return Err(conflict(format!(
                "merge-tree conflicts: {}",
                checked.conflicted_files.join(", ")
            )));
        }
        checked
            .tree_oid
            .ok_or_else(|| conflict("missing merged tree"))
    }

    fn diff(&self, tree: &str) -> Result<Vec<u8>> {
        output(git(&self.path).args([
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--binary",
            "--full-index",
            "--no-renames",
            &self.baseline,
            tree,
            "--",
        ]))
    }

    fn materialize(&mut self, tree: &str) -> Result<()> {
        self.delta = self.diff(tree)?;
        output(git(&self.path).args(["read-tree", tree]))?;
        output(git(&self.path).args(["checkout-index", "-a", "-f"]))?;
        Ok(())
    }

    pub(crate) fn join(&mut self, branches: &mut [(String, Vec<u8>)]) -> Result<()> {
        branches.sort_by(|a, b| a.0.cmp(&b.0));
        let ancestor = self.revision(&self.baseline, None)?;
        let mut current = self.baseline.clone();
        for (key, diff) in branches {
            if diff.is_empty() {
                continue;
            }
            current = self
                .patched_tree(&self.baseline, diff, false)
                .and_then(|branch| self.merge(&ancestor, &current, &branch))
                .map_err(|err| conflict(format!("parallel branch '{key}': {}", err.detail)))?;
        }
        self.materialize(&current)
    }

    pub(crate) fn patch(&mut self, bytes: &[u8], base: Option<&str>) -> Result<PatchApplyMode> {
        let (tree, mode) = match self.patched_tree(&self.baseline, bytes, false) {
            Ok(tree) => (tree, PatchApplyMode::Clean),
            Err(_) => {
                // Legato-generated unified diffs have no `index` blob IDs. Rebuild
                // their side against the original revision when Git can't do so.
                let tree = match self.patched_tree(&self.baseline, bytes, true) {
                    Ok(tree) => tree,
                    Err(err) => {
                        let base = base
                            .filter(|s| {
                                (4..=64).contains(&s.len())
                                    && s.bytes().all(|b| b.is_ascii_hexdigit())
                            })
                            .or(self.head.as_deref())
                            .ok_or(err)?;
                        let candidate = self.patched_tree(base, bytes, false)?;
                        self.merge(base, &self.baseline, &candidate)?
                    }
                };
                (tree, PatchApplyMode::ThreeWay)
            }
        };
        self.materialize(&tree)?;
        Ok(mode)
    }

    /// Recreate the failed candidate, dropping any files written by the verifier.
    pub(crate) fn fresh(&self) -> Result<Self> {
        let mut stage = Self::new(&self.root)?;
        if self.baseline != stage.baseline || self.head != stage.head {
            return Err(conflict("workspace changed during verification"));
        }
        stage.patch(&self.delta, None)?;
        Ok(stage)
    }

    pub(crate) fn changes(&self) -> Result<Vec<u8>> {
        self.diff(&self.disk_tree(&self.path)?)
    }

    pub(crate) fn verify(
        &self,
        store: &Store,
        thread: &str,
        run: &str,
        override_cmd: Option<&str>,
    ) -> Result<Option<(VerificationStatus, String)>> {
        enforce_diff_policy(store, thread, run, &self.root, &self.delta)?;
        let thread_row = store.get_thread(thread)?;
        let ws = store.get_workspace(&thread_row.workspace_id)?;
        let root = Path::new(&ws.root_path);
        let recipe = load_worktree_recipe(root);
        if self.delta.is_empty()
            || !store
                .merge_verify_override(&ws.id)?
                .or(recipe.merge_verify_enabled)
                .unwrap_or(true)
        {
            return Ok(None);
        }
        // Choose the command from the trusted workspace, never from incoming edits.
        let Some(command) = detect_fastest_verify_command(root, override_cmd) else {
            return Ok(None);
        };
        let decision = crate::infra::PolicyEvaluator::new(store.clone()).evaluate_command(
            &command,
            Some(&self.path),
            &crate::infra::PolicyEvalContext {
                workspace_id: Some(&ws.id),
                workspace_root: Some(root),
                thread_id: Some(thread),
                run_id: Some(run),
                ..Default::default()
            },
        );
        // An unmatched command defers to the caller's verification setting.
        // Explicit confirmation rules, hardlines and lookup failures still block.
        if decision.effect == PolicyEffect::Deny
            || (decision.effect == PolicyEffect::Ask && decision.origin.is_some())
        {
            return Err(RpcError::new(ErrorCode::Unauthorized, decision.reason));
        }
        // Clone only local dependency trees. Never run setup or copy credentials
        // from the original checkout into a verifier for incoming code.
        for name in ["node_modules", ".venv", "venv"] {
            let source = root.join(name);
            let dest = self.path.join(name);
            if source.symlink_metadata().is_ok_and(|m| m.is_dir())
                && dest
                    .symlink_metadata()
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            {
                super::worktree::clone_or_copy_dir_isolated(&source, &dest);
            }
        }
        Ok(Some(verify_in_dir_blocking(
            &self.path,
            root,
            &command,
            recipe.merge_verify_timeout_secs.unwrap_or(30),
        )))
    }

    pub(crate) fn publish(&self, scope: Option<(&Store, &str, &str)>) -> Result<()> {
        if self.delta.is_empty() {
            return Ok(());
        }
        with_repo_git_write_lock(&self.root, || {
            // Re-snapshot independently of the verifier's mutable worktree/index.
            let latest = Self::new(&self.root)?;
            if self.baseline != latest.baseline || self.head != latest.head {
                return Err(conflict(
                    "workspace changed during verification; merge again",
                ));
            }
            if let Some((store, thread, run)) = scope {
                enforce_diff_policy(store, thread, run, &self.root, &self.delta)?;
            }
            publish_delta(&self.root, &self.delta)
        })
    }
}

// Git checks the entire delta before writing, without touching the user's index.
// Hold byte/mode backups as well for I/O failures during the final write phase.
fn publish_delta(root: &Path, delta: &[u8]) -> Result<()> {
    let file = patch_file(delta)?;
    output(git(root).args(["apply", "--check"]).arg(file.path()))?;
    let mut backups = Vec::new();
    for name in git_patch_paths(root, delta)? {
        let rel = Path::new(&name);
        if !is_safe_workspace_rel_path(rel) {
            return Err(conflict(format!("unsafe merge path: {name}")));
        }
        let mut path = root.to_owned();
        for component in rel.components() {
            path.push(component);
            if path.is_symlink() {
                return Err(conflict(format!("symbolic link in merge path: {name}")));
            }
        }
        let old = match path.metadata() {
            Ok(meta) if meta.is_file() => Some((fs::read(&path).map_err(io)?, meta.permissions())),
            Ok(_) => return Err(conflict(format!("unsupported merge path: {name}"))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(io(e)),
        };
        backups.push((path, old));
    }
    if let Err(err) = output(
        git(root)
            .args(["apply", "--whitespace=nowarn"])
            .arg(file.path()),
    ) {
        let mut failures = Vec::new();
        for (path, old) in backups {
            let result = match old {
                Some((bytes, mode)) => {
                    fs::write(&path, bytes).and_then(|()| fs::set_permissions(&path, mode))
                }
                None if path.symlink_metadata().is_ok() => fs::remove_file(&path),
                None => Ok(()),
            };
            if let Err(e) = result {
                failures.push(format!("{}: {e}", path.display()));
            }
        }
        if failures.is_empty() {
            return Err(err);
        }
        return Err(conflict(format!(
            "{}; rollback failed: {}",
            err.detail,
            failures.join(", ")
        )));
    }
    Ok(())
}

/// Reconstruct the selected bytes, never a mutable candidate checkout. A force
/// decision is valid only for the exact failed combination of target and delta.
struct Candidate {
    patch: Patch,
    stage: Stage,
    mode: PatchApplyMode,
    header: String,
}
impl Candidate {
    fn load(store: &Store, patch: Patch, root: &Path, hunk_ids: &[String]) -> Result<Self> {
        let mut bytes = store.get_blob(&patch.diff_blob_hash)?;
        if !hunk_ids.is_empty() {
            bytes = filter_unified_diff_by_hunks(&String::from_utf8_lossy(&bytes), hunk_ids)
                .into_bytes();
            if bytes.is_empty() {
                return Err(RpcError::new(
                    ErrorCode::InvalidParams,
                    "no matching hunks selected for apply",
                ));
            }
        }
        enforce_diff_policy(store, &patch.thread_id, &patch.run_id, root, &bytes)?;
        let mut stage = Stage::new(root)?;
        let mode = if bytes.is_empty() {
            PatchApplyMode::Clean
        } else {
            stage.patch(&bytes, patch.base_ref.as_deref())?
        };
        let token = Sha256::new()
            .chain_update(patch.id.as_bytes())
            .chain_update(stage.baseline.as_bytes())
            .chain_update(stage.head.as_deref().unwrap_or_default())
            .chain_update(&stage.delta)
            .finalize();
        let header = format!(
            "merge_verification_failed patch_id={} token={token:x}",
            patch.id
        );
        Ok(Self {
            patch,
            stage,
            mode,
            header,
        })
    }

    fn check_failure(&self, token: &str) -> Result<()> {
        let patch = &self.patch;
        if patch.verification_status != VerificationStatus::Failed
            || patch.apply_status == PatchApplyStatus::Applied
            || patch
                .verification_log
                .as_deref()
                .and_then(|s| s.lines().next())
                != Some(&self.header)
            || self.header
                != format!(
                    "merge_verification_failed patch_id={} token={token}",
                    patch.id
                )
        {
            return Err(conflict("stale merge decision; retry verification"));
        }
        Ok(())
    }
}

pub(crate) fn apply_candidate(
    store: &Store,
    id: &str,
    root: &Path,
    hunk_ids: &[String],
    adopt: bool,
    force: Option<&str>,
) -> Result<(Patch, PatchApplyMode)> {
    apply_candidate_with_command(store, id, root, hunk_ids, adopt, force, None)
}

pub(crate) fn apply_candidate_with_command(
    store: &Store,
    id: &str,
    root: &Path,
    hunk_ids: &[String],
    adopt: bool,
    force: Option<&str>,
    command: Option<&str>,
) -> Result<(Patch, PatchApplyMode)> {
    let patch = store.get_patch(id)?;
    let run = store.get_run(&patch.run_id)?;
    let candidate = Candidate::load(store, patch, root, hunk_ids).inspect_err(|err| {
        if force.is_none() && err.code == ErrorCode::PatchApplyConflict {
            let _ = store.update_patch_apply_status(id, PatchApplyStatus::Conflict);
        }
    })?;
    let stage = &candidate.stage;
    let patch = &candidate.patch;
    if let Some(token) = force {
        candidate.check_failure(token)?;
    } else if (adopt
        || run.shape == RunShape::Compare
        || candidate.mode == PatchApplyMode::ThreeWay
        || patch
            .base_ref
            .as_ref()
            .is_some_and(|b| !stage.head.as_ref().is_some_and(|head| head.starts_with(b))))
        && let Some((status, log)) =
            stage.verify(store, &patch.thread_id, &patch.run_id, command)?
    {
        if status != VerificationStatus::Passed {
            let detail = format!("{}\n{log}", candidate.header);
            store.update_patch_verification(id, VerificationStatus::Failed, Some(&detail))?;
            return Err(conflict(detail));
        }
        store.update_patch_verification(id, status, Some(&log))?;
    }
    stage.publish(Some((store, &patch.thread_id, &patch.run_id)))?;
    Ok((
        store.update_patch_apply_status(id, PatchApplyStatus::Applied)?,
        candidate.mode,
    ))
}

pub(crate) fn repair_seed(
    store: &Store,
    patch: Patch,
    root: &Path,
    hunk_ids: &[String],
    token: &str,
) -> Result<Vec<u8>> {
    let candidate = Candidate::load(store, patch, root, hunk_ids)?;
    candidate.check_failure(token)?;
    Ok(candidate.stage.delta.clone())
}

#[cfg(test)]
mod merge_queue_tests;
