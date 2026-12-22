//! A restart first fences old writers, then checkpoints their retained worktrees.
//! Retrying either step after a second crash must not overwrite the initial diff.
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use legato_db::{NewAttentionItem, Store};
use legato_protocol::{
    AttentionKind, AttentionSummaryState, ErrorCode, IsolationMode, NodeResumeCheckpoint,
    NodeStatus, PermissionMode, PushEvent, RpcError, Run, RunResumeCheckpoint, RunShape,
    RunStartParams, RunStartResult, RunStatus,
};

use super::RunEngine;
use crate::execution::isolation::{SnapshotManifest, diff_workspace_against_manifest};
use crate::infra::AttentionBus;

fn managed_slot(home: &Path, path: &Path) -> bool {
    ["worktrees", "sandboxes"].into_iter().any(|folder| {
        let root = home.join(folder);
        path.parent() == Some(root.as_path())
            && path.file_name().is_some()
            && !root.is_symlink()
            && !path.is_symlink()
    })
}

fn capture_checkpoint(
    store: &Store,
    home: &Path,
    run: &Run,
    root: &Path,
) -> Result<RunResumeCheckpoint, RpcError> {
    let mut manifests = HashMap::new();
    let mut main = None;
    for (id, json) in store.execution_manifests(&run.id)? {
        if let Ok(manifest) = serde_json::from_str::<SnapshotManifest>(&json) {
            let path = PathBuf::from(&manifest.root_path);
            if run.base_snapshot_id.as_ref() == Some(&id) {
                main = Some(path.clone());
            }
            manifests.insert(path, manifest);
        }
    }
    let nodes = store.list_run_nodes_for_run(&run.id)?;
    if main.is_none() && run.isolation_mode == IsolationMode::WorktreeCow {
        main = ["worktrees", "sandboxes"]
            .into_iter()
            .map(|dir| home.join(dir).join(&run.id))
            .find(|p| managed_slot(home, p) && p.is_dir());
    }
    if main.is_none() && run.shape != RunShape::Compare {
        main = nodes
            .iter()
            .find_map(|node| node.worktree_path.as_ref().map(PathBuf::from));
    }
    let mut hashes = HashMap::new();
    for (path, manifest) in manifests {
        if path.is_dir()
            && (managed_slot(home, &path) || path == root)
            && let Ok(diff) = diff_workspace_against_manifest(store, &path, &manifest)
            && !diff.files_changed.is_empty()
        {
            hashes.insert(path, store.put_blob(diff.diff_text.as_bytes())?);
        }
    }
    let mut branches = Vec::new();
    for node in nodes
        .iter()
        .filter(|node| node.status == NodeStatus::Interrupted)
    {
        let path = node
            .worktree_path
            .as_ref()
            .map(PathBuf::from)
            .or_else(|| main.clone());
        branches.push(NodeResumeCheckpoint {
            node_key: node.node_key.clone(),
            worktree_path: path
                .as_deref()
                .filter(|p| *p != root)
                .map(|p| p.display().to_string()),
            partial_diff_blob_hash: path.as_ref().and_then(|p| hashes.get(p)).cloned(),
            native_session_id: store.run_node_native_session(&node.id)?,
        });
    }
    Ok(RunResumeCheckpoint {
        run_id: run.id.clone(),
        run_epoch: run.run_epoch,
        worktree_path: main
            .as_deref()
            .filter(|p| *p != root)
            .map(|p| p.display().to_string()),
        partial_diff_blob_hash: main.as_ref().and_then(|p| hashes.get(p)).cloned(),
        native_session_id: branches.iter().find_map(|n| n.native_session_id.clone()),
        interrupted_node_keys: branches.iter().map(|n| n.node_key.clone()).collect(),
        nodes: branches,
    })
}

pub(crate) fn capture_interrupted_runs(
    store: &Store,
    home: &Path,
    attention: &AttentionBus,
) -> Result<HashSet<PathBuf>, RpcError> {
    let mut retained: HashSet<_> = store
        .retained_execution_paths()?
        .into_iter()
        .map(PathBuf::from)
        .collect();
    for id in store.interrupted_run_ids()? {
        let run = store.get_run(&id)?;
        let thread = store.get_thread(&run.thread_id)?;
        let workspace = store.get_workspace(&thread.workspace_id)?;
        let checkpoint = if let Some(saved) = store.resume_checkpoint(&id)? {
            saved
        } else {
            let captured = capture_checkpoint(store, home, &run, Path::new(&workspace.root_path))?;
            if !store.save_resume_checkpoint(&captured)? {
                continue;
            }
            captured
        };
        retained.extend(checkpoint.worktree_path.iter().map(PathBuf::from));
        retained.extend(
            checkpoint
                .nodes
                .iter()
                .filter_map(|n| n.worktree_path.as_ref().map(PathBuf::from)),
        );
        if run.shape == RunShape::Discuss
            || (run.shape == RunShape::Single
                && checkpoint
                    .interrupted_node_keys
                    .iter()
                    .any(|k| k == "fusion_chef"))
            || store.interruption_notice_id(&id, run.run_epoch)?.is_some()
        {
            continue;
        }
        let evidence_json = serde_json::json!({
            "run_epoch": run.run_epoch,
            "interrupted_node_keys": checkpoint.interrupted_node_keys,
        })
        .to_string();
        attention.raise(NewAttentionItem {
            kind: AttentionKind::RunInterrupted,
            workspace_id: workspace.id,
            workspace_name: workspace.name,
            thread_id: thread.id,
            thread_title: thread.title,
            run_id: Some(id.clone()),
            node_id: None,
            agent_id: run.primary_agent_id,
            slot_key: None,
            slot_label: None,
            group_key: Some(id),
            title: "运行已中断".into(),
            question: run.prompt.clone(),
            consequence: String::new(),
            evidence_json,
            options: Vec::new(),
            original_input: run.prompt,
            summary: None,
            summary_state: AttentionSummaryState::None,
            resolver_ref: Some(run.run_epoch.to_string()),
        })?;
    }
    Ok(retained)
}

