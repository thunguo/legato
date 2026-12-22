//! A retained slot is opened in place. The fresh allocator deliberately clears its target,
//! so no retained path may ever pass through it, even when a checkpoint is incomplete.
use std::path::{Path, PathBuf};

use legato_db::Store;
use legato_protocol::{
    ErrorCode, IsolationMode, NodeStatus, Patch, RpcError, Run, RunNode, RunShape,
    WorktreeLeaseRecord, WorktreeLeaseStatus,
};

use crate::execution::isolation::{
    SnapshotManifest, WorktreeLease, apply_raw_diff_elastic, capture_private_turn_ref,
    capture_snapshot, diff_workspace_against_manifest, patch_apply::enforce_diff_policy,
    prepare_isolated_slot, prepare_worktree_from_snapshot,
};

fn conflict(detail: impl Into<String>) -> RpcError {
    RpcError::new(ErrorCode::Conflict, detail)
}

fn ensure_fresh(home: &Path, root: &Path, id: &str) -> Result<(), RpcError> {
    if Path::new(id).file_name() != Some(id.as_ref()) || !root.is_dir() {
        return Err(conflict(
            "invalid worktree slot or missing source directory",
        ));
    }
    for subdir in ["worktrees", "sandboxes"] {
        let parent = home.join(subdir);
        if parent.is_symlink() || parent.join(id).symlink_metadata().is_ok() {
            return Err(conflict(format!(
                "refusing to overwrite worktree slot {id}"
            )));
        }
    }
    Ok(())
}

fn fresh_slot(home: &Path, root: &Path, id: &str) -> Result<WorktreeLease, RpcError> {
    ensure_fresh(home, root, id)?;
    prepare_isolated_slot(home, root, id)
}

// Git links a worktree to its administrative directory in both directions. Check
// both ends before accepting a retained tree, including children of linked trees.
fn git_worktree_matches(root: &Path, path: &Path) -> Option<bool> {
    fn git_dir(tree: &Path) -> Option<PathBuf> {
        let marker = tree.join(".git");
        if marker.is_dir() {
            return marker.canonicalize().ok();
        }
        let link = std::fs::read_to_string(marker).ok()?;
        tree.join(link.trim().strip_prefix("gitdir: ")?)
            .canonicalize()
            .ok()
    }
    let source = root.ancestors().find(|p| p.join(".git").exists())?;
    let source_git = git_dir(source)?;
    let common = if source_git.join("commondir").is_file() {
        let relative = std::fs::read_to_string(source_git.join("commondir")).ok()?;
        source_git.join(relative.trim()).canonicalize().ok()?
    } else {
        source_git
    };
    let admin = git_dir(path)?;
    if admin.parent()? != common.join("worktrees") {
        return Some(false);
    }
    let backlink = std::fs::read_to_string(admin.join("gitdir")).ok()?;
    Some(
        admin.join(backlink.trim()).canonicalize().ok()?
            == path.join(".git").canonicalize().ok()?,
    )
}

fn retained_slot(
    home: &Path,
    root: &Path,
    id: &str,
    path: &Path,
    base_ref: Option<String>,
) -> Result<WorktreeLease, RpcError> {
    let git = path == home.join("worktrees").join(id);
    if Path::new(id).file_name() != Some(id.as_ref())
        || (!git && path != home.join("sandboxes").join(id))
        || !path.is_dir()
        || path.is_symlink()
        || path.parent().is_none_or(Path::is_symlink)
        || path.join(".git").is_dir()
        || path.join(".git").is_symlink()
        || git != path.join(".git").is_file()
        || (git && git_worktree_matches(root, path) != Some(true))
        || !root.is_dir()
        || path.canonicalize().ok() == root.canonicalize().ok()
    {
        return Err(conflict(format!(
            "missing or unsafe retained worktree: {}",
            path.display()
        )));
    }
    Ok(WorktreeLease {
        repo_root: root.to_owned(),
        worktree_path: path.to_owned(),
        is_git_worktree: git,
        base_ref,
    })
}

fn load_base(
    store: &Store,
    run: &Run,
    id: &str,
    kind: &str,
) -> Result<(SnapshotManifest, Option<String>), RpcError> {
    let (summary, json) = store.get_snapshot_manifest(id)?;
    if summary.run_id.as_deref() != Some(&run.id)
        || summary.thread_id != run.thread_id
        || summary.kind != kind
    {
        return Err(conflict(
            "snapshot does not belong to this run and slot type",
        ));
    }
    let manifest = serde_json::from_str(&json)
        .map_err(|e| conflict(format!("invalid retained snapshot: {e}")))?;
    Ok((manifest, summary.git_head))
}

