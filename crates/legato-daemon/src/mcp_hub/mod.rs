pub mod oauth;
pub mod scanner;
pub mod store;
pub mod transport;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use http::{Method, Request};
use http_body_util::{BodyExt, Full};
use legato_db::{NewAttentionItem, Store};
use legato_gateway::GatewayRuntime;
use legato_protocol::{
    AttentionDecisionAction, AttentionKind, AttentionOption, AttentionSummaryState, ErrorCode,
    McpApprovalPolicy, McpAuditListParams, McpAuditListResult, McpBridgeNotificationEvent,
    McpCapabilityScope, McpConfirmStdioParams, McpDeleteParams, McpDeleteResult, McpHealthStatus,
    McpImportJsonParams, McpImportJsonResult, McpInstancePolicy, McpListParams, McpListResult,
    McpOAuthRevokeParams, McpOAuthSessionView, McpOAuthStartParams, McpOAuthStatus, McpParseJsonParams, McpParseJsonResult, McpPromptInfo, McpResourceInfo,
    McpScanNativeParams, McpScanNativeResult, McpServerView, McpSetScopeParams,
    McpSetStrictModeParams, McpSetToolPolicyParams, McpSourceKind, McpStrictModeResult,
    McpTestParams, McpTestResult, McpToolInfo, McpToolPolicy, McpToolsParams, McpToolsResult,
    McpTransportKind, McpUpsertParams, MemoryKind, MemoryListParams, MemoryScope, MemorySource,
    MemoryState, NoteDeliveryMode, PushEvent, RpcError, RuleScope,
};
use serde_json::{Value, json};
use tokio::sync::{Mutex, RwLock};
use uuid::Uuid;

use crate::attention_bus::AttentionBus;
use crate::mcp_hub::oauth::{
    McpOAuthManager, get_valid_oauth_access_token, revoke_and_purge_oauth,
};
use crate::mcp_hub::scanner::{
    native_fingerprints_for_harness, read_native_mcp_spec_for_import, scan_native_mcp_servers,
};
use crate::mcp_hub::store::{
    McpConfigStore, McpServerRecord, McpServerRuntimeSnapshot, compute_mcp_content_hash,
    env_secret_key, extract_pinned_version, header_secret_key, is_secret_key_name,
    oauth_client_secret_key, parse_mcp_json_text, sanitize_slug, secret_prefix,
    suggest_instance_policy,
};
use crate::mcp_hub::transport::{McpClientCallbacks, McpUpstreamClient, build_http_client};
use crate::skill_hub::{ActiveRunSkill, SkillHub};

/// Shared thread/run-scoped `(server_id, tool_name)` approval grants carried across failover.
pub type ToolGrantSet = Arc<Mutex<HashSet<(String, String)>>>;

/// Direct-mode MCP server descriptor (used only as explicit per-server exception when
/// `direct_mode == true`; secrets are resolved strictly for this single process injection).
#[derive(Debug, Clone)]
pub struct DirectMcpSpec {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub transport: McpTransportKind,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub cwd: Option<String>,
    pub env: BTreeMap<String, String>,
    pub url: Option<String>,
    pub headers: BTreeMap<String, String>,
}

/// Process-scoped MCP injection descriptor attached to a single `AdapterRunRequest`.
#[derive(Debug, Clone)]
pub struct McpRunInjection {
    pub run_token: String,
    pub hub_server_name: String,
    pub hub_command: String,
    pub hub_args: Vec<String>,
    pub direct_servers: Vec<DirectMcpSpec>,
    pub strict_mode: bool,
    pub deduped_native_names: Vec<String>,
    /// Compact progressive-disclosure Skills system prompt (names + 1-line summaries ONLY).
    pub skill_prompt_section: Option<String>,
}

