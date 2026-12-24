use std::sync::Arc;

use legato_protocol::{
    ErrorCode, ProjectCreateParams, RpcError, SnapshotListParams, SnapshotRestoreParams,
    TerminalListParams, TerminalRunParams, TerminalTroubleshootParams, ThreadContextReceiptParams,
    ThreadCreateParams, ThreadGetParams, ThreadGoalGetParams, ThreadGoalSetParams,
    ThreadGoalStopParams, ThreadLedgerGetParams, ThreadListParams, ThreadQueueDeleteParams,
    ThreadQueueMessageParams, ThreadQueueReorderParams, ThreadQueueUpdateParams,
    ThreadRenameParams, ThreadRollbackParams, ThreadSearchParams, ThreadSummarizeContinueParams,
    WorkspaceCreateParams, WorkspaceGetHarnessPermissionsParams, WorkspaceListFilesParams,
    WorkspaceOpenExternalParams, WorkspacePackParams, WorkspaceReadFileParams,
    WorkspaceSetHarnessPermissionParams, WorkspaceWriteFileParams,
};
use serde_json::Value;

use super::{DaemonState, decode_params, decode_params_or_default, encode_result};

pub(super) async fn handle(
    state: &Arc<DaemonState>,
    watch: &crate::app::transport::PreviewWatch,
    method: &str,
    params: Value,
) -> Result<Value, RpcError> {
    match method {
        "workspace.list" => encode_result(state.workspace_service.list().await?),
        "workspace.create" => {
            let p: WorkspaceCreateParams = decode_params(params)?;
            encode_result(state.workspace_service.create(p).await?)
        }
        "workspace.list_files" => {
            let p: WorkspaceListFilesParams = decode_params(params)?;
            encode_result(state.workspace_service.list_files(p).await?)
        }
        "workspace.read_file" => {
            let p: WorkspaceReadFileParams = decode_params(params)?;
            encode_result(state.workspace_service.read_file(p).await?)
        }
        "workspace.write_file" => {
            let p: WorkspaceWriteFileParams = decode_params(params)?;
            encode_result(state.workspace_service.write_file(p).await?)
        }
        "workspace.open_external" => {
            let p: WorkspaceOpenExternalParams = decode_params(params)?;
            encode_result(state.workspace_service.open_external(p).await?)
        }
        "workspace.pack" => {
            let p: WorkspacePackParams = decode_params(params)?;
            encode_result(state.workspace_service.pack(p).await?)
        }
        "workspace.get_harness_permissions" => {
            let p: WorkspaceGetHarnessPermissionsParams = decode_params(params)?;
            encode_result(state.workspace_service.get_harness_permissions(p).await?)
        }
        "workspace.set_harness_permission" => {
            let p: WorkspaceSetHarnessPermissionParams = decode_params(params)?;
            encode_result(state.workspace_service.set_harness_permission(p).await?)
        }
        "project.create" => {
            let p: ProjectCreateParams = decode_params(params)?;
            encode_result(state.workspace_service.create_project(p).await?)
        }
        "thread.preview.watch" => {
            let p: legato_protocol::ThreadPreviewWatchParams = decode_params(params)?;
            watch.set(p.enabled);
            encode_result(p)
        }
        "thread.preview.list" => {
            let p: legato_protocol::ThreadPreviewListParams = decode_params(params)?;
            let previews = state
                .thread_service
                .list_previews(Some(p.thread_ids))
                .await?;
            encode_result(legato_protocol::ThreadPreviewListResult { previews })
        }
        "thread.list" => {
            let p: ThreadListParams = decode_params_or_default(params)?;
            encode_result(state.thread_service.list(p).await?)
        }
        "thread.create" => {
            let p: ThreadCreateParams = decode_params(params)?;
            encode_result(state.thread_service.create(p).await?)
        }
        "thread.rename" => {
            let p: ThreadRenameParams = decode_params(params)?;
            encode_result(state.thread_service.rename(p).await?)
        }
        "thread.get" => {
            let p: ThreadGetParams = decode_params(params)?;
            encode_result(state.thread_service.get_snapshot(&p.thread_id).await?)
        }
        "thread.search" => {
            let p: ThreadSearchParams = decode_params(params)?;
            encode_result(
                state
                    .thread_service
                    .search(&p.query, p.limit.unwrap_or(20))
                    .await?,
            )
        }
        "thread.ledger_get" => {
            let p: ThreadLedgerGetParams = decode_params(params)?;
            encode_result(state.thread_service.ledger_get(p).await?)
        }
        "thread.queue_message" => {
            let p: ThreadQueueMessageParams = decode_params(params)?;
            encode_result(state.thread_service.queue_message(p).await?)
        }
        "thread.queue_update" => {
            let p: ThreadQueueUpdateParams = decode_params(params)?;
            let promote = p.promote_to_steer;
            let updated = state.thread_service.queue_update(p).await?;
            if promote
                && let Ok(snap) = state.thread_service.get_snapshot(&updated.thread_id).await
                && let Some(active_run_id) = snap.thread.active_run_id
            {
                let _ = state
                    .run_service
                    .steer(legato_protocol::RunSteerParams {
                        run_id: active_run_id,
                        text: updated.prompt.clone(),
                    })
                    .await;
            }
            encode_result(updated)
        }
        "thread.queue_delete" => {
            let p: ThreadQueueDeleteParams = decode_params(params)?;
            encode_result(state.thread_service.queue_delete(p).await?)
        }
        "thread.queue_reorder" => {
            let p: ThreadQueueReorderParams = decode_params(params)?;
            encode_result(state.thread_service.queue_reorder(p).await?)
        }
        "thread.context_receipt" => {
            let p: ThreadContextReceiptParams = decode_params(params)?;
            encode_result(state.thread_service.context_receipt(p).await?)
        }
        "thread.summarize_continue" => {
            let p: ThreadSummarizeContinueParams = decode_params(params)?;
            encode_result(state.thread_service.summarize_continue(p).await?)
        }
        "thread.goal_set" => {
            let p: ThreadGoalSetParams = decode_params(params)?;
            encode_result(state.thread_service.goal_set(p).await?)
        }
        "thread.goal_get" => {
            let p: ThreadGoalGetParams = decode_params(params)?;
            encode_result(state.thread_service.goal_get(p).await?)
        }
        "thread.goal_stop" => {
            let p: ThreadGoalStopParams = decode_params(params)?;
            encode_result(state.thread_service.goal_stop(p).await?)
        }
        "thread.rollback_preview" => {
            let p: ThreadRollbackParams = decode_params(params)?;
            encode_result(state.thread_service.rollback_preview(p).await?)
        }
        "thread.rollback" => {
            let p: ThreadRollbackParams = decode_params(params)?;
            encode_result(state.thread_service.rollback(p).await?)
        }
        "snapshot.list" => {
            let p: SnapshotListParams = decode_params(params)?;
            encode_result(state.workspace_service.list_snapshots(&p.thread_id).await?)
        }
        "snapshot.restore" => {
            let p: SnapshotRestoreParams = decode_params(params)?;
            encode_result(
                state
                    .workspace_service
                    .restore_snapshot(p.snapshot_id)
                    .await?,
            )
        }
        "terminal.run" => {
            let p: TerminalRunParams = decode_params(params)?;
            encode_result(state.workspace_service.terminal_run(p).await?)
        }
        "terminal.list" => {
            let p: TerminalListParams = decode_params(params)?;
            encode_result(state.workspace_service.terminal_list(&p.workspace_id).await)
        }
        "terminal.troubleshoot" => {
            let p: TerminalTroubleshootParams = decode_params(params)?;
            encode_result(state.workspace_service.terminal_troubleshoot(p).await?)
        }
        _ => Err(RpcError::new(
            ErrorCode::MethodNotFound,
            format!("unknown RPC method '{method}'"),
        )),
    }
}
