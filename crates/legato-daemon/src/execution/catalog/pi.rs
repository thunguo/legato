use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use legato_protocol::{AgentAvailability, ModelInfo};
use serde_json::{Value, json};

use super::{
    JsonlChild, LiveProbeOutcome, ScratchDir, dedup_models, default_auth_methods_for_agent,
    extract_release_date, list_val, normalize_efforts, str_val,
};

pub(super) fn probe_pi_live(binary_path: &Path) -> Option<LiveProbeOutcome> {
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
                acp_modes: Vec::new(),
                acp_current_mode_id: None,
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
            acp_modes: Vec::new(),
            acp_current_mode_id: None,
        });
    }
    None
}