/// Metadata passed by `RunEngine` when registering an active run with `McpHub`.
#[derive(Debug, Clone)]
pub struct RunMcpRegistration {
    pub workspace_id: String,
    pub workspace_name: String,
    pub workspace_root: PathBuf,
    pub thread_id: String,
    pub thread_title: String,
    pub run_id: String,
    pub node_id: String,
    pub agent_id: String,
    pub slot_key: Option<String>,
    pub slot_label: Option<String>,
    pub original_input: String,
    pub gateway_target_id: Option<String>,
    pub gateway_model: Option<String>,
    pub socket_path: PathBuf,
    pub hub_binary_override: Option<PathBuf>,
    pub user_home_override: Option<PathBuf>,
    /// Optional carried-over session grants from a previous slot during failover handoff.
    pub carry_over_grants: Option<ToolGrantSet>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum InstanceScopeKey {
    Global,
    Workspace(String),
    PerRun(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct InstanceKey {
    server_id: String,
    scope: InstanceScopeKey,
}

#[derive(Debug, Clone)]
struct RunMcpSession {
    run_token: String,
    workspace_id: String,
    workspace_name: String,
    workspace_root: PathBuf,
    thread_id: String,
    thread_title: String,
    run_id: String,
    node_id: String,
    agent_id: String,
    slot_key: Option<String>,
    slot_label: Option<String>,
    original_input: String,
    gateway_target_id: Option<String>,
    gateway_model: Option<String>,
    active_hub_server_ids: Vec<String>,
    active_skills: Vec<ActiveRunSkill>,
    allow_similar_tools: ToolGrantSet,
}

/// Central Legato MCP Capability Hub inside `legatod`.
///
/// - Persists server configs in `~/.legato-v2/capabilities/mcp.json` and ALL secrets in `ProviderVault`.
/// - Manages upstream connections across `stdio`, `Streamable HTTP`, and `SSE` with
///   `Global` / `Workspace` / `PerRun` instance pooling.
/// - Aggregates tools, resources, prompts, roots, progress, cancellation, logging, and `list_changed`,
///   plus progressive Skill disclosure tools (`skill_list`, `skill_read`, `skill_files`).
/// - Routes tool approvals (`Ask`), reverse `elicitation/create`, and reverse `sampling/createMessage`
///   through `AttentionBus` and `GatewayRuntime`, logging every tool call into SQLite `mcp_audit_logs`.
pub struct McpHub {
    config_store: McpConfigStore,
    db: Store,
    gateway: Arc<GatewayRuntime>,
    attention: Arc<AttentionBus>,
    skill_hub: Arc<SkillHub>,
    oauth: Arc<McpOAuthManager>,
    instances: Mutex<HashMap<InstanceKey, Arc<McpUpstreamClient>>>,
    snapshots: RwLock<HashMap<String, McpServerRuntimeSnapshot>>,
    run_sessions: RwLock<HashMap<String, RunMcpSession>>,
}

impl std::fmt::Debug for McpHub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpHub")
            .field("config_path", &self.config_store.file_path())
            .finish_non_exhaustive()
    }
}

impl McpHub {
    pub fn open(
        home_dir: &Path,
        db: Store,
        gateway: Arc<GatewayRuntime>,
        attention: Arc<AttentionBus>,
        skill_hub: Arc<SkillHub>,
    ) -> Result<Arc<Self>, RpcError> {
        let config_store = McpConfigStore::open(home_dir)?;
        Ok(Arc::new(Self {
            config_store,
            db,
            gateway,
            attention,
            skill_hub,
            oauth: Arc::new(McpOAuthManager::default()),
            instances: Mutex::new(HashMap::new()),
            snapshots: RwLock::new(HashMap::new()),
            run_sessions: RwLock::new(HashMap::new()),
        }))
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
                McpConfigStore::to_view(
                    rec,
                    snaps.get(&rec.id),
                    inst_counts.get(&rec.id).copied().unwrap_or(0),
                    &self.gateway.vault,
                )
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
                "MCP Server 名称不能为空",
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
                "stdio 类型的 MCP Server 必须提供 command",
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
                "Streamable HTTP / SSE 类型的 MCP Server 必须提供 http(s):// URL",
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

        // Persist secret env vars & secret headers encrypted into ProviderVault.
        let mut secret_env_keys: HashSet<String> = existing
            .as_ref()
            .map(|e| e.secret_env_keys.iter().cloned().collect())
            .unwrap_or_default();
        for (k, v) in secret_env_to_store {
            let trimmed = v.trim().to_owned();
            if trimmed.is_empty() {
                let _ = self.gateway.vault.delete_secret(&env_secret_key(&server_id, &k));
                secret_env_keys.remove(&k);
            } else {
                self.gateway
                    .vault
                    .set_secret(&env_secret_key(&server_id, &k), trimmed)
                    .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))?;
                secret_env_keys.insert(k);
            }
        }
        let mut secret_header_keys: HashSet<String> = existing
            .as_ref()
            .map(|e| e.secret_header_keys.iter().cloned().collect())
            .unwrap_or_default();
        for (k, v) in secret_headers_to_store {
            let trimmed = v.trim().to_owned();
            if trimmed.is_empty() {
                let _ = self
                    .gateway
                    .vault
                    .delete_secret(&header_secret_key(&server_id, &k));
                secret_header_keys.remove(&k);
            } else {
                self.gateway
                    .vault
                    .set_secret(&header_secret_key(&server_id, &k), trimmed)
                    .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))?;
                secret_header_keys.insert(k);
            }
        }
        if let Some(sec) = params.oauth_client_secret {
            self.gateway
                .vault
                .set_secret(&oauth_client_secret_key(&server_id), sec)
                .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))?;
        }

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
        let command_changed = existing.as_ref().is_some_and(|e| {
            e.command != command || e.args != params.args || e.cwd != cwd
        });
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

        let saved = self.config_store.upsert_record(record)?;
        let view = self.view_for_record(&saved).await;
        self.attention
            .publisher()
            .emit(PushEvent::McpStateChanged(view.clone()));
        Ok(view)
    }

    pub async fn confirm_stdio(&self, params: McpConfirmStdioParams) -> Result<McpServerView, RpcError> {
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
        let saved = self.config_store.upsert_record(rec)?;
        let view = self.view_for_record(&saved).await;
        self.attention
            .publisher()
            .emit(PushEvent::McpStateChanged(view.clone()));
        Ok(view)
    }

    pub fn parse_json(&self, params: McpParseJsonParams) -> Result<McpParseJsonResult, RpcError> {
        let (entries, warnings) = parse_mcp_json_text(&params.json_text)?;
        Ok(McpParseJsonResult {
            drafts: entries.into_iter().map(|e| e.draft).collect(),
            warnings,
        })
    }

    pub async fn import_json(
        &self,
        params: McpImportJsonParams,
    ) -> Result<McpImportJsonResult, RpcError> {
        let (entries, warnings) = parse_mcp_json_text(&params.json_text)?;
        let mut servers = Vec::new();
        let scope = params.scope.unwrap_or(McpCapabilityScope::Global);
        let workspace_ids = match (scope, params.workspace_id.clone()) {
            (McpCapabilityScope::Workspace, Some(ws)) => vec![ws],
            _ => Vec::new(),
        };
        let source_kind = params.source_kind.unwrap_or(McpSourceKind::PastedJson);

        for entry in entries {
            let existing_id = self
                .config_store
                .find_by_name(&entry.draft.name)
                .map(|r| r.id);
            let view = self
                .upsert(McpUpsertParams {
                    id: existing_id,
                    name: entry.draft.name,
                    description: None,
                    transport: entry.draft.transport,
                    command: entry.draft.command,
                    args: entry.draft.args,
                    cwd: entry.draft.cwd,
                    env: entry.draft.env,
                    secret_env: entry.secret_env,
                    url: entry.draft.url,
                    headers: entry.draft.headers,
                    secret_headers: entry.secret_headers,
                    oauth: None,
                    oauth_client_secret: None,
                    instance_policy: Some(entry.draft.suggested_instance_policy),
                    direct_mode: Some(false),
                    scope: Some(scope),
                    workspace_ids: Some(workspace_ids.clone()),
                    harnesses: None,
                    enabled: Some(true),
                    timeout_ms: None,
                    source_kind: Some(source_kind),
                    source_harness: params.source_harness.clone(),
                    source_path: params.source_path.clone(),
                    stdio_confirmed: Some(
                        entry.draft.transport != McpTransportKind::Stdio || params.confirm_stdio,
                    ),
                    pinned_version: entry.draft.pinned_version,
                    default_tool_approval: None,
                    sampling_policy: None,
                })
                .await?;
            servers.push(view);
        }

        Ok(McpImportJsonResult { servers, warnings })
    }

    /// Complete uninstall teardown:
    /// 1. Checks workflow references (when `!force`, returns warnings without deleting).
    /// 2. Cancels in-flight OAuth & stops ALL running instances of this server.
    /// 3. Revokes OAuth token at remote RFC 7009 endpoint (best-effort).
    /// 4. Purges ALL encrypted secrets (`mcp:<server_id>:*`) from `ProviderVault`.
    /// 5. Deletes config from `capabilities/mcp.json` and clears runtime snapshots.
    pub async fn delete_server(&self, params: McpDeleteParams) -> Result<McpDeleteResult, RpcError> {
        let Some(rec) = self.config_store.get_record(&params.server_id) else {
            return Err(RpcError::new(
                ErrorCode::NotFound,
                format!("MCP server '{}' not found", params.server_id),
            ));
        };

        let warnings = self
            .db
            .find_workflows_referencing_mcp(&rec.id, &rec.slug, &rec.name)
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

        // 2. Revoke OAuth token before deleting vault secrets.
        let revoked_oauth =
            revoke_and_purge_oauth(&rec.id, &rec.oauth, &self.gateway.vault).await;

        // 3. Purge every vault secret belonging to this server.
        let cleared_secrets = self
            .gateway
            .vault
            .delete_secrets_with_prefix(&secret_prefix(&rec.id))
            .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))?;

        // 4. Delete from `mcp.json` & drop cached telemetry + strip from active run sessions.
        let _ = self.config_store.delete_record(&rec.id)?;
        self.snapshots.write().await.remove(&rec.id);
        {
            let mut sessions = self.run_sessions.write().await;
            for sess in sessions.values_mut() {
                sess.active_hub_server_ids.retain(|id| id != &rec.id);
            }
        }

        // Emit deleted/disabled notification so UI refreshes cleanly.
        let mut deleted_view = McpConfigStore::to_view(&rec, None, 0, &self.gateway.vault);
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

    pub async fn test_server(
        self: &Arc<Self>,
        params: McpTestParams,
    ) -> Result<McpTestResult, RpcError> {
        let rec = self
            .config_store
            .get_record(&params.server_id)
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::NotFound,
                    format!("MCP server '{}' not found", params.server_id),
                )
            })?;

        if rec.transport == McpTransportKind::Stdio && !rec.stdio_confirmed {
            let err_msg = "该 stdio MCP Server 尚未确认完整启动命令，请先确认后再测试连接".to_owned();
            return Ok(McpTestResult {
                ok: false,
                latency_ms: 0,
                protocol_version: None,
                server_name: None,
                server_version: None,
                tools: Vec::new(),
                resources: Vec::new(),
                prompts: Vec::new(),
                error: Some(err_msg),
            });
        }

        let started = Instant::now();
        let workspace_root = params
            .workspace_id
            .as_deref()
            .and_then(|wid| self.db.get_workspace(wid).ok())
            .map(|w| PathBuf::from(w.root_path));

        // Force fresh handshake during explicit test.
        let _ = self.stop_server_instances(&rec.id).await;

        let connect_res = self
            .get_or_connect_instance(
                &rec,
                params.workspace_id.as_deref(),
                workspace_root.as_deref(),
                None,
            )
            .await;

        match connect_res {
            Ok(client) => {
                let init = client.initialize_info().await;
                let raw_tools = client.list_tools().await.unwrap_or_default();
                let raw_resources = client.list_resources().await.unwrap_or_default();
                let raw_prompts = client.list_prompts().await.unwrap_or_default();

                let tools = parse_tool_infos(&rec, &raw_tools);
                let resources = parse_resource_infos(&rec, &raw_resources);
                let prompts = parse_prompt_infos(&rec, &raw_prompts);

                let snap = McpServerRuntimeSnapshot {
                    health: McpHealthStatus::Ready,
                    health_error: None,
                    protocol_version: init.as_ref().map(|i| i.protocol_version.clone()),
                    server_version: init.as_ref().and_then(|i| i.server_version.clone()),
                    tools: tools.clone(),
                    resources: resources.clone(),
                    prompts: prompts.clone(),
                    oauth_status: None,
                };
                self.snapshots.write().await.insert(rec.id.clone(), snap);
                let view = self.view_for_record(&rec).await;
                self.attention
                    .publisher()
                    .emit(PushEvent::McpStateChanged(view));

                // Clean up ephemeral test instance if policy is PerRun.
                if rec.instance_policy == McpInstancePolicy::PerRun {
                    let _ = self.stop_server_instances(&rec.id).await;
                }

                Ok(McpTestResult {
                    ok: true,
                    latency_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(0),
                    protocol_version: init.as_ref().map(|i| i.protocol_version.clone()),
                    server_name: init.as_ref().and_then(|i| i.server_name.clone()),
                    server_version: init.as_ref().and_then(|i| i.server_version.clone()),
                    tools,
                    resources,
                    prompts,
                    error: None,
                })
            }
            Err(err) => {
                let oauth_status = if err.code == ErrorCode::Unauthorized {
                    Some(McpOAuthStatus::Unauthorized)
                } else {
                    None
                };
                self.snapshots.write().await.insert(
                    rec.id.clone(),
                    McpServerRuntimeSnapshot {
                        health: McpHealthStatus::Error,
                        health_error: Some(err.detail.clone()),
                        oauth_status,
                        ..Default::default()
                    },
                );
                let view = self.view_for_record(&rec).await;
                self.attention
                    .publisher()
                    .emit(PushEvent::McpStateChanged(view));

                Ok(McpTestResult {
                    ok: false,
                    latency_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(0),
                    protocol_version: None,
                    server_name: None,
                    server_version: None,
                    tools: Vec::new(),
                    resources: Vec::new(),
                    prompts: Vec::new(),
                    error: Some(err.detail),
                })
            }
        }
    }

    pub async fn list_tools(&self, params: McpToolsParams) -> McpToolsResult {
        let list = self
            .list(McpListParams {
                workspace_id: params.workspace_id,
            })
            .await;
        let mut tools = Vec::new();
        for srv in list.servers {
            if let Some(target_id) = params.server_id.as_deref()
                && srv.id != target_id
            {
                continue;
            }
            tools.extend(srv.tools);
        }
        McpToolsResult { tools }
    }

    pub async fn set_tool_policy(
        &self,
        params: McpSetToolPolicyParams,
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
        let entry = rec
            .tool_policies
            .entry(params.tool_name.clone())
            .or_insert_with(|| McpToolPolicy {
                enabled: true,
                approval: rec.default_tool_approval,
            });
        if let Some(en) = params.enabled {
            entry.enabled = en;
        }
        if let Some(app) = params.approval {
            entry.approval = app;
        }
        let saved = self.config_store.upsert_record(rec)?;
        let view = self.view_for_record(&saved).await;
        self.attention
            .publisher()
            .emit(PushEvent::McpStateChanged(view.clone()));
        Ok(view)
    }

    pub async fn set_scope(&self, params: McpSetScopeParams) -> Result<McpServerView, RpcError> {
        let mut rec = self
            .config_store
            .get_record(&params.server_id)
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::NotFound,
                    format!("MCP server '{}' not found", params.server_id),
                )
            })?;
        rec.scope = params.scope;
        rec.workspace_ids = params.workspace_ids;
        if let Some(harnesses) = params.harnesses {
            rec.harnesses = harnesses;
        }
        if let Some(enabled) = params.enabled {
            rec.enabled = enabled;
            if !enabled {
                let _ = self.stop_server_instances(&rec.id).await;
            }
        }
        if let Some(direct) = params.direct_mode {
            rec.direct_mode = direct;
        }
        if let Some(policy) = params.instance_policy {
            if rec.instance_policy != policy {
                let _ = self.stop_server_instances(&rec.id).await;
            }
            rec.instance_policy = policy;
        }
        let saved = self.config_store.upsert_record(rec)?;
        let view = self.view_for_record(&saved).await;
        self.attention
            .publisher()
            .emit(PushEvent::McpStateChanged(view.clone()));
        Ok(view)
    }

    pub fn set_strict_mode(
        &self,
        params: McpSetStrictModeParams,
    ) -> Result<McpStrictModeResult, RpcError> {
        let strict_harnesses = self
            .config_store
            .set_strict_harness(&params.harness_id, params.strict)?;
        Ok(McpStrictModeResult { strict_harnesses })
    }

    pub async fn start_oauth(
        &self,
        params: McpOAuthStartParams,
    ) -> Result<McpOAuthSessionView, RpcError> {
        let mut rec = self
            .config_store
            .get_record(&params.server_id)
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::NotFound,
                    format!("MCP server '{}' not found", params.server_id),
                )
            })?;
        let url = rec.url.clone().ok_or_else(|| {
            RpcError::new(
                ErrorCode::InvalidParams,
                "只有远程 Streamable HTTP / SSE MCP Server 支持 OAuth 授权",
            )
        })?;
        if !rec.oauth.enabled {
            rec.oauth.enabled = true;
            let _ = self.config_store.upsert_record(rec.clone())?;
        }
        self.oauth
            .start_flow(
                rec.id,
                url,
                rec.oauth,
                Arc::clone(&self.gateway.vault),
                self.attention.publisher().clone(),
                params.open_browser.unwrap_or(true),
            )
            .await
    }

    pub async fn revoke_oauth(
        &self,
        params: McpOAuthRevokeParams,
    ) -> Result<McpServerView, RpcError> {
        let rec = self
            .config_store
            .get_record(&params.server_id)
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::NotFound,
                    format!("MCP server '{}' not found", params.server_id),
                )
            })?;
        self.oauth.cancel(&rec.id).await;
        let _ = self.stop_server_instances(&rec.id).await;
        let _ = revoke_and_purge_oauth(&rec.id, &rec.oauth, &self.gateway.vault).await;
        if let Some(snap) = self.snapshots.write().await.get_mut(&rec.id) {
            snap.oauth_status = Some(if rec.oauth.enabled {
                McpOAuthStatus::Unauthorized
            } else {
                McpOAuthStatus::None
            });
        }
        let view = self.view_for_record(&rec).await;
        self.attention
            .publisher()
            .emit(PushEvent::McpStateChanged(view.clone()));
        Ok(view)
    }

    pub fn audit_list(&self, params: McpAuditListParams) -> Result<McpAuditListResult, RpcError> {
        let entries = self
            .db
            .list_mcp_audit_logs(
                params.server_id.as_deref(),
                params.workspace_id.as_deref(),
                params.run_id.as_deref(),
                params.limit.unwrap_or(100),
            )
            .map_err(RpcError::from)?;
        Ok(McpAuditListResult { entries })
    }

    pub fn scan_native(
        &self,
        params: McpScanNativeParams,
        user_home_override: Option<&Path>,
    ) -> McpScanNativeResult {
        let records = self.config_store.list_records();
        let ws_path = params.workspace_root.as_deref().map(Path::new);
        let entries = scan_native_mcp_servers(&records, ws_path, user_home_override);
        McpScanNativeResult { entries }
    }

    /// Import one detected native/project MCP entry into Legato (copying secrets into vault).
    pub async fn import_native_item(
        &self,
        item: &legato_protocol::CapabilityMcpImportItem,
        scope: Option<McpCapabilityScope>,
        workspace_id: Option<String>,
        confirm_stdio: bool,
        conflict_action: legato_protocol::CapabilityConflictAction,
    ) -> Result<Option<McpServerView>, RpcError> {
        let path = Path::new(&item.source_path);
        let Some((draft, secret_env, secret_headers)) =
            read_native_mcp_spec_for_import(path, &item.name)
        else {
            return Err(RpcError::new(
                ErrorCode::NotFound,
                format!(
                    "native MCP server '{}' not found in '{}'",
                    item.name, item.source_path
                ),
            ));
        };

        let existing = self
            .config_store
            .list_records()
            .into_iter()
            .find(|r| {
                r.name.eq_ignore_ascii_case(&draft.name)
                    || r.slug.eq_ignore_ascii_case(&draft.name)
                    || r.content_hash == draft.content_hash
            });

        if let Some(ref prev) = existing
            && (prev.content_hash == draft.content_hash
                || conflict_action == legato_protocol::CapabilityConflictAction::KeepCurrent)
        {
            return Ok(None);
        }

        let target_scope = scope.unwrap_or(if item.is_project_level && workspace_id.is_some() {
            McpCapabilityScope::Workspace
        } else {
            McpCapabilityScope::Global
        });
        let workspace_ids = if target_scope == McpCapabilityScope::Workspace {
            workspace_id.into_iter().collect()
        } else {
            Vec::new()
        };

        let view = self
            .upsert(McpUpsertParams {
                id: existing.map(|r| r.id),
                name: draft.name,
                description: None,
                transport: draft.transport,
                command: draft.command,
                args: draft.args,
                cwd: draft.cwd,
                env: draft.env,
                secret_env,
                url: draft.url,
                headers: draft.headers,
                secret_headers,
                oauth: None,
                oauth_client_secret: None,
                instance_policy: Some(draft.suggested_instance_policy),
                direct_mode: Some(false),
                scope: Some(target_scope),
                workspace_ids: Some(workspace_ids),
                harnesses: None,
                enabled: Some(true),
                timeout_ms: None,
                source_kind: Some(if item.is_project_level {
                    McpSourceKind::ProjectFile
                } else {
                    McpSourceKind::Imported
                }),
                source_harness: Some(item.harness_id.clone()),
                source_path: Some(item.source_path.clone()),
                stdio_confirmed: Some(confirm_stdio || draft.transport != McpTransportKind::Stdio),
                pinned_version: draft.pinned_version,
                default_tool_approval: None,
                sampling_policy: None,
            })
            .await?;

        Ok(Some(view))
    }

    // -----------------------------------------------------------------------
    // Per-Run Registration, Dedup, Strict Mode & Failover Handoff Continuity
    // -----------------------------------------------------------------------

    /// Assemble the exact MCP capability set for one Harness run:
    /// - Filters enabled servers matching scope (Global / Workspace) & Harness allowlist & stdio confirmation.
    /// - Applies native deduplication when strict mode is off (identical `(name, content_hash)` skipped).
    /// - Splits Hub-aggregated servers vs `direct_mode` exceptions.
    /// - Registers an ephemeral `run_token` for `legatod mcp --socket <sock> --run <token>`.
    pub async fn prepare_run_injection(&self, reg: RunMcpRegistration) -> McpRunInjection {
        let strict_mode = self.config_store.is_strict_harness(&reg.agent_id);
        let native_fps = if strict_mode {
            Vec::new()
        } else {
            native_fingerprints_for_harness(
                &reg.agent_id,
                Some(&reg.workspace_root),
                reg.user_home_override.as_deref(),
            )
        };

        let records = self.config_store.list_records();
        let mut active_hub_server_ids = Vec::new();
        let mut direct_servers = Vec::new();
        let mut deduped_native_names = Vec::new();

        for rec in records {
            if !rec.enabled {
                continue;
            }
            if rec.transport == McpTransportKind::Stdio && !rec.stdio_confirmed {
                continue;
            }
            if rec.scope == McpCapabilityScope::Workspace
                && !rec.workspace_ids.iter().any(|w| w == &reg.workspace_id)
            {
                continue;
            }
            if !rec.harnesses.is_empty()
                && !rec
                    .harnesses
                    .iter()
                    .any(|h| h.eq_ignore_ascii_case(&reg.agent_id))
            {
                continue;
            }

            // Dedup rule (when strict_mode == false): skip if native Harness already has the
            // exact same server name AND canonical content hash.
            if !strict_mode
                && native_fps.iter().any(|(n, h)| {
                    (n.eq_ignore_ascii_case(&rec.name) || n.eq_ignore_ascii_case(&rec.slug))
                        && h == &rec.content_hash
                })
            {
                deduped_native_names.push(rec.name.clone());
                continue;
            }

            if rec.direct_mode {
                let env = self.resolve_env_with_secrets(&rec);
                let headers = self.resolve_headers_with_secrets(&rec);
                direct_servers.push(DirectMcpSpec {
                    id: rec.id,
                    slug: rec.slug,
                    name: rec.name,
                    transport: rec.transport,
                    command: rec.command,
                    args: rec.args,
                    cwd: rec.cwd,
                    env,
                    url: rec.url,
                    headers,
                });
            } else {
                active_hub_server_ids.push(rec.id);
            }
        }

        let active_skills = self.skill_hub.resolve_active_skills_for_run(
            &reg.agent_id,
            &reg.workspace_id,
            &reg.workspace_root,
            strict_mode,
            reg.user_home_override.as_deref(),
        );
        let skill_prompt_section = SkillHub::build_progressive_disclosure_prompt(&active_skills);

        let run_token = format!("mcprun_{}", Uuid::new_v4().simple());
        let grants = reg
            .carry_over_grants
            .unwrap_or_else(|| Arc::new(Mutex::new(HashSet::new())));
        let session = RunMcpSession {
            run_token: run_token.clone(),
            workspace_id: reg.workspace_id,
            workspace_name: reg.workspace_name,
            workspace_root: reg.workspace_root,
            thread_id: reg.thread_id,
            thread_title: reg.thread_title,
            run_id: reg.run_id,
            node_id: reg.node_id,
            agent_id: reg.agent_id,
            slot_key: reg.slot_key,
            slot_label: reg.slot_label,
            original_input: reg.original_input,
            gateway_target_id: reg.gateway_target_id,
            gateway_model: reg.gateway_model,
            active_hub_server_ids,
            active_skills,
            allow_similar_tools: grants,
        };
        self.run_sessions
            .write()
            .await
            .insert(run_token.clone(), session);

        let hub_command = resolve_mcp_bridge_binary(reg.hub_binary_override.as_deref());
        let hub_args = vec![
            "mcp".to_owned(),
            "--socket".to_owned(),
            reg.socket_path.display().to_string(),
            "--run".to_owned(),
            run_token.clone(),
        ];

        McpRunInjection {
            run_token,
            hub_server_name: "legato_hub".to_owned(),
            hub_command,
            hub_args,
            direct_servers,
            strict_mode,
            deduped_native_names,
            skill_prompt_section,
        }
    }

    /// Retrieve the live `allow_similar_tools` grant set for a run token so a failover handoff
    /// (e.g., Claude -> Codex) seamlessly preserves both the capability set and prior approvals.
    pub async fn grants_for_run(&self, run_token: &str) -> Option<ToolGrantSet> {
        self.run_sessions
            .read()
            .await
            .get(run_token)
            .map(|s| Arc::clone(&s.allow_similar_tools))
    }

    /// Active Hub server IDs attached to a run token (useful for inspection & handoff tests).
    pub async fn active_servers_for_run(&self, run_token: &str) -> Vec<String> {
        self.run_sessions
            .read()
            .await
            .get(run_token)
            .map(|s| s.active_hub_server_ids.clone())
            .unwrap_or_default()
    }

    /// Active Skill slugs attached to a run token (useful for inspection & handoff continuity tests).
    pub async fn active_skills_for_run(&self, run_token: &str) -> Vec<String> {
        self.run_sessions
            .read()
            .await
            .get(run_token)
            .map(|s| s.active_skills.iter().map(|sk| sk.slug.clone()).collect())
            .unwrap_or_default()
    }

    /// Cleanly release a finished run token and terminate any `PerRun` MCP server instances.
    pub async fn release_run_session(&self, run_token: &str) {
        self.run_sessions.write().await.remove(run_token);
        let to_close: Vec<Arc<McpUpstreamClient>> = {
            let mut guard = self.instances.lock().await;
            let keys: Vec<InstanceKey> = guard
                .keys()
                .filter(|k| matches!(&k.scope, InstanceScopeKey::PerRun(tok) if tok == run_token))
                .cloned()
                .collect();
            keys.into_iter().filter_map(|k| guard.remove(&k)).collect()
        };
        for client in to_close {
            client.close().await;
        }
    }

    // -----------------------------------------------------------------------
    // Downstream Aggregated MCP Server Protocol (`mcp.bridge_rpc`)
    // -----------------------------------------------------------------------

    /// Handle one MCP JSON-RPC 2.0 request/notification arriving from a `legatod mcp --run <token>`
    /// stdio relay process (or standalone `legato mcp` without `--run`).
    pub async fn handle_bridge_rpc(
        self: &Arc<Self>,
        run_token: Option<&str>,
        req: &Value,
    ) -> Option<Value> {
        let method = req.get("method").and_then(Value::as_str).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

        // Notifications (no `id`):
        let Some(id) = req.get("id").cloned() else {
            match method {
                "notifications/cancelled" => {
                    self.forward_cancellation(run_token, &params).await;
                }
                "notifications/roots/list_changed" => {
                    self.forward_roots_changed(run_token).await;
                }
                _ => {}
            }
            return None;
        };

        let result: Result<Value, (i32, String)> = match method {
            "initialize" => Ok(json!({
                "protocolVersion": crate::mcp_hub::transport::MCP_PROTOCOL_VERSION,
                "capabilities": {
                    "tools": { "listChanged": true },
                    "resources": { "subscribe": true, "listChanged": true },
                    "prompts": { "listChanged": true },
                    "logging": {}
                },
                "serverInfo": {
                    "name": "legato_hub",
                    "version": env!("CARGO_PKG_VERSION")
                }
            })),
            "ping" => Ok(json!({})),
            "tools/list" => self.bridge_list_tools(run_token).await,
            "tools/call" => self.bridge_call_tool(run_token, &params).await,
            "resources/list" => self.bridge_list_resources(run_token).await,
            "resources/templates/list" => self.bridge_list_resource_templates(run_token).await,
            "resources/read" => self.bridge_read_resource(run_token, &params).await,
            "resources/subscribe" => self.bridge_subscribe_resource(run_token, &params, true).await,
            "resources/unsubscribe" => self.bridge_subscribe_resource(run_token, &params, false).await,
            "prompts/list" => self.bridge_list_prompts(run_token).await,
            "prompts/get" => self.bridge_get_prompt(run_token, &params).await,
            "logging/setLevel" => self.bridge_set_logging_level(run_token, &params).await,
            other => Err((-32601, format!("unknown MCP method '{other}'"))),
        };

        Some(match result {
            Ok(val) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": val
            }),
            Err((code, message)) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": code, "message": message }
            }),
        })
    }

    async fn resolve_active_records(&self, run_token: Option<&str>) -> (Option<RunMcpSession>, Vec<McpServerRecord>) {
        if let Some(tok) = run_token
            && let Some(sess) = self.run_sessions.read().await.get(tok).cloned()
        {
            let records = sess
                .active_hub_server_ids
                .iter()
                .filter_map(|id| self.config_store.get_record(id))
                .filter(|r| r.enabled && (r.transport != McpTransportKind::Stdio || r.stdio_confirmed))
                .collect();
            return (Some(sess), records);
        }
        // Standalone `legato mcp` without `--run`: expose all globally enabled confirmed Hub servers.
        let records = self
            .config_store
            .list_records()
            .into_iter()
            .filter(|r| {
                r.enabled
                    && !r.direct_mode
                    && r.scope == McpCapabilityScope::Global
                    && (r.transport != McpTransportKind::Stdio || r.stdio_confirmed)
            })
            .collect();
        (None, records)
    }

    async fn bridge_list_tools(
        self: &Arc<Self>,
        run_token: Option<&str>,
    ) -> Result<Value, (i32, String)> {
        let mut aggregated = builtin_legato_context_tools();
        aggregated.extend(SkillHub::built_in_skill_tool_defs());
        let (sess, records) = self.resolve_active_records(run_token).await;

        for rec in records {
            let Ok(client) = self
                .get_or_connect_instance(
                    &rec,
                    sess.as_ref().map(|s| s.workspace_id.as_str()),
                    sess.as_ref().map(|s| s.workspace_root.as_path()),
                    sess.as_ref(),
                )
                .await
            else {
                continue;
            };
            let Ok(raw_tools) = client.list_tools().await else {
                continue;
            };
            for mut tool in raw_tools {
                let Some(raw_name) = tool.get("name").and_then(Value::as_str).map(str::to_owned)
                else {
                    continue;
                };
                if rec
                    .tool_policies
                    .get(&raw_name)
                    .is_some_and(|p| !p.enabled)
                {
                    continue;
                }
                let namespaced = format!("{}__{raw_name}", rec.slug);
                if let Some(obj) = tool.as_object_mut() {
                    obj.insert("name".to_owned(), Value::String(namespaced));
                }
                aggregated.push(tool);
            }
        }

        Ok(json!({ "tools": aggregated }))
    }

    async fn bridge_call_tool(
        self: &Arc<Self>,
        run_token: Option<&str>,
        params: &Value,
    ) -> Result<Value, (i32, String)> {
        let namespaced = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| (-32602, "missing tool name".to_owned()))?;
        let arguments = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let progress_token = params.pointer("/_meta/progressToken").cloned();

        // Built-in `legato_*` context tools (with active run session context for memory tools).
        let run_session = match run_token {
            Some(tok) => self.run_sessions.read().await.get(tok).cloned(),
            None => None,
        };
        if let Some(builtin_res) =
            self.try_dispatch_builtin_tool(namespaced, &arguments, run_session.as_ref())
        {
            return builtin_res;
        }

        // Built-in progressive Skill disclosure tools (`skill_list`, `skill_read`, `skill_files`).
        if matches!(namespaced, "skill_list" | "skill_read" | "skill_files") {
            let active_skills = if let Some(tok) = run_token
                && let Some(sess) = self.run_sessions.read().await.get(tok).cloned()
            {
                sess.active_skills
            } else {
                self.skill_hub.global_active_skills()
            };
            return SkillHub::execute_skill_tool(namespaced, &arguments, &active_skills);
        }

        let (server_slug, raw_tool_name) = namespaced.split_once("__").ok_or_else(|| {
            (-32601, format!("unknown MCP tool '{namespaced}'"))
        })?;

        let (sess, records) = self.resolve_active_records(run_token).await;
        let rec = records
            .into_iter()
            .find(|r| r.slug == server_slug)
            .ok_or_else(|| {
                (
                    -32601,
                    format!("MCP server '{server_slug}' is not active for this run"),
                )
            })?;

        let args_json = serde_json::to_string(&arguments).unwrap_or_else(|_| "{}".to_owned());
        let policy_entry = rec.tool_policies.get(raw_tool_name);
        let enabled = policy_entry.is_none_or(|p| p.enabled);
        let approval_policy = policy_entry.map_or(rec.default_tool_approval, |p| p.approval);

        if !enabled {
            let _ = self.record_audit(
                &rec,
                raw_tool_name,
                namespaced,
                sess.as_ref(),
                approval_policy,
                "denied_disabled",
                None,
                &args_json,
                true,
                Some("tool disabled by policy"),
                0,
            );
            return Err((
                -32000,
                format!("MCP tool '{namespaced}' is disabled in Legato Capability Hub"),
            ));
        }

        // Enforce tool approval policy (`Auto` / `Ask` / `Deny`).
        let mut approval_outcome = "auto_allowed".to_owned();
        let mut attention_item_id: Option<String> = None;

        match approval_policy {
            McpApprovalPolicy::Auto => {}
            McpApprovalPolicy::Deny => {
                let _ = self.record_audit(
                    &rec,
                    raw_tool_name,
                    namespaced,
                    sess.as_ref(),
                    approval_policy,
                    "denied_by_policy",
                    None,
                    &args_json,
                    true,
                    Some("tool denied by policy"),
                    0,
                );
                return Err((
                    -32000,
                    format!("MCP tool '{namespaced}' is denied by Legato approval policy"),
                ));
            }
            McpApprovalPolicy::Ask => {
                let already_granted = if let Some(s) = sess.as_ref() {
                    s.allow_similar_tools
                        .lock()
                        .await
                        .contains(&(rec.id.clone(), raw_tool_name.to_owned()))
                } else {
                    false
                };

                if already_granted {
                    approval_outcome = "approved_similar_cached".to_owned();
                } else {
                    let (approved, granted_similar, item_id) = self
                        .request_mcp_tool_approval(
                            &rec,
                            raw_tool_name,
                            namespaced,
                            &args_json,
                            sess.as_ref(),
                        )
                        .await?;
                    attention_item_id = Some(item_id);
                    if !approved {
                        let _ = self.record_audit(
                            &rec,
                            raw_tool_name,
                            namespaced,
                            sess.as_ref(),
                            approval_policy,
                            "denied_by_user",
                            attention_item_id.as_deref(),
                            &args_json,
                            true,
                            Some("user denied MCP tool invocation"),
                            0,
                        );
                        return Err((
                            -32000,
                            format!("用户拒绝执行 MCP 工具 '{namespaced}'"),
                        ));
                    }
                    if granted_similar {
                        if let Some(s) = sess.as_ref() {
                            s.allow_similar_tools
                                .lock()
                                .await
                                .insert((rec.id.clone(), raw_tool_name.to_owned()));
                        }
                        approval_outcome = "approved_similar".to_owned();
                    } else {
                        approval_outcome = "approved_once".to_owned();
                    }
                }
            }
        }

        let started = Instant::now();
        let client = self
            .get_or_connect_instance(
                &rec,
                sess.as_ref().map(|s| s.workspace_id.as_str()),
                sess.as_ref().map(|s| s.workspace_root.as_path()),
                sess.as_ref(),
            )
            .await
            .map_err(|e| (-32000, e.detail))?;

        let call_res = client
            .call_tool(raw_tool_name, arguments, progress_token)
            .await;
        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(0);

        match call_res {
            Ok(val) => {
                let is_err = val
                    .get("isError")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let err_text = if is_err {
                    val.pointer("/content/0/text")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                } else {
                    None
                };
                let _ = self.record_audit(
                    &rec,
                    raw_tool_name,
                    namespaced,
                    sess.as_ref(),
                    approval_policy,
                    &approval_outcome,
                    attention_item_id.as_deref(),
                    &args_json,
                    is_err,
                    err_text.as_deref(),
                    duration_ms,
                );
                Ok(val)
            }
            Err(err) => {
                let _ = self.record_audit(
                    &rec,
                    raw_tool_name,
                    namespaced,
                    sess.as_ref(),
                    approval_policy,
                    &approval_outcome,
                    attention_item_id.as_deref(),
                    &args_json,
                    true,
                    Some(&err.detail),
                    duration_ms,
                );
                Err((-32000, err.detail))
            }
        }
    }

    async fn bridge_list_resources(
        self: &Arc<Self>,
        run_token: Option<&str>,
    ) -> Result<Value, (i32, String)> {
        let mut out = Vec::new();
        let (sess, records) = self.resolve_active_records(run_token).await;
        for rec in records {
            let Ok(client) = self
                .get_or_connect_instance(
                    &rec,
                    sess.as_ref().map(|s| s.workspace_id.as_str()),
                    sess.as_ref().map(|s| s.workspace_root.as_path()),
                    sess.as_ref(),
                )
                .await
            else {
                continue;
            };
            let Ok(items) = client.list_resources().await else {
                continue;
            };
            for mut r in items {
                if let Some(orig_uri) = r.get("uri").and_then(Value::as_str).map(str::to_owned) {
                    let ns_uri = encode_namespaced_uri(&rec.slug, &orig_uri);
                    if let Some(obj) = r.as_object_mut() {
                        obj.insert("uri".to_owned(), Value::String(ns_uri));
                    }
                    out.push(r);
                }
            }
        }
        Ok(json!({ "resources": out }))
    }

    async fn bridge_list_resource_templates(
        self: &Arc<Self>,
        run_token: Option<&str>,
    ) -> Result<Value, (i32, String)> {
        let mut out = Vec::new();
        let (sess, records) = self.resolve_active_records(run_token).await;
        for rec in records {
            let Ok(client) = self
                .get_or_connect_instance(
                    &rec,
                    sess.as_ref().map(|s| s.workspace_id.as_str()),
                    sess.as_ref().map(|s| s.workspace_root.as_path()),
                    sess.as_ref(),
                )
                .await
            else {
                continue;
            };
            let Ok(items) = client.list_resource_templates().await else {
                continue;
            };
            for mut r in items {
                if let Some(orig) = r
                    .get("uriTemplate")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                {
                    let ns = encode_namespaced_uri(&rec.slug, &orig);
                    if let Some(obj) = r.as_object_mut() {
                        obj.insert("uriTemplate".to_owned(), Value::String(ns));
                    }
                    out.push(r);
                }
            }
        }
        Ok(json!({ "resourceTemplates": out }))
    }

    async fn bridge_read_resource(
        self: &Arc<Self>,
        run_token: Option<&str>,
        params: &Value,
    ) -> Result<Value, (i32, String)> {
        let uri = params
            .get("uri")
            .and_then(Value::as_str)
            .ok_or_else(|| (-32602, "missing resource uri".to_owned()))?;
        let (slug, orig_uri) = decode_namespaced_uri(uri).ok_or_else(|| {
            (
                -32602,
                format!("expected namespaced resource uri legato-mcp://<server>/<uri>, got '{uri}'"),
            )
        })?;
        let (sess, records) = self.resolve_active_records(run_token).await;
        let rec = records
            .into_iter()
            .find(|r| r.slug == slug)
            .ok_or_else(|| (-32601, format!("MCP server '{slug}' not active")))?;
        let client = self
            .get_or_connect_instance(
                &rec,
                sess.as_ref().map(|s| s.workspace_id.as_str()),
                sess.as_ref().map(|s| s.workspace_root.as_path()),
                sess.as_ref(),
            )
            .await
            .map_err(|e| (-32000, e.detail))?;
        client
            .read_resource(&orig_uri)
            .await
            .map_err(|e| (-32000, e.detail))
    }

    async fn bridge_subscribe_resource(
        self: &Arc<Self>,
        run_token: Option<&str>,
        params: &Value,
        subscribe: bool,
    ) -> Result<Value, (i32, String)> {
        let uri = params
            .get("uri")
            .and_then(Value::as_str)
            .ok_or_else(|| (-32602, "missing resource uri".to_owned()))?;
        let (slug, orig_uri) = decode_namespaced_uri(uri)
            .ok_or_else(|| (-32602, format!("invalid namespaced resource uri '{uri}'")))?;
        let (sess, records) = self.resolve_active_records(run_token).await;
        let rec = records
            .into_iter()
            .find(|r| r.slug == slug)
            .ok_or_else(|| (-32601, format!("MCP server '{slug}' not active")))?;
        let client = self
            .get_or_connect_instance(
                &rec,
                sess.as_ref().map(|s| s.workspace_id.as_str()),
                sess.as_ref().map(|s| s.workspace_root.as_path()),
                sess.as_ref(),
            )
            .await
            .map_err(|e| (-32000, e.detail))?;
        let res = if subscribe {
            client.subscribe_resource(&orig_uri).await
        } else {
            client.unsubscribe_resource(&orig_uri).await
        };
        res.map_err(|e| (-32000, e.detail))
    }

    async fn bridge_list_prompts(
        self: &Arc<Self>,
        run_token: Option<&str>,
    ) -> Result<Value, (i32, String)> {
        let mut out = Vec::new();
        let (sess, records) = self.resolve_active_records(run_token).await;
        for rec in records {
            let Ok(client) = self
                .get_or_connect_instance(
                    &rec,
                    sess.as_ref().map(|s| s.workspace_id.as_str()),
                    sess.as_ref().map(|s| s.workspace_root.as_path()),
                    sess.as_ref(),
                )
                .await
            else {
                continue;
            };
            let Ok(items) = client.list_prompts().await else {
                continue;
            };
            for mut p in items {
                if let Some(orig) = p.get("name").and_then(Value::as_str).map(str::to_owned) {
                    if let Some(obj) = p.as_object_mut() {
                        obj.insert("name".to_owned(), Value::String(format!("{}__{orig}", rec.slug)));
                    }
                    out.push(p);
                }
            }
        }
        Ok(json!({ "prompts": out }))
    }

    async fn bridge_get_prompt(
        self: &Arc<Self>,
        run_token: Option<&str>,
        params: &Value,
    ) -> Result<Value, (i32, String)> {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| (-32602, "missing prompt name".to_owned()))?;
        let arguments = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let (slug, orig) = name
            .split_once("__")
            .ok_or_else(|| (-32601, format!("unknown MCP prompt '{name}'")))?;
        let (sess, records) = self.resolve_active_records(run_token).await;
        let rec = records
            .into_iter()
            .find(|r| r.slug == slug)
            .ok_or_else(|| (-32601, format!("MCP server '{slug}' not active")))?;
        let client = self
            .get_or_connect_instance(
                &rec,
                sess.as_ref().map(|s| s.workspace_id.as_str()),
                sess.as_ref().map(|s| s.workspace_root.as_path()),
                sess.as_ref(),
            )
            .await
            .map_err(|e| (-32000, e.detail))?;
        client
            .get_prompt(orig, arguments)
            .await
            .map_err(|e| (-32000, e.detail))
    }

    async fn bridge_set_logging_level(
        self: &Arc<Self>,
        run_token: Option<&str>,
        params: &Value,
    ) -> Result<Value, (i32, String)> {
        let level = params
            .get("level")
            .and_then(Value::as_str)
            .unwrap_or("info");
        let (sess, records) = self.resolve_active_records(run_token).await;
        for rec in records {
            if let Ok(client) = self
                .get_or_connect_instance(
                    &rec,
                    sess.as_ref().map(|s| s.workspace_id.as_str()),
                    sess.as_ref().map(|s| s.workspace_root.as_path()),
                    sess.as_ref(),
                )
                .await
            {
                let _ = client.set_logging_level(level).await;
            }
        }
        Ok(json!({}))
    }

    async fn forward_cancellation(&self, run_token: Option<&str>, params: &Value) {
        let Some(req_id) = params.get("requestId").cloned() else {
            return;
        };
        let reason = params.get("reason").and_then(Value::as_str);
        let clients: Vec<Arc<McpUpstreamClient>> = {
            let guard = self.instances.lock().await;
            guard
                .iter()
                .filter(|(k, _)| match (&k.scope, run_token) {
                    (InstanceScopeKey::PerRun(tok), Some(rt)) => tok == rt,
                    (InstanceScopeKey::Global | InstanceScopeKey::Workspace(_), _) => true,
                    _ => false,
                })
                .map(|(_, c)| Arc::clone(c))
                .collect()
        };
        for c in clients {
            let _ = c.cancel_request(req_id.clone(), reason).await;
        }
    }

    async fn forward_roots_changed(&self, run_token: Option<&str>) {
        let ws_id = if let Some(rt) = run_token {
            self.run_sessions
                .read()
                .await
                .get(rt)
                .map(|s| s.workspace_id.clone())
        } else {
            None
        };
        let clients: Vec<Arc<McpUpstreamClient>> = {
            let guard = self.instances.lock().await;
            guard
                .iter()
                .filter(|(k, _)| match (&k.scope, ws_id.as_deref(), run_token) {
                    (InstanceScopeKey::PerRun(tok), _, Some(rt)) => tok == rt,
                    (InstanceScopeKey::Workspace(w), Some(target), _) => w == target,
                    (InstanceScopeKey::Global, _, _) => true,
                    _ => false,
                })
                .map(|(_, c)| Arc::clone(c))
                .collect()
        };
        for c in clients {
            let _ = c.notify_roots_changed().await;
        }
    }

    // -----------------------------------------------------------------------
    // Approval (`AttentionKind::McpToolApproval`), Sampling & Elicitation
    // -----------------------------------------------------------------------

    async fn request_mcp_tool_approval(
        &self,
        rec: &McpServerRecord,
        raw_tool_name: &str,
        namespaced: &str,
        args_json: &str,
        sess: Option<&RunMcpSession>,
    ) -> Result<(bool, bool, String), (i32, String)> {
        let (ws_id, ws_name, thread_id, thread_title) =
            self.resolve_attention_scope(sess).map_err(|e| (-32000, e.detail))?;

        let (item, rx) = self
            .attention
            .raise_blocking_with_waiter(
                NewAttentionItem {
                    kind: AttentionKind::McpToolApproval,
                    workspace_id: ws_id,
                    workspace_name: ws_name,
                    thread_id,
                    thread_title,
                    run_id: sess.map(|s| s.run_id.clone()),
                    node_id: sess.map(|s| s.node_id.clone()),
                    agent_id: sess.map(|s| s.agent_id.clone()),
                    slot_key: sess.and_then(|s| s.slot_key.clone()),
                    slot_label: sess.and_then(|s| s.slot_label.clone()),
                    group_key: sess.map(|s| s.run_id.clone()),
                    title: format!("MCP {} · {}", rec.name, raw_tool_name),
                    question: format!(
                        "允许通过 MCP Server「{}」调用工具 `{}` 吗？",
                        rec.name, raw_tool_name
                    ),
                    consequence: format!("调用命名空间工具 `{namespaced}`，结果将返回给当前执行者。"),
                    evidence_json: json!({
                        "tool_name": namespaced,
                        "server_id": rec.id,
                        "server_name": rec.name,
                        "raw_tool": raw_tool_name,
                        "arguments": serde_json::from_str::<Value>(args_json).unwrap_or_else(|_| json!({}))
                    })
                    .to_string(),
                    options: vec![
                        AttentionOption {
                            id: "allow".to_owned(),
                            label: "允许本次".to_owned(),
                            description: None,
                            action: Some("allow".to_owned()),
                            high_impact: false,
                        },
                        AttentionOption {
                            id: "allow_similar".to_owned(),
                            label: "本会话同类放行".to_owned(),
                            description: Some(format!("本次运行内不再询问 {namespaced}")),
                            action: Some("allow_similar".to_owned()),
                            high_impact: false,
                        },
                        AttentionOption {
                            id: "deny".to_owned(),
                            label: "拒绝".to_owned(),
                            description: None,
                            action: Some("deny".to_owned()),
                            high_impact: false,
                        },
                    ],
                    original_input: sess
                        .map(|s| s.original_input.clone())
                        .unwrap_or_else(|| format!("MCP tool call: {namespaced}")),
                    summary: None,
                    summary_state: AttentionSummaryState::None,
                    resolver_ref: Some(rec.id.clone()),
                },
                false,
            )
            .await
            .map_err(|e| (-32000, e.detail))?;

        let item_id = item.id.clone();
        match rx.await {
            Ok(envelope) => {
                let (approved, similar) = match envelope.decision.action {
                    AttentionDecisionAction::Allow => (true, false),
                    AttentionDecisionAction::AllowSimilar => (true, true),
                    _ => (false, false),
                };
                let _ = envelope.ack_tx.send(Ok(NoteDeliveryMode::None));
                Ok((approved, similar, item_id))
            }
            Err(_) => Ok((false, false, item_id)),
        }
    }

    async fn handle_reverse_sampling(
        self: &Arc<Self>,
        rec: &McpServerRecord,
        params: Value,
        sess: Option<RunMcpSession>,
    ) -> Result<Value, (i32, String)> {
        match rec.sampling_policy {
            McpApprovalPolicy::Deny => {
                return Err((
                    -32000,
                    format!("MCP Server '{}' 的 sampling 请求已被策略拒绝", rec.name),
                ));
            }
            McpApprovalPolicy::Ask => {
                let (ws_id, ws_name, thread_id, thread_title) = self
                    .resolve_attention_scope(sess.as_ref())
                    .map_err(|e| (-32000, e.detail))?;
                let preview = params
                    .pointer("/messages/0/content/text")
                    .and_then(Value::as_str)
                    .unwrap_or("请求通过 Legato 网关生成模型补全");
                let (_item, rx) = self
                    .attention
                    .raise_blocking_with_waiter(
                        NewAttentionItem {
                            kind: AttentionKind::McpSampling,
                            workspace_id: ws_id,
                            workspace_name: ws_name,
                            thread_id,
                            thread_title,
                            run_id: sess.as_ref().map(|s| s.run_id.clone()),
                            node_id: sess.as_ref().map(|s| s.node_id.clone()),
                            agent_id: sess.as_ref().map(|s| s.agent_id.clone()),
                            slot_key: sess.as_ref().and_then(|s| s.slot_key.clone()),
                            slot_label: sess.as_ref().and_then(|s| s.slot_label.clone()),
                            group_key: sess.as_ref().map(|s| s.run_id.clone()),
                            title: format!("MCP 采样请求 · {}", rec.name),
                            question: format!(
                                "MCP Server「{}」发起模型采样（sampling/createMessage），是否允许经 Legato 网关执行？",
                                rec.name
                            ),
                            consequence: "将消耗 Legato 网关所配模型源的 1 次调用额度。".to_owned(),
                            evidence_json: json!({
                                "server_name": rec.name,
                                "preview": preview,
                                "sampling_request": params
                            })
                            .to_string(),
                            options: vec![
                                AttentionOption {
                                    id: "allow".to_owned(),
                                    label: "允许经网关采样".to_owned(),
                                    description: None,
                                    action: Some("allow".to_owned()),
                                    high_impact: false,
                                },
                                AttentionOption {
                                    id: "deny".to_owned(),
                                    label: "拒绝".to_owned(),
                                    description: None,
                                    action: Some("deny".to_owned()),
                                    high_impact: false,
                                },
                            ],
                            original_input: sess
                                .as_ref()
                                .map(|s| s.original_input.clone())
                                .unwrap_or_else(|| preview.to_owned()),
                            summary: None,
                            summary_state: AttentionSummaryState::None,
                            resolver_ref: Some(rec.id.clone()),
                        },
                        false,
                    )
                    .await
                    .map_err(|e| (-32000, e.detail))?;

                let approved = match rx.await {
                    Ok(env) => {
                        let ok = matches!(
                            env.decision.action,
                            AttentionDecisionAction::Allow | AttentionDecisionAction::AllowSimilar
                        );
                        let _ = env.ack_tx.send(Ok(NoteDeliveryMode::None));
                        ok
                    }
                    Err(_) => false,
                };
                if !approved {
                    return Err((-32000, "用户拒绝了 MCP sampling 请求".to_owned()));
                }
            }
            McpApprovalPolicy::Auto => {}
        }

        // Route sampling/createMessage directly through Legato's embedded AI Gateway!
        let (target_id, default_model) = self
            .resolve_sampling_gateway_target(sess.as_ref())
            .ok_or_else(|| {
                (
                    -32000,
                    "未配置任何启用的 Legato 网关服务商，无法执行 MCP sampling/createMessage"
                        .to_owned(),
                )
            })?;

        let requested_model = params
            .pointer("/modelPreferences/hints/0/name")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or(default_model);

        let mut messages = Vec::new();
        if let Some(sys) = params.get("systemPrompt").and_then(Value::as_str)
            && !sys.trim().is_empty()
        {
            messages.push(json!({ "role": "system", "content": sys }));
        }
        if let Some(arr) = params.get("messages").and_then(Value::as_array) {
            for m in arr {
                let role = m.get("role").and_then(Value::as_str).unwrap_or("user");
                let text = m
                    .pointer("/content/text")
                    .and_then(Value::as_str)
                    .or_else(|| m.get("content").and_then(Value::as_str))
                    .unwrap_or("");
                messages.push(json!({ "role": role, "content": text }));
            }
        }
        let max_tokens = params
            .get("maxTokens")
            .and_then(Value::as_u64)
            .unwrap_or(1024);

        let endpoint = format!(
            "{}/v1/chat/completions",
            self.gateway.target_base_url(&target_id)
        );
        let req_body = json!({
            "model": requested_model,
            "messages": messages,
            "max_tokens": max_tokens,
            "stream": false
        });
        let http = build_http_client().map_err(|e| (-32000, e.detail))?;
        let http_req = Request::builder()
            .method(Method::POST)
            .uri(&endpoint)
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {}", self.gateway.token))
            .body(Full::new(Bytes::from(
                serde_json::to_vec(&req_body).unwrap_or_default(),
            )))
            .map_err(|e| (-32000, e.to_string()))?;

        let resp = tokio::time::timeout(Duration::from_secs(60), http.request(http_req))
            .await
            .map_err(|_| (-32000, "Legato Gateway sampling request timed out".to_owned()))?
            .map_err(|e| (-32000, format!("Legato Gateway sampling failed: {e}")))?;

        let status = resp.status();
        let bytes = resp
            .into_body()
            .collect()
            .await
            .map_err(|e| (-32000, e.to_string()))?
            .to_bytes();
        if !status.is_success() {
            return Err((
                -32000,
                format!(
                    "Legato Gateway returned HTTP {}: {}",
                    status.as_u16(),
                    String::from_utf8_lossy(&bytes).trim()
                ),
            ));
        }

        let val: Value = serde_json::from_slice(&bytes).map_err(|e| (-32000, e.to_string()))?;
        let content_text = val
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let model_used = val
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or(&requested_model)
            .to_owned();
        let stop_reason = val
            .pointer("/choices/0/finish_reason")
            .and_then(Value::as_str)
            .unwrap_or("endTurn")
            .to_owned();

        Ok(json!({
            "role": "assistant",
            "content": {
                "type": "text",
                "text": content_text
            },
            "model": model_used,
            "stopReason": stop_reason
        }))
    }

    async fn handle_reverse_elicitation(
        self: &Arc<Self>,
        rec: &McpServerRecord,
        params: Value,
        sess: Option<RunMcpSession>,
    ) -> Result<Value, (i32, String)> {
        let (ws_id, ws_name, thread_id, thread_title) = self
            .resolve_attention_scope(sess.as_ref())
            .map_err(|e| (-32000, e.detail))?;

        let message = params
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("MCP Server 需要你补充信息")
            .to_owned();
        let schema = params
            .get("requestedSchema")
            .cloned()
            .unwrap_or_else(|| json!({}));

        // Extract enum options & primary property name from JSON Schema so the Inbox renders
        // crisp selectable options whenever available.
        let mut primary_field = "value".to_owned();
        let mut options = Vec::new();
        if let Some(props) = schema.get("properties").and_then(Value::as_object)
            && let Some((first_key, first_spec)) = props.iter().next()
        {
            primary_field = first_key.clone();
            if let Some(enum_vals) = first_spec.get("enum").and_then(Value::as_array) {
                for ev in enum_vals {
                    if let Some(s) = ev.as_str() {
                        options.push(AttentionOption {
                            id: s.to_owned(),
                            label: s.to_owned(),
                            description: first_spec
                                .get("description")
                                .and_then(Value::as_str)
                                .map(str::to_owned),
                            action: Some("answer".to_owned()),
                            high_impact: false,
                        });
                    }
                }
            }
        }

        let (_item, rx) = self
            .attention
            .raise_blocking_with_waiter(
                NewAttentionItem {
                    kind: AttentionKind::McpElicitation,
                    workspace_id: ws_id,
                    workspace_name: ws_name,
                    thread_id,
                    thread_title,
                    run_id: sess.as_ref().map(|s| s.run_id.clone()),
                    node_id: sess.as_ref().map(|s| s.node_id.clone()),
                    agent_id: sess.as_ref().map(|s| s.agent_id.clone()),
                    slot_key: sess.as_ref().and_then(|s| s.slot_key.clone()),
                    slot_label: sess.as_ref().and_then(|s| s.slot_label.clone()),
                    group_key: sess.as_ref().map(|s| s.run_id.clone()),
                    title: format!("MCP 信息补充 · {}", rec.name),
                    question: message.clone(),
                    consequence: format!(
                        "你的答复将直接返回给 MCP Server「{}」以继续当前工具执行。",
                        rec.name
                    ),
                    evidence_json: json!({
                        "server_name": rec.name,
                        "requestedSchema": schema
                    })
                    .to_string(),
                    options,
                    original_input: sess
                        .as_ref()
                        .map(|s| s.original_input.clone())
                        .unwrap_or(message),
                    summary: None,
                    summary_state: AttentionSummaryState::None,
                    resolver_ref: Some(rec.id.clone()),
                },
                true,
            )
            .await
            .map_err(|e| (-32000, e.detail))?;

        match rx.await {
            Ok(env) => {
                let _ = env.ack_tx.send(Ok(NoteDeliveryMode::InlineWithResponse));
                match env.decision.action {
                    AttentionDecisionAction::Deny => Ok(json!({ "action": "decline" })),
                    AttentionDecisionAction::Answer | AttentionDecisionAction::Allow => {
                        let raw_val = env
                            .decision
                            .answer_text
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                            .or_else(|| env.decision.selected_option_ids.first().cloned())
                            .or_else(|| env.decision.note.clone())
                            .unwrap_or_default();
                        // If user supplied a JSON object matching the full schema, pass it directly.
                        let content = if raw_val.starts_with('{')
                            && let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw_val)
                        {
                            Value::Object(map)
                        } else {
                            let mut map = serde_json::Map::new();
                            map.insert(primary_field, Value::String(raw_val));
                            Value::Object(map)
                        };
                        Ok(json!({
                            "action": "accept",
                            "content": content
                        }))
                    }
                    _ => Ok(json!({ "action": "cancel" })),
                }
            }
            Err(_) => Ok(json!({ "action": "cancel" })),
        }
    }

    // -----------------------------------------------------------------------
    // Internal Instance Pool & Helpers
    // -----------------------------------------------------------------------

    async fn get_or_connect_instance(
        self: &Arc<Self>,
        rec: &McpServerRecord,
        workspace_id: Option<&str>,
        workspace_root: Option<&Path>,
        sess: Option<&RunMcpSession>,
    ) -> Result<Arc<McpUpstreamClient>, RpcError> {
        if rec.transport == McpTransportKind::Stdio && !rec.stdio_confirmed {
            return Err(RpcError::new(
                ErrorCode::Unauthorized,
                format!("stdio MCP server '{}' requires command confirmation", rec.name),
            ));
        }

        let scope_key = match rec.instance_policy {
            McpInstancePolicy::Global => InstanceScopeKey::Global,
            McpInstancePolicy::Workspace => InstanceScopeKey::Workspace(
                workspace_id.unwrap_or("__default__").to_owned(),
            ),
            McpInstancePolicy::PerRun => InstanceScopeKey::PerRun(
                sess.map(|s| s.run_token.clone())
                    .unwrap_or_else(|| format!("adhoc_{}", Uuid::new_v4().simple())),
            ),
        };
        let key = InstanceKey {
            server_id: rec.id.clone(),
            scope: scope_key,
        };

        if let Some(existing) = self.instances.lock().await.get(&key).cloned() {
            return Ok(existing);
        }

        let roots_list = build_roots_value(workspace_root, sess);
        let hub_weak = Arc::downgrade(self);
        let rec_for_cb = rec.clone();
        let sess_for_cb = sess.cloned();
        let hub_weak_notif = Arc::downgrade(self);
        let server_id_notif = rec.id.clone();

        let callbacks = McpClientCallbacks {
            on_server_request: Arc::new(move |method, params| {
                let hub_w = hub_weak.clone();
                let rec_c = rec_for_cb.clone();
                let sess_c = sess_for_cb.clone();
                let roots_c = roots_list.clone();
                Box::pin(async move {
                    match method.as_str() {
                        "ping" => Ok(json!({})),
                        "roots/list" => Ok(json!({ "roots": roots_c })),
                        "sampling/createMessage" => {
                            let Some(hub) = hub_w.upgrade() else {
                                return Err((-32000, "MCP hub shut down".to_owned()));
                            };
                            hub.handle_reverse_sampling(&rec_c, params, sess_c).await
                        }
                        "elicitation/create" => {
                            let Some(hub) = hub_w.upgrade() else {
                                return Err((-32000, "MCP hub shut down".to_owned()));
                            };
                            hub.handle_reverse_elicitation(&rec_c, params, sess_c).await
                        }
                        other => Err((-32601, format!("unsupported MCP reverse request '{other}'"))),
                    }
                })
            }),
            on_notification: Arc::new(move |method, params| {
                let Some(hub) = hub_weak_notif.upgrade() else {
                    return;
                };
                let srv_id = server_id_notif.clone();
                tokio::spawn(async move {
                    hub.handle_upstream_notification(&srv_id, &method, params)
                        .await;
                });
            }),
        };

        let timeout = Duration::from_millis(rec.timeout_ms.max(2_000));
        let client = match rec.transport {
            McpTransportKind::Stdio => {
                let cmd = rec.command.as_deref().ok_or_else(|| {
                    RpcError::new(ErrorCode::InvalidParams, "missing stdio command")
                })?;
                let env = self.resolve_env_with_secrets(rec);
                let cwd = rec
                    .cwd
                    .as_deref()
                    .map(Path::new)
                    .or(workspace_root);
                McpUpstreamClient::connect_stdio(cmd, &rec.args, cwd, &env, timeout, callbacks)
                    .await?
            }
            McpTransportKind::StreamableHttp => {
                let url = rec
                    .url
                    .as_deref()
                    .ok_or_else(|| RpcError::new(ErrorCode::InvalidParams, "missing server url"))?;
                let headers = self.resolve_headers_with_secrets(rec);
                let bearer = get_valid_oauth_access_token(&rec.id, &self.gateway.vault).await?;
                McpUpstreamClient::connect_streamable_http(url, &headers, bearer, timeout, callbacks)
                    .await?
            }
            McpTransportKind::Sse => {
                let url = rec
                    .url
                    .as_deref()
                    .ok_or_else(|| RpcError::new(ErrorCode::InvalidParams, "missing SSE url"))?;
                let headers = self.resolve_headers_with_secrets(rec);
                let bearer = get_valid_oauth_access_token(&rec.id, &self.gateway.vault).await?;
                McpUpstreamClient::connect_sse(url, &headers, bearer, timeout, callbacks).await?
            }
        };

        let client_arc = Arc::new(client);
        self.instances
            .lock()
            .await
            .insert(key, Arc::clone(&client_arc));
        Ok(client_arc)
    }

    async fn handle_upstream_notification(
        self: &Arc<Self>,
        server_id: &str,
        method: &str,
        params: Value,
    ) {
        // Forward to every active downstream stdio relay subscribed to this server!
        let target_tokens: Vec<String> = {
            let guard = self.run_sessions.read().await;
            guard
                .values()
                .filter(|s| s.active_hub_server_ids.iter().any(|id| id == server_id))
                .map(|s| s.run_token.clone())
                .collect()
        };
        let notif_msg = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params
        });
        for tok in target_tokens {
            self.attention
                .publisher()
                .emit(PushEvent::McpBridgeNotification(
                    McpBridgeNotificationEvent {
                        run_token: tok,
                        notification: notif_msg.clone(),
                    },
                ));
        }

        // Refresh cached tool/resource/prompt lists when upstream notifies `list_changed`.
        if matches!(
            method,
            "notifications/tools/list_changed"
                | "notifications/resources/list_changed"
                | "notifications/prompts/list_changed"
        ) && let Some(rec) = self.config_store.get_record(server_id)
        {
            let client_opt = {
                let guard = self.instances.lock().await;
                guard
                    .iter()
                    .find(|(k, _)| k.server_id == server_id)
                    .map(|(_, c)| Arc::clone(c))
            };
            if let Some(client) = client_opt {
                let raw_tools = client.list_tools().await.unwrap_or_default();
                let raw_resources = client.list_resources().await.unwrap_or_default();
                let raw_prompts = client.list_prompts().await.unwrap_or_default();
                let init = client.initialize_info().await;
                self.snapshots.write().await.insert(
                    rec.id.clone(),
                    McpServerRuntimeSnapshot {
                        health: McpHealthStatus::Ready,
                        health_error: None,
                        protocol_version: init.as_ref().map(|i| i.protocol_version.clone()),
                        server_version: init.as_ref().and_then(|i| i.server_version.clone()),
                        tools: parse_tool_infos(&rec, &raw_tools),
                        resources: parse_resource_infos(&rec, &raw_resources),
                        prompts: parse_prompt_infos(&rec, &raw_prompts),
                        oauth_status: None,
                    },
                );
                let view = self.view_for_record(&rec).await;
                self.attention
                    .publisher()
                    .emit(PushEvent::McpStateChanged(view));
            }
        }
    }

    async fn stop_server_instances(&self, server_id: &str) -> usize {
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

    async fn view_for_record(&self, rec: &McpServerRecord) -> McpServerView {
        let snaps = self.snapshots.read().await;
        let inst_counts = self.instance_counts_by_server().await;
        McpConfigStore::to_view(
            rec,
            snaps.get(&rec.id),
            inst_counts.get(&rec.id).copied().unwrap_or(0),
            &self.gateway.vault,
        )
    }

    fn resolve_env_with_secrets(&self, rec: &McpServerRecord) -> BTreeMap<String, String> {
        let mut env = rec.env.clone();
        for key in &rec.secret_env_keys {
            if let Some(val) = self.gateway.vault.get_secret(&env_secret_key(&rec.id, key)) {
                env.insert(key.clone(), val);
            }
        }
        env
    }

    fn resolve_headers_with_secrets(&self, rec: &McpServerRecord) -> BTreeMap<String, String> {
        let mut headers = rec.headers.clone();
        for key in &rec.secret_header_keys {
            if let Some(val) = self
                .gateway
                .vault
                .get_secret(&header_secret_key(&rec.id, key))
            {
                headers.insert(key.clone(), val);
            }
        }
        headers
    }

    fn resolve_sampling_gateway_target(&self, sess: Option<&RunMcpSession>) -> Option<(String, String)> {
        if let Some(tid) = sess.and_then(|s| s.gateway_target_id.clone()) {
            let mdl = sess
                .and_then(|s| s.gateway_model.clone())
                .unwrap_or_else(|| "default".to_owned());
            return Some((tid, mdl));
        }
        let providers = self.gateway.vault.list_providers();
        let first = providers.into_iter().find(|p| p.enabled)?;
        let mdl = first
            .default_model
            .or_else(|| first.models.first().cloned())
            .unwrap_or_else(|| "default".to_owned());
        Some((first.id, mdl))
    }

    fn resolve_attention_scope(
        &self,
        sess: Option<&RunMcpSession>,
    ) -> Result<(String, String, String, String), RpcError> {
        if let Some(s) = sess {
            return Ok((
                s.workspace_id.clone(),
                s.workspace_name.clone(),
                s.thread_id.clone(),
                s.thread_title.clone(),
            ));
        }
        let workspaces = self.db.list_workspaces().map_err(RpcError::from)?;
        let ws = workspaces.first().ok_or_else(|| {
            RpcError::new(
                ErrorCode::InvalidParams,
                "no workspace available for MCP attention prompt",
            )
        })?;
        let threads = self
            .db
            .list_threads(Some(&ws.id), true)
            .map_err(RpcError::from)?;
        let thread = if let Some(t) = threads.into_iter().next() {
            t
        } else {
            self.db
                .create_thread(&ws.id, None, "MCP Hub", ws.mode)
                .map_err(RpcError::from)?
        };
        Ok((ws.id.clone(), ws.name.clone(), thread.id, thread.title))
    }

    #[allow(clippy::too_many_arguments)]
    fn record_audit(
        &self,
        rec: &McpServerRecord,
        raw_tool_name: &str,
        namespaced: &str,
        sess: Option<&RunMcpSession>,
        approval_policy: McpApprovalPolicy,
        approval_outcome: &str,
        attention_item_id: Option<&str>,
        arguments_json: &str,
        is_error: bool,
        error_message: Option<&str>,
        duration_ms: u64,
    ) -> Result<(), RpcError> {
        self.db
            .insert_mcp_audit_log(
                &rec.id,
                &rec.name,
                raw_tool_name,
                namespaced,
                sess.map(|s| s.workspace_id.as_str()),
                sess.map(|s| s.thread_id.as_str()),
                sess.map(|s| s.run_id.as_str()),
                sess.map(|s| s.node_id.as_str()),
                sess.map(|s| s.agent_id.as_str()),
                approval_policy,
                approval_outcome,
                attention_item_id,
                arguments_json,
                is_error,
                error_message,
                duration_ms,
            )
            .map(|_| ())
            .map_err(RpcError::from)
    }

    fn try_dispatch_builtin_tool(
        &self,
        name: &str,
        args: &Value,
        sess: Option<&RunMcpSession>,
    ) -> Option<Result<Value, (i32, String)>> {
        let text_res = match name {
            "legato_search_history" => {
                let query = args.get("query").and_then(Value::as_str).unwrap_or("");
                let limit = args
                    .get("limit")
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                    .unwrap_or(20);
                self.db
                    .search_messages(query, limit)
                    .map_err(|e| (-32000, e.to_string()))
                    .and_then(|hits| {
                        serde_json::to_string_pretty(&json!({ "hits": hits }))
                            .map_err(|e| (-32603, e.to_string()))
                    })
            }
            "legato_get_thread_context" => {
                let Some(tid) = args.get("thread_id").and_then(Value::as_str) else {
                    return Some(Err((-32602, "missing thread_id".to_owned())));
                };
                let res: Result<String, (i32, String)> = (|| {
                    let thread = self.db.get_thread(tid).map_err(|e| (-32000, e.to_string()))?;
                    let messages = self
                        .db
                        .list_messages(tid)
                        .map_err(|e| (-32000, e.to_string()))?;
                    let runs = self.db.list_runs(tid).map_err(|e| (-32000, e.to_string()))?;
                    let nodes = self
                        .db
                        .list_run_nodes_for_thread(tid)
                        .map_err(|e| (-32000, e.to_string()))?;
                    let patches = self
                        .db
                        .list_patches(tid)
                        .map_err(|e| (-32000, e.to_string()))?;
                    let attention_items = self
                        .db
                        .list_attention_items(&legato_protocol::AttentionListParams {
                            thread_id: Some(tid.to_owned()),
                            include_resolved: true,
                            ..Default::default()
                        })
                        .map_err(|e| (-32000, e.to_string()))?;
                    serde_json::to_string_pretty(&legato_protocol::ThreadSnapshot {
                        thread,
                        messages,
                        runs,
                        nodes,
                        patches,
                        attention_items,
                    })
                    .map_err(|e| (-32603, e.to_string()))
                })();
                res
            }
            "legato_get_patch_diff" => {
                let Some(pid) = args.get("patch_id").and_then(Value::as_str) else {
                    return Some(Err((-32602, "missing patch_id".to_owned())));
                };
                let res: Result<String, (i32, String)> = (|| {
                    let patch = self.db.get_patch(pid).map_err(|e| (-32000, e.to_string()))?;
                    let bytes = self
                        .db
                        .get_blob(&patch.diff_blob_hash)
                        .map_err(|e| (-32000, e.to_string()))?;
                    let diff_text = String::from_utf8_lossy(&bytes).into_owned();
                    let files = crate::diff_hunks::parse_unified_diff(&diff_text);
                    let comments = self
                        .db
                        .list_review_comments(pid)
                        .map_err(|e| (-32000, e.to_string()))?;
                    serde_json::to_string_pretty(&legato_protocol::PatchGetDiffResult {
                        patch,
                        diff_text,
                        files,
                        comments,
                    })
                    .map_err(|e| (-32603, e.to_string()))
                })();
                res
            }
            "legato_remember" => {
                let content = args
                    .get("content")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("");
                if content.is_empty() {
                    return Some(Err((-32602, "missing or empty content".to_owned())));
                }
                let scope_hint = args.get("scope_hint").and_then(Value::as_str);
                let workspace_id = sess
                    .map(|s| s.workspace_id.as_str())
                    .or_else(|| args.get("workspace_id").and_then(Value::as_str))
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let scope = match scope_hint {
                    Some("personal") => MemoryScope::Personal,
                    Some("workspace") => {
                        if workspace_id.is_some() {
                            MemoryScope::Workspace
                        } else {
                            MemoryScope::Personal
                        }
                    }
                    _ => {
                        if workspace_id.is_some() {
                            MemoryScope::Workspace
                        } else {
                            MemoryScope::Personal
                        }
                    }
                };
                let kind = match args.get("kind_hint").and_then(Value::as_str) {
                    Some("rule") => MemoryKind::Rule,
                    _ => MemoryKind::Memory,
                };
                let source = MemorySource::AgentSuggested {
                    agent_id: sess
                        .map(|s| s.agent_id.clone())
                        .unwrap_or_else(|| "mcp".to_owned()),
                    run_id: sess.map(|s| s.run_id.clone()).unwrap_or_default(),
                    thread_id: sess.map(|s| s.thread_id.clone()).unwrap_or_default(),
                };
                let run_id = sess.map(|s| s.run_id.as_str());
                self.db
                    .create_suggested_memory(scope, workspace_id, kind, content, source, run_id)
                    .map_err(|e| (-32000, e.to_string()))
                    .and_then(|created| {
                        if let Some(item) = created {
                            self.attention
                                .publisher()
                                .emit(PushEvent::MemorySuggested(item.clone()));
                            serde_json::to_string_pretty(&json!({
                                "status": "suggested",
                                "active": false,
                                "item": item,
                                "message": "Proposed for user review. It remains Suggested and will NOT become active until the user clicks accept."
                            }))
                            .map_err(|e| (-32603, e.to_string()))
                        } else {
                            serde_json::to_string_pretty(&json!({
                                "status": "skipped",
                                "active": false,
                                "message": "Skipped (duplicate of an existing memory or per-run limit of 3 suggestions reached)."
                            }))
                            .map_err(|e| (-32603, e.to_string()))
                        }
                    })
            }
            "legato_recall" => {
                let query = args.get("query").and_then(Value::as_str).unwrap_or("").trim();
                let limit = args
                    .get("limit")
                    .and_then(Value::as_u64)
                    .and_then(|v| usize::try_from(v).ok())
                    .unwrap_or(8)
                    .clamp(1, 20);
                let ws_id = sess
                    .map(|s| s.workspace_id.as_str())
                    .or_else(|| args.get("workspace_id").and_then(Value::as_str))
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let res: Result<String, (i32, String)> = (|| {
                    let mut memories = self
                        .db
                        .rank_active_memories_for_prompt(
                            ws_id.unwrap_or(""),
                            query,
                            &[],
                            limit,
                            4_000,
                        )
                        .map_err(|e| (-32000, e.to_string()))?;
                    if ws_id.is_none() {
                        memories.retain(|m| m.scope == MemoryScope::Personal);
                    }
                    let mut rules = self
                        .db
                        .list_memory_items(&MemoryListParams {
                            scope: if ws_id.is_none() {
                                Some(MemoryScope::Personal)
                            } else {
                                None
                            },
                            workspace_id: ws_id.map(str::to_owned),
                            kind: Some(MemoryKind::Rule),
                            state: Some(MemoryState::Active),
                            query: if query.is_empty() {
                                None
                            } else {
                                Some(query.to_owned())
                            },
                        })
                        .map_err(|e| (-32000, e.to_string()))?;
                    if ws_id.is_none() {
                        rules.retain(|r| r.scope == MemoryScope::Personal);
                    }
                    rules.truncate(limit);
                    let mut items = Vec::with_capacity(rules.len() + memories.len());
                    items.extend(rules.iter().cloned());
                    items.extend(memories.iter().cloned());
                    items.truncate(limit);
                    serde_json::to_string_pretty(&json!({
                        "items": items,
                        "rules": rules,
                        "memories": memories
                    }))
                    .map_err(|e| (-32603, e.to_string()))
                })();
                res
            }
            "legato_list_memory" => {
                let scope = args
                    .get("scope")
                    .and_then(Value::as_str)
                    .and_then(|s| match s {
                        "personal" => Some(MemoryScope::Personal),
                        "workspace" => Some(MemoryScope::Workspace),
                        _ => None,
                    });
                let kind = args
                    .get("kind")
                    .and_then(Value::as_str)
                    .and_then(|k| match k {
                        "rule" => Some(MemoryKind::Rule),
                        "memory" => Some(MemoryKind::Memory),
                        _ => None,
                    });
                let ws_id = sess
                    .map(|s| s.workspace_id.as_str())
                    .or_else(|| args.get("workspace_id").and_then(Value::as_str))
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let eff_scope = if ws_id.is_none() && scope == Some(MemoryScope::Workspace) {
                    return Some(Ok(json!({
                        "content": [{ "type": "text", "text": "{\"items\":[]}" }]
                    })));
                } else if ws_id.is_none() {
                    Some(MemoryScope::Personal)
                } else {
                    scope
                };
                self.db
                    .list_memory_items(&MemoryListParams {
                        scope: eff_scope,
                        workspace_id: ws_id.map(str::to_owned),
                        kind,
                        state: Some(MemoryState::Active),
                        query: None,
                    })
                    .map_err(|e| (-32000, e.to_string()))
                    .and_then(|mut items| {
                        if ws_id.is_none() {
                            items.retain(|i| i.scope == MemoryScope::Personal);
                        }
                        serde_json::to_string_pretty(&json!({ "items": items }))
                            .map_err(|e| (-32603, e.to_string()))
                    })
            }
            "legato_list_rules" => {
                let scope = args
                    .get("scope")
                    .and_then(Value::as_str)
                    .and_then(|s| match s {
                        "global" => Some(RuleScope::Global),
                        "project" => Some(RuleScope::Project),
                        "thread" => Some(RuleScope::Thread),
                        _ => None,
                    });
                let scope_id = args.get("scope_id").and_then(Value::as_str);
                self.db
                    .list_rules(scope, scope_id)
                    .map_err(|e| (-32000, e.to_string()))
                    .and_then(|rules| {
                        serde_json::to_string_pretty(&json!({ "rules": rules }))
                            .map_err(|e| (-32603, e.to_string()))
                    })
            }
            _ => return None,
        };
        Some(text_res.map(|text| {
            json!({
                "content": [{ "type": "text", "text": text }]
            })
        }))
    }
}