pub(super) struct Workspace {
    pub cwd: PathBuf,
    pub lease: Option<WorktreeLease>,
    pub before: Option<SnapshotManifest>,
}

// Lifted Compare has no shared run directory. Its first answer belongs to the
// source Single, and each challenger has its own pre_challenger manifest.
fn is_lifted(run: &Run, nodes: &[RunNode]) -> bool {
    run.shape == RunShape::Compare && nodes.iter().any(|n| n.node_key == "cand_1")
}

fn validate_lift(store: &Store, run: &Run, nodes: &[RunNode]) -> Result<(), RpcError> {
    if run.isolation_mode != IsolationMode::WorktreeCow
        || nodes.len() < 2
        || !nodes
            .iter()
            .any(|n| n.node_key == "cand_1" && n.status == NodeStatus::Succeeded)
        || nodes.iter().any(|n| !n.node_key.starts_with("cand_"))
    {
        return Err(conflict("incomplete lifted Compare run"));
    }
    if let Some(id) = &run.base_snapshot_id {
        let (summary, _) = store.get_snapshot_manifest(id)?;
        let source = store.get_run(
            summary
                .run_id
                .as_deref()
                .ok_or_else(|| conflict("missing source Single run"))?,
        )?;
        if source.shape != RunShape::Single
            || source.thread_id != run.thread_id
            || source.base_snapshot_id != run.base_snapshot_id
        {
            return Err(conflict("invalid lifted Compare baseline"));
        }
        load_base(store, &source, id, "pre_run")?;
    }
    Ok(())
}

fn candidate_kind(node: &RunNode) -> &'static str {
    if node.node_key.starts_with("cand_") {
        "pre_challenger"
    } else {
        "pre_candidate"
    }
}

/// Read-only checks before the run and thread claim. Repeat path checks when
/// opening a slot because admission can leave a queued worker waiting.
pub(in crate::execution::engine) fn validate_resume(
    store: &Store,
    home: &Path,
    root: &Path,
    run: &Run,
    nodes: &[RunNode],
) -> Result<(), RpcError> {
    if run.isolation_mode == IsolationMode::ReadOnly {
        return Ok(());
    }
    let lifted = is_lifted(run, nodes);
    let cwd = if lifted {
        validate_lift(store, run, nodes)?;
        root.to_owned()
    } else if let Some((_, ws)) = resume_base(store, home, root, run, nodes)? {
        ws.cwd
    } else {
        if run.isolation_mode == IsolationMode::WorktreeCow {
            ensure_fresh(home, root, &run.id)?;
        }
        return Ok(());
    };
    if run.isolation_mode != IsolationMode::WorktreeCow {
        return Ok(());
    }
    if run.shape == RunShape::Compare {
        let leases = store.list_worktree_leases_for_run(&run.id)?;
        for node in nodes
            .iter()
            .filter(|n| n.node_key != "cand_1" && n.status != NodeStatus::Skipped)
        {
            if let Some(record) = leases.iter().find(|r| r.node_id.as_ref() == Some(&node.id)) {
                if !matches!(
                    record.status,
                    WorktreeLeaseStatus::Running | WorktreeLeaseStatus::AwaitingDecision
                ) {
                    if node.status == NodeStatus::Succeeded {
                        continue;
                    }
                    return Err(conflict("candidate lease is no longer available"));
                }
                candidate_base(store, home, &cwd, run, node, record)?;
            } else if node.worktree_path.is_some() {
                return Err(conflict("retained candidate is missing its lease"));
            } else if node.status != NodeStatus::Succeeded {
                unpublished_candidate(store, home, &cwd, run, node)?;
            }
        }
    } else {
        for node in nodes.iter().filter(|n| branch_path(&cwd, n).is_some()) {
            if run.shape != RunShape::Dag {
                return Err(conflict("unexpected retained worktree"));
            }
            // branch_path is present, so this only opens an existing child.
            branch(store, home, &cwd, run, node)?;
        }
    }
    Ok(())
}

