use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use chrono::Utc;
use legato_gateway::ProviderVault;
use legato_protocol::{
    ErrorCode, McpApprovalPolicy, McpCapabilityScope, McpHealthStatus, McpInstancePolicy,
    McpOAuthConfig, McpOAuthStatus, McpParsedDraft, McpPromptInfo, McpResourceInfo, McpServerView,
    McpSourceKind, McpToolInfo, McpToolPolicy, McpTransportKind, RpcError,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

/// Vault secret key helpers — guarantees every secret stays inside ChaCha20-Poly1305 `vault.bin`.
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
        }
    }
}

/// Thread-safe persistence store for `~/.legato-v2/capabilities/mcp.json`.
#[derive(Debug)]
pub struct McpConfigStore {
    file_path: PathBuf,
    state: RwLock<McpRegistryFile>,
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
            state: RwLock::new(parsed),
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
    pub fn find_by_slug(&self, slug: &str) -> Option<McpServerRecord> {
        self.state
            .read()
            .ok()?
            .servers
            .iter()
            .find(|s| s.slug.eq_ignore_ascii_case(slug))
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

    pub fn set_strict_harness(&self, harness_id: &str, strict: bool) -> Result<Vec<String>, RpcError> {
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

    /// Build a safe public `McpServerView` by combining stored config, live runtime snapshot,
    /// and OAuth vault state (never leaking plaintext secrets).
    #[must_use]
    pub fn to_view(
        record: &McpServerRecord,
        runtime: Option<&McpServerRuntimeSnapshot>,
        running_instances: usize,
        vault: &ProviderVault,
    ) -> McpServerView {
        let oauth_status = if let Some(st) = runtime.and_then(|r| r.oauth_status) {
            st
        } else if !record.oauth.enabled {
            McpOAuthStatus::None
        } else if vault.has_secret(&oauth_tokens_secret_key(&record.id)) {
            McpOAuthStatus::Authorized
        } else {
            McpOAuthStatus::Unauthorized
        };

        let mut health = runtime.map(|r| r.health).unwrap_or(McpHealthStatus::Idle);
        if record.transport == McpTransportKind::Stdio && !record.stdio_confirmed {
            health = McpHealthStatus::NeedsConfirmation;
        }

        let mut oauth = record.oauth.clone();
        oauth.has_client_secret = vault.has_secret(&oauth_client_secret_key(&record.id));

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

/// Normalize any server display name into a clean MCP tool namespace slug (`[a-z0-9_]+`).
#[must_use]
pub fn sanitize_slug(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut last_underscore = false;
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_underscore = false;
        } else if !last_underscore && !out.is_empty() {
            out.push('_');
            last_underscore = true;
        }
    }
    let trimmed = out.trim_matches('_').to_owned();
    if trimmed.is_empty() {
        "mcp_server".to_owned()
    } else if trimmed.starts_with(|c: char| c.is_ascii_digit()) {
        format!("s_{trimmed}")
    } else {
        trimmed
    }
}

/// Heuristic identifying env/header keys that should be encrypted in `ProviderVault`.
#[must_use]
pub fn is_secret_key_name(key: &str) -> bool {
    let upper = key.trim().to_ascii_uppercase();
    const PATTERNS: &[&str] = &[
        "TOKEN",
        "SECRET",
        "API_KEY",
        "APIKEY",
        "PASSWORD",
        "PASSWD",
        "AUTHORIZATION",
        "BEARER",
        "CREDENTIAL",
        "PRIVATE_KEY",
        "COOKIE",
        "ACCESS_KEY",
        "CLIENT_SECRET",
        "X-API-KEY",
        "X_API_KEY",
    ];
    PATTERNS.iter().any(|p| upper.contains(p)) || upper.ends_with("_KEY") || upper == "KEY"
}

/// Suggest a conservative default `McpInstancePolicy`:
/// servers touching workspace files, git, databases, or roots default to `Workspace`;
/// remote SaaS HTTP/SSE servers default to `Global`.
#[must_use]
pub fn suggest_instance_policy(
    name: &str,
    transport: McpTransportKind,
    command: Option<&str>,
    args: &[String],
    cwd: Option<&str>,
) -> McpInstancePolicy {
    if cwd.is_some_and(|c| !c.trim().is_empty()) {
        return McpInstancePolicy::Workspace;
    }
    if transport != McpTransportKind::Stdio {
        return McpInstancePolicy::Global;
    }
    let hay = format!(
        "{} {} {}",
        name.to_ascii_lowercase(),
        command.unwrap_or_default().to_ascii_lowercase(),
        args.join(" ").to_ascii_lowercase()
    );
    const WORKSPACE_HINTS: &[&str] = &[
        "filesystem",
        "file-system",
        "files",
        "git",
        "repo",
        "workspace",
        "root",
        "sqlite",
        "code",
        "lsp",
        "ripgrep",
        "grep",
        "shell",
        "terminal",
        "${workspace",
    ];
    if WORKSPACE_HINTS.iter().any(|h| hay.contains(h))
        || args.iter().any(|a| a == "." || a == "./" || a.contains("${workspace"))
    {
        McpInstancePolicy::Workspace
    } else {
        McpInstancePolicy::Global
    }
}

/// Extract a pinned package version from common stdio launch commands (`npx`, `uvx`, `bunx`, `pnpx`).
#[must_use]
pub fn extract_pinned_version(command: Option<&str>, args: &[String]) -> Option<String> {
    let mut tokens = Vec::new();
    if let Some(c) = command {
        tokens.push(c);
    }
    for a in args {
        tokens.push(a.as_str());
    }
    for tok in tokens {
        let t = tok.trim();
        if t.is_empty() || t.starts_with('-') {
            continue;
        }
        // Python uvx/pip pin: `mcp-server-git==0.6.2`
        if let Some((_, ver)) = t.split_once("==")
            && !ver.is_empty()
            && ver.chars().next().is_some_and(|c| c.is_ascii_digit())
        {
            return Some(t.to_owned());
        }
        // npm scoped or unscoped pin: `@scope/pkg@1.2.3` or `pkg@1.2.3`
        let search_from = usize::from(t.starts_with('@'));
        if let Some(rel_at) = t[search_from..].rfind('@') {
            let at_idx = search_from + rel_at;
            let ver = &t[at_idx + 1..];
            if !ver.is_empty()
                && !ver.eq_ignore_ascii_case("latest")
                && ver.chars().next().is_some_and(|c| c.is_ascii_digit())
            {
                return Some(t.to_owned());
            }
        }
    }
    None
}

/// Canonical SHA-256 hash over an MCP server's executable/endpoint definition (used for
/// native sync comparison `BothSynced`/`BothDiverged` and runtime deduplication).
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn compute_mcp_content_hash(
    transport: McpTransportKind,
    command: Option<&str>,
    args: &[String],
    cwd: Option<&str>,
    url: Option<&str>,
    env: &BTreeMap<String, String>,
    secret_env_keys: &[String],
    headers: &BTreeMap<String, String>,
    secret_header_keys: &[String],
) -> String {
    let env_keys: BTreeSet<&str> = env
        .keys()
        .map(String::as_str)
        .chain(secret_env_keys.iter().map(String::as_str))
        .collect();
    let header_keys: BTreeSet<&str> = headers
        .keys()
        .map(String::as_str)
        .chain(secret_header_keys.iter().map(String::as_str))
        .collect();

    let canonical = serde_json::json!({
        "transport": transport,
        "command": command.map(str::trim).filter(|s| !s.is_empty()),
        "args": args,
        "cwd": cwd.map(str::trim).filter(|s| !s.is_empty()),
        "url": url.map(|u| u.trim().trim_end_matches('/')).filter(|s| !s.is_empty()),
        "env_non_secret": env,
        "env_keys": env_keys.into_iter().collect::<Vec<_>>(),
        "headers_non_secret": headers,
        "header_keys": header_keys.into_iter().collect::<Vec<_>>(),
    });
    let serialized = serde_json::to_string(&canonical).unwrap_or_default();
    let digest = Sha256::digest(serialized.as_bytes());
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

/// Parse pasted README `mcpServers` JSON (supports Claude/Cursor `mcpServers`, VS Code `servers`,
/// OpenCode `mcp`, bare server map, single server object, and markdown fenced code blocks).
pub fn parse_mcp_json_text(raw: &str) -> Result<(Vec<ParsedMcpServerEntry>, Vec<String>), RpcError> {
    let cleaned = strip_markdown_code_fence(raw.trim());
    let root: Value = serde_json::from_str(cleaned).map_err(|err| {
        RpcError::new(
            ErrorCode::InvalidParams,
            format!("无法解析 MCP JSON 配置：{err}"),
        )
    })?;
    let Some(obj) = root.as_object() else {
        return Err(RpcError::new(
            ErrorCode::InvalidParams,
            "MCP JSON 根节点必须是 JSON 对象（如 {\"mcpServers\": {...}}）",
        ));
    };

    let mut warnings = Vec::new();
    let mut entries = Vec::new();

    if let Some(map) = obj
        .get("mcpServers")
        .or_else(|| obj.get("mcp_servers"))
        .or_else(|| obj.get("servers"))
        .or_else(|| obj.get("mcp"))
        .and_then(Value::as_object)
    {
        for (name, spec) in map {
            match parse_single_server_spec(name, spec) {
                Ok(parsed) => entries.push(parsed),
                Err(w) => warnings.push(format!("跳过 '{name}'：{w}")),
            }
        }
    } else if looks_like_single_server(obj) {
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("imported_mcp");
        match parse_single_server_spec(name, &root) {
            Ok(parsed) => entries.push(parsed),
            Err(w) => return Err(RpcError::new(ErrorCode::InvalidParams, w)),
        }
    } else {
        // Bare map `{ "github": { "command": "npx", ... }, ... }`
        for (name, spec) in obj {
            if spec.is_object() {
                match parse_single_server_spec(name, spec) {
                    Ok(parsed) => entries.push(parsed),
                    Err(w) => warnings.push(format!("跳过 '{name}'：{w}")),
                }
            }
        }
    }

    if entries.is_empty() {
        return Err(RpcError::new(
            ErrorCode::InvalidParams,
            "未在 JSON 中找到有效的 MCP Server 配置（需要 command 或 url）",
        ));
    }

    Ok((entries, warnings))
}

fn strip_markdown_code_fence(s: &str) -> &str {
    let trimmed = s.trim();
    if let Some(rest) = trimmed.strip_prefix("```") {
        let after_lang = rest
            .find('\n')
            .map(|idx| &rest[idx + 1..])
            .unwrap_or(rest);
        if let Some(end) = after_lang.rfind("```") {
            return after_lang[..end].trim();
        }
    }
    trimmed
}

fn looks_like_single_server(obj: &serde_json::Map<String, Value>) -> bool {
    obj.contains_key("command")
        || obj.contains_key("url")
        || obj.contains_key("serverUrl")
        || obj.contains_key("httpUrl")
}

pub fn parse_single_server_spec(name: &str, spec: &Value) -> Result<ParsedMcpServerEntry, String> {
    let Some(obj) = spec.as_object() else {
        return Err("配置项不是对象".to_owned());
    };

    let url = obj
        .get("url")
        .or_else(|| obj.get("serverUrl"))
        .or_else(|| obj.get("httpUrl"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    // Support both standard `{ command: "npx", args: [...] }` and OpenCode `{ command: ["npx", ...] }`.
    let (command, args) = match obj.get("command") {
        Some(Value::String(cmd)) => {
            let cmd_trimmed = cmd.trim().to_owned();
            let args_vec = obj
                .get("args")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            (
                (!cmd_trimmed.is_empty()).then_some(cmd_trimmed),
                args_vec,
            )
        }
        Some(Value::Array(arr)) => {
            let parts: Vec<String> = arr
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();
            if parts.is_empty() {
                (None, Vec::new())
            } else {
                (Some(parts[0].clone()), parts[1..].to_vec())
            }
        }
        _ => (None, Vec::new()),
    };

    let raw_type = obj
        .get("type")
        .or_else(|| obj.get("transport"))
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase());

    let transport = match raw_type.as_deref() {
        Some("sse") => McpTransportKind::Sse,
        Some("http" | "streamable-http" | "streamable_http" | "streamablehttp" | "remote") => {
            McpTransportKind::StreamableHttp
        }
        Some("stdio" | "local") => McpTransportKind::Stdio,
        _ => {
            if let Some(u) = url.as_deref() {
                if u.to_ascii_lowercase().ends_with("/sse")
                    || u.to_ascii_lowercase().contains("/sse?")
                {
                    McpTransportKind::Sse
                } else {
                    McpTransportKind::StreamableHttp
                }
            } else if command.is_some() {
                McpTransportKind::Stdio
            } else {
                return Err("缺少 command 或 url".to_owned());
            }
        }
    };

    if transport == McpTransportKind::Stdio && command.is_none() {
        return Err("stdio 传输缺少 command".to_owned());
    }
    if transport != McpTransportKind::Stdio && url.is_none() {
        return Err("远程传输缺少 url".to_owned());
    }

    let cwd = obj
        .get("cwd")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let mut env = BTreeMap::new();
    let mut secret_env = BTreeMap::new();
    if let Some(env_obj) = obj
        .get("env")
        .or_else(|| obj.get("environment"))
        .and_then(Value::as_object)
    {
        for (k, v) in env_obj {
            let val_str = match v {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                Value::Bool(b) => b.to_string(),
                _ => continue,
            };
            if is_secret_key_name(k) {
                secret_env.insert(k.clone(), val_str);
            } else {
                env.insert(k.clone(), val_str);
            }
        }
    }

    let mut headers = BTreeMap::new();
    let mut secret_headers = BTreeMap::new();
    if let Some(hdr_obj) = obj.get("headers").and_then(Value::as_object) {
        for (k, v) in hdr_obj {
            if let Some(val_str) = v.as_str() {
                if is_secret_key_name(k) {
                    secret_headers.insert(k.clone(), val_str.to_owned());
                } else {
                    headers.insert(k.clone(), val_str.to_owned());
                }
            }
        }
    }

    let secret_env_keys: Vec<String> = secret_env.keys().cloned().collect();
    let secret_header_keys: Vec<String> = secret_headers.keys().cloned().collect();
    let suggested_instance_policy = suggest_instance_policy(
        name,
        transport,
        command.as_deref(),
        &args,
        cwd.as_deref(),
    );
    let pinned_version = extract_pinned_version(command.as_deref(), &args);
    let content_hash = compute_mcp_content_hash(
        transport,
        command.as_deref(),
        &args,
        cwd.as_deref(),
        url.as_deref(),
        &env,
        &secret_env_keys,
        &headers,
        &secret_header_keys,
    );

    Ok(ParsedMcpServerEntry {
        draft: McpParsedDraft {
            name: name.trim().to_owned(),
            transport,
            command,
            args,
            cwd,
            env,
            secret_env_keys,
            url,
            headers,
            secret_header_keys,
            suggested_instance_policy,
            pinned_version,
            requires_stdio_confirmation: transport == McpTransportKind::Stdio,
            content_hash,
        },
        secret_env,
        secret_headers,
    })
}
