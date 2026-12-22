mod approval;
mod bridge;
mod builtins;
mod code;
mod code_schema;
mod management;
pub mod oauth;
pub mod scanner;
mod session;
pub mod store;
pub mod transport;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use legato_db::Store;
use legato_gateway::{GatewayRuntime, SecretStore};
use legato_protocol::{
    ErrorCode, McpApprovalPolicy, McpCapabilityScope, McpConfirmStdioParams, McpDeleteParams,
    McpDeleteResult, McpHealthStatus, McpListParams, McpListResult, McpPromptInfo, McpResourceInfo,
    McpServerView, McpSourceKind, McpToolInfo, McpTransportKind, McpUpsertParams, PushEvent,
    RpcError,
};
use serde_json::Value;
use tokio::sync::{Mutex, RwLock};
use uuid::Uuid;

use crate::capabilities::mcp::oauth::{McpOAuthManager, revoke_and_purge_oauth};
use crate::capabilities::mcp::store::{
    McpConfigStore, McpServerRecord, McpServerRuntimeSnapshot, compute_mcp_content_hash,
    env_secret_key, extract_pinned_version, header_secret_key, is_secret_key_name,
    oauth_client_secret_key, sanitize_slug, secret_prefix, suggest_instance_policy,
};
use crate::capabilities::mcp::transport::McpUpstreamClient;
use crate::capabilities::skill::{ActiveRunSkill, SkillHub};
pub use crate::infra::runtime_contracts::{
    DirectMcpSpec, McpRunInjection, RunMcpRegistration, ToolGrantSet,
};
use crate::infra::{AttentionBus, PolicyEvaluator};
use crate::services::{MemoryService, PatchService, ThreadService};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum InstanceScopeKey {
    Global,
    Workspace(String),
    PerRun(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct InstanceKey {
    pub(super) server_id: String,
    pub(super) scope: InstanceScopeKey,
}

#[derive(Debug, Clone)]
pub(super) struct RunMcpSession {
    pub(super) run_token: String,
    pub(super) workspace_id: String,
    pub(super) workspace_name: String,
    pub(super) workspace_root: PathBuf,
    pub(super) thread_id: String,
    pub(super) thread_title: String,
    pub(super) run_id: String,
    pub(super) node_id: String,
    pub(super) attempt_epoch: i64,
    pub(super) agent_id: String,
    pub(super) mcp_list_changed: bool,
    pub(super) slot_key: Option<String>,
    pub(super) slot_label: Option<String>,
    pub(super) original_input: String,
    pub(super) gateway_target_id: Option<String>,
    pub(super) gateway_model: Option<String>,
    pub(super) active_hub_server_ids: Vec<String>,
    pub(super) prioritized_mcps: Vec<String>,
    pub(super) unlocked_tools: Arc<RwLock<HashSet<String>>>,
    pub(super) active_skills: Vec<ActiveRunSkill>,
    pub(super) allow_similar_tools: ToolGrantSet,
    pub(super) permission_mode: legato_protocol::PermissionMode,
    pub(super) risk_tier: legato_protocol::PermissionRiskTier,
    pub(super) action_surface: legato_protocol::ActionSurface,
    pub(super) subrun_depth: u8,
}

type ListChangedLookup = Arc<dyn Fn(&str) -> bool + Send + Sync>;

impl McpServerRecord {
    fn allows_run(&self, workspace: &str, agent: &str) -> bool {
        (self.scope == McpCapabilityScope::Global
            || self.workspace_ids.iter().any(|w| w == workspace))
            && (self.harnesses.is_empty()
                || self.harnesses.iter().any(|h| h.eq_ignore_ascii_case(agent)))
    }

    fn directly_requested(&self, session: Option<&RunMcpSession>) -> bool {
        session.is_some_and(|s| s.prioritized_mcps.contains(&self.slug))
            || self.tool_policies.values().any(|p| p.enabled && p.pinned)
    }
}

fn progressive_discovery(cfg: &legato_protocol::McpDiscoveryConfig, enabled_tools: usize) -> bool {
    use legato_protocol::McpToolDiscoveryMode;
    match cfg.mode {
        McpToolDiscoveryMode::Progressive => true,
        McpToolDiscoveryMode::Eager => false,
        McpToolDiscoveryMode::Auto => enabled_tools > cfg.progressive_threshold as usize,
    }
}

/// Central Legato MCP Capability Hub inside `legatod`.
///
/// - Persists server configs in `~/.legato-v2/capabilities/mcp.json` and ALL secrets in `SecretStore`.
/// - Manages upstream connections across `stdio`, `Streamable HTTP`, and `SSE` with
///   `Global` / `Workspace` / `PerRun` instance pooling.
/// - Aggregates tools, resources, prompts, roots, progress, cancellation, logging, and `list_changed`,
///   plus progressive Skill disclosure tools (`skill_list`, `skill_read`, `skill_files`).
/// - Routes tool approvals (`Ask`), reverse `elicitation/create`, and reverse `sampling/createMessage`
///   through `AttentionBus` and `GatewayRuntime`, logging every tool call into SQLite `mcp_audit_logs`.
pub struct McpHub {
    pub(super) config_store: McpConfigStore,
    pub(super) db: Store,
    pub(super) gateway: Arc<GatewayRuntime>,
    pub(super) secrets: Arc<SecretStore>,
    pub(super) attention: Arc<AttentionBus>,
    pub(super) policy: Arc<PolicyEvaluator>,
    pub(super) skill_hub: Arc<SkillHub>,
    pub(super) threads: Arc<ThreadService>,
    pub(super) patches: Arc<PatchService>,
    pub(super) memories: Arc<MemoryService>,
    pub(super) oauth: Arc<McpOAuthManager>,
    pub(super) instances: Mutex<HashMap<InstanceKey, Arc<McpUpstreamClient>>>,
    pub(super) snapshots: RwLock<HashMap<String, McpServerRuntimeSnapshot>>,
    pub(super) run_sessions: RwLock<HashMap<String, RunMcpSession>>,
    code_registry: Arc<code::Registry>,
    list_changed_lookup: std::sync::OnceLock<ListChangedLookup>,
    pub(super) delegate_bridge:
        std::sync::OnceLock<std::sync::Weak<dyn crate::infra::SubRunDelegateBridge>>,
    pub(super) surface_policy: RwLock<legato_protocol::McpSurfacePolicy>,
}

impl std::fmt::Debug for McpHub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpHub")
            .field("config_path", &self.config_store.file_path())
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub struct McpHubDeps {
    pub db: Store,
    pub gateway: Arc<GatewayRuntime>,
    pub attention: Arc<AttentionBus>,
    pub skill_hub: Arc<SkillHub>,
    pub threads: Arc<ThreadService>,
    pub patches: Arc<PatchService>,
    pub memories: Arc<MemoryService>,
}

impl McpHub {
    pub fn open(home_dir: &Path, deps: McpHubDeps) -> Result<Arc<Self>, RpcError> {
        let config_store = McpConfigStore::open(home_dir)?;
        let secrets = Arc::clone(deps.gateway.vault.secrets());
        let policy = Arc::new(PolicyEvaluator::new(deps.db.clone()));
        Ok(Arc::new(Self {
            config_store,
            db: deps.db,
            gateway: deps.gateway,
            secrets,
            attention: deps.attention,
            policy,
            skill_hub: deps.skill_hub,
            threads: deps.threads,
            patches: deps.patches,
            memories: deps.memories,
            oauth: Arc::new(McpOAuthManager::default()),
            instances: Mutex::new(HashMap::new()),
            snapshots: RwLock::new(HashMap::new()),
            run_sessions: RwLock::new(HashMap::new()),
            code_registry: Default::default(),
            list_changed_lookup: std::sync::OnceLock::new(),
            delegate_bridge: std::sync::OnceLock::new(),
            surface_policy: RwLock::new(legato_protocol::McpSurfacePolicy::default()),
        }))
    }

    /// Resolve the registered adapter's capabilities once when each run starts.
    pub(crate) fn set_list_changed_lookup(&self, lookup: ListChangedLookup) {
        let _ = self.list_changed_lookup.set(lookup);
    }

    #[must_use]
    pub fn discovery_config(&self) -> legato_protocol::McpDiscoveryConfig {
        self.config_store.discovery_config()
    }

    pub async fn set_discovery_config(
        &self,
        cfg: legato_protocol::McpDiscoveryConfig,
    ) -> Result<legato_protocol::McpDiscoveryConfig, RpcError> {
        let store = self.config_store.clone();
        let previous = store.discovery_config();
        let saved = tokio::task::spawn_blocking(move || store.set_discovery_config(cfg))
            .await
            .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))??;
        let current = self.discovery_config();
        for session in self.run_sessions.read().await.values() {
            if !code::enabled(&current, session) {
                self.code_registry.cancel(Some(&session.run_token), None);
            }
            if session.mcp_list_changed && previous != current {
                self.notify_tool_change(session);
            }
        }
        Ok(saved)
    }

    /// Attach the L1 `SubRunDelegateBridge` as a `Weak` reference from L4 composition root
    /// so `McpHub` exposes `legato_delegate` with zero L3->L1 import or `Arc` cycle.
    pub fn attach_delegate_bridge(
        &self,
        bridge: std::sync::Weak<dyn crate::infra::SubRunDelegateBridge>,
    ) {
        let _ = self.delegate_bridge.set(bridge);
    }

    pub async fn surface_policy(&self) -> legato_protocol::McpSurfacePolicy {
        self.surface_policy.read().await.clone()
    }

    pub async fn set_surface_policy(
        &self,
        policy: legato_protocol::McpSurfacePolicy,
    ) -> legato_protocol::McpSurfacePolicy {
        *self.surface_policy.write().await = policy.clone();
        policy
    }

    /// Approve a schema-drifted MCP tool so it leaves quarantine and can be invoked again.
    pub async fn approve_tool_quarantine(
        &self,
        server_id: &str,
        tool_name: &str,
    ) -> Result<McpServerView, RpcError> {
        let rec = self.config_store.get_record(server_id).ok_or_else(|| {
            RpcError::new(
                ErrorCode::NotFound,
                format!("MCP server '{server_id}' not found"),
            )
        })?;
        self.db
            .approve_mcp_tool_quarantine(server_id, tool_name)
            .map_err(|e| RpcError::new(ErrorCode::DatabaseError, e.to_string()))?;

        // Update in-memory snapshot immediately so UI reflects cleared quarantine.
        if let Some(snap) = self.snapshots.write().await.get_mut(server_id) {
            for tool in &mut snap.tools {
                if tool.name == tool_name {
                    tool.quarantined = false;
                    tool.quarantine_reason = None;
                }
            }
        }
        let view = self.view_for_record(&rec).await;
        self.attention
            .publisher()
            .emit(PushEvent::McpStateChanged(view.clone()));
        Ok(view)
    }

    #[must_use]
    pub fn strict_harnesses(&self) -> Vec<String> {
        self.config_store.strict_harnesses()
    }

    #[must_use]
    pub fn config_path(&self) -> &Path {
        self.config_store.file_path()
    }

    pub async fn shutdown_all(&self) {
        self.drain_code().await;
        self.oauth.cancel_all().await;
        let drained: Vec<Arc<McpUpstreamClient>> = {
            let mut guard = self.instances.lock().await;
            guard.drain().map(|(_, c)| c).collect()
        };
        for client in drained {
            client.close().await;
        }
        self.run_sessions.write().await.clear();
    }

    // -----------------------------------------------------------------------
    // Lifecycle & Configuration RPCs
    // -----------------------------------------------------------------------

    pub async fn list(&self, params: McpListParams) -> McpListResult {
        let records = self.config_store.list_records();
        let snaps = self.snapshots.read().await;
        let inst_counts = self.instance_counts_by_server().await;
        let servers = records
            .iter()
            .filter(|rec| {
                if let Some(ws) = params.workspace_id.as_deref() {
                    rec.scope == McpCapabilityScope::Global
                        || rec.workspace_ids.iter().any(|w| w == ws)
                } else {
                    true
                }
            })
            .map(|rec| {
                let mut view = McpConfigStore::to_view(
                    rec,
                    snaps.get(&rec.id),
                    inst_counts.get(&rec.id).copied().unwrap_or(0),
                    &self.secrets,
                );
                self.hydrate_view_tools_from_cache(rec, &mut view);
                view
            })
            .collect();
        McpListResult {
            servers,
            strict_harnesses: self.config_store.strict_harnesses(),
        }
    }

    pub async fn upsert(&self, params: McpUpsertParams) -> Result<McpServerView, RpcError> {
        let name = params.name.trim().to_owned();
        if name.is_empty() {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "MCP server name must not be empty",
            ));
        }
        if params.transport == McpTransportKind::Stdio
            && params
                .command
                .as_deref()
                .map(str::trim)
                .is_none_or(str::is_empty)
        {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "stdio MCP server requires a non-empty command",
            ));
        }
        if params.transport != McpTransportKind::Stdio
            && params
                .url
                .as_deref()
                .map(str::trim)
                .is_none_or(|u| !u.starts_with("http://") && !u.starts_with("https://"))
        {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "Streamable HTTP / SSE MCP server requires an http:// or https:// URL",
            ));
        }

        let existing = params
            .id
            .as_deref()
            .and_then(|id| self.config_store.get_record(id));
        let server_id = existing
            .as_ref()
            .map(|e| e.id.clone())
            .or_else(|| params.id.clone().filter(|s| !s.trim().is_empty()))
            .unwrap_or_else(|| format!("mcp_{}", Uuid::new_v4().simple()));

        // Partition any accidentally-placed secret env/header keys out of plaintext config into vault.
        let mut clean_env = BTreeMap::new();
        let mut secret_env_to_store = params.secret_env.clone();
        for (k, v) in params.env {
            if is_secret_key_name(&k) {
                secret_env_to_store.insert(k, v);
            } else {
                clean_env.insert(k, v);
            }
        }
        let mut clean_headers = BTreeMap::new();
        let mut secret_headers_to_store = params.secret_headers.clone();
        for (k, v) in params.headers {
            if is_secret_key_name(&k) {
                secret_headers_to_store.insert(k, v);
            } else {
                clean_headers.insert(k, v);
            }
        }

        // Persist secret env vars & secret headers encrypted into SecretStore off the async worker.
        let mut secret_env_keys: HashSet<String> = existing
            .as_ref()
            .map(|e| e.secret_env_keys.iter().cloned().collect())
            .unwrap_or_default();
        let mut secret_header_keys: HashSet<String> = existing
            .as_ref()
            .map(|e| e.secret_header_keys.iter().cloned().collect())
            .unwrap_or_default();
        let secrets = Arc::clone(&self.secrets);
        let server_id_for_secrets = server_id.clone();
        let oauth_client_secret = params.oauth_client_secret;
        let (secret_env_keys, secret_header_keys) = tokio::task::spawn_blocking(move || {
            for (k, v) in secret_env_to_store {
                let trimmed = v.trim().to_owned();
                if trimmed.is_empty() {
                    let _ = secrets.delete(&env_secret_key(&server_id_for_secrets, &k));
                    secret_env_keys.remove(&k);
                } else {
                    secrets
                        .set(&env_secret_key(&server_id_for_secrets, &k), trimmed)
                        .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))?;
                    secret_env_keys.insert(k);
                }
            }
            for (k, v) in secret_headers_to_store {
                let trimmed = v.trim().to_owned();
                if trimmed.is_empty() {
                    let _ = secrets.delete(&header_secret_key(&server_id_for_secrets, &k));
                    secret_header_keys.remove(&k);
                } else {
                    secrets
                        .set(&header_secret_key(&server_id_for_secrets, &k), trimmed)
                        .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))?;
                    secret_header_keys.insert(k);
                }
            }
            if let Some(sec) = oauth_client_secret {
                secrets
                    .set(&oauth_client_secret_key(&server_id_for_secrets), sec)
                    .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))?;
            }
            Ok::<_, RpcError>((secret_env_keys, secret_header_keys))
        })
        .await
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;

        let mut sorted_secret_env: Vec<String> = secret_env_keys.into_iter().collect();
        sorted_secret_env.sort();
        let mut sorted_secret_headers: Vec<String> = secret_header_keys.into_iter().collect();
        sorted_secret_headers.sort();

        let command = params
            .command
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let cwd = params
            .cwd
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let url = params
            .url
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());

        let instance_policy = params
            .instance_policy
            .or_else(|| existing.as_ref().map(|e| e.instance_policy))
            .unwrap_or_else(|| {
                suggest_instance_policy(
                    &name,
                    params.transport,
                    command.as_deref(),
                    &params.args,
                    cwd.as_deref(),
                )
            });

        let pinned_version = params
            .pinned_version
            .or_else(|| extract_pinned_version(command.as_deref(), &params.args));

        let content_hash = compute_mcp_content_hash(
            params.transport,
            command.as_deref(),
            &params.args,
            cwd.as_deref(),
            url.as_deref(),
            &clean_env,
            &sorted_secret_env,
            &clean_headers,
            &sorted_secret_headers,
        );

        let source_kind = params
            .source_kind
            .or_else(|| existing.as_ref().map(|e| e.source_kind))
            .unwrap_or(McpSourceKind::Manual);

        // Security rule: stdio commands imported externally require explicit confirmation unless
        // user explicitly passed `stdio_confirmed: true` (or manually authored via form).
        let command_changed = existing
            .as_ref()
            .is_some_and(|e| e.command != command || e.args != params.args || e.cwd != cwd);
        let stdio_confirmed = if params.transport != McpTransportKind::Stdio {
            true
        } else if let Some(explicit) = params.stdio_confirmed {
            explicit
        } else if let Some(prev) = existing.as_ref()
            && !command_changed
        {
            prev.stdio_confirmed
        } else {
            source_kind == McpSourceKind::Manual
        };

        let record = McpServerRecord {
            id: server_id.clone(),
            slug: existing
                .as_ref()
                .map(|e| e.slug.clone())
                .unwrap_or_else(|| sanitize_slug(&name)),
            name,
            description: params
                .description
                .or_else(|| existing.as_ref().map(|e| e.description.clone()))
                .unwrap_or_default(),
            transport: params.transport,
            command,
            args: params.args,
            cwd,
            env: clean_env,
            secret_env_keys: sorted_secret_env,
            url,
            headers: clean_headers,
            secret_header_keys: sorted_secret_headers,
            oauth: params
                .oauth
                .or_else(|| existing.as_ref().map(|e| e.oauth.clone()))
                .unwrap_or_default(),
            instance_policy,
            direct_mode: params
                .direct_mode
                .or_else(|| existing.as_ref().map(|e| e.direct_mode))
                .unwrap_or(false),
            scope: params
                .scope
                .or_else(|| existing.as_ref().map(|e| e.scope))
                .unwrap_or(McpCapabilityScope::Global),
            workspace_ids: params
                .workspace_ids
                .or_else(|| existing.as_ref().map(|e| e.workspace_ids.clone()))
                .unwrap_or_default(),
            harnesses: params
                .harnesses
                .or_else(|| existing.as_ref().map(|e| e.harnesses.clone()))
                .unwrap_or_default(),
            enabled: params
                .enabled
                .or_else(|| existing.as_ref().map(|e| e.enabled))
                .unwrap_or(true),
            timeout_ms: params
                .timeout_ms
                .or_else(|| existing.as_ref().map(|e| e.timeout_ms))
                .unwrap_or(30_000)
                .clamp(2_000, 300_000),
            source_kind,
            source_harness: params
                .source_harness
                .or_else(|| existing.as_ref().and_then(|e| e.source_harness.clone())),
            source_path: params
                .source_path
                .or_else(|| existing.as_ref().and_then(|e| e.source_path.clone())),
            content_hash,
            stdio_confirmed,
            pinned_version,
            latest_known_version: existing
                .as_ref()
                .and_then(|e| e.latest_known_version.clone()),
            default_tool_approval: params
                .default_tool_approval
                .or_else(|| existing.as_ref().map(|e| e.default_tool_approval))
                .unwrap_or(McpApprovalPolicy::Auto),
            sampling_policy: params
                .sampling_policy
                .or_else(|| existing.as_ref().map(|e| e.sampling_policy))
                .unwrap_or(McpApprovalPolicy::Ask),
            tool_policies: existing
                .as_ref()
                .map(|e| e.tool_policies.clone())
                .unwrap_or_default(),
            created_at: existing.as_ref().map(|e| e.created_at).unwrap_or(0),
            updated_at: 0,
        };

        // Restart running instances if core connection definition changed.
        if existing
            .as_ref()
            .is_some_and(|e| e.content_hash != record.content_hash || !record.enabled)
        {
            let _ = self.stop_server_instances(&server_id).await;
        }

        let saved = self.config_store.upsert_record_async(record).await?;
        let view = self.view_for_record(&saved).await;
        self.attention
            .publisher()
            .emit(PushEvent::McpStateChanged(view.clone()));
        Ok(view)
    }

    pub async fn confirm_stdio(
        &self,
        params: McpConfirmStdioParams,
    ) -> Result<McpServerView, RpcError> {
        let mut rec = self
            .config_store
            .get_record(&params.server_id)
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::NotFound,
                    format!("MCP server '{}' not found", params.server_id),
                )
            })?;
        rec.stdio_confirmed = params.confirmed;
        if !params.confirmed {
            let _ = self.stop_server_instances(&rec.id).await;
        }
        let saved = self.config_store.upsert_record_async(rec).await?;
        let view = self.view_for_record(&saved).await;
        self.attention
            .publisher()
            .emit(PushEvent::McpStateChanged(view.clone()));
        Ok(view)
    }

    /// Complete uninstall teardown:
    /// 1. Checks workflow references (when `!force`, returns warnings without deleting).
    /// 2. Cancels in-flight OAuth & stops ALL running instances of this server.
    /// 3. Revokes OAuth token at remote RFC 7009 endpoint (best-effort).
    /// 4. Purges ALL encrypted secrets (`mcp:<server_id>:*`) from `ProviderVault`.
    /// 5. Deletes config from `capabilities/mcp.json` and clears runtime snapshots.
    pub async fn delete_server(
        &self,
        params: McpDeleteParams,
    ) -> Result<McpDeleteResult, RpcError> {
        let Some(rec) = self.config_store.get_record(&params.server_id) else {
            return Err(RpcError::new(
                ErrorCode::NotFound,
                format!("MCP server '{}' not found", params.server_id),
            ));
        };

        let rec_id = rec.id.clone();
        let rec_slug = rec.slug.clone();
        let rec_name = rec.name.clone();
        let warnings = self
            .db
            .run_read(move |s| s.find_workflows_referencing_mcp(&rec_id, &rec_slug, &rec_name))
            .await
            .map_err(RpcError::from)?;
        if !warnings.is_empty() && !params.force {
            return Ok(McpDeleteResult {
                deleted: false,
                warnings,
                stopped_instances: 0,
                cleared_secrets: 0,
                revoked_oauth: false,
            });
        }

        // 1. Stop running OAuth flow & live processes/connections.
        self.oauth.cancel(&rec.id).await;
        let stopped_instances = self.stop_server_instances(&rec.id).await;

        // 2. Revoke OAuth token before deleting encrypted secrets.
        let revoked_oauth = revoke_and_purge_oauth(&rec.id, &rec.oauth, &self.secrets).await;

        // 3. Purge every encrypted secret belonging to this server.
        let secrets = Arc::clone(&self.secrets);
        let prefix = secret_prefix(&rec.id);
        let cleared_secrets =
            tokio::task::spawn_blocking(move || secrets.delete_with_prefix(&prefix))
                .await
                .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))?
                .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))?;

        // 4. Delete from `mcp.json` & drop cached telemetry + strip from active run sessions.
        let _ = self
            .config_store
            .delete_record_async(rec.id.clone())
            .await?;
        self.snapshots.write().await.remove(&rec.id);
        let del_sid = rec.id.clone();
        let _ = self
            .db
            .run_write(move |s| s.delete_mcp_tool_schemas_for_server(&del_sid))
            .await;
        {
            let mut sessions = self.run_sessions.write().await;
            for sess in sessions.values_mut() {
                sess.active_hub_server_ids.retain(|id| id != &rec.id);
            }
        }

        // Emit deleted/disabled notification so UI refreshes cleanly.
        let mut deleted_view = McpConfigStore::to_view(&rec, None, 0, &self.secrets);
        deleted_view.enabled = false;
        deleted_view.health = McpHealthStatus::Idle;
        self.attention
            .publisher()
            .emit(PushEvent::McpStateChanged(deleted_view));

        Ok(McpDeleteResult {
            deleted: true,
            warnings,
            stopped_instances,
            cleared_secrets,
            revoked_oauth,
        })
    }

    pub(super) async fn stop_server_instances(&self, server_id: &str) -> usize {
        let to_close: Vec<Arc<McpUpstreamClient>> = {
            let mut guard = self.instances.lock().await;
            let keys: Vec<InstanceKey> = guard
                .keys()
                .filter(|k| k.server_id == server_id)
                .cloned()
                .collect();
            keys.into_iter().filter_map(|k| guard.remove(&k)).collect()
        };
        let count = to_close.len();
        for c in to_close {
            c.close().await;
        }
        count
    }

    async fn instance_counts_by_server(&self) -> HashMap<String, usize> {
        let mut counts = HashMap::new();
        let guard = self.instances.lock().await;
        for key in guard.keys() {
            *counts.entry(key.server_id.clone()).or_insert(0) += 1;
        }
        counts
    }

    pub(super) async fn view_for_record(&self, rec: &McpServerRecord) -> McpServerView {
        let snaps = self.snapshots.read().await;
        let inst_counts = self.instance_counts_by_server().await;
        let mut view = McpConfigStore::to_view(
            rec,
            snaps.get(&rec.id),
            inst_counts.get(&rec.id).copied().unwrap_or(0),
            &self.secrets,
        );
        self.hydrate_view_tools_from_cache(rec, &mut view);
        view
    }

    fn hydrate_view_tools_from_cache(&self, rec: &McpServerRecord, view: &mut McpServerView) {
        if view.tools.is_empty()
            && let Ok(cached) = self.db.list_mcp_tool_schemas_for_server(&rec.id)
        {
            view.tools = cached
                .into_iter()
                .map(|row| {
                    let pol = rec.tool_policies.get(&row.tool_name);
                    McpToolInfo {
                        namespaced_name: format!("{}__{}", rec.slug, row.tool_name),
                        name: row.tool_name,
                        description: row.description,
                        input_schema_json: row.input_schema_json,
                        enabled: pol.is_none_or(|p| p.enabled),
                        approval: pol.map_or(rec.default_tool_approval, |p| p.approval),
                        pinned: pol.is_some_and(|p| p.pinned),
                        risk_class: row.risk_class,
                        quarantined: row.quarantined,
                        quarantine_reason: row.quarantine_reason,
                        schema_hash: row.latest_hash,
                    }
                })
                .collect();
        } else {
            for tool in &mut view.tools {
                if let Some(pol) = rec.tool_policies.get(&tool.name) {
                    tool.enabled = pol.enabled;
                    tool.approval = pol.approval;
                    tool.pinned = pol.pinned;
                }
            }
        }
    }

    pub(super) fn resolve_env_with_secrets(
        &self,
        rec: &McpServerRecord,
    ) -> BTreeMap<String, String> {
        let mut env = BTreeMap::new();
        for (k, v) in &rec.env {
            env.insert(k.clone(), expand_env_indirection(v));
        }
        for key in &rec.secret_env_keys {
            if let Some(val) = self.secrets.get(&env_secret_key(&rec.id, key)) {
                env.insert(key.clone(), expand_env_indirection(&val));
            }
        }
        env
    }

    pub(super) fn resolve_headers_with_secrets(
        &self,
        rec: &McpServerRecord,
    ) -> BTreeMap<String, String> {
        let mut headers = BTreeMap::new();
        for (k, v) in &rec.headers {
            headers.insert(k.clone(), expand_env_indirection(v));
        }
        for key in &rec.secret_header_keys {
            if let Some(val) = self.secrets.get(&header_secret_key(&rec.id, key)) {
                headers.insert(key.clone(), expand_env_indirection(&val));
            }
        }
        headers
    }
}