fn resume_base(
    store: &Store,
    home: &Path,
    root: &Path,
    run: &Run,
    nodes: &[RunNode],
) -> Result<Option<(String, Workspace)>, RpcError> {
    // A crash can separate snapshot insertion from publishing runs.base_snapshot_id.
    let saved = match &run.base_snapshot_id {
        Some(id) => Some(id.clone()),
        None => store
            .execution_manifests(&run.id)?
            .into_iter()
            .next()
            .map(|(id, _)| id),
    };
    let Some(id) = saved else {
        if nodes.iter().any(|n| n.worktree_path.is_some()) {
            return Err(conflict("retained worktree has no original run snapshot"));
        }
        return Ok(None);
    };
    let (before, head) = load_base(store, run, &id, "pre_run")?;
    let cwd = PathBuf::from(&before.root_path);
    let lease = if run.isolation_mode == IsolationMode::WorktreeCow {
        Some(retained_slot(home, root, &run.id, &cwd, head)?)
    } else {
        if cwd != root || !cwd.is_dir() {
            return Err(conflict("original workspace is missing or has changed"));
        }
        None
    };
    Ok(Some((
        id,
        Workspace {
            cwd,
            lease,
            before: Some(before),
        },
    )))
}

pub(super) fn prepare(
    store: &Store,
    home: &Path,
    root: &Path,
    run: &Run,
    nodes: &[RunNode],
    resuming: bool,
    seed: Option<&[u8]>,
) -> Result<Workspace, RpcError> {
    let lifted = is_lifted(run, nodes);
    if lifted {
        validate_lift(store, run, nodes)?;
    }
    if lifted || run.isolation_mode == IsolationMode::ReadOnly {
        return Ok(Workspace {
            cwd: root.to_owned(),
            lease: None,
            before: None,
        });
    }
    let isolated = run.isolation_mode == IsolationMode::WorktreeCow;
    let saved = if resuming {
        resume_base(store, home, root, run, nodes)?
    } else {
        None
    };
    let workspace = if let Some((id, workspace)) = saved {
        if run.base_snapshot_id.is_none() {
            store.update_run_base_snapshot(&run.id, &id)?;
        }
        workspace
    } else {
        if !root.is_dir() {
            return Err(conflict("workspace directory is missing"));
        }
        let lease = isolated
            .then(|| fresh_slot(home, root, &run.id))
            .transpose()?;
        let cwd = lease.as_ref().map_or(root, |l| &l.worktree_path);
        let _ = capture_private_turn_ref(cwd, &format!("{}/base", run.id));
        let (id, before) = capture_snapshot(store, cwd, &run.thread_id, Some(&run.id), "pre_run")?;
        store.update_run_base_snapshot(&run.id, &id)?;
        Workspace {
            cwd: PathBuf::from(&before.root_path),
            lease,
            before: Some(before),
        }
    };
    let cwd = &workspace.cwd;
    if isolated && matches!(run.shape, RunShape::Single | RunShape::Dag) {
        for node in nodes {
            match node.worktree_path.as_deref() {
                None => {
                    store.update_run_node_worktree(&node.id, &cwd.to_string_lossy())?;
                }
                Some(path) if Path::new(path) != cwd && run.shape == RunShape::Single => {
                    return Err(conflict(
                        "single worktree does not match its original snapshot",
                    ));
                }
                _ => {}
            }
        }
    }
    // A handoff seed belongs to a new run only. Retained trees already include its edits.
    if let Some(bytes) = seed.filter(|b| !resuming && !b.is_empty()) {
        enforce_diff_policy(store, &run.thread_id, &run.id, cwd, bytes)?;
        apply_raw_diff_elastic("handoff_seed", bytes, cwd)?;
    }
    Ok(workspace)
}

pub(super) struct Candidate {
    pub node: RunNode,
    pub record: WorktreeLeaseRecord,
    pub before: SnapshotManifest,
}

fn candidate_base(
    store: &Store,
    home: &Path,
    root: &Path,
    run: &Run,
    node: &RunNode,
    record: &WorktreeLeaseRecord,
) -> Result<SnapshotManifest, RpcError> {
    if record.thread_id != run.thread_id
        || Path::new(&record.repo_root) != root
        || node
            .worktree_path
            .as_ref()
            .is_some_and(|p| p != &record.worktree_path)
    {
        return Err(conflict(
            "candidate lease does not match its retained worktree",
        ));
    }
    let path = Path::new(&record.worktree_path);
    retained_slot(
        home,
        root,
        &format!("{}_{}", run.id, node.node_key),
        path,
        record.base_ref.clone(),
    )?;
    let kind = candidate_kind(node);
    let before = if let Some(id) = &record.base_snapshot_id
        && record.base_snapshot_id != run.base_snapshot_id
    {
        load_base(store, run, id, kind)?.0
    } else {
        // Old leases referenced the source Single baseline or had no snapshot ID.
        slot_manifest(store, run, path, kind)?.1
    };
    if Path::new(&before.root_path) != path {
        return Err(conflict("candidate snapshot belongs to another worktree"));
    }
    Ok(before)
}

