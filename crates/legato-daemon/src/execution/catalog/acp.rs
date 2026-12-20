use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use legato_protocol::{AgentAvailability, AuthMethodInfo, AuthMethodKind, ModelInfo};
use serde_json::{Value, json};

use super::{
    JsonlChild, LiveProbeOutcome, ScratchDir, VALID_EFFORTS, dedup_models,
    default_auth_methods_for_agent, extract_release_date, list_val, normalize_efforts, str_val,
};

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

pub(super) fn probe_acp_live(agent_id: &str, binary_path: &Path) -> Option<LiveProbeOutcome> {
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
