use std::collections::HashSet;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use legato_protocol::{AgentAvailability, AuthMethodInfo, AuthMethodKind, ModelInfo};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::sandbox::home_dir;

struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new(prefix: &str) -> Option<Self> {
        let dir = std::env::temp_dir().join(format!("legato_{prefix}_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).ok()?;
        let canon = dir.canonicalize().unwrap_or(dir);
        Some(Self(canon))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Result of a live protocol handshake + model catalog read against an installed CLI.
#[derive(Debug, Clone)]
pub struct LiveProbeOutcome {
    pub availability: AgentAvailability,
    pub version: Option<String>,
    pub auth_source: Option<String>,
    pub models: Vec<ModelInfo>,
    pub auth_methods: Vec<AuthMethodInfo>,
    pub diagnostics: Option<String>,
}

/// Default structured authentication methods offered in-app for each known CLI.
#[must_use]
pub fn default_auth_methods_for_agent(agent_id: &str) -> Vec<AuthMethodInfo> {
    match agent_id {
        "claude" => vec![
            AuthMethodInfo {
                id: "claudeai".to_owned(),
                name: "Claude.ai (Browser OAuth)".to_owned(),
                description: Some("Sign in with Claude Pro / Max subscription".to_owned()),
                kind: AuthMethodKind::OauthBrowser,
            },
            AuthMethodInfo {
                id: "console".to_owned(),
                name: "Anthropic Console".to_owned(),
                description: Some("Sign in with Anthropic Console API billing".to_owned()),
                kind: AuthMethodKind::OauthBrowser,
            },
            AuthMethodInfo {
                id: "api_key".to_owned(),
                name: "Anthropic API Key".to_owned(),
                description: Some(
                    "Store encrypted in Legato Vault (zero global pollution)".to_owned(),
                ),
                kind: AuthMethodKind::ApiKey,
            },
        ],
        "codex" => vec![
            AuthMethodInfo {
                id: "chatgpt".to_owned(),
                name: "ChatGPT (Browser OAuth)".to_owned(),
                description: Some("Official Codex app-server OAuth flow".to_owned()),
                kind: AuthMethodKind::OauthBrowser,
            },
            AuthMethodInfo {
                id: "chatgptDeviceCode".to_owned(),
                name: "ChatGPT Device Code".to_owned(),
                description: Some("Sign in with a one-time verification code".to_owned()),
                kind: AuthMethodKind::DeviceCode,
            },
            AuthMethodInfo {
                id: "apiKey".to_owned(),
                name: "OpenAI API Key".to_owned(),
                description: Some(
                    "Store encrypted in Legato Vault (zero global pollution)".to_owned(),
                ),
                kind: AuthMethodKind::ApiKey,
            },
        ],
        "agy" => vec![
            AuthMethodInfo {
                id: "oauth-personal".to_owned(),
                name: "Continue with Google".to_owned(),
                description: Some("ACP Google OAuth sign-in".to_owned()),
                kind: AuthMethodKind::OauthBrowser,
            },
            AuthMethodInfo {
                id: "gemini-api-key".to_owned(),
                name: "Gemini API Key".to_owned(),
                description: Some(
                    "Store encrypted in Legato Vault (zero global pollution)".to_owned(),
                ),
                kind: AuthMethodKind::ApiKey,
            },
        ],
        "dsh" => vec![AuthMethodInfo {
            id: "api_key".to_owned(),
            name: "DeepSeek API Key".to_owned(),
            description: Some("Store encrypted in Legato Vault".to_owned()),
            kind: AuthMethodKind::ApiKey,
        }],
        "kimi" => vec![
            AuthMethodInfo {
                id: "interactive_pty".to_owned(),
                name: "In-App Terminal Login".to_owned(),
                description: Some("Run `kimi login` inside embedded terminal".to_owned()),
                kind: AuthMethodKind::InteractivePty,
            },
            AuthMethodInfo {
                id: "api_key".to_owned(),
                name: "Moonshot API Key".to_owned(),
                description: Some("Store encrypted in Legato Vault".to_owned()),
                kind: AuthMethodKind::ApiKey,
            },
        ],
        _ => vec![AuthMethodInfo {
            id: "interactive_pty".to_owned(),
            name: "In-App Terminal Login".to_owned(),
            description: Some("Complete login inside embedded terminal".to_owned()),
            kind: AuthMethodKind::InteractivePty,
        }],
    }
}

/// Parse ACP `initialize.result.authMethods` into structured `AuthMethodInfo` entries.
#[must_use]
pub fn parse_acp_auth_methods(init: &Value) -> Vec<AuthMethodInfo> {
    let mut methods = Vec::new();
    for raw in list_val(&init["authMethods"]) {
        let id = str_val(&raw["id"]).to_owned();
        if id.is_empty() {
            continue;
        }
        let name = raw["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(&id)
            .to_owned();
        let description = raw["description"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let lower_id = id.to_ascii_lowercase();
        let lower_name = name.to_ascii_lowercase();
        let kind = if lower_id.contains("api")
            || lower_id.contains("key")
            || lower_name.contains("api key")
        {
            AuthMethodKind::ApiKey
        } else if lower_id.contains("device") || lower_name.contains("device") {
            AuthMethodKind::DeviceCode
        } else {
            AuthMethodKind::OauthBrowser
        };
        methods.push(AuthMethodInfo {
            id,
            name,
            description,
            kind,
        });
    }
    methods
}

const VALID_EFFORTS: &[&str] = &[
    "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
];

/// Probe one installed CLI binary for real auth status, version, and full dynamic model catalog.
#[must_use]
pub fn probe_cli_live(agent_id: &str, binary_path: &Path) -> Option<LiveProbeOutcome> {
    match agent_id {
        "codex" => probe_codex_live(binary_path),
        "claude" => probe_claude_live(binary_path),
        "pi" => probe_pi_live(binary_path),
        "agy" | "opencode" | "kimi" | "dsh" => probe_acp_live(agent_id, binary_path),
        _ => None,
    }
}

struct JsonlChild {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<String>,
}

impl JsonlChild {
    fn spawn(cmd: &mut Command) -> Option<Self> {
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let stdin = child.stdin.take()?;
        let stdout = child.stdout.take()?;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Some(Self { child, stdin, rx })
    }

    fn send(&mut self, msg: &Value) -> bool {
        let Ok(encoded) = serde_json::to_string(msg) else {
            return false;
        };
        if self.stdin.write_all(encoded.as_bytes()).is_err() {
            return false;
        }
        if self.stdin.write_all(b"\n").is_err() {
            return false;
        }
        self.stdin.flush().is_ok()
    }

    fn recv_json(&self, deadline: Instant) -> Option<Value> {
        loop {
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            let line = self
                .rx
                .recv_timeout(deadline.saturating_duration_since(now))
                .ok()?;
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
                return Some(val);
            }
        }
    }
}

impl Drop for JsonlChild {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn str_val(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

fn list_val(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

fn normalize_efforts(raw: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for item in list_val(raw) {
        let candidate = item
            .as_str()
            .unwrap_or_else(|| str_val(&item["reasoningEffort"]));
        if VALID_EFFORTS.contains(&candidate) && !out.iter().any(|x| x == candidate) {
            out.push(candidate.to_owned());
        }
    }
    out
}

fn extract_release_date(raw: &Value) -> Option<String> {
    ["releaseDate", "release_date", "releasedAt", "released_at"]
        .iter()
        .find_map(|key| {
            raw[*key]
                .as_str()
                .filter(|v| !v.is_empty() && v.len() <= 40)
                .map(ToOwned::to_owned)
        })
}

fn dedup_models(mut rows: Vec<ModelInfo>) -> Vec<ModelInfo> {
    let mut seen = HashSet::new();
    rows.retain(|m| !m.id.trim().is_empty() && seen.insert(m.id.clone()));
    for m in &mut rows {
        if m.display_name.trim().is_empty() {
            m.display_name = m.id.clone();
        }
    }
    rows
}

fn codex_rpc(
    child: &mut JsonlChild,
    deadline: Instant,
    id: i64,
    method: &str,
    params: Value,
) -> Result<Value, (Option<i64>, String)> {
    if !child.send(&json!({"id": id, "method": method, "params": params})) {
        return Err((None, format!("failed sending {method} to codex app-server")));
    }
    while let Some(msg) = child.recv_json(deadline) {
        if msg["id"].as_i64() != Some(id) || msg.get("method").is_some() {
            continue;
        }
        if !msg["error"].is_null() {
            let code = msg["error"]["code"].as_i64();
            let detail = msg["error"]["message"]
                .as_str()
                .unwrap_or("codex rpc error")
                .to_owned();
            return Err((code, detail));
        }
        if let Some(result) = msg.get("result").filter(|r| r.is_object()) {
            return Ok(result.clone());
        }
        return Err((None, "invalid codex result shape".to_owned()));
    }
    Err((None, format!("timed out waiting for codex {method}")))
}

fn probe_codex_live(binary_path: &Path) -> Option<LiveProbeOutcome> {
    let home = home_dir().unwrap_or_else(|| Path::new(".").to_path_buf());
    let mut cmd = Command::new(binary_path);
    cmd.arg("app-server")
        .current_dir(&home)
        .env("NO_COLOR", "1");
    let mut child = JsonlChild::spawn(&mut cmd)?;
    let deadline = Instant::now() + Duration::from_secs(12);

    let init = codex_rpc(
        &mut child,
        deadline,
        1,
        "initialize",
        json!({"clientInfo": {"name": "legato", "version": env!("CARGO_PKG_VERSION")}}),
    )
    .ok()?;
    let _ = child.send(&json!({"method": "initialized", "params": {}}));

    let version = str_val(&init["userAgent"])
        .split_whitespace()
        .next()
        .and_then(|s| s.split_once('/'))
        .map(|(_, v)| v.to_owned())
        .filter(|v| !v.is_empty() && v.len() < 50);

    let mut auth_source: Option<String> = None;
    match codex_rpc(
        &mut child,
        deadline,
        2,
        "account/read",
        json!({"refreshToken": false}),
    ) {
        Ok(auth) => {
            let acct_type = str_val(&auth["account"]["type"]);
            if acct_type == "chatgpt" {
                auth_source = Some("ChatGPT".to_owned());
            } else if acct_type == "apiKey" {
                auth_source = Some("API Key".to_owned());
            } else if !acct_type.is_empty() {
                auth_source = Some(acct_type.to_owned());
            } else if auth["requiresOpenaiAuth"] == Value::Bool(false) {
                auth_source = Some("local_config".to_owned());
            } else if auth.get("account").is_some_and(Value::is_null) {
                return Some(LiveProbeOutcome {
                    availability: AgentAvailability::NeedsAuth,
                    version,
                    auth_source: None,
                    models: Vec::new(),
                    auth_methods: default_auth_methods_for_agent("codex"),
                    diagnostics: Some("Codex 需要登录".to_owned()),
                });
            }
        }
        Err((Some(401 | -32000), _)) => {
            return Some(LiveProbeOutcome {
                availability: AgentAvailability::NeedsAuth,
                version,
                auth_source: None,
                models: Vec::new(),
                auth_methods: default_auth_methods_for_agent("codex"),
                diagnostics: Some("Codex 需要登录".to_owned()),
            });
        }
        Err(_) => {}
    }

    let mut pages = Vec::new();
    let mut cursor = Value::Null;
    for req_id in 3..=12 {
        match codex_rpc(
            &mut child,
            deadline,
            req_id,
            "model/list",
            json!({"cursor": cursor, "limit": 100}),
        ) {
            Ok(reply) => {
                pages.push(reply.clone());
                cursor = reply["nextCursor"].clone();
                if cursor.is_null() {
                    break;
                }
            }
            Err((Some(401 | -32000), _)) => {
                return Some(LiveProbeOutcome {
                    availability: AgentAvailability::NeedsAuth,
                    version,
                    auth_source: None,
                    models: Vec::new(),
                    auth_methods: default_auth_methods_for_agent("codex"),
                    diagnostics: Some("Codex 需要登录".to_owned()),
                });
            }
            Err(_) => break,
        }
    }

    let mut models = parse_codex_model_pages(&pages);

    let cfg_deadline = deadline.min(Instant::now() + Duration::from_millis(800));
    if let Ok(cfg_reply) = codex_rpc(
        &mut child,
        cfg_deadline,
        14,
        "config/read",
        json!({"includeLayers": false}),
    ) {
        apply_codex_config_defaults(&mut models, &cfg_reply["config"]);
    }

    Some(LiveProbeOutcome {
        availability: AgentAvailability::Ready,
        version,
        auth_source: auth_source.or_else(|| Some("oauth_local".to_owned())),
        models,
        auth_methods: default_auth_methods_for_agent("codex"),
        diagnostics: None,
    })
}

/// Parse paginated `codex app-server` `model/list` replies into structured `ModelInfo` entries.
#[must_use]
pub fn parse_codex_model_pages(pages: &[Value]) -> Vec<ModelInfo> {
    let mut rows = Vec::new();
    for page in pages {
        for raw in list_val(&page["data"]) {
            let id = str_val(&raw["model"]).to_owned();
            if id.is_empty() {
                continue;
            }
            let display_name = str_val(&raw["displayName"]).to_owned();
            let reasoning_efforts = normalize_efforts(&raw["supportedReasoningEfforts"]);
            let default_effort = ["defaultReasoningEffort", "defaultEffort"]
                .iter()
                .find_map(|k| {
                    raw[*k]
                        .as_str()
                        .filter(|lvl| reasoning_efforts.iter().any(|x| x == lvl))
                        .map(ToOwned::to_owned)
                });
            rows.push(ModelInfo {
                id,
                display_name,
                is_default: raw["isDefault"].as_bool().unwrap_or(false),
                reasoning_efforts,
                default_effort,
                release_date: extract_release_date(raw),
            });
        }
    }
    dedup_models(rows)
}

/// Apply local `~/.codex/config.toml` default model and reasoning effort override onto `model/list`.
pub fn apply_codex_config_defaults(models: &mut [ModelInfo], config: &Value) {
    let configured = str_val(&config["model"]);
    let effort = str_val(&config["model_reasoning_effort"]);
    if !configured.is_empty() && models.iter().any(|m| m.id == configured) {
        for m in models.iter_mut() {
            m.is_default = m.id == configured;
        }
    }
    for m in models.iter_mut() {
        if m.is_default && !effort.is_empty() && m.reasoning_efforts.iter().any(|lvl| lvl == effort)
        {
            m.default_effort = Some(effort.to_owned());
        }
    }
}

fn probe_claude_live(binary_path: &Path) -> Option<LiveProbeOutcome> {
    let home = home_dir().unwrap_or_else(|| Path::new(".").to_path_buf());
    let mut cmd = Command::new(binary_path);
    cmd.args([
        "--output-format",
        "stream-json",
        "--input-format",
        "stream-json",
        "--verbose",
        "--setting-sources",
        "user",
        "--no-session-persistence",
    ])
    .current_dir(&home)
    .env("NO_COLOR", "1");

    let mut child = JsonlChild::spawn(&mut cmd)?;
    let deadline = Instant::now() + Duration::from_secs(12);
    if !child.send(&json!({
        "type": "control_request",
        "request_id": "init-1",
        "request": { "subtype": "initialize" }
    })) {
        return None;
    }

    while let Some(msg) = child.recv_json(deadline) {
        if msg["type"].as_str() != Some("control_response") {
            continue;
        }
        let inner = &msg["response"];
        if inner["request_id"].as_str() != Some("init-1") {
            continue;
        }
        if inner["subtype"].as_str() != Some("success") {
            let reason = inner["error"]
                .as_str()
                .unwrap_or("Claude Code 初始化失败")
                .to_owned();
            let lower = reason.to_lowercase();
            let needs_auth = lower.contains("auth")
                || lower.contains("login")
                || lower.contains("sign in")
                || lower.contains("api key");
            return Some(LiveProbeOutcome {
                availability: if needs_auth {
                    AgentAvailability::NeedsAuth
                } else {
                    AgentAvailability::Unknown
                },
                version: None,
                auth_source: None,
                models: Vec::new(),
                auth_methods: default_auth_methods_for_agent("claude"),
                diagnostics: Some(reason),
            });
        }
        let payload = &inner["response"];
        let version = payload["claude_code_version"]
            .as_str()
            .filter(|v| !v.is_empty())
            .map(ToOwned::to_owned);
        let models = parse_claude_initialize_models(&payload["models"]);
        let auth_source = payload
            .pointer("/account/apiKeySource")
            .and_then(Value::as_str)
            .or_else(|| {
                payload
                    .pointer("/account/subscriptionType")
                    .and_then(Value::as_str)
            })
            .map(ToOwned::to_owned)
            .or_else(|| Some("oauth_local".to_owned()));

        return Some(LiveProbeOutcome {
            availability: AgentAvailability::Ready,
            version,
            auth_source,
            models,
            auth_methods: default_auth_methods_for_agent("claude"),
            diagnostics: None,
        });
    }
    None
}

/// Parse Claude Code's `control_response.response.models` array into `ModelInfo` entries.
#[must_use]
pub fn parse_claude_initialize_models(raw_models: &Value) -> Vec<ModelInfo> {
    let mut rows = Vec::new();
    for raw in list_val(raw_models) {
        let id = str_val(&raw["value"]).to_owned();
        if id.is_empty() {
            continue;
        }
        let display_name = str_val(&raw["displayName"]).to_owned();
        let reasoning_efforts = normalize_efforts(&raw["supportedEffortLevels"]);
        let default_effort = ["defaultEffortLevel", "defaultEffort"]
            .iter()
            .find_map(|k| {
                raw[*k]
                    .as_str()
                    .filter(|lvl| reasoning_efforts.iter().any(|x| x == lvl))
                    .map(ToOwned::to_owned)
            });
        rows.push(ModelInfo {
            is_default: id == "default",
            id,
            display_name,
            reasoning_efforts,
            default_effort,
            release_date: extract_release_date(raw),
        });
    }
    dedup_models(rows)
}

fn acp_rpc(
    child: &mut JsonlChild,
    deadline: Instant,
    id: i64,
    method: &str,
    params: Value,
) -> Result<Value, (Option<i64>, String)> {
    if !child.send(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params
    })) {
        return Err((None, format!("failed sending ACP {method}")));
    }
    while let Some(msg) = child.recv_json(deadline) {
        if msg["method"].is_string() {
            if !msg["id"].is_null() {
                let _ = child.send(&json!({
                    "jsonrpc": "2.0",
                    "id": msg["id"],
                    "error": {"code": -32601, "message": "Unsupported client operation"}
                }));
            }
            continue;
        }
        if msg["id"].as_i64() != Some(id) {
            continue;
        }
        if !msg["error"].is_null() {
            let code = msg["error"]["code"].as_i64();
            let detail = msg["error"]["message"]
                .as_str()
                .unwrap_or("ACP error")
                .to_owned();
            return Err((code, detail));
        }
        return Ok(msg["result"].clone());
    }
    Err((None, format!("ACP {method} timed out")))
}

fn probe_acp_live(agent_id: &str, binary_path: &Path) -> Option<LiveProbeOutcome> {
    let tmp = ScratchDir::new(agent_id)?;
    let cwd = tmp.path().to_path_buf();
    let mut cmd = Command::new(binary_path);
    if agent_id == "dsh" {
        cmd.args(["--profile", "acp"]);
    } else {
        cmd.arg("acp");
    }
    cmd.current_dir(&cwd)
        .env("NO_COLOR", "1")
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
        .env("OPENCODE_DISABLE_AUTOUPDATE", "true")
        .env("BROWSER", "/usr/bin/false");

    let mut child = JsonlChild::spawn(&mut cmd)?;
    let init_deadline = Instant::now() + Duration::from_secs(10);
    let init = acp_rpc(
        &mut child,
        init_deadline,
        1,
        "initialize",
        json!({
            "protocolVersion": 1,
            "clientInfo": {"name": "legato", "version": env!("CARGO_PKG_VERSION")},
            "clientCapabilities": {
                "fs": {"readTextFile": true, "writeTextFile": false},
                "terminal": false
            }
        }),
    )
    .ok()?;

    let version = init
        .pointer("/agentInfo/version")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned);
    let parsed_methods = parse_acp_auth_methods(&init);
    let auth_methods = if parsed_methods.is_empty() {
        default_auth_methods_for_agent(agent_id)
    } else {
        parsed_methods
    };

    let sess_deadline = Instant::now() + Duration::from_secs(15);
    match acp_rpc(
        &mut child,
        sess_deadline,
        2,
        "session/new",
        json!({"cwd": cwd, "mcpServers": []}),
    ) {
        Ok(session) => {
            let models = parse_acp_session_models(&session);
            Some(LiveProbeOutcome {
                availability: AgentAvailability::Ready,
                version,
                auth_source: Some("acp_session".to_owned()),
                models,
                auth_methods,
                diagnostics: None,
            })
        }
        Err((code, detail)) => {
            let lower = detail.to_lowercase();
            let is_auth = code == Some(-32000)
                || ["auth", "login", "sign in", "credential", "api key", "登录"]
                    .iter()
                    .any(|kw| lower.contains(kw));
            if is_auth {
                Some(LiveProbeOutcome {
                    availability: AgentAvailability::NeedsAuth,
                    version,
                    auth_source: None,
                    models: Vec::new(),
                    auth_methods,
                    diagnostics: Some(format!("请先在本机完成登录 ({detail})")),
                })
            } else {
                Some(LiveProbeOutcome {
                    availability: AgentAvailability::Unknown,
                    version,
                    auth_source: None,
                    models: Vec::new(),
                    auth_methods,
                    diagnostics: Some(detail),
                })
            }
        }
    }
}

fn acp_model_option(source: &Value) -> Option<&Value> {
    list_val(&source["configOptions"])
        .iter()
        .find(|v| v["category"] == "model" || v["id"] == "model")
}

fn acp_effort_option(source: &Value) -> Option<&Value> {
    list_val(&source["configOptions"]).iter().find(|v| {
        !str_val(&v["id"]).is_empty()
            && (v["category"] == "thought_level"
                || matches!(
                    str_val(&v["id"]),
                    "thought_level" | "reasoning_effort" | "effort"
                ))
    })
}

fn acp_option_items(option: &Value) -> Vec<&Value> {
    let mut out = Vec::new();
    for g in list_val(&option["options"]) {
        if g["options"].is_array() {
            out.extend(list_val(&g["options"]));
        } else {
            out.push(g);
        }
    }
    out
}

/// Parse ACP `session/new` response (`models.availableModels` + `configOptions`) into `ModelInfo`.
#[must_use]
pub fn parse_acp_session_models(session: &Value) -> Vec<ModelInfo> {
    let opt = acp_model_option(session);
    let opt_items = opt.map(acp_option_items).unwrap_or_default();
    let current = opt
        .and_then(|o| o["currentValue"].as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| str_val(&session["models"]["currentModelId"]));

    let available = list_val(&session["models"]["availableModels"]);
    let mut rows = Vec::new();

    for (raw, id_val) in available
        .iter()
        .map(|v| (v, &v["modelId"]))
        .chain(opt_items.iter().copied().map(|v| (v, &v["value"])))
    {
        let id = str_val(id_val).to_owned();
        if id.is_empty() || rows.iter().any(|r: &ModelInfo| r.id == id) {
            continue;
        }
        let variant = opt_items
            .iter()
            .copied()
            .find(|v| str_val(&v["value"]) == id)
            .unwrap_or(raw);
        let active = if current.is_empty() {
            raw["isDefault"].as_bool().unwrap_or(false)
        } else {
            id == current
        };
        let effort_opt = acp_effort_option(variant)
            .or_else(|| acp_effort_option(raw))
            .or_else(|| acp_effort_option(session).filter(|_| active));

        let reasoning_efforts = if let Some(eo) = effort_opt {
            acp_option_items(eo)
                .into_iter()
                .map(|v| str_val(&v["value"]))
                .filter(|v| VALID_EFFORTS.contains(v))
                .map(ToOwned::to_owned)
                .collect::<Vec<_>>()
        } else {
            let declared = if variant["supportedReasoningEfforts"].is_array() {
                &variant["supportedReasoningEfforts"]
            } else if variant["supportedEffortLevels"].is_array() {
                &variant["supportedEffortLevels"]
            } else if raw["supportedReasoningEfforts"].is_array() {
                &raw["supportedReasoningEfforts"]
            } else {
                &raw["supportedEffortLevels"]
            };
            normalize_efforts(declared)
        };

        let default_effort = effort_opt
            .and_then(|eo| eo["currentValue"].as_str())
            .filter(|v| reasoning_efforts.iter().any(|x| x == v))
            .map(ToOwned::to_owned);

        let display_name = raw["name"]
            .as_str()
            .or_else(|| variant["name"].as_str())
            .unwrap_or(&id)
            .to_owned();

        rows.push(ModelInfo {
            id,
            display_name,
            is_default: active,
            reasoning_efforts,
            default_effort,
            release_date: extract_release_date(raw).or_else(|| extract_release_date(variant)),
        });
    }

    dedup_models(rows)
}

fn probe_pi_live(binary_path: &Path) -> Option<LiveProbeOutcome> {
    let tmp = ScratchDir::new("pi")?;
    let mut cmd = Command::new(binary_path);
    cmd.args([
        "--mode",
        "rpc",
        "--no-tools",
        "--no-extensions",
        "--no-skills",
        "--no-prompt-templates",
        "--no-themes",
    ])
    .current_dir(tmp.path())
    .env("NO_COLOR", "1");

    let mut child = JsonlChild::spawn(&mut cmd)?;
    let deadline = Instant::now() + Duration::from_secs(10);
    if !child.send(&json!({"id": "models", "type": "get_available_models"})) {
        return None;
    }
    while let Some(msg) = child.recv_json(deadline) {
        if msg["id"].as_str() != Some("models") {
            continue;
        }
        if msg["success"] != Value::Bool(true) {
            return Some(LiveProbeOutcome {
                availability: AgentAvailability::NeedsAuth,
                version: None,
                auth_source: None,
                models: Vec::new(),
                auth_methods: default_auth_methods_for_agent("pi"),
                diagnostics: Some("请在 Pi 中完成登录".to_owned()),
            });
        }
        let items = if msg["data"]["models"].is_array() {
            list_val(&msg["data"]["models"])
        } else {
            list_val(&msg["data"])
        };
        let mut models = Vec::new();
        for m in items {
            let id = str_val(&m["id"]).to_owned();
            if id.is_empty() {
                continue;
            }
            let title = m["name"].as_str().unwrap_or(&id).to_owned();
            models.push(ModelInfo {
                id,
                display_name: title,
                is_default: false,
                reasoning_efforts: normalize_efforts(&m["supportedReasoningEfforts"]),
                default_effort: None,
                release_date: extract_release_date(m),
            });
        }
        return Some(LiveProbeOutcome {
            availability: if models.is_empty() {
                AgentAvailability::NeedsAuth
            } else {
                AgentAvailability::Ready
            },
            version: None,
            auth_source: (!models.is_empty()).then(|| "pi_rpc".to_owned()),
            models: dedup_models(models),
            auth_methods: default_auth_methods_for_agent("pi"),
            diagnostics: None,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_codex_model_pages_and_applies_local_config_override() {
        let page = json!({
            "data": [
                {
                    "model": "vibeapi/claude-opus-4-6",
                    "displayName": "Claude Opus 4.6 · vibeapi",
                    "isDefault": true,
                    "defaultReasoningEffort": "ultra",
                    "supportedReasoningEfforts": [
                        {"reasoningEffort": "low"},
                        {"reasoningEffort": "medium"},
                        {"reasoningEffort": "high"},
                        {"reasoningEffort": "ultra"},
                        {"reasoningEffort": "persistent"}
                    ]
                },
                {
                    "model": "grok/grok-4.7",
                    "displayName": "Grok 4.7",
                    "isDefault": false,
                    "supportedReasoningEfforts": [
                        {"reasoningEffort": "high"},
                        {"reasoningEffort": "ultra"}
                    ]
                }
            ]
        });
        let mut models = parse_codex_model_pages(&[page]);
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].display_name, "Claude Opus 4.6 · vibeapi");
        assert_eq!(
            models[0].reasoning_efforts,
            vec!["low", "medium", "high", "ultra"]
        );
        assert!(models[0].is_default);

        apply_codex_config_defaults(
            &mut models,
            &json!({"model": "grok/grok-4.7", "model_reasoning_effort": "ultra"}),
        );
        assert!(!models[0].is_default);
        assert!(models[1].is_default);
        assert_eq!(models[1].default_effort.as_deref(), Some("ultra"));
    }

    #[test]
    fn parses_claude_initialize_models_with_effort_levels() {
        let raw = json!([
            {
                "value": "default",
                "displayName": "Default (recommended)",
                "supportedEffortLevels": ["low", "medium", "high", "xhigh", "max"]
            },
            {
                "value": "vibeapi/claude-opus-5-5[1m]",
                "displayName": "Claude Opus 5.5 · vibeapi",
                "supportedEffortLevels": ["low", "medium", "high", "xhigh", "max"]
            }
        ]);
        let models = parse_claude_initialize_models(&raw);
        assert_eq!(models.len(), 2);
        assert!(models[0].is_default);
        assert_eq!(models[1].id, "vibeapi/claude-opus-5-5[1m]");
        assert_eq!(models[1].display_name, "Claude Opus 5.5 · vibeapi");
        assert_eq!(
            models[1].reasoning_efforts,
            vec!["low", "medium", "high", "xhigh", "max"]
        );
    }

    #[test]
    fn parses_acp_session_models_and_thought_levels() {
        let session = json!({
            "models": {
                "currentModelId": "gemini-3-pro",
                "availableModels": [
                    {"modelId": "gemini-3-pro", "name": "Gemini 3 Pro"},
                    {"modelId": "gemini-3-flash", "name": "Gemini 3 Flash"}
                ]
            },
            "configOptions": [
                {
                    "id": "thought_level",
                    "category": "thought_level",
                    "currentValue": "high",
                    "options": [
                        {"value": "low", "name": "Low"},
                        {"value": "high", "name": "High"}
                    ]
                }
            ]
        });
        let models = parse_acp_session_models(&session);
        assert_eq!(models.len(), 2);
        assert!(models[0].is_default);
        assert_eq!(models[0].display_name, "Gemini 3 Pro");
        assert_eq!(models[0].reasoning_efforts, vec!["low", "high"]);
        assert_eq!(models[0].default_effort.as_deref(), Some("high"));
        assert!(!models[1].is_default);
    }
}
