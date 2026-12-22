use std::fs;

use legato_protocol::{NodeKind, NodeStatus, WorkspaceMode};
use tempfile::tempdir;

use super::*;
use crate::execution::isolation::diff_workspace_against_manifest;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn fixture(root: &Path, shape: RunShape, mode: IsolationMode) -> TestResult<(Store, Run, RunNode)> {
    fs::create_dir(root)?;
    fs::write(root.join("file.txt"), "before\n")?;
    let store = Store::open_in_memory()?;
    let ws = store.create_workspace(
        "resume",
        &root.to_string_lossy(),
        WorkspaceMode::Engineering,
        mode,
    )?;
    let thread = store.create_thread(&ws.id, None, "resume", WorkspaceMode::Engineering)?;
    let run = store.create_run(&thread.id, shape, mode, "resume", None, None)?;
    let node = store.create_run_node(
        &run.id,
        "one",
        NodeKind::Agent,
        "one",
        None,
        None,
        &[],
        None,
    )?;
    Ok((store, run, node))
}

#[test]
fn single_reopens_original_manifest_without_reapplying_handoff() -> TestResult {
    for mode in [IsolationMode::DirectSnapshot, IsolationMode::WorktreeCow] {
        let tmp = tempdir()?;
        let home = tmp.path();
        let root = home.join("repo");
        let (store, run, node) = fixture(&root, RunShape::Single, mode)?;
        let ws = prepare(
            &store,
            home,
            &root,
            &run,
            std::slice::from_ref(&node),
            false,
            None,
        )?;
        let run = store.get_run(&run.id)?;
        assert!(run.base_snapshot_id.is_some());
        let node = store.get_run_node(&node.id)?;
        if mode == IsolationMode::WorktreeCow {
            assert_eq!(
                node.worktree_path.as_deref().map(Path::new),
                Some(ws.cwd.as_path())
            );
        }
        fs::write(ws.cwd.join("file.txt"), "partial\n")?;
        let resumed = prepare(
            &store,
            home,
            &root,
            &run,
            &[node],
            true,
            Some(b"invalid seed"),
        )?;
        assert_eq!(ws.cwd, resumed.cwd);
        assert_eq!(
            store.get_run(&run.id)?.base_snapshot_id,
            run.base_snapshot_id
        );
        let diff = diff_workspace_against_manifest(
            &store,
            &resumed.cwd,
            &resumed.before.ok_or("no base")?,
        )?;
        assert!(diff.diff_text.contains("-before") && diff.diff_text.contains("+partial"));
        assert_eq!(store.execution_manifests(&run.id)?.len(), 1);
    }
    Ok(())
}

#[test]
fn only_pending_single_nodes_can_start_again() -> TestResult {
    let tmp = tempdir()?;
    let (_, _, mut node) = fixture(
        &tmp.path().join("repo"),
        RunShape::Single,
        IsolationMode::ReadOnly,
    )?;
    assert!(super::super::resumed_output(&node, true).is_none());
    for status in [NodeStatus::Cancelled, NodeStatus::Failed] {
        node.status = status;
        assert!(
            super::super::resumed_output(&node, true)
                .transpose()
                .is_err()
        );
    }
    node.status = NodeStatus::Succeeded;
    node.output_md = "saved".into();
    assert_eq!(
        super::super::resumed_output(&node, true)
            .transpose()?
            .as_deref(),
        Some("saved")
    );
    Ok(())
}

#[test]
fn missing_or_replaced_slot_never_falls_back_to_workspace() -> TestResult {
    let tmp = tempdir()?;
    let home = tmp.path();
    let root = home.join("repo");
    let (store, run, node) = fixture(&root, RunShape::Single, IsolationMode::WorktreeCow)?;
    let ws = prepare(
        &store,
        home,
        &root,
        &run,
        std::slice::from_ref(&node),
        true,
        None,
    )?;
    let run = store.get_run(&run.id)?;
    let nodes = store.list_run_nodes_for_run(&run.id)?;
    fs::rename(&ws.cwd, home.join("saved"))?;
    assert!(prepare(&store, home, &root, &run, &nodes, true, None).is_err());
    assert!(!ws.cwd.exists());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&root, &ws.cwd)?;
        assert!(prepare(&store, home, &root, &run, &nodes, true, None).is_err());
    }
    assert_eq!(fs::read_to_string(root.join("file.txt"))?, "before\n");
    Ok(())
}

