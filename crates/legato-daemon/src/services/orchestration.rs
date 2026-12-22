pub mod cli_sync;

use crate::execution::routing::{local_engine_to_protocol, resolve_auto_route};
use crate::infra::orchestration_store::OrchestrationStore;

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use legato_db::Store;
use legato_gateway::{
    GatewayRuntime, HealthState as GwHealthState, ProviderRecord, ProviderView, RoutingGroupRecord,
    RoutingMember as GwRoutingMember, RoutingStrategy as GwRoutingStrategy,
    WireProtocol as GwWireProtocol, builtin_presets, extract_host,
};
use legato_protocol::{
    AgentAuthCancelParams, AgentAuthCancelResult, AgentAuthStartParams, AgentAuthStartResult,
    AgentBindingEntry, AgentBindingSetParams, AgentBindingsResult, AgentCliSyncParams,
    AgentCliSyncResult, AgentInfo, AgentListResult, AgentSetupParams, AgentSetupResult,
    AutoRouteDecision, AutoRoutingGetResult, AutoRoutingPreviewParams,
    AutoRoutingResetCooldownParams, AutoRoutingSetParams, BudgetDeleteParams, BudgetDeleteResult,
    BudgetOverrideParams, BudgetOverrideResult, BudgetPolicy, BudgetSummary, BudgetUpsertParams,
    CustomAcpDeleteParams, CustomAcpDeleteResult, CustomAcpHarnessSpec, CustomAcpListResult,
    CustomAcpUpsertParams, DiagnosticMeasurement, DoctorCheckItem, DoctorParams, DoctorReport,
    ErrorCode, GatewayStatus, GatewayWireProtocol, IsolationMode, LocalEnginesResult,
    PathShadowWarning, ProviderConfigView, ProviderDeleteParams, ProviderDeleteResult,
    ProviderHealthInfo, ProviderHealthState, ProviderListResult, ProviderPresetInfo,
    ProviderPresetsResult, ProviderResetHealthParams, ProviderTestParams, ProviderTestResult,
    ProviderUpsertParams, PushEvent, RateLimitHoldsResult, ResourceGuardSnapshot,
    RoutingDeleteParams, RoutingDeleteResult, RoutingGroupInfo, RoutingListResult,
    RoutingMemberInfo, RoutingStrategy, RoutingUpsertParams, RpcError, SetupAction,
    SetupPtyAckResult, SetupPtyCloseParams, SetupPtyResizeParams, SetupPtyStartParams,
    SetupPtyStartResult, SetupPtyWriteParams,
};
use uuid::Uuid;

use crate::execution::engine::RunEngine;
use crate::execution::{
    AgentRegistry, AuthFlowManager, SetupPtyManager, run_setup_command_streaming,
};
use crate::infra::{BudgetGuard, EventPublisher};

/// Orchestrates agents, auth flows, mini-PTY setup, gateway providers, routing groups,
/// agent bindings, auto-routing rules, failover cooldowns, budget guardrails, and doctor diagnostics.
#[derive(Debug, Clone)]
pub struct OrchestrationService {
    store: Store,
    agents: Arc<AgentRegistry>,
    gateway: Arc<GatewayRuntime>,
    orchestration: Arc<OrchestrationStore>,
    publisher: EventPublisher,
    auth_flow: Arc<AuthFlowManager>,
    setup_pty: Arc<SetupPtyManager>,
    budget_guard: Arc<BudgetGuard>,
    run_engine: Arc<RunEngine>,
}

impl OrchestrationService {
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn new(
        store: Store,
        agents: Arc<AgentRegistry>,
        gateway: Arc<GatewayRuntime>,
        orchestration: Arc<OrchestrationStore>,
        publisher: EventPublisher,
        auth_flow: Arc<AuthFlowManager>,
        setup_pty: Arc<SetupPtyManager>,
        budget_guard: Arc<BudgetGuard>,
        run_engine: Arc<RunEngine>,
    ) -> Self {
        Self {
            store,
            agents,
            gateway,
            orchestration,
            publisher,
            auth_flow,
            setup_pty,
            budget_guard,
            run_engine,
        }
    }

