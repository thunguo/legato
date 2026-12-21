use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use legato_gateway::GatewayRuntime;
use legato_protocol::{
    AgentAvailability, AgentBinding, AgentCapabilities, AgentInfo, CustomAcpHarnessSpec, ErrorCode,
    ModelInfo, RpcError, SetupAction,
};

use super::adapters::{CliStreamingAdapter, LocalStreamingAdapter};
pub(super) use super::discovery::binary_in_path;
use super::discovery::{build_discovered_adapters, resolve_gateway_target_models};
pub use super::discovery::{extract_https_url, run_setup_command_streaming};
use crate::execution::catalog::probe_custom_acp_live;
use crate::execution::types::{AgentAdapter, CliDialect};
use crate::infra::OrchestrationStore;
use crate::infra::harness_permissions::{DiscoveredAcpMode, permission_schema_for_harness};
use crate::infra::harness_specs::ALL_HARNESSES;

type CachedAcpModes = (Vec<DiscoveredAcpMode>, Option<String>);

/// Registry holding discovered CLI adapters, user-registered custom ACP adapters,
/// plus the built-in Studio Demo adapter.
#[derive(Debug)]
pub struct AgentRegistry {
    adapters: RwLock<Vec<Arc<dyn AgentAdapter>>>,
    custom_acp_specs: RwLock<Vec<CustomAcpHarnessSpec>>,
    discovered_acp_modes: RwLock<HashMap<String, CachedAcpModes>>,
    gateway: Option<Arc<GatewayRuntime>>,
    orchestration: Option<Arc<OrchestrationStore>>,
    allow_mock_fallback: bool,
    live_cli_execution: bool,
    chunk_delay: Duration,
}

impl AgentRegistry {
    /// Discover installed agent CLIs + local auth credentials without slow blocking.
    #[must_use]
    pub fn discover(
        allow_mock_fallback: bool,
        live_cli_execution: bool,
        chunk_delay: Duration,
        gateway: Option<Arc<GatewayRuntime>>,
        orchestration: Option<Arc<OrchestrationStore>>,
    ) -> Self {
        let adapters = build_discovered_adapters(
            live_cli_execution,
            chunk_delay,
            false,
            gateway.clone(),
            orchestration.clone(),
        );
        Self {
            adapters: RwLock::new(adapters),
            custom_acp_specs: RwLock::new(Vec::new()),
            discovered_acp_modes: RwLock::new(HashMap::new()),
            gateway,
            orchestration,
            allow_mock_fallback,
            live_cli_execution,
            chunk_delay,
        }
    }

    /// Record dynamically discovered ACP `modes.availableModes` from a live `session/new`
    /// handshake so `AgentInfo.permission_schema` stays live-accurate with zero extra probes.
    pub fn record_discovered_acp_modes(
        &self,
        agent_id: &str,
        modes: Vec<DiscoveredAcpMode>,
        current_mode_id: Option<String>,
    ) {
        if modes.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.discovered_acp_modes.write() {
            guard.insert(agent_id.to_owned(), (modes, current_mode_id));
        }
    }

    /// Synchronize user-registered custom ACP harnesses from SQLite into the live adapter table.
    pub fn sync_custom_acp_harnesses(&self, specs: &[CustomAcpHarnessSpec]) {
        if let Ok(mut g) = self.custom_acp_specs.write() {
            *g = specs.to_vec();
        }
        let custom_adapters: Vec<Arc<dyn AgentAdapter>> = specs
            .iter()
            .filter(|s| s.enabled)
            .map(|s| self.build_custom_acp_adapter(s))
            .collect();
        if let Ok(mut guard) = self.adapters.write() {
            guard.retain(|a| !a.id().starts_with("acp-"));
            guard.extend(custom_adapters);
        }
    }

    #[must_use]
    pub fn custom_acp_spec_for(&self, agent_id: &str) -> Option<CustomAcpHarnessSpec> {
        self.custom_acp_specs
            .read()
            .ok()?
            .iter()
            .find(|s| s.id == agent_id && s.enabled)
            .cloned()
    }

