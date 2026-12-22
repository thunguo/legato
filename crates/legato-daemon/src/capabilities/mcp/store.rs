mod parser;

pub use self::parser::{
    compute_mcp_content_hash, extract_pinned_version, is_secret_key_name, parse_mcp_json_text,
    parse_single_server_spec, sanitize_slug, suggest_instance_policy,
};

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use chrono::Utc;
use legato_gateway::SecretStore;
use legato_protocol::{
    ErrorCode, McpApprovalPolicy, McpCapabilityScope, McpDiscoveryConfig, McpHealthStatus,
    McpInstancePolicy, McpOAuthConfig, McpOAuthStatus, McpParsedDraft, McpPromptInfo,
    McpResourceInfo, McpServerView, McpSourceKind, McpToolInfo, McpToolPolicy, McpTransportKind,
    RpcError,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Secret key helpers — guarantees every secret stays inside ChaCha20-Poly1305 `secrets.bin`.
#[must_use]
pub fn secret_prefix(server_id: &str) -> String {
    format!("mcp:{server_id}:")
}

#[must_use]
pub fn env_secret_key(server_id: &str, env_name: &str) -> String {
    format!("mcp:{server_id}:env:{env_name}")
}

#[must_use]
pub fn header_secret_key(server_id: &str, header_name: &str) -> String {
    format!("mcp:{server_id}:header:{header_name}")
}

#[must_use]
pub fn oauth_client_secret_key(server_id: &str) -> String {
    format!("mcp:{server_id}:oauth:client_secret")
}

#[must_use]
pub fn oauth_tokens_secret_key(server_id: &str) -> String {
    format!("mcp:{server_id}:oauth:tokens")
}

/// Persisted non-secret MCP server record saved under `~/.legato-v2/capabilities/mcp.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerRecord {
    pub id: String,
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub transport: McpTransportKind,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    /// Non-secret environment variables only; secret values live strictly in `ProviderVault`.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub secret_env_keys: Vec<String>,
    #[serde(default)]
    pub url: Option<String>,
    /// Non-secret HTTP headers only; secret values live strictly in `ProviderVault`.
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub secret_header_keys: Vec<String>,
    #[serde(default)]
    pub oauth: McpOAuthConfig,
    #[serde(default)]
    pub instance_policy: McpInstancePolicy,
    #[serde(default)]
    pub direct_mode: bool,
    #[serde(default)]
    pub scope: McpCapabilityScope,
    #[serde(default)]
    pub workspace_ids: Vec<String>,
    #[serde(default)]
    pub harnesses: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default)]
    pub source_kind: McpSourceKind,
    #[serde(default)]
    pub source_harness: Option<String>,
    #[serde(default)]
    pub source_path: Option<String>,
    pub content_hash: String,
    #[serde(default)]
    pub stdio_confirmed: bool,
    #[serde(default)]
    pub pinned_version: Option<String>,
    #[serde(default)]
    pub latest_known_version: Option<String>,
    #[serde(default)]
    pub default_tool_approval: McpApprovalPolicy,
    #[serde(default = "default_ask")]
    pub sampling_policy: McpApprovalPolicy,
    #[serde(default)]
    pub tool_policies: BTreeMap<String, McpToolPolicy>,
    pub created_at: i64,
    pub updated_at: i64,
}

const fn default_true() -> bool {
    true
}

const fn default_timeout_ms() -> u64 {
    30_000
}

const fn default_ask() -> McpApprovalPolicy {
    McpApprovalPolicy::Ask
}

/// Live cached runtime telemetry for an MCP server (not persisted in `mcp.json`).
#[derive(Debug, Clone, Default)]
pub struct McpServerRuntimeSnapshot {
    pub health: McpHealthStatus,
    pub health_error: Option<String>,
    pub protocol_version: Option<String>,
    pub server_version: Option<String>,
    pub tools: Vec<McpToolInfo>,
    pub resources: Vec<McpResourceInfo>,
    pub prompts: Vec<McpPromptInfo>,
    pub oauth_status: Option<McpOAuthStatus>,
}