    pub fn budget_summary(&self) -> Result<BudgetSummary, RpcError> {
        self.budget_guard.summary()
    }

    pub fn budget_upsert(&self, params: BudgetUpsertParams) -> Result<BudgetPolicy, RpcError> {
        self.budget_guard.upsert_policy(&params)
    }

    pub fn budget_delete(&self, params: BudgetDeleteParams) -> Result<BudgetDeleteResult, RpcError> {
        let deleted = self.budget_guard.delete_policy(&params.id)?;
        Ok(BudgetDeleteResult { deleted })
    }

    pub fn budget_override(
        &self,
        params: BudgetOverrideParams,
    ) -> Result<BudgetOverrideResult, RpcError> {
        self.budget_guard.override_incident(&params)
    }

    pub async fn resource_status(&self) -> ResourceGuardSnapshot {
        self.run_engine.resource_guard_snapshot().await
    }

    pub async fn set_concurrency_limits(
        &self,
        limits: legato_protocol::ConcurrencyLimits,
    ) -> Result<ResourceGuardSnapshot, RpcError> {
        let guard = Arc::clone(self.run_engine.resources());
        let config = Arc::clone(&self.orchestration);
        tokio::task::spawn_blocking(move || guard.persist_limits(&config, limits))
            .await
            .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
        let snapshot = self.resource_status().await;
        self.publisher.emit(PushEvent::ResourceGuardUpdated(snapshot.clone()));
        Ok(snapshot)
    }

    pub async fn rate_limit_holds(&self) -> RateLimitHoldsResult {
        let holds = self.run_engine.resources().active_holds().await;
        RateLimitHoldsResult { holds }
    }

    /// Run honest diagnostics (`measured / n_considered / why_unmeasured`) across daemon, SQLite,
    /// gateway, budgets, and PATH shadowing for all 7 built-in CLI binaries.
    pub async fn doctor(
        &self,
        _params: DoctorParams,
        uptime_secs: u64,
    ) -> Result<DoctorReport, RpcError> {
        let agents = self.agents.list();
        let ready_agents = agents
            .iter()
            .filter(|a| matches!(a.availability, legato_protocol::AgentAvailability::Ready))
            .count();
        let gw = self.gateway_status();
        let res_snap = self.run_engine.resource_guard_snapshot().await;
        let budget = self.budget_guard.summary().unwrap_or_default();

        let binaries: Vec<String> = agents.iter().map(|a| a.binary_name.clone()).collect();
        let path_shadows = tokio::task::spawn_blocking(move || scan_path_shadows(&binaries))
            .await
            .unwrap_or_default();

        let checks = vec![
            DoctorCheckItem {
                id: "agents".to_owned(),
                category: "harnesses".to_owned(),
                status: if ready_agents > 0 { "ok" } else { "warn" }.to_owned(),
                summary: format!("{ready_agents}/{} harnesses ready", agents.len()),
                detail: Some(
                    agents
                        .iter()
                        .map(|a| format!("{}:{:?}", a.id, a.availability))
                        .collect::<Vec<_>>()
                        .join(", "),
                ),
                measurement: DiagnosticMeasurement {
                    measured: true,
                    n_considered: u32::try_from(agents.len()).unwrap_or(u32::MAX),
                    why_unmeasured: None,
                },
            },
            DoctorCheckItem {
                id: "gateway".to_owned(),
                category: "gateway".to_owned(),
                status: if gw.running { "ok" } else { "warn" }.to_owned(),
                summary: format!(
                    "Loopback gateway {} ({} enabled providers)",
                    if gw.running { "listening" } else { "stopped" },
                    gw.enabled_provider_count
                ),
                detail: Some(gw.listen_url.clone()),
                measurement: DiagnosticMeasurement {
                    measured: true,
                    n_considered: u32::try_from(gw.provider_count).unwrap_or(u32::MAX),
                    why_unmeasured: None,
                },
            },
            DoctorCheckItem {
                id: "resources".to_owned(),
                category: "runtime".to_owned(),
                status: if res_snap.process_tree_rss_mb < res_snap.rss_limit_mb {
                    "ok"
                } else {
                    "warn"
                }
                .to_owned(),
                summary: format!(
                    "Running {}/{} · RSS {} / {} MiB · Caffeinate {}",
                    res_snap.global_running,
                    res_snap.global_limit,
                    res_snap.process_tree_rss_mb,
                    res_snap.rss_limit_mb,
                    if res_snap.caffeinate_active { "on" } else { "idle" }
                ),
                detail: None,
                measurement: DiagnosticMeasurement {
                    measured: true,
                    n_considered: 1,
                    why_unmeasured: None,
                },
            },
            DoctorCheckItem {
                id: "budget".to_owned(),
                category: "governance".to_owned(),
                status: if budget.active_incidents.is_empty() {
                    "ok"
                } else {
                    "warn"
                }
                .to_owned(),
                summary: format!(
                    "Metered spend ${:.2} · {} policies · {} active alerts",
                    budget.total_metered_spent_cents as f64 / 100.0,
                    budget.policies.len(),
                    budget.active_incidents.len()
                ),
                detail: None,
                measurement: DiagnosticMeasurement {
                    measured: !budget.policies.is_empty(),
                    n_considered: u32::try_from(budget.policies.len()).unwrap_or(0),
                    why_unmeasured: if budget.policies.is_empty() {
                        Some("No metered budget policies configured yet.".to_owned())
                    } else {
                        None
                    },
                },
            },
        ];

        Ok(DoctorReport {
            daemon_version: env!("CARGO_PKG_VERSION").to_owned(),
            uptime_secs,
            checks,
            path_shadows,
        })
    }

