use std::path::PathBuf;
use std::sync::Arc;

use legato_db::Store;
use legato_protocol::{
    EntityReference, ErrorCode, IsolationMode, Patch, PatchApplyHunksParams, PatchApplyParams,
    PatchCommentParams, PatchDispatchFixParams, PatchGetDiffResult, PatchRevertParams,
    PatchVerifyParams, PushEvent, ReferenceKind, ReviewComment, RpcError, RunShape, RunStartParams,
    RunStartResult,
};

use crate::execution::diff_hunks::parse_unified_diff;
use crate::execution::engine::RunEngine;
use crate::execution::isolation::{
    apply_patch_hunks_to_workspace, apply_patch_to_workspace, revert_patch_in_workspace,
    verify_patch_command,
};
use crate::infra::EventPublisher;

/// Single source of truth for patch diffs, selective hunk apply, verification, revert, and review.
/// Shared by both JSON-RPC (`rpc/patch_git.rs`) and built-in MCP (`legato_get_patch_diff`).
#[derive(Debug, Clone)]
pub struct PatchService {
    store: Store,
    publisher: EventPublisher,
}

impl PatchService {
    #[must_use]
    pub fn new(store: Store, publisher: EventPublisher) -> Self {
        Self { store, publisher }
    }

    async fn patch_and_workspace_root(&self, patch_id: &str) -> Result<(Patch, PathBuf), RpcError> {
        let pid = patch_id.to_owned();
        self.store
            .run_read(move |s| {
                let patch = s.get_patch(&pid)?;
                let thread = s.get_thread(&patch.thread_id)?;
                let ws = s.get_workspace(&thread.workspace_id)?;
                Ok((patch, PathBuf::from(ws.root_path)))
            })
            .await
            .map_err(RpcError::from)
    }

    pub async fn get_diff(&self, patch_id: &str) -> Result<PatchGetDiffResult, RpcError> {
        let pid = patch_id.to_owned();
        self.store
            .run_read(move |s| {
                let patch = s.get_patch(&pid)?;
                let bytes = s.get_blob(&patch.diff_blob_hash)?;
                let diff_text = String::from_utf8_lossy(&bytes).into_owned();
                let files = parse_unified_diff(&diff_text);
                let comments = s.list_review_comments(&pid)?;
                Ok(PatchGetDiffResult {
                    patch,
                    diff_text,
                    files,
                    comments,
                })
            })
            .await
            .map_err(RpcError::from)
    }

    pub async fn apply_hunks(&self, params: PatchApplyHunksParams) -> Result<Patch, RpcError> {
        let (_patch, ws_root) = self.patch_and_workspace_root(&params.patch_id).await?;
        let store = self.store.clone();
        let patch_id = params.patch_id;
        let hunk_ids = params.hunk_ids;
        let applied = tokio::task::spawn_blocking(move || {
            apply_patch_hunks_to_workspace(&store, &patch_id, &hunk_ids, &ws_root)
        })
        .await
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
        self.publisher
            .emit(PushEvent::PatchUpdated(applied.clone()));
        Ok(applied)
    }

    pub async fn verify(&self, params: PatchVerifyParams) -> Result<Patch, RpcError> {
        let (_patch, ws_root) = self.patch_and_workspace_root(&params.patch_id).await?;
        let store = self.store.clone();
        let patch_id = params.patch_id;
        let cmd = params.command;
        let verified = tokio::task::spawn_blocking(move || {
            verify_patch_command(&store, &patch_id, &ws_root, &cmd)
        })
        .await
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
        self.publisher
            .emit(PushEvent::PatchUpdated(verified.clone()));
        Ok(verified)
    }

    pub async fn apply(&self, params: PatchApplyParams) -> Result<Patch, RpcError> {
        let (_patch, ws_root) = self.patch_and_workspace_root(&params.patch_id).await?;
        let store = self.store.clone();
        let patch_id = params.patch_id;
        let applied = tokio::task::spawn_blocking(move || {
            apply_patch_to_workspace(&store, &patch_id, &ws_root)
        })
        .await
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
        self.publisher
            .emit(PushEvent::PatchUpdated(applied.clone()));
        Ok(applied)
    }

    pub async fn revert(&self, params: PatchRevertParams) -> Result<Patch, RpcError> {
        let (_patch, ws_root) = self.patch_and_workspace_root(&params.patch_id).await?;
        let store = self.store.clone();
        let patch_id = params.patch_id;
        let reverted = tokio::task::spawn_blocking(move || {
            revert_patch_in_workspace(&store, &patch_id, &ws_root)
        })
        .await
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
        self.publisher
            .emit(PushEvent::PatchUpdated(reverted.clone()));
        Ok(reverted)
    }

    pub async fn add_comment(&self, params: PatchCommentParams) -> Result<ReviewComment, RpcError> {
        self.store
            .run_write(move |s| {
                let author = params.author.as_deref().unwrap_or("user");
                s.add_review_comment(
                    &params.patch_id,
                    &params.file_path,
                    params.line_number,
                    author,
                    &params.body,
                )
            })
            .await
            .map_err(RpcError::from)
    }

    pub async fn dispatch_fix(
        &self,
        run_engine: &Arc<RunEngine>,
        params: PatchDispatchFixParams,
    ) -> Result<RunStartResult, RpcError> {
        let pid = params.patch_id.clone();
        let (patch, comments) = self
            .store
            .run_read(move |s| {
                let patch = s.get_patch(&pid)?;
                let comments = s.list_review_comments(&pid)?;
                Ok((patch, comments))
            })
            .await
            .map_err(RpcError::from)?;
        let focused_comment = params
            .comment_id
            .as_deref()
            .and_then(|cid| comments.iter().find(|c| c.id == cid))
            .map(|c| {
                format!(
                    "Focused review comment at `{}:{}`: {}",
                    c.file_path, c.line_number, c.body
                )
            })
            .unwrap_or_default();
        let prompt = if focused_comment.is_empty() {
            format!(
                "Review and fix patch `{}` ({}): {}",
                patch.title, patch.id, params.instruction
            )
        } else {
            format!(
                "Review and fix patch `{}` ({}):\n{}\n\nInstruction: {}",
                patch.title, patch.id, focused_comment, params.instruction
            )
        };
        run_engine
            .start_run(RunStartParams {
                title_input: None,
                thread_id: patch.thread_id.clone(),
                prompt,
                shape: RunShape::Single,
                agents: vec![params.agent],
                isolation_mode: IsolationMode::DirectSnapshot,
                workflow_yaml: None,
                workflow_def_id: None,
                permission_mode: None,
                references: vec![EntityReference {
                    kind: ReferenceKind::Patch,
                    id: patch.id,
                    label: patch.title,
                }],
                excluded_memory_ids: Vec::new(),
                sandbox_auto_allow: None,
                auto_verify: None,
                verify_command: None,
            })
            .await
    }
}
