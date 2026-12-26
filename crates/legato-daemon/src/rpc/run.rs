use std::sync::Arc;

use legato_protocol::{
    DiscussionAddParticipantParams, DiscussionConvergeParams, DiscussionDecideTradeoffParams,
    DiscussionGetParams, DiscussionInterjectParams, ErrorCode, RpcError, RunCancelParams,
    RunCompareJudgeParams, RunCrossDiscussParams, RunDagBorrowParams, RunDagResumeAfterChatParams,
    RunDagReworkParams, RunDiscardCompareParams, RunEscalateCompareParams, RunFuseParams,
    RunHandoffContinueParams, RunInviteAgentParams, RunPlanCommentAddParams,
    RunPlanCommentsListParams, RunReverifyCompareParams, RunStartParams, RunSteerParams,
    RunSubrunCancelParams, RunSubrunSteerParams, RunSubrunsParams, RunWaitParams,
    WorkflowDeleteParams, WorkflowPlanParams, WorkflowRenderYamlParams, WorkflowResumeParams,
    WorkflowRpiTemplateParams, WorkflowSaveParams, WorkflowSaveRepoParams, WorkflowTemplatesParams,
    WorkflowValidateParams,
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
        "run.board.enable" => encode_result(watch.boards.enable(decode_params(params)?).await?),
        "run.board.watch" => encode_result(watch.boards.watch(decode_params(params)?).await?),
        "run.start" => {
            let p: RunStartParams = decode_params(params)?;
            encode_result(state.run_service.start(p).await?)
        }
        "run.resume" => {
            let p: legato_protocol::RunResumeParams = decode_params(params)?;
            encode_result(state.run_service.resume(p.run_id).await?)
        }
        "run.cancel" => {
            let p: RunCancelParams = decode_params(params)?;
            encode_result(state.run_service.cancel(p.run_id).await?)
        }
        "run.steer" => {
            let p: RunSteerParams = decode_params(params)?;
            encode_result(state.run_service.steer(p).await?)
        }
        "run.handoff_continue" => {
            let p: RunHandoffContinueParams = decode_params(params)?;
            encode_result(state.run_service.handoff_continue(p).await?)
        }
        "run.cross_discuss" => {
            let p: RunCrossDiscussParams = decode_params(params)?;
            encode_result(state.run_service.cross_discuss(p).await?)
        }
        "run.invite_agent" => {
            let p: RunInviteAgentParams = decode_params(params)?;
            encode_result(state.run_service.invite_agent(p).await?)
        }
        "run.fuse" => {
            let p: RunFuseParams = decode_params(params)?;
            encode_result(state.run_service.fuse(p).await?)
        }
        "run.discard_compare" => {
            let p: RunDiscardCompareParams = decode_params(params)?;
            encode_result(state.run_service.discard_compare(p).await?)
        }
        "run.escalate_compare" => {
            let p: RunEscalateCompareParams = decode_params(params)?;
            encode_result(state.run_service.escalate_compare(p).await?)
        }
        "run.reverify_compare" => {
            let p: RunReverifyCompareParams = decode_params(params)?;
            encode_result(state.run_service.reverify_compare(p).await?)
        }
        "run.compare_judge" => {
            let p: RunCompareJudgeParams = decode_params(params)?;
            encode_result(state.run_service.compare_judge(p).await?)
        }
        "run.subruns" => {
            let p: RunSubrunsParams = decode_params(params)?;
            encode_result(state.run_service.subruns(p).await?)
        }
        "run.subrun_steer" => {
            let p: RunSubrunSteerParams = decode_params(params)?;
            encode_result(state.run_service.subrun_steer(p).await?)
        }
        "run.subrun_cancel" => {
            let p: RunSubrunCancelParams = decode_params(params)?;
            encode_result(state.run_service.subrun_cancel(p).await?)
        }
        "run.dag_rework" => {
            let p: RunDagReworkParams = decode_params(params)?;
            encode_result(state.run_service.dag_rework(p).await?)
        }
        "run.dag_borrow" => {
            let p: RunDagBorrowParams = decode_params(params)?;
            encode_result(state.run_service.dag_borrow(p).await?)
        }
        "run.dag_resume_after_chat" => {
            let p: RunDagResumeAfterChatParams = decode_params(params)?;
            encode_result(state.run_service.dag_resume_after_chat(p).await?)
        }
        "run.plan_comment_add" => {
            let p: RunPlanCommentAddParams = decode_params(params)?;
            encode_result(state.run_service.plan_comment_add(p).await?)
        }
        "run.plan_comments_list" => {
            let p: RunPlanCommentsListParams = decode_params(params)?;
            encode_result(state.run_service.plan_comments_list(p).await?)
        }
        "run.wait" => {
            let p: RunWaitParams = decode_params(params)?;
            encode_result(state.run_service.run_wait(p).await?)
        }
        "workflow.validate" => {
            let p: WorkflowValidateParams = decode_params(params)?;
            encode_result(state.run_service.workflow_validate(p))
        }
        "workflow.save" => {
            let p: WorkflowSaveParams = decode_params(params)?;
            encode_result(state.run_service.workflow_save(p).await?)
        }
        "workflow.render_yaml" => {
            let p: WorkflowRenderYamlParams = decode_params(params)?;
            encode_result(state.run_service.workflow_render_yaml(p)?)
        }
        "workflow.templates" => {
            let p: WorkflowTemplatesParams = decode_params_or_default(params)?;
            encode_result(state.run_service.workflow_templates(p).await?)
        }
        "workflow.save_repo" => {
            let p: WorkflowSaveRepoParams = decode_params(params)?;
            encode_result(state.run_service.workflow_save_repo(p).await?)
        }
        "workflow.list" => encode_result(state.run_service.workflow_list().await?),
        "workflow.plan_from_prompt" => {
            let p: WorkflowPlanParams = decode_params(params)?;
            encode_result(state.run_service.workflow_plan_from_prompt(p).await?)
        }
        "workflow.delete" => {
            let p: WorkflowDeleteParams = decode_params(params)?;
            encode_result(state.run_service.workflow_delete(p).await?)
        }
        "workflow.resume_from_node" => {
            let p: WorkflowResumeParams = decode_params(params)?;
            encode_result(state.run_service.workflow_resume_from_node(p).await?)
        }
        "workflow.rpi_template" => {
            let p: WorkflowRpiTemplateParams = decode_params(params)?;
            encode_result(state.run_service.workflow_rpi_template(p)?)
        }
        "discussion.get" => {
            let p: DiscussionGetParams = decode_params(params)?;
            encode_result(state.run_service.discussion_get(&p.room_id).await?)
        }
        "discussion.interject" => {
            let p: DiscussionInterjectParams = decode_params(params)?;
            encode_result(state.run_service.discussion_interject(p).await?)
        }
        "discussion.converge" => {
            let p: DiscussionConvergeParams = decode_params(params)?;
            encode_result(state.run_service.discussion_converge(p).await?)
        }
        "discussion.decide_tradeoff" => {
            let p: DiscussionDecideTradeoffParams = decode_params(params)?;
            encode_result(state.run_service.discussion_decide_tradeoff(p).await?)
        }
        "discussion.add_participant" => {
            let p: DiscussionAddParticipantParams = decode_params(params)?;
            encode_result(state.run_service.discussion_add_participant(p).await?)
        }
        _ => Err(RpcError::new(
            ErrorCode::MethodNotFound,
            format!("unknown RPC method '{method}'"),
        )),
    }
}