    pub fn agent_list(&self) -> AgentListResult {
        AgentListResult {
            agents: self.agents.list(),
        }
    }

    pub async fn custom_acp_list(&self) -> Result<CustomAcpListResult, RpcError> {
        let harnesses = self
            .store
            .run_read(Store::list_custom_acp_harnesses)
            .await
            .map_err(RpcError::from)?;
        Ok(CustomAcpListResult { harnesses })
    }

    pub async fn custom_acp_upsert(
        &self,
        params: CustomAcpUpsertParams,
    ) -> Result<CustomAcpHarnessSpec, RpcError> {
        let saved = self
            .store
            .run_write(move |s| s.upsert_custom_acp_harness(&params))
            .await
            .map_err(RpcError::from)?;
        let all = self
            .store
            .run_read(Store::list_custom_acp_harnesses)
            .await
            .map_err(RpcError::from)?;
        self.agents.sync_custom_acp_harnesses(&all);
        if let Some(info) = self.agents.info_for(&saved.id) {
            self.publisher.emit(PushEvent::AgentStatusChanged(info));
        }
        Ok(saved)
    }

    pub async fn custom_acp_delete(
        &self,
        params: CustomAcpDeleteParams,
    ) -> Result<CustomAcpDeleteResult, RpcError> {
        let id = params.id;
        let deleted = self
            .store
            .run_write(move |s| s.delete_custom_acp_harness(&id))
            .await
            .map_err(RpcError::from)?;
        let all = self
            .store
            .run_read(Store::list_custom_acp_harnesses)
            .await
            .map_err(RpcError::from)?;
        self.agents.sync_custom_acp_harnesses(&all);
        Ok(CustomAcpDeleteResult { deleted })
    }

    pub async fn agent_probe(&self) -> Result<AgentListResult, RpcError> {
        let agents_ref = Arc::clone(&self.agents);
        let refreshed = tokio::task::spawn_blocking(move || agents_ref.refresh())
            .await
            .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?;
        for agent in &refreshed {
            self.publisher
                .emit(PushEvent::AgentStatusChanged(agent.clone()));
        }
        Ok(AgentListResult { agents: refreshed })
    }