    fn build_custom_acp_adapter(&self, spec: &CustomAcpHarnessSpec) -> Arc<dyn AgentAdapter> {
        let resolved_bin = binary_in_path(&spec.binary).or_else(|| {
            let p = PathBuf::from(&spec.binary);
            p.is_file().then_some(p)
        });
        let availability = if !self.live_cli_execution || resolved_bin.is_some() {
            AgentAvailability::Ready
        } else {
            AgentAvailability::MissingCli
        };
        let models = if spec.models.is_empty() {
            vec![
                spec.default_model
                    .clone()
                    .unwrap_or_else(|| "default".to_owned()),
            ]
        } else {
            spec.models.clone()
        };
        let default_model = spec
            .default_model
            .clone()
            .or_else(|| models.first().cloned());
        let model_catalog = models
            .iter()
            .map(|m| ModelInfo {
                id: m.clone(),
                display_name: m.clone(),
                is_default: default_model.as_deref() == Some(m.as_str()),
                reasoning_efforts: vec!["medium".to_owned()],
                default_effort: Some("medium".to_owned()),
                release_date: None,
            })
            .collect();
        let mut live_modes_pair = self
            .discovered_acp_modes
            .read()
            .ok()
            .and_then(|g| g.get(&spec.id).cloned());
        if live_modes_pair.is_none()
            && self.live_cli_execution
            && let Some(ref bin_path) = resolved_bin
            && let Some(outcome) = probe_custom_acp_live(spec, bin_path)
            && !outcome.acp_modes.is_empty()
        {
            self.record_discovered_acp_modes(
                &spec.id,
                outcome.acp_modes.clone(),
                outcome.acp_current_mode_id.clone(),
            );
            live_modes_pair = Some((outcome.acp_modes, outcome.acp_current_mode_id));
        }
        let permission_schema = match live_modes_pair {
            Some((ref modes, ref cur)) => {
                permission_schema_for_harness(&spec.id, Some(modes.as_slice()), cur.as_deref())
            }
            None => permission_schema_for_harness(&spec.id, None, None),
        };
        let info = AgentInfo {
            id: spec.id.clone(),
            display_name: spec.display_name.clone(),
            binary_name: spec.binary.clone(),
            availability,
            version: Some("custom-acp".to_owned()),
            auth_source: Some("custom_acp".to_owned()),
            default_model,
            models,
            model_catalog,
            reasoning_efforts: vec!["medium".to_owned()],
            auth_methods: Vec::new(),
            active_binding: Some(AgentBinding::NativeOfficial),
            capabilities: AgentCapabilities {
                streaming: true,
                native_session_resume: true,
                tool_permissions: true,
                structured_diff: true,
                vision: false,
                cost_reporting: false,
                live_steer: false,
                mid_session_mode_switch: true,
                inline_approval_note: false,
                strict_mcp_isolation: false,
                mcp_list_changed: false,
                permission_limitation_note: None,
            },
            permission_schema,
            install_hint: Some(format!("Ensure `{}` is executable and in PATH", spec.binary)),
            login_hint: None,
            diagnostics: (availability == AgentAvailability::MissingCli)
                .then(|| format!("Custom ACP binary '{}' not found in PATH", spec.binary)),
        };

        if self.live_cli_execution
            && let Some(bin_path) = resolved_bin
        {
            Arc::new(CliStreamingAdapter::new(
                info,
                CliDialect::GenericAcp,
                bin_path,
                self.gateway.clone(),
                self.orchestration.clone(),
            ))
        } else {
            Arc::new(LocalStreamingAdapter::from_info(info, self.chunk_delay))
        }
    }

    /// Re-probe local binaries, auth status, and live dynamic model catalogs in parallel.
    pub fn refresh(&self) -> Vec<AgentInfo> {
        let mut fresh = build_discovered_adapters(
            self.live_cli_execution,
            self.chunk_delay,
            self.live_cli_execution,
            self.gateway.clone(),
            self.orchestration.clone(),
        );
        if let Ok(specs) = self.custom_acp_specs.read() {
            for spec in specs.iter().filter(|s| s.enabled) {
                fresh.push(self.build_custom_acp_adapter(spec));
            }
        }
        if let Ok(mut guard) = self.adapters.write() {
            *guard = fresh;
        }
        self.list()
    }