#[test]
fn compare_reuses_one_lease_and_does_not_dispatch_completed_sibling() -> TestResult {
    let tmp = tempdir()?;
    let home = tmp.path();
    let root = home.join("repo");
    let (store, run, node) = fixture(&root, RunShape::Compare, IsolationMode::WorktreeCow)?;
    let other = store.create_run_node(
        &run.id,
        "two",
        NodeKind::Agent,
        "two",
        None,
        None,
        &[],
        None,
    )?;
    let ws = prepare(&store, home, &root, &run, &[], false, None)?;
    let first = candidate(&store, home, &ws.cwd, &run, &node, false)?;
    let second = candidate(&store, home, &ws.cwd, &run, &other, false)?;
    assert_eq!(
        first.node.worktree_path.as_ref(),
        Some(&first.record.worktree_path)
    );
    assert!(first.record.base_snapshot_id.is_some());
    let done = store.update_run_node(
        &other.id,
        NodeStatus::Succeeded,
        Some("already done"),
        None,
        None,
        None,
        None,
    )?;
    fs::write(
        Path::new(&second.record.worktree_path).join("file.txt"),
        "done edits\n",
    )?;
    let path = Path::new(&first.record.worktree_path);
    fs::write(path.join("file.txt"), "candidate edit\n")?;
    store.reconcile_interrupted_worktree_leases()?;
    let run = store.get_run(&run.id)?;
    let nodes = store.list_run_nodes_for_run(&run.id)?;
    let resumed = prepare(&store, home, &root, &run, &nodes, true, None)?;
    assert!(recover_candidate_patch(&store, home, &resumed.cwd, &run, &done)?.is_some());
    assert!(recover_candidate_patch(&store, home, &resumed.cwd, &run, &done)?.is_none());
    assert_eq!(store.list_patches_for_run(&run.id)?.len(), 1);
    let resumed = candidate(&store, home, &resumed.cwd, &run, &first.node, true)?;
    assert_eq!(resumed.record.id, first.record.id);
    assert!(resumed.record.lease_epoch > first.record.lease_epoch);
    assert_eq!(resumed.record.status, WorktreeLeaseStatus::Running);
    assert_eq!(
        resumed.record.base_snapshot_id,
        first.record.base_snapshot_id
    );
    assert!(
        diff_workspace_against_manifest(&store, path, &resumed.before)?
            .diff_text
            .contains("+candidate edit")
    );
    assert_eq!(
        super::super::resumed_output(&done, true)
            .transpose()?
            .as_deref(),
        Some("already done")
    );
    assert!(super::super::resumed_output(&first.node, true).is_none());
    assert_eq!(
        store.get_worktree_lease(&second.record.id)?.status,
        WorktreeLeaseStatus::AwaitingDecision
    );
    assert_eq!(store.list_worktree_leases_for_run(&run.id)?.len(), 2);
    validate_resume(&store, home, &root, &run, &nodes)?;
    fs::rename(path, home.join("lost"))?;
    assert!(validate_resume(&store, home, &root, &run, &nodes).is_err());
    assert!(candidate(&store, home, &ws.cwd, &run, &first.node, true).is_err());
    assert!(!path.exists());
    Ok(())
}

#[test]
fn dag_child_keeps_its_own_baseline_across_attempts() -> TestResult {
    let tmp = tempdir()?;
    let home = tmp.path();
    let root = home.join("repo");
    let (store, run, node) = fixture(&root, RunShape::Dag, IsolationMode::WorktreeCow)?;
    let ws = prepare(
        &store,
        home,
        &root,
        &run,
        std::slice::from_ref(&node),
        false,
        None,
    )?;
    let mut node = store.get_run_node(&node.id)?;
    node.attempt_count = 1;
    fs::write(ws.cwd.join("file.txt"), "upstream\n")?;
    let (path, _) = branch(&store, home, &ws.cwd, &run, &node)?;
    fs::write(path.join("file.txt"), "branch\n")?;
    let run = store.get_run(&run.id)?;
    let nodes = store.list_run_nodes_for_run(&run.id)?;
    let resumed = prepare(&store, home, &root, &run, &nodes, true, None)?;
    assert_eq!(resumed.cwd, ws.cwd);
    assert_eq!(workflow_root(home, &root, &run, &nodes)?, ws.cwd);
    let mut retained = store.get_run_node(&node.id)?;
    retained.attempt_count = 2;
    let (same, before) = branch(&store, home, &resumed.cwd, &run, &retained)?;
    assert_eq!(path, same);
    let diff = diff_workspace_against_manifest(&store, &same, &before)?;
    assert!(diff.diff_text.contains("-upstream") && diff.diff_text.contains("+branch"));
    assert_eq!(store.execution_manifests(&run.id)?.len(), 2);
    validate_resume(&store, home, &root, &run, std::slice::from_ref(&retained))?;
    fs::rename(&same, home.join("lost"))?;
    assert!(validate_resume(&store, home, &root, &run, std::slice::from_ref(&retained)).is_err());
    assert!(branch(&store, home, &resumed.cwd, &run, &retained).is_err());
    assert_eq!(fs::read_to_string(ws.cwd.join("file.txt"))?, "upstream\n");
    Ok(())
}