impl RunEngine {
    pub async fn resume_interrupted(
        self: &Arc<Self>,
        id: String,
    ) -> Result<RunStartResult, RpcError> {
        let _admission = self.admission().await?;
        let home = self.home_dir.clone();
        let (run, nodes, workspace, mut params, notice) = self
            .store
            .run_read(move |s| {
                let conflict = |detail: &str| legato_db::DbError::Conflict(detail.into());
                let run = s.get_run(&id)?;
                if run.status != RunStatus::Interrupted || run.shape == RunShape::Discuss {
                    return Err(conflict("run is not resumable"));
                }
                let saved = s
                    .resume_checkpoint(&id)?
                    .filter(|c| c.run_epoch == run.run_epoch && c.run_id == id)
                    .ok_or_else(|| conflict("missing or obsolete checkpoint"))?;
                let nodes = s.list_run_nodes_for_run(&id)?;
                let thread = s.get_thread(&run.thread_id)?;
                let workspace = s.get_workspace(&thread.workspace_id)?;
                // Fusion is a separate run.fuse operation with its own verification inputs.
                // Its synthetic Single row must never launch the prompt as a plain chat turn.
                if run.shape == RunShape::Single
                    && nodes.iter().any(|n| n.node_key == "fusion_chef")
                {
                    return Err(conflict("retry fusion from the original comparison"));
                }
                if nodes.is_empty() || thread.active_run_id.is_some() {
                    return Err(conflict("thread busy or no saved attempts"));
                }
                let root = Path::new(&workspace.root_path);
                if !root.is_dir() {
                    return Err(conflict("workspace directory missing"));
                }
                // A missing isolated directory must never fall back to the user's working copy.
                let paths = saved.nodes.iter().filter_map(|n| n.worktree_path.as_ref());
                for path in saved.worktree_path.iter().chain(paths) {
                    let path = Path::new(path);
                    if !managed_slot(&home, path) || !path.is_dir() {
                        return Err(conflict("missing or unmanaged execution directory"));
                    }
                }
                super::dispatch::workspace::validate_resume(s, &home, root, &run, &nodes)
                    .map_err(|e| conflict(&e.detail))?;
                let params = s.run_context(&id)?.unwrap_or_else(|| RunStartParams {
                    thread_id: run.thread_id.clone(),
                    isolation_mode: run.isolation_mode,
                    shape: run.shape,
                    permission_mode: Some(PermissionMode::Ask),
                    ..Default::default()
                });
                if params.thread_id != run.thread_id
                    || params.shape != run.shape
                    || params.isolation_mode != run.isolation_mode
                {
                    return Err(conflict("saved start options do not match this run"));
                }
                let notice = s.interruption_notice_id(&id, run.run_epoch)?;
                Ok((run, nodes, workspace, params, notice))
            })
            .await?;
        params.prompt.clone_from(&run.prompt);
        let dag_def = if run.shape == RunShape::Dag {
            let id = run.id.clone();
            let frozen = self
                .store
                .run_read(move |s| s.get_workflow_frozen_def(&id))
                .await?
                .ok_or_else(|| {
                    RpcError::new(ErrorCode::WorkflowInvalid, "missing frozen workflow")
                })?;
            if frozen.borrowed_for_chat {
                return Err(RpcError::new(
                    ErrorCode::Conflict,
                    "return the borrowed workflow from chat before resuming",
                ));
            }
            let def = self
                .validated_resume_def(&run, &workspace, &nodes, None)
                .await?;
            if def.compute_fingerprint() != frozen.frozen_fingerprint {
                return Err(RpcError::new(
                    ErrorCode::WorkflowInvalid,
                    "frozen workflow changed",
                ));
            }
            Some(def)
        } else {
            None
        };
        let fingerprint = dag_def
            .as_ref()
            .and_then(|def| def.frozen_fingerprint.clone());
        let (result, owner, notice) = self
            .store
            .run_write(move |s| {
                s.claim_interrupted_run(&run.id, run.run_epoch, fingerprint.as_deref())?;
                let owner = s.get_thread(&run.thread_id)?;
                let nodes = s.list_run_nodes_for_run(&run.id)?;
                let run = s.get_run(&run.id)?;
                Ok((
                    RunStartResult { run, nodes },
                    owner,
                    notice.and_then(|id| s.get_attention_item(&id).ok()),
                ))
            })
            .await?;
        if let Some(item) = notice {
            self.emit(PushEvent::AttentionChanged(item));
        }
        self.launch_execution(&result, owner, workspace, params, dag_def, None, true)
            .await;
        Ok(result)
    }
}