    /// Dynamically overlay any active Legato Gateway binding & cached live ACP modes onto `base` in 0ms.
    fn project_info(&self, mut info: AgentInfo) -> AgentInfo {
        if !info.permission_schema.discovered_live
            && let Ok(modes_guard) = self.discovered_acp_modes.read()
            && let Some((modes, cur)) = modes_guard.get(&info.id)
            && !modes.is_empty()
        {
            info.permission_schema =
                permission_schema_for_harness(&info.id, Some(modes.as_slice()), cur.as_deref());
        }
        let Some(gw) = &self.gateway else {
            return info;
        };
        if info.id == "legato-demo" {
            return info;
        }
        let binding = self
            .orchestration
            .as_ref()
            .map(|o| o.binding_for_agent(&info.id))
            .unwrap_or(AgentBinding::NativeOfficial);
        match binding {
            AgentBinding::NativeOfficial => {
                info.active_binding = Some(AgentBinding::NativeOfficial);
                info
            }
            AgentBinding::LegatoGateway {
                target_id,
                default_model,
            } => {
                info.active_binding = Some(AgentBinding::LegatoGateway {
                    target_id: target_id.clone(),
                    default_model: default_model.clone(),
                });
                let (label, target_models, target_default) =
                    resolve_gateway_target_models(gw, &target_id, default_model.as_deref());

                // An agent with a binary (or in mock/test mode) bound to an enabled Legato Gateway
                // target is immediately Ready without requiring native CLI login!
                if info.availability != AgentAvailability::MissingCli || !self.live_cli_execution {
                    info.availability = AgentAvailability::Ready;
                    info.diagnostics = None;
                }
                info.auth_source = Some(format!("legato_gateway:{label}"));
                if !target_models.is_empty() {
                    let effs = if info.reasoning_efforts.is_empty() {
                        vec!["low".to_owned(), "medium".to_owned(), "high".to_owned()]
                    } else {
                        info.reasoning_efforts.clone()
                    };
                    let chosen_default = target_default.or_else(|| target_models.first().cloned());
                    info.model_catalog = target_models
                        .iter()
                        .map(|m| ModelInfo {
                            id: m.clone(),
                            display_name: m.clone(),
                            is_default: chosen_default.as_deref() == Some(m.as_str()),
                            reasoning_efforts: effs.clone(),
                            default_effort: effs.first().cloned(),
                            release_date: None,
                        })
                        .collect();
                    info.models = target_models;
                    info.default_model = chosen_default;
                    info.reasoning_efforts = effs;
                }
                info
            }
        }
    }

    #[must_use]
    pub fn is_live_cli_enabled(&self) -> bool {
        self.live_cli_execution
    }

    #[must_use]
    pub fn list(&self) -> Vec<AgentInfo> {
        self.adapters
            .read()
            .map(|g| g.iter().map(|a| self.project_info(a.info())).collect())
            .unwrap_or_default()
    }

    #[must_use]
    pub fn info_for(&self, agent_id: &str) -> Option<AgentInfo> {
        self.list().into_iter().find(|a| a.id == agent_id)
    }

    #[must_use]
    pub fn binary_path_for(&self, agent_id: &str) -> Option<PathBuf> {
        if let Some(slot) = super::prewarm::global_harness_standby_pool().peek(agent_id)
            && slot.binary_path.is_file()
        {
            return Some(slot.binary_path);
        }
        let spec = ALL_HARNESSES.iter().find(|s| s.id == agent_id)?;
        let bin = binary_in_path(spec.binary_name)?;
        super::prewarm::global_harness_standby_pool().record_ready(agent_id, bin.clone());
        Some(bin)
    }

    #[must_use]
    pub fn count_ready(&self) -> usize {
        self.list()
            .iter()
            .filter(|a| {
                matches!(
                    a.availability,
                    AgentAvailability::Ready | AgentAvailability::Mock
                )
            })
            .count()
    }

    pub fn resolve(&self, agent_id: &str) -> Result<Arc<dyn AgentAdapter>, RpcError> {
        self.resolve_for_binding(agent_id, None)
    }