/// Parsed server draft including raw secret values (in-memory only during import;
/// secrets are routed immediately into `ProviderVault` on save).
#[derive(Debug, Clone)]
pub struct ParsedMcpServerEntry {
    pub draft: McpParsedDraft,
    pub secret_env: BTreeMap<String, String>,
    pub secret_headers: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct McpRegistryFile {
    #[serde(default = "default_schema_version")]
    version: u32,
    #[serde(default)]
    servers: Vec<McpServerRecord>,
    #[serde(default)]
    strict_harnesses: Vec<String>,
    #[serde(default)]
    discovery_config: McpDiscoveryConfig,
}

const fn default_schema_version() -> u32 {
    1
}

impl Default for McpRegistryFile {
    fn default() -> Self {
        Self {
            version: 1,
            servers: Vec::new(),
            strict_harnesses: Vec::new(),
            discovery_config: McpDiscoveryConfig::default(),
        }
    }
}

/// Thread-safe persistence store for `~/.legato-v2/capabilities/mcp.json`.
#[derive(Debug, Clone)]
pub struct McpConfigStore {
    file_path: PathBuf,
    state: Arc<RwLock<McpRegistryFile>>,
}

impl McpConfigStore {
    pub fn open(home_dir: &Path) -> Result<Self, RpcError> {
        let cap_dir = home_dir.join("capabilities");
        fs::create_dir_all(&cap_dir).map_err(|err| {
            RpcError::new(
                ErrorCode::InternalError,
                format!("failed to create capabilities dir: {err}"),
            )
        })?;
        let file_path = cap_dir.join("mcp.json");
        let parsed = if file_path.is_file() {
            let raw = fs::read_to_string(&file_path).map_err(|err| {
                RpcError::new(
                    ErrorCode::InternalError,
                    format!("failed to read mcp.json: {err}"),
                )
            })?;
            serde_json::from_str::<McpRegistryFile>(&raw).unwrap_or_default()
        } else {
            McpRegistryFile::default()
        };
        Ok(Self {
            file_path,
            state: Arc::new(RwLock::new(parsed)),
        })
    }

    #[must_use]
    pub fn file_path(&self) -> &Path {
        &self.file_path
    }

    #[must_use]
    pub fn list_records(&self) -> Vec<McpServerRecord> {
        self.state
            .read()
            .map(|s| s.servers.clone())
            .unwrap_or_default()
    }

    #[must_use]
    pub fn get_record(&self, server_id: &str) -> Option<McpServerRecord> {
        self.state
            .read()
            .ok()?
            .servers
            .iter()
            .find(|s| s.id == server_id)
            .cloned()
    }