// ---------------------------------------------------------------------------
// Namespace, Roots, Built-in Tools & Binary Resolution Helpers
// ---------------------------------------------------------------------------

fn builtin_legato_context_tools() -> Vec<Value> {
    vec![
        json!({
            "name": "legato_search_history",
            "description": "Search past messages across Legato threads using FTS5 + CJK substring search.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50 }
                },
                "required": ["query"]
            }
        }),
        json!({
            "name": "legato_get_thread_context",
            "description": "Fetch messages, runs, patches, and attention items for a specific Legato thread.",
            "inputSchema": {
                "type": "object",
                "properties": { "thread_id": { "type": "string" } },
                "required": ["thread_id"]
            }
        }),
        json!({
            "name": "legato_get_patch_diff",
            "description": "Fetch the exact unified diff and inline review comments for a Legato Patch.",
            "inputSchema": {
                "type": "object",
                "properties": { "patch_id": { "type": "string" } },
                "required": ["patch_id"]
            }
        }),
        json!({
            "name": "legato_remember",
            "description": "Propose a durable repository fact, convention, or user preference for the user to review and confirm. Creates a Suggested item only (never activates silently; max 3 per run).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "content": { "type": "string", "description": "Concise rule or factual memory to propose." },
                    "scope_hint": { "type": "string", "enum": ["personal", "workspace"] },
                    "kind_hint": { "type": "string", "enum": ["rule", "memory"] }
                },
                "required": ["content"]
            }
        }),
        json!({
            "name": "legato_recall",
            "description": "Search active Legato rules and memories relevant to a query in Personal scope and the current workspace.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 20 }
                },
                "required": ["query"]
            }
        }),
        json!({
            "name": "legato_list_memory",
            "description": "List active Legato rules and memories for Personal scope and the current workspace.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scope": { "type": "string", "enum": ["personal", "workspace"] },
                    "kind": { "type": "string", "enum": ["rule", "memory"] }
                }
            }
        }),
        json!({
            "name": "legato_list_rules",
            "description": "Compatibility alias for legato_list_memory (global/project/thread scope).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scope": { "type": "string", "enum": ["global", "project", "thread"] },
                    "scope_id": { "type": "string" }
                }
            }
        }),
    ]
}