    /// Resolve an adapter taking an optional per-run `binding_override` into account.
    /// A slot backed by `LegatoGateway` is executable as long as the CLI binary is installed
    /// (even if the user never authenticated that CLI's native official account!).
    pub fn resolve_for_binding(
        &self,
        agent_id: &str,
        binding_override: Option<&AgentBinding>,
    ) -> Result<Arc<dyn AgentAdapter>, RpcError> {
        let guard = self
            .adapters
            .read()
            .map_err(|_| RpcError::new(ErrorCode::InternalError, "agent registry lock poisoned"))?;
        if let Some(adapter) = guard.iter().find(|a| a.id() == agent_id) {
            let raw = adapter.info();
            let projected = self.project_info(raw.clone());
            let gateway_override_ready =
                matches!(binding_override, Some(AgentBinding::LegatoGateway { .. }))
                    && (raw.availability != AgentAvailability::MissingCli
                        || !self.live_cli_execution);
            if gateway_override_ready
                || matches!(
                    projected.availability,
                    AgentAvailability::Ready | AgentAvailability::Mock
                )
                || self.allow_mock_fallback
            {
                return Ok(Arc::clone(adapter));
            }
            return Err(RpcError::new(
                ErrorCode::AgentUnavailable,
                format!("agent '{agent_id}' is not installed or authenticated"),
            ));
        }
        if self.allow_mock_fallback
            && let Some(demo) = guard.iter().find(|a| a.id() == "legato-demo")
        {
            return Ok(Arc::clone(demo));
        }
        Err(RpcError::new(
            ErrorCode::AgentUnavailable,
            format!("unknown agent '{agent_id}'"),
        ))
    }

    /// Check whether a specific `(agent_id, binding)` execution slot is currently runnable.
    #[must_use]
    pub fn is_slot_ready(&self, agent_id: &str, binding: &AgentBinding) -> bool {
        let Ok(guard) = self.adapters.read() else {
            return false;
        };
        let Some(adapter) = guard.iter().find(|a| a.id() == agent_id) else {
            return false;
        };
        let raw = adapter.info();
        match binding {
            AgentBinding::NativeOfficial => {
                matches!(
                    raw.availability,
                    AgentAvailability::Ready | AgentAvailability::Mock
                ) || self.allow_mock_fallback
            }
            AgentBinding::LegatoGateway { target_id, .. } => {
                let binary_ok =
                    raw.availability != AgentAvailability::MissingCli || !self.live_cli_execution;
                let target_ok = self.gateway.as_ref().is_some_and(|gw| {
                    if let Some(gid) = target_id.strip_prefix("route:") {
                        gw.vault
                            .list_routing_groups()
                            .iter()
                            .any(|g| g.id == gid && !g.members.is_empty())
                    } else {
                        gw.vault
                            .get_provider(target_id)
                            .is_some_and(|(p, _)| p.enabled)
                    }
                });
                binary_ok && target_ok
            }
        }
    }

    #[must_use]
    pub fn gateway(&self) -> Option<Arc<GatewayRuntime>> {
        self.gateway.clone()
    }

    #[must_use]
    pub fn orchestration(&self) -> Option<Arc<OrchestrationStore>> {
        self.orchestration.clone()
    }

    /// Insert or replace an adapter dynamically (used in tests for deterministic failover verification).
    pub fn register_custom(&self, adapter: Arc<dyn AgentAdapter>) {
        if let Ok(mut guard) = self.adapters.write() {
            if let Some(existing) = guard.iter_mut().find(|a| a.id() == adapter.id()) {
                *existing = adapter;
            } else {
                guard.push(adapter);
            }
        }
    }

    /// Look up the official install or login command for Magpie in-app setup.
    pub fn setup_command(&self, agent_id: &str, action: SetupAction) -> Result<String, RpcError> {
        let spec = ALL_HARNESSES
            .iter()
            .find(|s| s.id == agent_id)
            .ok_or_else(|| {
                RpcError::new(ErrorCode::NotFound, format!("unknown agent '{agent_id}'"))
            })?;
        Ok(match action {
            SetupAction::Install => spec.install_hint.to_owned(),
            SetupAction::Login => spec.login_hint.to_owned(),
        })
    }
}