type SlotManifest = (String, SnapshotManifest, Option<String>);

fn find_slot_manifest(
    store: &Store,
    run: &Run,
    paths: &[&Path],
    kind: &str,
) -> Result<Option<SlotManifest>, RpcError> {
    for (id, json) in store.execution_manifests(&run.id)?.into_iter().rev() {
        let manifest: SnapshotManifest = serde_json::from_str(&json)
            .map_err(|e| conflict(format!("invalid retained snapshot: {e}")))?;
        if paths.contains(&Path::new(&manifest.root_path)) {
            let (before, head) = load_base(store, run, &id, kind)?;
            return Ok(Some((id, before, head)));
        }
    }
    Ok(None)
}

fn slot_manifest(
    store: &Store,
    run: &Run,
    path: &Path,
    kind: &str,
) -> Result<SlotManifest, RpcError> {
    find_slot_manifest(store, run, &[path], kind)?
        .ok_or_else(|| conflict("retained worktree has no original snapshot"))
}

// A snapshot may have committed before its lease. Check the manifest first so a
// missing directory cannot be mistaken for a challenger that never started.
fn unpublished_candidate(
    store: &Store,
    home: &Path,
    root: &Path,
    run: &Run,
    node: &RunNode,
) -> Result<Option<SlotManifest>, RpcError> {
    let slot = format!("{}_{}", run.id, node.node_key);
    let git = home.join("worktrees").join(&slot);
    let copy = home.join("sandboxes").join(&slot);
    let saved = find_slot_manifest(store, run, &[&git, &copy], candidate_kind(node))?;
    if let Some((_, before, _)) = &saved {
        retained_slot(home, root, &slot, Path::new(&before.root_path), None)?;
    } else {
        ensure_fresh(home, root, &slot)?;
    }
    Ok(saved)
}

pub(super) fn candidate(
    store: &Store,
    home: &Path,
    root: &Path,
    run: &Run,
    node: &RunNode,
    resuming: bool,
) -> Result<Candidate, RpcError> {
    let kind = candidate_kind(node);
    let slot = format!("{}_{}", run.id, node.node_key);
    if resuming {
        let existing = store
            .list_worktree_leases_for_run(&run.id)?
            .into_iter()
            .find(|l| l.node_id.as_deref() == Some(&node.id));
        if let Some(record) = existing {
            let before = candidate_base(store, home, root, run, node, &record)?;
            // Startup reconciliation can promote an interrupted lease to AwaitingDecision.
            // Fence out any late verifier from the previous generation before restarting it.
            let record = store
                .transition_worktree_lease_cas(
                    &record.id,
                    Some(record.lease_epoch),
                    &[
                        WorktreeLeaseStatus::Running,
                        WorktreeLeaseStatus::AwaitingDecision,
                    ],
                    WorktreeLeaseStatus::Running,
                )?
                .into_applied()
                .ok_or_else(|| conflict("candidate lease is no longer available"))?;
            let node = store.update_run_node_worktree(&node.id, &before.root_path)?;
            return Ok(Candidate {
                node,
                record,
                before,
            });
        }
        if node.worktree_path.is_some() {
            return Err(conflict("retained candidate is missing its lease"));
        }
    }
    let (id, before, head) =
        if resuming && let Some(saved) = unpublished_candidate(store, home, root, run, node)? {
            saved
        } else {
            let lease = if kind == "pre_challenger"
                && let Some(id) = &run.base_snapshot_id
            {
                ensure_fresh(home, root, &slot)?;
                prepare_worktree_from_snapshot(home, root, store, id, &slot)?
            } else {
                fresh_slot(home, root, &slot)?
            };
            let (id, before) = capture_snapshot(
                store,
                &lease.worktree_path,
                &run.thread_id,
                Some(&run.id),
                kind,
            )?;
            (id, before, lease.base_ref)
        };
    // Publish the lease first so a crash between these writes can recover the node anchor.
    let record = store.create_worktree_lease(
        &run.thread_id,
        &run.id,
        Some(&node.id),
        &root.to_string_lossy(),
        &before.root_path,
        head.as_deref(),
        Some(&id),
    )?;
    let node = store.update_run_node_worktree(&node.id, &before.root_path)?;
    Ok(Candidate {
        node,
        record,
        before,
    })
}