fn build_roots_value(workspace_root: Option<&Path>, sess: Option<&RunMcpSession>) -> Vec<Value> {
    let root = sess
        .map(|s| s.workspace_root.as_path())
        .or(workspace_root);
    let Some(dir) = root else {
        return Vec::new();
    };
    let name = sess
        .map(|s| s.workspace_name.clone())
        .or_else(|| dir.file_name().map(|f| f.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "workspace".to_owned());
    let uri = format!("file://{}", dir.display());
    vec![json!({ "uri": uri, "name": name })]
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
            let policy = rec.tool_policies.get(&name);
            Some(McpToolInfo {
                namespaced_name: format!("{}__{name}", rec.slug),
                name,
                description,
                input_schema_json,
                enabled: policy.is_none_or(|p| p.enabled),
                approval: policy.map_or(rec.default_tool_approval, |p| p.approval),
            })
        })
        .collect()
}

fn parse_resource_infos(rec: &McpServerRecord, raw: &[Value]) -> Vec<McpResourceInfo> {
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
                mime_type: r
                    .get("mimeType")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            })
        })
        .collect()
}

fn parse_prompt_infos(rec: &McpServerRecord, raw: &[Value]) -> Vec<McpPromptInfo> {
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
    Some((
        slug.to_owned(),
        String::from_utf8_lossy(&out).into_owned(),
    ))
}

fn resolve_mcp_bridge_binary(override_bin: Option<&Path>) -> String {
    if let Some(p) = override_bin
        && p.is_file()
    {
        return p.display().to_string();
    }
    if let Ok(exe) = std::env::current_exe() {
        if exe
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n == "legatod" || n == "legato")
        {
            return exe.display().to_string();
        }
        // In `cargo test`, `current_exe` can sit under `target/debug/deps/` or
        // `target/debug/build/<crate>/<hash>/out/`; walk up to find `target/debug/legatod`.
        for ancestor in exe.ancestors().skip(1).take(6) {
            for name in ["legatod", "legato"] {
                let cand = ancestor.join(name);
                if cand.is_file() {
                    return cand.display().to_string();
                }
            }
        }
    }
    "legatod".to_owned()
}