    pub fn agent_setup(&self, params: AgentSetupParams) -> Result<AgentSetupResult, RpcError> {
        let command = self.agents.setup_command(&params.agent_id, params.action)?;
        let publisher = self.publisher.clone();
        let agents_ref = Arc::clone(&self.agents);
        let cmd_clone = command.clone();
        let agent_id = params.agent_id;
        let action = params.action;
        tokio::task::spawn_blocking(move || {
            run_setup_command_streaming(agent_id.clone(), action, cmd_clone, {
                let pub_clone = publisher.clone();
                move |ev| {
                    pub_clone.emit(PushEvent::AgentSetupProgress(ev));
                }
            });
            let updated = agents_ref.refresh();
            if let Some(info) = updated.into_iter().find(|a| a.id == agent_id) {
                publisher.emit(PushEvent::AgentStatusChanged(info));
            }
        });
        Ok(AgentSetupResult {
            started: true,
            command,
        })
    }

    pub async fn agent_auth_start(
        &self,
        params: AgentAuthStartParams,
    ) -> Result<AgentAuthStartResult, RpcError> {
        let event = self
            .auth_flow
            .start_auth(
                params.agent_id,
                params.method_id,
                params.api_key,
                params.base_url,
                Arc::clone(&self.gateway),
                Arc::clone(&self.agents),
            )
            .await?;
        self.emit_gateway_updated();
        Ok(AgentAuthStartResult {
            started: true,
            event,
        })
    }

    pub fn agent_auth_cancel(&self, params: AgentAuthCancelParams) -> AgentAuthCancelResult {
        AgentAuthCancelResult {
            cancelled: self.auth_flow.cancel(&params.agent_id),
        }
    }

    pub fn agent_binding_list(&self) -> AgentBindingsResult {
        let bindings = self
            .orchestration
            .agent_bindings()
            .into_iter()
            .map(|(agent_id, binding)| AgentBindingEntry { agent_id, binding })
            .collect();
        AgentBindingsResult { bindings }
    }

    pub async fn agent_binding_set(
        &self,
        params: AgentBindingSetParams,
    ) -> Result<AgentInfo, RpcError> {
        let orch = Arc::clone(&self.orchestration);
        let agent_id = params.agent_id.clone();
        let binding = params.binding;
        tokio::task::spawn_blocking(move || orch.set_agent_binding(&agent_id, binding))
            .await
            .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?
            .map_err(RpcError::from)?;
        let info = self.agents.info_for(&params.agent_id).ok_or_else(|| {
            RpcError::new(
                ErrorCode::NotFound,
                format!("unknown agent '{}'", params.agent_id),
            )
        })?;
        self.publisher
            .emit(PushEvent::AgentStatusChanged(info.clone()));
        self.emit_gateway_updated();
        Ok(info)
    }

    pub async fn agent_cli_sync(
        &self,
        params: AgentCliSyncParams,
    ) -> Result<AgentCliSyncResult, RpcError> {
        // Legato binds an ephemeral loopback port per daemon run and injects gateway config strictly
        // per child process. Writing a random ephemeral port into global `~/.claude` / `~/.codex`
        // would break external terminals on restart and violate Legato's zero-global-pollution rule.
        Err(RpcError::new(
            ErrorCode::InvalidParams,
            format!(
                "Legato uses zero-pollution process-scoped gateway injection for '{}' and will not mutate global CLI config files with ephemeral ports",
                params.agent_id
            ),
        ))
    }

