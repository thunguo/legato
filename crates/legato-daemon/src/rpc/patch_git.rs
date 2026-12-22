use std::sync::Arc;

use legato_protocol::{
    ErrorCode, GitCommitParams, GitDiffParams, GitFetchForgeParams, GitGenerateCommitParams,
    GitPushParams, GitStageParams, GitStatusParams, GitTurnDiffParams, PatchApplyHunksParams,
    PatchApplyParams, PatchCommentParams, PatchDispatchFixParams, PatchGetDiffParams,
    PatchQuickReviewParams, PatchRevertParams, PatchVerifyParams, PatchWalkthroughParams, RpcError,
    WorktreeListLeasesParams, WorktreeSpotlightEnableParams, WorktreeSpotlightWorkspaceParams,
};
use serde_json::Value;

use super::{DaemonState, decode_params, decode_params_or_default, encode_result};

pub(super) async fn handle(
    state: &Arc<DaemonState>,
    method: &str,
    params: Value,
) -> Result<Value, RpcError> {
    match method {
        "patch.get_diff" => {
            let p: PatchGetDiffParams = decode_params(params)?;
            encode_result(state.patch_service.get_diff(&p.patch_id).await?)
        }
        "patch.apply_hunks" => {
            let p: PatchApplyHunksParams = decode_params(params)?;
            encode_result(state.patch_service.apply_hunks(p).await?)
        }
        "patch.verify" => {
            let p: PatchVerifyParams = decode_params(params)?;
            encode_result(state.patch_service.verify(p).await?)
        }
        "patch.merge_settings" => {
            encode_result(state.patch_service.merge_settings(decode_params(params)?).await?)
        }
        "patch.force_merge" => {
            encode_result(state.run_service.force_merge(decode_params(params)?).await?)
        }
        "patch.repair_merge" => encode_result(
            state.patch_service.repair_merge(&state.run_engine, decode_params(params)?).await?,
        ),
        "patch.apply" => {
            let p: PatchApplyParams = decode_params(params)?;
            encode_result(state.patch_service.apply(p).await?)
        }
        "patch.revert" => {
            let p: PatchRevertParams = decode_params(params)?;
            encode_result(state.patch_service.revert(p).await?)
        }
        "patch.comment" => {
            let p: PatchCommentParams = decode_params(params)?;
            encode_result(state.patch_service.add_comment(p).await?)
        }
        "patch.dispatch_fix" => {
            let p: PatchDispatchFixParams = decode_params(params)?;
            encode_result(
                state
                    .patch_service
                    .dispatch_fix(&state.run_engine, p)
                    .await?,
            )
        }
        "patch.walkthrough" => {
            let p: PatchWalkthroughParams = decode_params(params)?;
            encode_result(state.patch_service.walkthrough(&p.patch_id).await?)
        }
        "patch.quick_review" => {
            let p: PatchQuickReviewParams = decode_params(params)?;
            encode_result(state.patch_service.quick_review(p).await?)
        }
        "git.status" => {
            let p: GitStatusParams = decode_params(params)?;
            encode_result(state.workspace_service.git_status(p).await?)
        }
        "git.diff" => {
            let p: GitDiffParams = decode_params(params)?;
            encode_result(state.workspace_service.git_diff(p).await?)
        }
        "git.stage" => {
            let p: GitStageParams = decode_params(params)?;
            encode_result(state.workspace_service.git_stage(p).await?)
        }
        "git.generate_commit" => {
            let p: GitGenerateCommitParams = decode_params(params)?;
            encode_result(state.workspace_service.git_generate_commit(p).await?)
        }
        "git.commit" => {
            let p: GitCommitParams = decode_params(params)?;
            encode_result(state.workspace_service.git_commit(p).await?)
        }
        "git.push" => {
            let p: GitPushParams = decode_params(params)?;
            encode_result(state.workspace_service.git_push(p).await?)
        }
        "git.fetch_forge" => {
            let p: GitFetchForgeParams = decode_params(params)?;
            encode_result(state.workspace_service.git_fetch_forge(p).await?)
        }
        "git.turn_diff" => {
            let p: GitTurnDiffParams = decode_params(params)?;
            encode_result(state.workspace_service.git_turn_diff(p).await?)
        }
        "worktree.spotlight_status" => {
            let p: WorktreeSpotlightWorkspaceParams = decode_params(params)?;
            encode_result(state.workspace_service.spotlight_status(p).await?)
        }
        "worktree.spotlight_enable" => {
            let p: WorktreeSpotlightEnableParams = decode_params(params)?;
            encode_result(state.workspace_service.spotlight_enable(p).await?)
        }
        "worktree.spotlight_disable" => {
            let p: WorktreeSpotlightWorkspaceParams = decode_params(params)?;
            encode_result(state.workspace_service.spotlight_disable(p).await?)
        }
        "worktree.list_leases" => {
            let p: WorktreeListLeasesParams = decode_params_or_default(params)?;
            encode_result(state.workspace_service.list_worktree_leases(p).await?)
        }
        _ => Err(RpcError::new(
            ErrorCode::MethodNotFound,
            format!("unknown RPC method '{method}'"),
        )),
    }
}
