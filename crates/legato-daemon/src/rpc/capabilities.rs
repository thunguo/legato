use std::sync::Arc;

use legato_protocol::{
    CapabilityImportParams, CapabilityKind, CapabilityScanParams, CapabilityScopeSetParams,
    CapabilityScopeSetResult, ErrorCode, McpApproveQuarantineParams, McpAuditListParams,
    McpBridgeRpcParams, McpBridgeRpcResult, McpConfirmStdioParams, McpDeleteParams,
    McpDiscoveryConfigSetParams, McpImportJsonParams, McpListParams, McpOAuthRevokeParams,
    McpOAuthStartParams, McpParseJsonParams, McpScanNativeParams, McpSetScopeParams,
    McpSetStrictModeParams, McpSetToolPolicyParams, McpSurfacePolicySetParams, McpTestParams,
    McpToolsParams, McpUpsertParams, RpcError, SkillDeleteParams, SkillHistoryParams,
    SkillInstallParams, SkillListParams, SkillPreviewParams, SkillReadParams, SkillRollbackParams,
    SkillSaveParams, SkillSetScopeParams, SkillUpdateParams,
};
use serde_json::Value;

use super::{DaemonState, decode_params, decode_params_or_default, encode_result};

pub(super) async fn handle(
    state: &Arc<DaemonState>,
    method: &str,
    params: Value,
) -> Result<Value, RpcError> {
    match method {
        "mcp.list" => {
            let p: McpListParams = decode_params_or_default(params)?;
            encode_result(state.mcp_hub.list(p).await)
        }
        "mcp.upsert" => {
            let p: McpUpsertParams = decode_params(params)?;
            encode_result(state.mcp_hub.upsert(p).await?)
        }
        "mcp.confirm_stdio" => {
            let p: McpConfirmStdioParams = decode_params(params)?;
            encode_result(state.mcp_hub.confirm_stdio(p).await?)
        }
        "mcp.parse_json" => {
            let p: McpParseJsonParams = decode_params(params)?;
            encode_result(state.mcp_hub.parse_json(p)?)
        }
        "mcp.import_json" => {
            let p: McpImportJsonParams = decode_params(params)?;
            encode_result(state.mcp_hub.import_json(p).await?)
        }
        "mcp.delete" => {
            let p: McpDeleteParams = decode_params(params)?;
            encode_result(state.mcp_hub.delete_server(p).await?)
        }
        "mcp.test" => {
            let p: McpTestParams = decode_params(params)?;
            encode_result(state.mcp_hub.test_server(p).await?)
        }
        "mcp.tools" => {
            let p: McpToolsParams = if params.is_null() {
                McpToolsParams {
                    server_id: None,
                    workspace_id: None,
                }
            } else {
                decode_params(params)?
            };
            encode_result(state.mcp_hub.list_tools(p).await)
        }
        "mcp.set_tool_policy" => {
            let p: McpSetToolPolicyParams = decode_params(params)?;
            encode_result(state.mcp_hub.set_tool_policy(p).await?)
        }
        "mcp.set_scope" => {
            let p: McpSetScopeParams = decode_params(params)?;
            encode_result(state.mcp_hub.set_scope(p).await?)
        }
        "mcp.set_strict_mode" => {
            let p: McpSetStrictModeParams = decode_params(params)?;
            encode_result(state.mcp_hub.set_strict_mode(p).await?)
        }
        "mcp.oauth_start" => {
            let p: McpOAuthStartParams = decode_params(params)?;
            encode_result(state.mcp_hub.start_oauth(p).await?)
        }
        "mcp.oauth_revoke" => {
            let p: McpOAuthRevokeParams = decode_params(params)?;
            encode_result(state.mcp_hub.revoke_oauth(p).await?)
        }
        "mcp.audit_list" => {
            let p: McpAuditListParams = decode_params_or_default(params)?;
            encode_result(state.mcp_hub.audit_list(p).await?)
        }
        "mcp.scan_native" => {
            let p: McpScanNativeParams = decode_params_or_default(params)?;
            encode_result(state.mcp_hub.scan_native(p, None).await)
        }
        "mcp.bridge_rpc" => {
            let p: McpBridgeRpcParams = decode_params(params)?;
            let response = state
                .mcp_hub
                .handle_bridge_rpc(p.run_token.as_deref(), &p.request)
                .await;
            encode_result(McpBridgeRpcResult { response })
        }
        "mcp.approve_quarantine" => {
            let p: McpApproveQuarantineParams = decode_params(params)?;
            encode_result(
                state
                    .mcp_hub
                    .approve_tool_quarantine(&p.server_id, &p.tool_name)
                    .await?,
            )
        }
        "mcp.surface_policy_get" => encode_result(state.mcp_hub.surface_policy().await),
        "mcp.surface_policy_set" => {
            let p: McpSurfacePolicySetParams = decode_params(params)?;
            encode_result(state.mcp_hub.set_surface_policy(p.policy).await)
        }
        "mcp.discovery_config_get" => encode_result(state.mcp_hub.discovery_config()),
        "mcp.discovery_config_set" => {
            let p: McpDiscoveryConfigSetParams = decode_params(params)?;
            encode_result(state.mcp_hub.set_discovery_config(p.config).await?)
        }
        "skill.list" => {
            let p: SkillListParams = decode_params_or_default(params)?;
            let strict = state.mcp_hub.strict_harnesses();
            encode_result(state.skill_hub.list(p, strict, None).await)
        }
        "skill.preview" => {
            let p: SkillPreviewParams = decode_params(params)?;
            encode_result(state.skill_hub.preview(p).await?)
        }
        "skill.install" => {
            let p: SkillInstallParams = decode_params(params)?;
            encode_result(state.skill_hub.install(p, None).await?)
        }
        "skill.read" => {
            let p: SkillReadParams = decode_params(params)?;
            encode_result(state.skill_hub.read(p, None).await?)
        }
        "skill.save" => {
            let p: SkillSaveParams = decode_params(params)?;
            encode_result(state.skill_hub.save(p, None).await?)
        }
        "skill.history" => {
            let p: SkillHistoryParams = decode_params(params)?;
            encode_result(state.skill_hub.history(p).await?)
        }
        "skill.rollback" => {
            let p: SkillRollbackParams = decode_params(params)?;
            encode_result(state.skill_hub.rollback(p, None).await?)
        }
        "skill.update" => {
            let p: SkillUpdateParams = decode_params(params)?;
            encode_result(state.skill_hub.update(p, None).await?)
        }
        "skill.set_scope" => {
            let p: SkillSetScopeParams = decode_params(params)?;
            encode_result(state.skill_hub.set_scope(p, None).await?)
        }
        "skill.delete" => {
            let p: SkillDeleteParams = decode_params(params)?;
            encode_result(state.skill_hub.delete(p).await?)
        }
        "capability.scan" => {
            let p: CapabilityScanParams = decode_params_or_default(params)?;
            encode_result(state.scan_capabilities(p, None).await)
        }
        "capability.import" => {
            let p: CapabilityImportParams = decode_params(params)?;
            encode_result(state.import_capabilities(p, None).await?)
        }
        "capability.scope_set" => {
            let p: CapabilityScopeSetParams = decode_params(params)?;
            let res = match p.kind {
                CapabilityKind::Mcp => {
                    let view = state
                        .mcp_hub
                        .set_scope(McpSetScopeParams {
                            server_id: p.id,
                            scope: p.scope,
                            workspace_ids: p.workspace_ids,
                            harnesses: p.harnesses,
                            enabled: p.enabled,
                            direct_mode: None,
                            instance_policy: None,
                        })
                        .await?;
                    CapabilityScopeSetResult {
                        kind: CapabilityKind::Mcp,
                        mcp: Some(view),
                        skill: None,
                    }
                }
                CapabilityKind::Skill => {
                    let view = state
                        .skill_hub
                        .set_scope(
                            SkillSetScopeParams {
                                skill_id: p.id,
                                scope: p.scope,
                                workspace_ids: p.workspace_ids,
                                harnesses: p.harnesses,
                                enabled: p.enabled,
                            },
                            None,
                        )
                        .await?;
                    CapabilityScopeSetResult {
                        kind: CapabilityKind::Skill,
                        mcp: None,
                        skill: Some(view),
                    }
                }
            };
            encode_result(res)
        }
        _ => Err(RpcError::new(
            ErrorCode::MethodNotFound,
            format!("unknown RPC method '{method}'"),
        )),
    }
}