    pub async fn agent_cli_rollback(
        &self,
        params: AgentCliSyncParams,
    ) -> Result<AgentCliSyncResult, RpcError> {
        let home_dir = self.orchestration.home_dir().to_path_buf();
        let agent_id = params.agent_id.clone();
        let restored = tokio::task::spawn_blocking(move || {
            cli_sync::rollback_global_cli_config(&home_dir, &agent_id)
        })
        .await
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?
        .map_err(RpcError::from)?;
        Ok(AgentCliSyncResult {
            synced: false,
            backup_path: restored.display().to_string(),
            message: format!("已从备份恢复 {} 本机配置", params.agent_id),
        })
    }

    #[must_use]
    pub fn gateway_status(&self) -> GatewayStatus {
        let snap = self.gateway.status_snapshot();
        GatewayStatus {
            running: snap.running,
            listen_url: snap.listen_url,
            port: snap.port,
            provider_count: snap.provider_count,
            enabled_provider_count: snap.enabled_provider_count,
            routing_group_count: snap.routing_group_count,
            health: snap
                .health
                .into_iter()
                .map(|h| {
                    let host = self
                        .gateway
                        .vault
                        .get_provider(&h.provider_id)
                        .map(|(p, _)| extract_host(&p.base_url))
                        .unwrap_or_default();
                    ProviderHealthInfo {
                        provider_id: h.provider_id,
                        host,
                        state: match h.state {
                            GwHealthState::Healthy => ProviderHealthState::Healthy,
                            GwHealthState::CoolingDown => ProviderHealthState::CoolingDown,
                            GwHealthState::CircuitOpen => ProviderHealthState::CircuitOpen,
                            GwHealthState::AuthFailed => ProviderHealthState::AuthInvalid,
                        },
                        cooldown_remaining_secs: h.cooldown_remaining_secs,
                        consecutive_failures: h.consecutive_failures,
                        ewma_ttfb_ms: h.ewma_ttfb_ms,
                        last_error: h.last_error,
                    }
                })
                .collect(),
        }
    }

    pub async fn detect_local_engines(&self) -> LocalEnginesResult {
        let engines = self
            .gateway
            .detect_local_engines()
            .await
            .into_iter()
            .map(local_engine_to_protocol)
            .collect();
        LocalEnginesResult { engines }
    }

    pub fn auto_routing_get(&self) -> AutoRoutingGetResult {
        let config = self.orchestration.get_auto_routing();
        let cooldowns = self.orchestration.slot_cooldowns.snapshot_all();
        AutoRoutingGetResult { config, cooldowns }
    }

    pub async fn auto_routing_set(
        &self,
        params: AutoRoutingSetParams,
    ) -> Result<AutoRoutingGetResult, RpcError> {
        let orch = Arc::clone(&self.orchestration);
        let config = params.config;
        let saved = tokio::task::spawn_blocking(move || orch.set_auto_routing(config))
            .await
            .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?
            .map_err(RpcError::from)?;
        let cooldowns = self.orchestration.slot_cooldowns.snapshot_all();
        self.emit_gateway_updated();
        Ok(AutoRoutingGetResult {
            config: saved,
            cooldowns,
        })
    }

    pub fn auto_routing_preview(&self, params: AutoRoutingPreviewParams) -> AutoRouteDecision {
        resolve_auto_route(
            &self.agents,
            &params.prompt,
            params
                .isolation_mode
                .unwrap_or(IsolationMode::DirectSnapshot),
        )
    }

    pub async fn auto_routing_reset_cooldown(
        &self,
        params: AutoRoutingResetCooldownParams,
    ) -> AutoRoutingGetResult {
        self.orchestration
            .slot_cooldowns
            .reset(params.slot_key.as_deref());
        let guard = self.run_engine.resources();
        guard.release_holds(&self.publisher, |hold| {
            params.slot_key.as_ref().is_none_or(|key| key == &hold.slot_key)
        }).await;
        guard.notify_change();
        let config = self.orchestration.get_auto_routing();
        let cooldowns = self.orchestration.slot_cooldowns.snapshot_all();
        self.emit_gateway_updated();
        AutoRoutingGetResult { config, cooldowns }
    }

