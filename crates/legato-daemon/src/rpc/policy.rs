use std::sync::Arc;

use legato_protocol::{
    ErrorCode, PolicyDeleteParams, PolicyDeleteResult, PolicyListParams, PolicyListResult,
    PolicyListSessionGrantsParams, PolicyRevokeParams, PolicyUpsertParams,
    PolicyWorkflowStrictParams, PolicyWorkflowStrictResult, RpcError,
};
use serde_json::Value;

use super::{DaemonState, decode_params, decode_params_or_default, encode_result};

pub(super) async fn handle(
    state: &Arc<DaemonState>,
    method: &str,
    params: Value,
) -> Result<Value, RpcError> {
    match method {
        "policy.list" => {
            let p: PolicyListParams = decode_params_or_default(params)?;
            let ws_for_strict = p.workspace_id.clone();
            let (rules, strict_workflow_safety) = state
                .store
                .run_read(move |s| {
                    let rules = s.list_policy_rules(
                        p.workspace_id.as_deref(),
                        p.thread_id.as_deref(),
                        p.origin,
                    )?;
                    let strict = match ws_for_strict.as_deref() {
                        Some(wid) => s.get_workspace_strict_workflow_safety(wid)?,
                        None => false,
                    };
                    Ok((rules, strict))
                })
                .await
                .map_err(RpcError::from)?;
            encode_result(PolicyListResult {
                rules,
                strict_workflow_safety,
            })
        }
        "policy.upsert" => {
            let p: PolicyUpsertParams = decode_params(params)?;
            if p.origin != legato_protocol::PolicyOrigin::UserConfigured {
                return Err(RpcError::new(
                    ErrorCode::InvalidParams,
                    "policy.upsert only accepts user-configured rules",
                ));
            }
            if p.name.trim().is_empty() {
                return Err(RpcError::new(
                    ErrorCode::InvalidParams,
                    "policy rule name must not be empty",
                ));
            }
            let rule = state
                .store
                .run_write(move |s| s.upsert_policy_rule(&p))
                .await
                .map_err(RpcError::from)?;
            encode_result(rule)
        }
        "policy.delete" => {
            let p: PolicyDeleteParams = decode_params(params)?;
            let deleted = state
                .store
                .run_write(move |s| s.delete_policy_rule(&p.rule_id))
                .await
                .map_err(RpcError::from)?;
            encode_result(PolicyDeleteResult { deleted })
        }
        "policy.list_session_grants" => {
            let p: PolicyListSessionGrantsParams = decode_params(params)?;
            let rules = state
                .store
                .run_read(move |s| s.list_session_grants(&p.thread_id))
                .await
                .map_err(RpcError::from)?;
            encode_result(PolicyListResult {
                rules,
                strict_workflow_safety: false,
            })
        }
        "policy.revoke" => {
            let p: PolicyRevokeParams = decode_params(params)?;
            let deleted = state
                .store
                .run_write(move |s| s.revoke_session_grant(&p.rule_id))
                .await
                .map_err(RpcError::from)?;
            encode_result(PolicyDeleteResult { deleted })
        }
        "policy.set_workflow_strict" => {
            let p: PolicyWorkflowStrictParams = decode_params(params)?;
            let wid = p.workspace_id.clone();
            let strict = p.strict_workflow_safety;
            let saved = state
                .store
                .run_write(move |s| s.set_workspace_strict_workflow_safety(&wid, strict))
                .await
                .map_err(RpcError::from)?;
            encode_result(PolicyWorkflowStrictResult {
                workspace_id: p.workspace_id,
                strict_workflow_safety: saved,
            })
        }
        _ => Err(RpcError::new(
            ErrorCode::MethodNotFound,
            format!("unknown RPC method '{method}'"),
        )),
    }
}
