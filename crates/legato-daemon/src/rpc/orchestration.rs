use std::sync::Arc;

use legato_protocol::{
    AgentAuthCancelParams, AgentAuthStartParams, AgentBindingSetParams, AgentCliSyncParams,
    AgentSetupParams, AutoRoutingPreviewParams, AutoRoutingResetCooldownParams,
    AutoRoutingSetParams, BudgetDeleteParams, BudgetOverrideParams, BudgetUpsertParams,
    CustomAcpDeleteParams, CustomAcpUpsertParams, DoctorParams, ErrorCode, ProviderDeleteParams,
    ProviderResetHealthParams, ProviderTestParams, ProviderUpsertParams, RoutingDeleteParams,
    RoutingUpsertParams, RpcError, SetupPtyCloseParams, SetupPtyResizeParams, SetupPtyStartParams,
    SetupPtyWriteParams,
};
use serde_json::Value;

use super::{DaemonState, decode_params, decode_params_or_default, encode_result};

pub(super) async fn handle(
    state: &Arc<DaemonState>,
    method: &str,
    params: Value,
) -> Result<Value, RpcError> {
    let svc = &state.orchestration_service;
    match method {
        "agent.list" => encode_result(svc.agent_list()),
        "agent.custom_acp_list" => encode_result(svc.custom_acp_list().await?),
        "agent.custom_acp_upsert" => {
            let p: CustomAcpUpsertParams = decode_params(params)?;
            encode_result(svc.custom_acp_upsert(p).await?)
        }
        "agent.custom_acp_delete" => {
            let p: CustomAcpDeleteParams = decode_params(params)?;
            encode_result(svc.custom_acp_delete(p).await?)
        }
        "agent.probe" => encode_result(svc.agent_probe().await?),
        "agent.setup" => {
            let p: AgentSetupParams = decode_params(params)?;
            encode_result(svc.agent_setup(p)?)
        }
        "agent.auth_start" => {
            let p: AgentAuthStartParams = decode_params(params)?;
            encode_result(svc.agent_auth_start(p).await?)
        }
        "agent.auth_cancel" => {
            let p: AgentAuthCancelParams = decode_params(params)?;
            encode_result(svc.agent_auth_cancel(p))
        }
        "agent.binding_list" => encode_result(svc.agent_binding_list()),
        "agent.binding_set" => {
            let p: AgentBindingSetParams = decode_params(params)?;
            encode_result(svc.agent_binding_set(p).await?)
        }
        "agent.cli_sync" => {
            let p: AgentCliSyncParams = decode_params(params)?;
            encode_result(svc.agent_cli_sync(p).await?)
        }
        "agent.cli_rollback" => {
            let p: AgentCliSyncParams = decode_params(params)?;
            encode_result(svc.agent_cli_rollback(p).await?)
        }
        "gateway.status" => encode_result(svc.gateway_status()),
        "gateway.detect_local_engines" => encode_result(svc.detect_local_engines().await),
        "auto_routing.get" => encode_result(svc.auto_routing_get()),
        "auto_routing.set" => {
            let p: AutoRoutingSetParams = decode_params(params)?;
            encode_result(svc.auto_routing_set(p).await?)
        }
        "auto_routing.preview" => {
            let p: AutoRoutingPreviewParams = decode_params(params)?;
            encode_result(svc.auto_routing_preview(p))
        }
        "auto_routing.reset_cooldown" => {
            let p: AutoRoutingResetCooldownParams = if params.is_null() {
                AutoRoutingResetCooldownParams { slot_key: None }
            } else {
                decode_params(params)?
            };
            encode_result(svc.auto_routing_reset_cooldown(p).await)
        }
        "provider.presets" => encode_result(svc.provider_presets()),
        "provider.list" => encode_result(svc.provider_list()),
        "provider.upsert" => {
            let p: ProviderUpsertParams = decode_params(params)?;
            encode_result(svc.provider_upsert(p).await?)
        }
        "provider.delete" => {
            let p: ProviderDeleteParams = decode_params(params)?;
            encode_result(svc.provider_delete(p).await?)
        }
        "provider.test" => {
            let p: ProviderTestParams = decode_params(params)?;
            encode_result(svc.provider_test(p).await)
        }
        "provider.reset_health" => {
            let p: ProviderResetHealthParams = decode_params(params)?;
            encode_result(svc.provider_reset_health(p))
        }
        "routing.list" => encode_result(svc.routing_list()),
        "routing.upsert" => {
            let p: RoutingUpsertParams = decode_params(params)?;
            encode_result(svc.routing_upsert(p).await?)
        }
        "routing.delete" => {
            let p: RoutingDeleteParams = decode_params(params)?;
            encode_result(svc.routing_delete(p).await?)
        }
        "setup_pty.start" => {
            let p: SetupPtyStartParams = decode_params(params)?;
            encode_result(svc.setup_pty_start(p)?)
        }
        "setup_pty.write" => {
            let p: SetupPtyWriteParams = decode_params(params)?;
            encode_result(svc.setup_pty_write(p)?)
        }
        "setup_pty.resize" => {
            let p: SetupPtyResizeParams = decode_params(params)?;
            encode_result(svc.setup_pty_resize(p)?)
        }
        "setup_pty.close" => {
            let p: SetupPtyCloseParams = decode_params(params)?;
            encode_result(svc.setup_pty_close(p))
        }
        "orchestration.budget_summary" => encode_result(svc.budget_summary()?),
        "orchestration.budget_upsert" => {
            let p: BudgetUpsertParams = decode_params(params)?;
            encode_result(svc.budget_upsert(p)?)
        }
        "orchestration.budget_delete" => {
            let p: BudgetDeleteParams = decode_params(params)?;
            encode_result(svc.budget_delete(p)?)
        }
        "orchestration.budget_override" => {
            let p: BudgetOverrideParams = decode_params(params)?;
            encode_result(svc.budget_override(p)?)
        }
        "orchestration.resource_status" => encode_result(svc.resource_status().await),
        "orchestration.set_concurrency_limits" => {
            encode_result(svc.set_concurrency_limits(decode_params(params)?).await?)
        }
        "orchestration.rate_limit_holds" => encode_result(svc.rate_limit_holds().await),
        "orchestration.doctor" => {
            let p: DoctorParams = decode_params_or_default(params)?;
            encode_result(svc.doctor(p, state.started_at.elapsed().as_secs()).await?)
        }
        _ => Err(RpcError::new(
            ErrorCode::MethodNotFound,
            format!("unknown RPC method '{method}'"),
        )),
    }
}