#[test]
fn resume_repairs_snapshot_publication_gaps_without_recapturing_edits() -> TestResult {
    let tmp = tempdir()?;
    let home = tmp.path();
    let root = home.join("repo");
    let (store, run, node) = fixture(&root, RunShape::Compare, IsolationMode::WorktreeCow)?;
    let main = fresh_slot(home, &root, &run.id)?.worktree_path;
    let (base, _) = capture_snapshot(&store, &main, &run.thread_id, Some(&run.id), "pre_run")?;
    let ws = prepare(&store, home, &root, &run, &[], true, None)?;
    assert_eq!(ws.cwd, main);
    assert_eq!(store.get_run(&run.id)?.base_snapshot_id, Some(base));

    let slot = fresh_slot(home, &main, &format!("{}_{}", run.id, node.node_key))?.worktree_path;
    let (id, _) = capture_snapshot(
        &store,
        &slot,
        &run.thread_id,
        Some(&run.id),
        "pre_candidate",
    )?;
    fs::write(slot.join("file.txt"), "in progress\n")?;
    let run = store.get_run(&run.id)?;
    let nodes = std::slice::from_ref(&node);
    let saved = home.join("saved");
    fs::rename(&slot, &saved)?;
    assert!(validate_resume(&store, home, &root, &run, nodes).is_err());
    assert!(candidate(&store, home, &main, &run, &node, true).is_err());
    assert!(!slot.exists());
    fs::rename(&saved, &slot)?;
    validate_resume(&store, home, &root, &run, nodes)?;
    let recovered = candidate(&store, home, &main, &run, &node, true)?;
    assert_eq!(recovered.record.base_snapshot_id, Some(id));
    assert_eq!(store.execution_manifests(&run.id)?.len(), 2);
    assert!(
        diff_workspace_against_manifest(&store, &slot, &recovered.before)?
            .diff_text
            .contains("+in progress")
    );
    store.update_worktree_lease_status(&recovered.record.id, WorktreeLeaseStatus::Discarded)?;
    assert!(candidate(&store, home, &main, &run, &node, true).is_err());
    assert_eq!(fs::read_to_string(slot.join("file.txt"))?, "in progress\n");
    Ok(())
}

#[test]
fn legacy_candidate_restores_missing_anchor_from_lease_and_typed_snapshot() -> TestResult {
    let tmp = tempdir()?;
    let home = tmp.path();
    let root = home.join("repo");
    let (store, run, node) = fixture(&root, RunShape::Compare, IsolationMode::WorktreeCow)?;
    let ws = prepare(&store, home, &root, &run, &[], false, None)?;
    let slot = fresh_slot(home, &ws.cwd, &format!("{}_{}", run.id, node.node_key))?.worktree_path;
    let record = store.create_worktree_lease(
        &run.thread_id,
        &run.id,
        Some(&node.id),
        &ws.cwd.to_string_lossy(),
        &slot.to_string_lossy(),
        None,
        None,
    )?;
    capture_snapshot(
        &store,
        &slot,
        &run.thread_id,
        Some(&run.id),
        "pre_dag_branch",
    )?;
    assert!(candidate(&store, home, &ws.cwd, &run, &node, true).is_err());
    capture_snapshot(
        &store,
        &slot,
        &run.thread_id,
        Some(&run.id),
        "pre_candidate",
    )?;
    let recovered = candidate(&store, home, &ws.cwd, &run, &node, true)?;
    assert_eq!(recovered.record.id, record.id);
    assert_eq!(recovered.node.worktree_path, Some(record.worktree_path));
    Ok(())
}