    pub fn provider_presets(&self) -> ProviderPresetsResult {
        let presets = builtin_presets()
            .into_iter()
            .map(|p| ProviderPresetInfo {
                id: p.id,
                name: p.name,
                protocol: wire_protocol_from_gateway(p.protocol),
                base_url: p.base_url,
                default_models: p.default_models,
                docs_hint: p.docs_hint,
            })
            .collect();
        ProviderPresetsResult { presets }
    }

    pub fn provider_list(&self) -> ProviderListResult {
        let providers = self
            .gateway
            .vault
            .list_providers()
            .into_iter()
            .map(provider_view_from_gateway)
            .collect();
        let health = self.gateway_status().health;
        ProviderListResult { providers, health }
    }

    pub async fn provider_upsert(
        &self,
        params: ProviderUpsertParams,
    ) -> Result<ProviderConfigView, RpcError> {
        let id = params
            .id
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("prov_{}", &Uuid::new_v4().simple().to_string()[..8]));
        let existing = self.gateway.vault.get_provider(&id).map(|(r, _)| r);
        let rec = ProviderRecord {
            id: id.clone(),
            name: params.name,
            preset_id: params
                .preset_id
                .or_else(|| existing.as_ref().and_then(|e| e.preset_id.clone())),
            protocol: wire_protocol_to_gateway(params.protocol),
            base_url: params.base_url,
            enabled: params
                .enabled
                .unwrap_or_else(|| existing.as_ref().is_none_or(|e| e.enabled)),
            models: params.models,
            default_model: params.default_model,
            extra_headers: params.extra_headers.into_iter().collect(),
            created_at: existing.as_ref().map_or(0, |e| e.created_at),
            updated_at: 0,
        };
        let secret_opt = params.api_key.filter(|k| !k.trim().is_empty());
        let gw = Arc::clone(&self.gateway);
        let saved = tokio::task::spawn_blocking(move || gw.vault.upsert_provider(rec, secret_opt))
            .await
            .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?
            .map_err(|e| RpcError::new(ErrorCode::InvalidParams, e.to_string()))?;
        self.emit_gateway_updated();
        self.emit_all_bound_agents_changed();
        Ok(provider_view_from_gateway(saved))
    }

    pub async fn provider_delete(
        &self,
        params: ProviderDeleteParams,
    ) -> Result<ProviderDeleteResult, RpcError> {
        let gw = Arc::clone(&self.gateway);
        let orch = Arc::clone(&self.orchestration);
        let id = params.id;
        let deleted = tokio::task::spawn_blocking(move || {
            let deleted = gw
                .vault
                .delete_provider(&id)
                .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))?;
            if deleted {
                let _ = orch.prune_target(&id);
            }
            Ok::<_, RpcError>(deleted)
        })
        .await
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
        self.emit_gateway_updated();
        self.emit_all_bound_agents_changed();
        Ok(ProviderDeleteResult { deleted })
    }

    pub async fn provider_test(&self, params: ProviderTestParams) -> ProviderTestResult {
        let resolved_key = params.api_key.filter(|k| !k.trim().is_empty()).or_else(|| {
            params
                .id
                .as_deref()
                .and_then(|id| self.gateway.vault.get_provider(id))
                .and_then(|(_, key)| key)
        });
        let headers: HashMap<String, String> = params.extra_headers.into_iter().collect();
        let res = self
            .gateway
            .probe_provider_models(
                wire_protocol_to_gateway(params.protocol),
                &params.base_url,
                resolved_key.as_deref(),
                &headers,
            )
            .await;
        ProviderTestResult {
            ok: res.ok,
            latency_ms: res.latency_ms,
            status_code: res.status_code,
            models: res.models,
            error: res.error,
        }
    }

    pub fn provider_reset_health(&self, params: ProviderResetHealthParams) -> GatewayStatus {
        if let Some((rec, _)) = self.gateway.vault.get_provider(&params.id) {
            self.gateway
                .resilience
                .reset_provider(&rec.id, Some(&extract_host(&rec.base_url)));
        }
        let status = self.gateway_status();
        self.publisher
            .emit(PushEvent::GatewayUpdated(status.clone()));
        status
    }

    pub fn routing_list(&self) -> RoutingListResult {
        let groups = self
            .gateway
            .vault
            .list_routing_groups()
            .into_iter()
            .map(routing_group_from_gateway)
            .collect();
        RoutingListResult { groups }
    }

    pub async fn routing_upsert(
        &self,
        params: RoutingUpsertParams,
    ) -> Result<RoutingGroupInfo, RpcError> {
        let id = params
            .id
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("grp_{}", &Uuid::new_v4().simple().to_string()[..8]));
        let rec = RoutingGroupRecord {
            id,
            name: params.name,
            strategy: routing_strategy_to_gateway(params.strategy),
            members: params
                .members
                .into_iter()
                .map(|m| GwRoutingMember {
                    provider_id: m.provider_id,
                    model: m.model,
                })
                .collect(),
        };
        let gw = Arc::clone(&self.gateway);
        let saved = tokio::task::spawn_blocking(move || gw.vault.upsert_routing_group(rec))
            .await
            .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?
            .map_err(|e| RpcError::new(ErrorCode::InvalidParams, e.to_string()))?;
        self.emit_gateway_updated();
        self.emit_all_bound_agents_changed();
        Ok(routing_group_from_gateway(saved))
    }

    pub async fn routing_delete(
        &self,
        params: RoutingDeleteParams,
    ) -> Result<RoutingDeleteResult, RpcError> {
        let gw = Arc::clone(&self.gateway);
        let orch = Arc::clone(&self.orchestration);
        let id = params.id;
        let deleted = tokio::task::spawn_blocking(move || {
            let deleted = gw
                .vault
                .delete_routing_group(&id)
                .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))?;
            if deleted {
                let _ = orch.prune_target(&format!("route:{id}"));
            }
            Ok::<_, RpcError>(deleted)
        })
        .await
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
        self.emit_gateway_updated();
        self.emit_all_bound_agents_changed();
        Ok(RoutingDeleteResult { deleted })
    }

    pub fn setup_pty_start(
        &self,
        params: SetupPtyStartParams,
    ) -> Result<SetupPtyStartResult, RpcError> {
        let command = if params.agent_id == "shell" {
            params.command.unwrap_or_default()
        } else {
            match params.command.filter(|s| !s.trim().is_empty()) {
                Some(c) => c,
                None => self
                    .agents
                    .setup_command(&params.agent_id, SetupAction::Login)?,
            }
        };
        self.setup_pty.start(
            params.agent_id,
            command,
            params.cwd,
            params.cols.unwrap_or(96),
            params.rows.unwrap_or(24),
            Arc::clone(&self.agents),
        )
    }

    pub fn setup_pty_write(
        &self,
        params: SetupPtyWriteParams,
    ) -> Result<SetupPtyAckResult, RpcError> {
        let ok = self.setup_pty.write(&params.session_id, &params.data)?;
        Ok(SetupPtyAckResult { ok })
    }

    pub fn setup_pty_resize(
        &self,
        params: SetupPtyResizeParams,
    ) -> Result<SetupPtyAckResult, RpcError> {
        let ok = self
            .setup_pty
            .resize(&params.session_id, params.cols, params.rows)?;
        Ok(SetupPtyAckResult { ok })
    }

    pub fn setup_pty_close(&self, params: SetupPtyCloseParams) -> SetupPtyAckResult {
        SetupPtyAckResult {
            ok: self.setup_pty.close(&params.session_id),
        }
    }

    fn emit_gateway_updated(&self) {
        self.publisher
            .emit(PushEvent::GatewayUpdated(self.gateway_status()));
    }

    fn emit_all_bound_agents_changed(&self) {
        for agent in self.agents.list() {
            self.publisher.emit(PushEvent::AgentStatusChanged(agent));
        }
    }
}