/// Expand `${ENV_VAR}` references strictly at child-process / HTTP-header resolution time
/// without ever writing expanded secrets to config files or `ps`-visible command lines.
pub(crate) fn expand_env_indirection(raw: &str) -> String {
    if !raw.contains("${") {
        return raw.to_owned();
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        if let Some(end) = after.find('}') {
            let var_name = &after[..end];
            let valid_ident = !var_name.is_empty()
                && var_name
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
            if valid_ident && let Ok(val) = std::env::var(var_name) {
                out.push_str(&val);
            } else {
                out.push_str("${");
                out.push_str(var_name);
                out.push('}');
            }
            rest = &after[end + 1..];
        } else {
            out.push_str("${");
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

impl McpHub {
    /// A persisted catalog is enough for discovery. Execution also requires a
    /// matching fingerprint from this particular upstream connection.
    async fn refresh_tool_catalog(
        &self,
        rec: &McpServerRecord,
        client: &McpUpstreamClient,
    ) -> Result<Vec<McpToolInfo>, RpcError> {
        let mut hashes = client.tool_hashes.lock().await;
        *hashes = None;
        let raw = client.list_tools().await?;
        let mut tools = parse_tool_infos(rec, &raw);
        let server_id = rec.id.clone();
        let tools = self
            .db
            .run_write(move |db| {
                db.replace_mcp_tool_catalog(&server_id, &mut tools)?;
                Ok(tools)
            })
            .await
            .map_err(|e| RpcError::new(ErrorCode::DatabaseError, e.to_string()))?;
        *hashes = Some(
            tools
                .iter()
                .map(|t| (t.name.clone(), t.schema_hash.clone()))
                .collect(),
        );
        self.snapshots
            .write()
            .await
            .entry(rec.id.clone())
            .or_default()
            .tools
            .clone_from(&tools);
        Ok(tools)
    }
}

fn parse_tool_infos(rec: &McpServerRecord, raw: &[Value]) -> Vec<McpToolInfo> {
    raw.iter()
        .filter_map(|t| {
            let name = t.get("name").and_then(Value::as_str)?.to_owned();
            let description = t
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let input_schema_json = t
                .get("inputSchema")
                .map(|s| serde_json::to_string(s).unwrap_or_else(|_| "{}".to_owned()))
                .unwrap_or_else(|| "{}".to_owned());
            let risk_class =
                crate::infra::classify_mcp_tool_risk(&name, &description, &input_schema_json);
            let schema_hash = crate::infra::canonical_mcp_tool_schema_hash(
                &name,
                &description,
                &input_schema_json,
            );
            let policy = rec.tool_policies.get(&name);
            Some(McpToolInfo {
                namespaced_name: format!("{}__{name}", rec.slug),
                name,
                description,
                input_schema_json,
                enabled: policy.is_none_or(|p| p.enabled),
                approval: policy.map_or(rec.default_tool_approval, |p| p.approval),
                pinned: policy.is_some_and(|p| p.pinned),
                risk_class,
                quarantined: false,
                quarantine_reason: None,
                schema_hash,
            })
        })
        .collect()
}

pub(super) fn parse_resource_infos(rec: &McpServerRecord, raw: &[Value]) -> Vec<McpResourceInfo> {
    raw.iter()
        .filter_map(|r| {
            let uri = r.get("uri").and_then(Value::as_str)?.to_owned();
            let name = r
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(&uri)
                .to_owned();
            Some(McpResourceInfo {
                namespaced_uri: encode_namespaced_uri(&rec.slug, &uri),
                uri,
                name,
                description: r
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                mime_type: r.get("mimeType").and_then(Value::as_str).map(str::to_owned),
            })
        })
        .collect()
}

pub(super) fn parse_prompt_infos(rec: &McpServerRecord, raw: &[Value]) -> Vec<McpPromptInfo> {
    raw.iter()
        .filter_map(|p| {
            let name = p.get("name").and_then(Value::as_str)?.to_owned();
            Some(McpPromptInfo {
                namespaced_name: format!("{}__{name}", rec.slug),
                name,
                description: p
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            })
        })
        .collect()
}

#[must_use]
pub fn encode_namespaced_uri(slug: &str, original_uri: &str) -> String {
    let mut encoded = String::with_capacity(original_uri.len());
    for b in original_uri.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            encoded.push(char::from(b));
        } else {
            use std::fmt::Write as _;
            let _ = write!(&mut encoded, "%{b:02X}");
        }
    }
    format!("legato-mcp://{slug}/{encoded}")
}

#[must_use]
pub fn decode_namespaced_uri(uri: &str) -> Option<(String, String)> {
    let rest = uri.strip_prefix("legato-mcp://")?;
    let (slug, encoded) = rest.split_once('/')?;
    if slug.is_empty() || encoded.is_empty() {
        return None;
    }
    let bytes = encoded.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex_str, 16)
        {
            out.push(val);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some((slug.to_owned(), String::from_utf8_lossy(&out).into_owned()))
}

#[cfg(test)]
mod env_indirection_tests {
    use super::expand_env_indirection;

    #[test]
    fn expands_host_env_and_preserves_unknown_placeholders() {
        if let Ok(home) = std::env::var("HOME") {
            assert_eq!(
                expand_env_indirection("dir=${HOME}/bin"),
                format!("dir={home}/bin")
            );
        }
        assert_eq!(
            expand_env_indirection("Keep ${LEGATO_UNSET_VAR_XYZ_999}"),
            "Keep ${LEGATO_UNSET_VAR_XYZ_999}"
        );
        assert_eq!(
            expand_env_indirection("plain text without braces"),
            "plain text without braces"
        );
    }
}