    #[must_use]
    pub fn find_by_name(&self, name: &str) -> Option<McpServerRecord> {
        self.state
            .read()
            .ok()?
            .servers
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name))
            .cloned()
    }

    #[must_use]
    pub fn strict_harnesses(&self) -> Vec<String> {
        self.state
            .read()
            .map(|s| s.strict_harnesses.clone())
            .unwrap_or_default()
    }

    #[must_use]
    pub fn is_strict_harness(&self, harness_id: &str) -> bool {
        self.state
            .read()
            .map(|s| s.strict_harnesses.iter().any(|h| h == harness_id))
            .unwrap_or(false)
    }

    #[must_use]
    pub fn discovery_config(&self) -> McpDiscoveryConfig {
        self.state
            .read()
            .map(|s| s.discovery_config.clone())
            .unwrap_or_default()
    }

    pub fn set_discovery_config(
        &self,
        mut cfg: McpDiscoveryConfig,
    ) -> Result<McpDiscoveryConfig, RpcError> {
        if cfg.progressive_threshold == 0 {
            cfg.progressive_threshold = 20;
        }
        let mut guard = self
            .state
            .write()
            .map_err(|_| RpcError::new(ErrorCode::InternalError, "mcp store lock poisoned"))?;
        cfg.code_mode_workspace_ids
            .retain(|id| !id.trim().is_empty());
        cfg.code_mode_workspace_ids.sort();
        cfg.code_mode_workspace_ids.dedup();
        let mut next = guard.clone();
        next.discovery_config = cfg.clone();
        save_atomic(&self.file_path, &next)?;
        *guard = next;
        Ok(cfg)
    }

    pub fn set_strict_harness(
        &self,
        harness_id: &str,
        strict: bool,
    ) -> Result<Vec<String>, RpcError> {
        let mut guard = self
            .state
            .write()
            .map_err(|_| RpcError::new(ErrorCode::InternalError, "mcp store lock poisoned"))?;
        let trimmed = harness_id.trim().to_ascii_lowercase();
        if trimmed.is_empty() {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "harness_id cannot be empty",
            ));
        }
        guard.strict_harnesses.retain(|h| h != &trimmed);
        if strict {
            guard.strict_harnesses.push(trimmed);
            guard.strict_harnesses.sort();
        }
        save_atomic(&self.file_path, &guard)?;
        Ok(guard.strict_harnesses.clone())
    }

    pub fn upsert_record(&self, mut record: McpServerRecord) -> Result<McpServerRecord, RpcError> {
        let mut guard = self
            .state
            .write()
            .map_err(|_| RpcError::new(ErrorCode::InternalError, "mcp store lock poisoned"))?;

        let now = Utc::now().timestamp_millis();
        if record.id.trim().is_empty() {
            record.id = format!("mcp_{}", Uuid::new_v4().simple());
        }
        if record.created_at == 0 {
            record.created_at = now;
        }
        record.updated_at = now;

        // Ensure unique slug across distinct servers.
        let base_slug = sanitize_slug(&record.name);
        let mut candidate = if record.slug.trim().is_empty() {
            base_slug.clone()
        } else {
            sanitize_slug(&record.slug)
        };
        let mut suffix = 2u32;
        while guard
            .servers
            .iter()
            .any(|s| s.id != record.id && s.slug == candidate)
        {
            candidate = format!("{base_slug}_{suffix}");
            suffix += 1;
        }
        record.slug = candidate;

        if let Some(existing) = guard.servers.iter_mut().find(|s| s.id == record.id) {
            record.created_at = existing.created_at;
            *existing = record.clone();
        } else {
            guard.servers.push(record.clone());
        }
        save_atomic(&self.file_path, &guard)?;
        Ok(record)
    }

    pub fn delete_record(&self, server_id: &str) -> Result<Option<McpServerRecord>, RpcError> {
        let mut guard = self
            .state
            .write()
            .map_err(|_| RpcError::new(ErrorCode::InternalError, "mcp store lock poisoned"))?;
        let pos = guard.servers.iter().position(|s| s.id == server_id);
        let removed = pos.map(|idx| guard.servers.remove(idx));
        if removed.is_some() {
            save_atomic(&self.file_path, &guard)?;
        }
        Ok(removed)
    }

    pub async fn upsert_record_async(
        &self,
        record: McpServerRecord,
    ) -> Result<McpServerRecord, RpcError> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || store.upsert_record(record))
            .await
            .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?
    }

    pub async fn delete_record_async(
        &self,
        server_id: String,
    ) -> Result<Option<McpServerRecord>, RpcError> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || store.delete_record(&server_id))
            .await
            .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?
    }

    pub async fn set_strict_harness_async(
        &self,
        harness_id: String,
        strict: bool,
    ) -> Result<Vec<String>, RpcError> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || store.set_strict_harness(&harness_id, strict))
            .await
            .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?
    }

    /// Build a safe public `McpServerView` by combining stored config, live runtime snapshot,
    /// and OAuth secret state (never leaking plaintext secrets).
    #[must_use]
    pub fn to_view(
        record: &McpServerRecord,
        runtime: Option<&McpServerRuntimeSnapshot>,
        running_instances: usize,
        secrets: &SecretStore,
    ) -> McpServerView {
        let oauth_status = if let Some(st) = runtime.and_then(|r| r.oauth_status) {
            st
        } else if !record.oauth.enabled {
            McpOAuthStatus::None
        } else if secrets.has(&oauth_tokens_secret_key(&record.id)) {
            McpOAuthStatus::Authorized
        } else {
            McpOAuthStatus::Unauthorized
        };

        let mut health = runtime.map(|r| r.health).unwrap_or(McpHealthStatus::Idle);
        if record.transport == McpTransportKind::Stdio && !record.stdio_confirmed {
            health = McpHealthStatus::NeedsConfirmation;
        }

        let mut oauth = record.oauth.clone();
        oauth.has_client_secret = secrets.has(&oauth_client_secret_key(&record.id));

        let tools = runtime
            .map(|r| {
                r.tools
                    .iter()
                    .map(|t| {
                        let policy = record.tool_policies.get(&t.name);
                        McpToolInfo {
                            name: t.name.clone(),
                            namespaced_name: format!("{}__{}", record.slug, t.name),
                            description: t.description.clone(),
                            input_schema_json: t.input_schema_json.clone(),
                            enabled: policy.is_none_or(|p| p.enabled),
                            approval: policy.map_or(record.default_tool_approval, |p| p.approval),
                            pinned: policy.is_some_and(|p| p.pinned),
                            risk_class: t.risk_class,
                            quarantined: t.quarantined,
                            quarantine_reason: t.quarantine_reason.clone(),
                            schema_hash: t.schema_hash.clone(),
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();

        McpServerView {
            id: record.id.clone(),
            slug: record.slug.clone(),
            name: record.name.clone(),
            description: record.description.clone(),
            transport: record.transport,
            command: record.command.clone(),
            args: record.args.clone(),
            cwd: record.cwd.clone(),
            env: record.env.clone(),
            secret_env_keys: record.secret_env_keys.clone(),
            url: record.url.clone(),
            headers: record.headers.clone(),
            secret_header_keys: record.secret_header_keys.clone(),
            oauth,
            oauth_status,
            instance_policy: record.instance_policy,
            direct_mode: record.direct_mode,
            scope: record.scope,
            workspace_ids: record.workspace_ids.clone(),
            harnesses: record.harnesses.clone(),
            enabled: record.enabled,
            timeout_ms: record.timeout_ms,
            source_kind: record.source_kind,
            source_harness: record.source_harness.clone(),
            source_path: record.source_path.clone(),
            content_hash: record.content_hash.clone(),
            stdio_confirmed: record.stdio_confirmed,
            pinned_version: record.pinned_version.clone(),
            latest_known_version: record.latest_known_version.clone(),
            default_tool_approval: record.default_tool_approval,
            sampling_policy: record.sampling_policy,
            health,
            health_error: runtime.and_then(|r| r.health_error.clone()),
            protocol_version: runtime.and_then(|r| r.protocol_version.clone()),
            server_version: runtime.and_then(|r| r.server_version.clone()),
            tools,
            resources: runtime.map(|r| r.resources.clone()).unwrap_or_default(),
            prompts: runtime.map(|r| r.prompts.clone()).unwrap_or_default(),
            running_instances,
            created_at: record.created_at,
            updated_at: record.updated_at,
        }
    }
}

fn save_atomic(path: &Path, doc: &McpRegistryFile) -> Result<(), RpcError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| {
            RpcError::new(
                ErrorCode::InternalError,
                format!("failed to create mcp config dir: {err}"),
            )
        })?;
    }
    let tmp = path.with_extension(format!("json.tmp.{}", Uuid::new_v4().simple()));
    let body = serde_json::to_string_pretty(doc).map_err(|err| {
        RpcError::new(
            ErrorCode::InternalError,
            format!("failed to serialize mcp.json: {err}"),
        )
    })?;
    fs::write(&tmp, body).map_err(|err| {
        RpcError::new(
            ErrorCode::InternalError,
            format!("failed to write temp mcp.json: {err}"),
        )
    })?;
    fs::rename(&tmp, path).map_err(|err| {
        let _ = fs::remove_file(&tmp);
        RpcError::new(
            ErrorCode::InternalError,
            format!("failed to commit mcp.json: {err}"),
        )
    })?;
    Ok(())
}