#[test]
fn linked_git_worktrees_require_the_original_repository_and_backlink() -> TestResult {
    let tmp = tempdir()?;
    let home = tmp.path();
    let root = home.join("repo");
    let make_link = |name: &str| -> TestResult<PathBuf> {
        let path = home.join("worktrees").join(name);
        let admin = root.join(".git/worktrees").join(name);
        fs::create_dir_all(&path)?;
        fs::create_dir_all(&admin)?;
        fs::write(path.join(".git"), format!("gitdir: {}\n", admin.display()))?;
        fs::write(
            admin.join("gitdir"),
            path.join(".git").to_string_lossy().as_bytes(),
        )?;
        fs::write(admin.join("commondir"), "../..\n")?;
        Ok(path)
    };
    let main = make_link("main")?;
    let child = make_link("child")?;
    assert!(retained_slot(home, &root, "main", &main, None)?.is_git_worktree);
    assert!(retained_slot(home, &main, "child", &child, None)?.is_git_worktree);
    let foreign = home.join("foreign");
    fs::create_dir_all(foreign.join(".git"))?;
    assert!(retained_slot(home, &foreign, "main", &main, None).is_err());
    fs::write(
        root.join(".git/worktrees/child/gitdir"),
        main.join(".git").to_string_lossy().as_bytes(),
    )?;
    assert!(retained_slot(home, &main, "child", &child, None).is_err());
    Ok(())
}

#[test]
fn lifted_compare_keeps_candidate_a_and_restores_new_challengers_from_source() -> TestResult {
    let tmp = tempdir()?;
    let home = tmp.path();
    let root = home.join("repo");
    let (store, source, _) = fixture(&root, RunShape::Single, IsolationMode::DirectSnapshot)?;
    prepare(&store, home, &root, &source, &[], false, None)?;
    let source = store.get_run(&source.id)?;
    fs::write(root.join("file.txt"), "candidate A only\n")?;
    let run = store.create_run(
        &source.thread_id,
        RunShape::Compare,
        IsolationMode::WorktreeCow,
        "lift",
        None,
        None,
    )?;
    store.update_run_base_snapshot(
        &run.id,
        source
            .base_snapshot_id
            .as_deref()
            .ok_or("missing Single base")?,
    )?;
    let run = store.get_run(&run.id)?;
    let make_node = |key: &str| {
        store.create_run_node(&run.id, key, NodeKind::Agent, key, None, None, &[], None)
    };
    let a = make_node("cand_1")?;
    let a = store.update_run_node(
        &a.id,
        NodeStatus::Succeeded,
        Some("saved A"),
        None,
        None,
        None,
        None,
    )?;
    let b = make_node("cand_2")?;
    let c = make_node("cand_3")?;
    let first = candidate(&store, home, &root, &run, &b, false)?;
    let slot = Path::new(&first.record.worktree_path);
    assert_eq!(
        slot,
        home.join("sandboxes").join(format!("{}_cand_2", run.id))
    );
    assert_eq!(fs::read_to_string(slot.join("file.txt"))?, "before\n");
    assert_ne!(first.record.base_snapshot_id, source.base_snapshot_id);
    assert_eq!(
        store
            .get_snapshot_manifest(
                first
                    .record
                    .base_snapshot_id
                    .as_deref()
                    .ok_or("missing challenger base")?
            )?
            .0
            .kind,
        "pre_challenger"
    );
    fs::write(slot.join("file.txt"), "unfinished B\n")?;
    store.reconcile_interrupted_worktree_leases()?;
    let nodes = store.list_run_nodes_for_run(&run.id)?;
    validate_resume(&store, home, &root, &run, &nodes)?;
    let ws = prepare(&store, home, &root, &run, &nodes, true, None)?;
    assert_eq!(ws.cwd, root);
    assert!(ws.before.is_none() && ws.lease.is_none());
    assert_eq!(
        super::super::resumed_output(&a, true)
            .transpose()?
            .as_deref(),
        Some("saved A")
    );
    assert!(recover_candidate_patch(&store, home, &ws.cwd, &run, &a)?.is_none());
    let resumed = candidate(&store, home, &ws.cwd, &run, &first.node, true)?;
    assert_eq!(resumed.record.id, first.record.id);
    assert!(
        diff_workspace_against_manifest(&store, slot, &resumed.before)?
            .diff_text
            .contains("+unfinished B")
    );
    let late = candidate(&store, home, &ws.cwd, &run, &c, true)?;
    assert_eq!(
        fs::read_to_string(Path::new(&late.record.worktree_path).join("file.txt"))?,
        "before\n"
    );
    assert_eq!(
        fs::read_to_string(root.join("file.txt"))?,
        "candidate A only\n"
    );
    assert!(!home.join("sandboxes").join(&run.id).exists());
    assert_eq!(
        store.get_run(&run.id)?.base_snapshot_id,
        source.base_snapshot_id
    );
    Ok(())
}
