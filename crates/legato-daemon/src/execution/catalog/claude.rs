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

pub(super) fn probe_claude_live(binary_path: &Path) -> Option<LiveProbeOutcome> {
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
                acp_modes: Vec::new(),
                acp_current_mode_id: None,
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
            acp_modes: Vec::new(),
            acp_current_mode_id: None,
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
