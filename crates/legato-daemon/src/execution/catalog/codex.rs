use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use legato_protocol::{AgentAvailability, ModelInfo};
use serde_json::{Value, json};

use super::{
    JsonlChild, LiveProbeOutcome, dedup_models, default_auth_methods_for_agent,
    extract_release_date, list_val, normalize_efforts, str_val,
};
use crate::infra::sandbox::home_dir;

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

pub(super) fn probe_codex_live(binary_path: &Path) -> Option<LiveProbeOutcome> {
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
                    acp_modes: Vec::new(),
                    acp_current_mode_id: None,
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
                acp_modes: Vec::new(),
                acp_current_mode_id: None,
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
                    acp_modes: Vec::new(),
                    acp_current_mode_id: None,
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
        acp_modes: Vec::new(),
        acp_current_mode_id: None,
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