fn wire_protocol_to_gateway(p: GatewayWireProtocol) -> GwWireProtocol {
    match p {
        GatewayWireProtocol::Anthropic => GwWireProtocol::Anthropic,
        GatewayWireProtocol::OpenAiChat => GwWireProtocol::OpenAiChat,
        GatewayWireProtocol::OpenAiResponses => GwWireProtocol::OpenAiResponses,
        GatewayWireProtocol::Gemini => GwWireProtocol::Gemini,
    }
}

fn wire_protocol_from_gateway(p: GwWireProtocol) -> GatewayWireProtocol {
    match p {
        GwWireProtocol::Anthropic => GatewayWireProtocol::Anthropic,
        GwWireProtocol::OpenAiChat => GatewayWireProtocol::OpenAiChat,
        GwWireProtocol::OpenAiResponses => GatewayWireProtocol::OpenAiResponses,
        GwWireProtocol::Gemini => GatewayWireProtocol::Gemini,
    }
}

fn routing_strategy_to_gateway(s: RoutingStrategy) -> GwRoutingStrategy {
    match s {
        RoutingStrategy::PriorityOrder => GwRoutingStrategy::PriorityOrder,
        RoutingStrategy::RoundRobin => GwRoutingStrategy::RoundRobin,
        RoutingStrategy::LeastLatency => GwRoutingStrategy::LeastLatency,
    }
}