pub(super) fn save_candidate_patch(
    store: &Store,
    run: &Run,
    node: &RunNode,
    lease: &WorktreeLeaseRecord,
    before: &SnapshotManifest,
) -> Result<Option<(Patch, String)>, RpcError> {
    let diff = diff_workspace_against_manifest(store, Path::new(&lease.worktree_path), before)?;
    if diff.files_changed.is_empty() {
        return Ok(None);
    }
    let summary = format!(
        "{} · {} file(s) changed",
        node.label,
        diff.files_changed.len()
    );
    let patch = store.create_patch(
        &run.id,
        Some(&node.id),
        &run.thread_id,
        &node.label,
        &summary,
        lease.base_ref.as_deref(),
        None,
        Some(&lease.worktree_path),
        &diff.diff_text,
        &diff.files_changed,
    )?;
    Ok(Some((patch, diff.diff_text)))
}

/// execute_agent_node commits Succeeded before the candidate patch. Repair that narrow
/// crash window without dispatching the agent, repeating verification, or replacing a lease.
pub(super) fn recover_candidate_patch(
    store: &Store,
    home: &Path,
    root: &Path,
    run: &Run,
    node: &RunNode,
) -> Result<Option<Patch>, RpcError> {
    if node.node_key == "cand_1" {
        return Ok(None);
    }
    let Some(lease) = store
        .list_worktree_leases_for_run(&run.id)?
        .into_iter()
        .find(|r| r.node_id.as_ref() == Some(&node.id))
    else {
        return Ok(None);
    };
    if !matches!(
        lease.status,
        WorktreeLeaseStatus::Running | WorktreeLeaseStatus::AwaitingDecision
    ) || lease.strategy_summary.is_some()
        || store
            .list_patches_for_run(&run.id)?
            .iter()
            .any(|p| p.node_id.as_ref() == Some(&node.id))
    {
        return Ok(None);
    }
    let before = candidate_base(store, home, root, run, node, &lease)?;
    Ok(save_candidate_patch(store, run, node, &lease, &before)?.map(|(patch, _)| patch))
}

/// Gate reattachment and explicit workflow rework also need the shared root, never the
/// first available branch. Resolve before claiming the gate or resetting any nodes.
pub(in crate::execution::engine) fn workflow_root(
    home: &Path,
    root: &Path,
    run: &Run,
    nodes: &[RunNode],
) -> Result<PathBuf, RpcError> {
    if run.isolation_mode != IsolationMode::WorktreeCow {
        return Ok(root.to_owned());
    }
    let path = nodes
        .iter()
        .filter_map(|n| n.worktree_path.as_deref().map(Path::new))
        .find(|p| p.file_name() == Some(run.id.as_ref()));
    let path = path
        .map(Path::to_owned)
        .or_else(|| {
            // Every node in the layer can be anchored to a child at interruption.
            ["worktrees", "sandboxes"]
                .iter()
                .map(|sub| home.join(sub).join(&run.id))
                .find(|p| p.is_dir())
        })
        .ok_or_else(|| conflict("workflow worktree is missing"))?;
    Ok(retained_slot(home, root, &run.id, &path, None)?.worktree_path)
}

pub(in crate::execution::engine) fn branch_path<'a>(
    root: &Path,
    node: &'a RunNode,
) -> Option<&'a Path> {
    node.worktree_path
        .as_deref()
        .map(Path::new)
        .filter(|path| *path != root)
}

/// A resumed attempt has an advanced attempt count. The persisted slot name still
/// identifies the *original* branch snapshot, including across multiple interruptions.
pub(in crate::execution::engine) fn branch(
    store: &Store,
    home: &Path,
    root: &Path,
    run: &Run,
    node: &RunNode,
) -> Result<(PathBuf, SnapshotManifest), RpcError> {
    let prefix = format!("dag_{}_{}_", run.id, node.node_key);
    if let Some(path) = branch_path(root, node) {
        let slot = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|name| {
                name.strip_prefix(&prefix)
                    .and_then(|s| s.parse::<u32>().ok())
                    .is_some_and(|attempt| attempt <= node.attempt_count)
            })
            .ok_or_else(|| conflict("wrong retained DAG branch"))?;
        retained_slot(home, root, slot, path, None)?;
        let (_, before, _) = slot_manifest(store, run, path, "pre_dag_branch")?;
        return Ok((path.to_owned(), before));
    }
    let lease = fresh_slot(home, root, &format!("{prefix}{}", node.attempt_count))?;
    let (_, before) = capture_snapshot(
        store,
        &lease.worktree_path,
        &run.thread_id,
        Some(&run.id),
        "pre_dag_branch",
    )?;
    store.update_run_node_worktree(&node.id, &before.root_path)?;
    Ok((lease.worktree_path, before))
}

#[cfg(test)]
mod tests;