fn routing_strategy_from_gateway(s: GwRoutingStrategy) -> RoutingStrategy {
    match s {
        GwRoutingStrategy::PriorityOrder => RoutingStrategy::PriorityOrder,
        GwRoutingStrategy::RoundRobin => RoutingStrategy::RoundRobin,
        GwRoutingStrategy::LeastLatency => RoutingStrategy::LeastLatency,
    }
}

fn provider_view_from_gateway(v: ProviderView) -> ProviderConfigView {
    ProviderConfigView {
        id: v.id,
        name: v.name,
        preset_id: v.preset_id,
        protocol: wire_protocol_from_gateway(v.protocol),
        base_url: v.base_url,
        enabled: v.enabled,
        has_api_key: v.has_api_key,
        api_key_masked: v.api_key_masked,
        models: v.models,
        default_model: v.default_model,
        extra_headers: v.extra_headers.into_iter().collect::<BTreeMap<_, _>>(),
        created_at: v.created_at,
        updated_at: v.updated_at,
    }
}

fn routing_group_from_gateway(g: RoutingGroupRecord) -> RoutingGroupInfo {
    RoutingGroupInfo {
        id: g.id,
        name: g.name,
        strategy: routing_strategy_from_gateway(g.strategy),
        members: g
            .members
            .into_iter()
            .map(|m| RoutingMemberInfo {
                provider_id: m.provider_id,
                model: m.model,
            })
            .collect(),
    }
}

/// Detect PATH shadowing where multiple copies of the same CLI binary exist across `$PATH`.
fn scan_path_shadows(binaries: &[String]) -> Vec<PathShadowWarning> {
    let Ok(raw_path) = std::env::var("PATH") else {
        return Vec::new();
    };
    let dirs: Vec<std::path::PathBuf> = std::env::split_paths(&raw_path).collect();
    let mut warnings = Vec::new();
    let mut seen_bins = std::collections::HashSet::new();
    for bin in binaries {
        if bin.trim().is_empty() || !seen_bins.insert(bin.clone()) {
            continue;
        }
        let mut hits: Vec<String> = Vec::new();
        for dir in &dirs {
            let candidate = dir.join(bin);
            if candidate.is_file() {
                let s = candidate.display().to_string();
                if !hits.contains(&s) {
                    hits.push(s);
                }
            }
        }
        if hits.len() > 1 {
            let resolved_path = hits.remove(0);
            warnings.push(PathShadowWarning {
                binary: bin.clone(),
                resolved_path,
                shadowed_paths: hits,
            });
        }
    }
    warnings
}
