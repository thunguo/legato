pub mod acp;
pub mod claude;
pub mod codex;
pub mod pi;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use legato_db::NewAttentionItem;
use legato_gateway::GatewayRuntime;
use legato_protocol::{
    AttentionDecision, AttentionKind, AttentionOption, AttentionSummaryState, ErrorCode,
    IsolationMode, McpTransportKind, NodeStatus, NoteDeliveryMode, PermissionMode, PushEvent,
    RpcError, RunStatus,
};
use tokio::sync::{mpsc, oneshot, watch};
use uuid::Uuid;

use crate::adapter::{
    AdapterRunOutput, AdapterRunRequest, CliDialect, build_scoped_gateway_injection,
    copy_kimi_non_secret_user_settings,
};
use crate::attention_bus::AttentionBus;
use crate::mcp_hub::McpRunInjection;
use crate::sandbox::home_dir;

/// Runtime context attached to interactive user runs so any Harness protocol bridge
/// can route mid-run permission prompts and user questions through the unified `AttentionBus`.
#[derive(Debug, Clone)]
pub struct BridgeAttentionContext {
    pub attention: Arc<AttentionBus>,
    pub workspace_id: String,
    pub workspace_name: String,
    pub thread_id: String,
    pub thread_title: String,
    pub run_id: String,
    pub node_id: String,
    pub agent_id: String,
    pub slot_key: Option<String>,
    pub slot_label: Option<String>,
    pub original_input: String,
    pub permission_mode: PermissionMode,
    pub cancel_rx: watch::Receiver<bool>,
}

/// RAII guard for temporary per-run config directories used by scoped gateway injection.
#[derive(Debug)]
pub struct ScopedBridgeDirGuard(pub PathBuf);

impl Drop for ScopedBridgeDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Scoped environment & prefix arguments for launching any bidirectional Harness subprocess
/// while preserving 100% of A/B process-level gateway injection and zero global CLI mutation.
#[derive(Debug)]
pub struct PreparedBridgeEnv {
    pub env: Vec<(String, String)>,
    pub prefix_args: Vec<String>,
    pub mcp_cli_args: Vec<String>,
    pub acp_mcp_servers: Vec<serde_json::Value>,
    pub scoped_file_arg: Option<(String, PathBuf)>,
    pub resolved_model: Option<String>,
    pub using_gateway: bool,
    pub _guards: Vec<ScopedBridgeDirGuard>,
}

/// Effective permission policy after combining `IsolationMode::ReadOnly` and `PermissionMode`.
#[must_use]
pub fn effective_permission_mode(
    isolation: IsolationMode,
    requested: PermissionMode,
) -> PermissionMode {
    if isolation == IsolationMode::ReadOnly {
        PermissionMode::ReadOnly
    } else {
        requested
    }
}

/// Build zero-pollution process-scoped environment and temporary config directories for
/// bidirectional protocol bridges (`claude`, `codex`, `agy`, `kimi`, `opencode`, `dsh`, `pi`).
pub fn prepare_bridge_env(
    dialect: CliDialect,
    gateway: Option<&GatewayRuntime>,
    req: &AdapterRunRequest,
    permission_mode: PermissionMode,
    user_home_override: Option<&Path>,
) -> PreparedBridgeEnv {
    let mut env = Vec::new();
    let mut prefix_args = Vec::new();
    let mut mcp_cli_args = Vec::new();
    let mut acp_mcp_servers = Vec::new();
    let mut scoped_file_arg = None;
    let mut resolved_model = req.model.clone();
    let mut using_gateway = false;
    let mut guards = Vec::new();

    if let Some(fake_home) = user_home_override {
        env.push(("HOME".to_owned(), fake_home.display().to_string()));
    }

    if let Some(gw) = gateway {
        let effective_binding = req
            .binding_override
            .clone()
            .unwrap_or_else(|| gw.vault.binding_for_agent(&req.agent_id));
        if let legato_gateway::AgentGatewayBinding::LegatoGateway {
            target_id,
            default_model,
        } = effective_binding
        {
            using_gateway = true;
            if resolved_model.is_none() {
                resolved_model = default_model;
            }
            let effective_model = resolved_model
                .as_deref()
                .map(str::trim)
                .filter(|m| !m.is_empty() && *m != "default");
            let base_url = if req.agent_id == "agy"
                && let Some(m) = effective_model
            {
                gw.target_base_url_with_model(&target_id, Some(m))
            } else {
                gw.target_base_url(&target_id)
            };

            let inj = build_scoped_gateway_injection(
                dialect,
                &req.agent_id,
                &base_url,
                &gw.token,
                resolved_model.as_deref(),
            );
            env.extend(inj.env);
            prefix_args.extend(inj.prefix_args);

            // Live-verified bridge overrides (never mutating any global CLI config dir!):
            match req.agent_id.as_str() {
                "claude" => {
                    // Isolate Claude config/session directory during gateway-bound fresh runs so
                    // `~/.claude` is never touched or polluted by Legato gateway runs.
                    if req.resume_session_id.is_none() {
                        let tmp_cfg = std::env::temp_dir().join(format!(
                            "legato-claude-cfg-{}",
                            Uuid::new_v4().simple()
                        ));
                        if std::fs::create_dir_all(&tmp_cfg).is_ok() {
                            env.push(("CLAUDE_CONFIG_DIR".to_owned(), tmp_cfg.display().to_string()));
                            guards.push(ScopedBridgeDirGuard(tmp_cfg));
                        }
                    }
                }
                "codex" => {
                    // Isolate CODEX_HOME during gateway-bound fresh runs so `~/.codex` is never touched.
                    if req.resume_session_id.is_none() {
                        let tmp_home = std::env::temp_dir().join(format!(
                            "legato-codex-home-{}",
                            Uuid::new_v4().simple()
                        ));
                        if std::fs::create_dir_all(&tmp_home).is_ok() {
                            env.push(("CODEX_HOME".to_owned(), tmp_home.display().to_string()));
                            guards.push(ScopedBridgeDirGuard(tmp_home));
                        }
                    }
                }
                "agy" => {
                    // `agy acp` does not accept `--no-server`/`--settings` CLI flags; it reads
                    // `$HOME/.gemini/antigravity-cli/settings.json`. Create an isolated ephemeral
                    // HOME for this gateway-bound run so `~/.gemini` is never touched.
                    prefix_args.clear();
                    let tmp_home = std::env::temp_dir()
                        .join(format!("legato-agy-acp-home-{}", Uuid::new_v4().simple()));
                    let agy_dir = tmp_home.join(".gemini").join("antigravity-cli");
                    if std::fs::create_dir_all(&agy_dir).is_ok()
                        && std::fs::write(
                            agy_dir.join("settings.json"),
                            r#"{"modelProvider":"gemini"}"#,
                        )
                        .is_ok()
                    {
                        env.push(("HOME".to_owned(), tmp_home.display().to_string()));
                        guards.push(ScopedBridgeDirGuard(tmp_home));
                    }
                }
                "opencode" => {
                    // Live-verified against `opencode` v1.19.6 ACP:
                    // 1) Enable `"tool_call": true` on the gateway model so OpenCode registers tools.
                    // 2) Set `"permission"` according to Legato's `PermissionMode` (`ask` / `allow` / read-only).
                    // 3) Isolate XDG dirs so OpenCode never rewrites `~/.config/opencode/opencode.json`.
                    let model_id = effective_model.unwrap_or("default");
                    let v1 = format!("{base_url}/v1");
                    let perm_val = match permission_mode {
                        PermissionMode::Ask => serde_json::json!("ask"),
                        PermissionMode::Auto => serde_json::json!("allow"),
                        PermissionMode::ReadOnly => serde_json::json!({
                            "*": "deny",
                            "read": "allow",
                            "glob": "allow",
                            "grep": "allow"
                        }),
                    };
                    let cfg_json = serde_json::json!({
                        "$schema": "https://opencode.ai/config.json",
                        "model": format!("legato/{model_id}"),
                        "permission": perm_val,
                        "provider": {
                            "legato": {
                                "npm": "@ai-sdk/openai-compatible",
                                "name": "Legato Gateway",
                                "options": {
                                    "baseURL": v1,
                                    "apiKey": gw.token,
                                },
                                "models": {
                                    model_id: {
                                        "id": model_id,
                                        "name": model_id,
                                        "tool_call": true,
                                        "limit": {
                                            "context": 128_000,
                                            "output": 16_384
                                        }
                                    }
                                }
                            }
                        }
                    })
                    .to_string();
                    env.retain(|(k, _)| k != "OPENCODE_CONFIG_CONTENT");
                    env.push(("OPENCODE_CONFIG_CONTENT".to_owned(), cfg_json));

                    let xdg_root = std::env::temp_dir()
                        .join(format!("legato-opencode-acp-{}", Uuid::new_v4().simple()));
                    let cfg = xdg_root.join("config");
                    let state = xdg_root.join("state");
                    let cache = xdg_root.join("cache");
                    let data = xdg_root.join("data");
                    if std::fs::create_dir_all(&cfg).is_ok()
                        && std::fs::create_dir_all(&state).is_ok()
                        && std::fs::create_dir_all(&cache).is_ok()
                        && std::fs::create_dir_all(&data).is_ok()
                    {
                        env.push(("XDG_CONFIG_HOME".to_owned(), cfg.display().to_string()));
                        env.push(("XDG_STATE_HOME".to_owned(), state.display().to_string()));
                        env.push(("XDG_CACHE_HOME".to_owned(), cache.display().to_string()));
                        env.push(("XDG_DATA_HOME".to_owned(), data.display().to_string()));
                        guards.push(ScopedBridgeDirGuard(xdg_root));
                    }
                }
                _ => {}
            }

            if let Some((env_key, filename, mut content)) = inj.scoped_config_env {
                // Live-verified for `dsh --profile acp`: the `acp` Cordis plugin declares its own
                // `provider`/`model` block separate from `agent-default-model`, so append `- id: acp`
                // to the ephemeral patch overlay!
                if req.agent_id == "dsh" {
                    let model_id = effective_model.unwrap_or("default").replace('"', "\\\"");
                    content.push_str(&format!(
                        "- id: acp\n\
                         \x20\x20config:\n\
                         \x20\x20\x20\x20provider: legato\n\
                         \x20\x20\x20\x20model: \"{model_id}\"\n"
                    ));
                    if permission_mode == PermissionMode::ReadOnly {
                        content.push_str(
                            "- id: approval\n\
                             \x20\x20config:\n\
                             \x20\x20\x20\x20policy: never\n",
                        );
                    }
                }

                let tmp_dir = std::env::temp_dir().join(format!(
                    "legato-bridge-{}-{}",
                    req.agent_id,
                    Uuid::new_v4().simple()
                ));
                if std::fs::create_dir_all(&tmp_dir).is_ok() {
                    if req.agent_id == "kimi" {
                        let base_home = user_home_override.map(Path::to_path_buf).or_else(home_dir);
                        if let Some(h) = base_home {
                            for candidate in [h.join(".kimi-code"), h.join(".kimi")] {
                                copy_kimi_non_secret_user_settings(&candidate, &tmp_dir);
                            }
                        }
                    }
                    let cfg_file = tmp_dir.join(&filename);
                    if std::fs::write(&cfg_file, content).is_ok() {
                        env.push((env_key, tmp_dir.display().to_string()));
                        if let Some(flag) = inj.scoped_file_flag {
                            scoped_file_arg = Some((flag, cfg_file));
                        }
                        guards.push(ScopedBridgeDirGuard(tmp_dir));
                    }
                }
            }
        }
    }

    // Even in NativeOfficial mode, OpenCode still honors `OPENCODE_CONFIG_CONTENT` for permission
    // policy while keeping the user's real XDG auth intact when we don't override XDG_DATA_HOME.
    // For `dsh`, set `DSH_PERMISSION_MODE` cleanly in both gateway and native modes.
    if req.agent_id == "dsh" {
        let mode_str = match permission_mode {
            PermissionMode::ReadOnly => "read-only",
            PermissionMode::Ask => "read-only",
            PermissionMode::Auto => "danger-full-access",
        };
        env.push(("DSH_PERMISSION_MODE".to_owned(), mode_str.to_owned()));
    }

    // Process-scoped Legato MCP Hub injection across ALL 7 Harnesses (zero global config mutation!).
    if let Some(mcp) = req.mcp_injection.as_ref() {
        apply_scoped_mcp_injection(
            &req.agent_id,
            mcp,
            user_home_override,
            &mut env,
            &mut prefix_args,
            &mut mcp_cli_args,
            &mut acp_mcp_servers,
            &mut guards,
        );
    }

    PreparedBridgeEnv {
        env,
        prefix_args,
        mcp_cli_args,
        acp_mcp_servers,
        scoped_file_arg,
        resolved_model,
        using_gateway,
        _guards: guards,
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_scoped_mcp_injection(
    agent_id: &str,
    mcp: &McpRunInjection,
    user_home_override: Option<&Path>,
    env: &mut Vec<(String, String)>,
    prefix_args: &mut Vec<String>,
    mcp_cli_args: &mut Vec<String>,
    acp_mcp_servers: &mut Vec<serde_json::Value>,
    guards: &mut Vec<ScopedBridgeDirGuard>,
) {
    let base_home = user_home_override
        .map(Path::to_path_buf)
        .or_else(home_dir);

    match agent_id {
        "claude" => {
            let tmp_dir = std::env::temp_dir()
                .join(format!("legato-claude-mcp-{}", Uuid::new_v4().simple()));
            if std::fs::create_dir_all(&tmp_dir).is_ok() {
                let mut servers = serde_json::Map::new();
                servers.insert(
                    mcp.hub_server_name.clone(),
                    serde_json::json!({
                        "command": mcp.hub_command,
                        "args": mcp.hub_args
                    }),
                );
                for direct in &mcp.direct_servers {
                    servers.insert(direct.slug.clone(), direct_server_to_standard_json(direct));
                }
                let cfg_path = tmp_dir.join("mcp-config.json");
                let payload = serde_json::json!({ "mcpServers": servers });
                if let Ok(encoded) = serde_json::to_string_pretty(&payload)
                    && std::fs::write(&cfg_path, encoded).is_ok()
                {
                    mcp_cli_args.push("--mcp-config".to_owned());
                    mcp_cli_args.push(cfg_path.display().to_string());
                    if mcp.strict_mode {
                        mcp_cli_args.push("--strict-mcp-config".to_owned());
                    }
                    guards.push(ScopedBridgeDirGuard(tmp_dir));
                }
            }
        }
        "codex" => {
            let cmd_toml = serde_json::to_string(&mcp.hub_command).unwrap_or_default();
            let args_toml = serde_json::to_string(&mcp.hub_args).unwrap_or_else(|_| "[]".to_owned());
            prefix_args.push("-c".to_owned());
            prefix_args.push(format!("mcp_servers.{}.command={cmd_toml}", mcp.hub_server_name));
            prefix_args.push("-c".to_owned());
            prefix_args.push(format!("mcp_servers.{}.args={args_toml}", mcp.hub_server_name));
            // Legato's central `McpHub` already enforces per-tool Auto/Ask/Deny approvals via
            // AttentionBus, so instruct Codex not to reject Hub MCP calls when `approval_policy="never"`.
            prefix_args.push("-c".to_owned());
            prefix_args.push(format!(
                "mcp_servers.{}.default_tools_approval_mode=\"approve\"",
                mcp.hub_server_name
            ));

            for direct in &mcp.direct_servers {
                let key = &direct.slug;
                match direct.transport {
                    McpTransportKind::Stdio => {
                        if let Some(cmd) = &direct.command {
                            let c_t = serde_json::to_string(cmd).unwrap_or_default();
                            prefix_args.push("-c".to_owned());
                            prefix_args.push(format!("mcp_servers.{key}.command={c_t}"));
                        }
                        if !direct.args.is_empty() {
                            let a_t = serde_json::to_string(&direct.args).unwrap_or_else(|_| "[]".to_owned());
                            prefix_args.push("-c".to_owned());
                            prefix_args.push(format!("mcp_servers.{key}.args={a_t}"));
                        }
                        for (ek, ev) in &direct.env {
                            let v_t = serde_json::to_string(ev).unwrap_or_default();
                            prefix_args.push("-c".to_owned());
                            prefix_args.push(format!("mcp_servers.{key}.env.{ek}={v_t}"));
                        }
                    }
                    McpTransportKind::StreamableHttp | McpTransportKind::Sse => {
                        if let Some(url) = &direct.url {
                            let u_t = serde_json::to_string(url).unwrap_or_default();
                            prefix_args.push("-c".to_owned());
                            prefix_args.push(format!("mcp_servers.{key}.url={u_t}"));
                        }
                    }
                }
            }

            // Strict mode on Codex: isolate CODEX_HOME (copying auth.json only, excluding user mcp_servers).
            if mcp.strict_mode && !env.iter().any(|(k, _)| k == "CODEX_HOME") {
                let tmp_home = std::env::temp_dir()
                    .join(format!("legato-codex-strict-{}", Uuid::new_v4().simple()));
                if std::fs::create_dir_all(&tmp_home).is_ok() {
                    if let Some(h) = base_home.as_ref() {
                        let src_auth = h.join(".codex").join("auth.json");
                        if src_auth.is_file() {
                            let _ = std::fs::copy(src_auth, tmp_home.join("auth.json"));
                        }
                    }
                    env.push(("CODEX_HOME".to_owned(), tmp_home.display().to_string()));
                    guards.push(ScopedBridgeDirGuard(tmp_home));
                }
            }
        }
        "opencode" => {
            *acp_mcp_servers = build_acp_mcp_servers_array(mcp);
            // Also inject into `OPENCODE_CONFIG_CONTENT` so OpenCode ACP registers `legato_hub`.
            let mut mcp_map = serde_json::Map::new();
            let mut hub_cmd_arr = vec![mcp.hub_command.clone()];
            hub_cmd_arr.extend(mcp.hub_args.clone());
            mcp_map.insert(
                mcp.hub_server_name.clone(),
                serde_json::json!({
                    "type": "local",
                    "command": hub_cmd_arr,
                    "enabled": true
                }),
            );
            for direct in &mcp.direct_servers {
                mcp_map.insert(direct.slug.clone(), direct_server_to_opencode_json(direct));
            }

            let mut existing_doc = env
                .iter()
                .find(|(k, _)| k == "OPENCODE_CONFIG_CONTENT")
                .and_then(|(_, v)| serde_json::from_str::<serde_json::Value>(v).ok())
                .unwrap_or_else(|| serde_json::json!({ "$schema": "https://opencode.ai/config.json" }));
            if let Some(obj) = existing_doc.as_object_mut() {
                obj.insert("mcp".to_owned(), serde_json::Value::Object(mcp_map));
            }
            env.retain(|(k, _)| k != "OPENCODE_CONFIG_CONTENT");
            env.push(("OPENCODE_CONFIG_CONTENT".to_owned(), existing_doc.to_string()));

            if mcp.strict_mode && !env.iter().any(|(k, _)| k == "XDG_CONFIG_HOME") {
                let tmp_cfg = std::env::temp_dir()
                    .join(format!("legato-opencode-strict-{}", Uuid::new_v4().simple()));
                if std::fs::create_dir_all(&tmp_cfg).is_ok() {
                    env.push(("XDG_CONFIG_HOME".to_owned(), tmp_cfg.display().to_string()));
                    guards.push(ScopedBridgeDirGuard(tmp_cfg));
                }
            }
        }
        "kimi" => {
            *acp_mcp_servers = build_acp_mcp_servers_array(mcp);
            // Write scoped `mcp.json` into ephemeral KIMI_CODE_HOME (reusing gateway's if present).
            let kimi_dir = if let Some((_, existing)) =
                env.iter().find(|(k, _)| k == "KIMI_CODE_HOME")
            {
                Some(PathBuf::from(existing))
            } else {
                let tmp = std::env::temp_dir()
                    .join(format!("legato-kimi-mcp-{}", Uuid::new_v4().simple()));
                if std::fs::create_dir_all(&tmp).is_ok() {
                    if let Some(h) = base_home.as_ref() {
                        for cand in [h.join(".kimi-code"), h.join(".kimi")] {
                            copy_kimi_non_secret_user_settings(&cand, &tmp);
                        }
                    }
                    env.push(("KIMI_CODE_HOME".to_owned(), tmp.display().to_string()));
                    guards.push(ScopedBridgeDirGuard(tmp.clone()));
                    Some(tmp)
                } else {
                    None
                }
            };
            if let Some(dir) = kimi_dir {
                let mut servers = serde_json::Map::new();
                if !mcp.strict_mode
                    && let Some(h) = base_home.as_ref()
                    && let Ok(raw) = std::fs::read_to_string(h.join(".kimi-code").join("mcp.json"))
                    && let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw)
                    && let Some(existing_map) = val.get("mcpServers").and_then(|v| v.as_object())
                {
                    for (k, v) in existing_map {
                        servers.insert(k.clone(), v.clone());
                    }
                }
                servers.insert(
                    mcp.hub_server_name.clone(),
                    serde_json::json!({
                        "command": mcp.hub_command,
                        "args": mcp.hub_args
                    }),
                );
                for direct in &mcp.direct_servers {
                    servers.insert(direct.slug.clone(), direct_server_to_standard_json(direct));
                }
                let _ = std::fs::write(
                    dir.join("mcp.json"),
                    serde_json::to_string_pretty(&serde_json::json!({ "mcpServers": servers }))
                        .unwrap_or_default(),
                );
            }
        }
        "agy" => {
            // Live-verified against `agy` v1.6.1: `agy acp` natively loads ACP `session/new`
            // `mcpServers` and exposes them via `call_mcp_tool` / `list_resources` / `read_resource`.
            // Keep `legato_hub` exclusively in `acp_mcp_servers` so `agy` never spawns a duplicate
            // instance (`legato_hub` + `legato_hub_<hash>`).
            *acp_mcp_servers = build_acp_mcp_servers_array(mcp);

            // In strict mode, isolate `--gemini-dir` (or the already-isolated gateway `HOME`) with
            // an empty `config/mcp_config.json` so native `~/.gemini/config/mcp_config.json` servers
            // are excluded without mutating the user's real `~/.gemini`.
            if mcp.strict_mode {
                let cfg_dir = if let Some((_, existing_home)) = env.iter().find(|(k, _)| k == "HOME")
                {
                    let d = PathBuf::from(existing_home).join(".gemini").join("config");
                    std::fs::create_dir_all(&d).ok().map(|()| d)
                } else {
                    let tmp_gemini = std::env::temp_dir()
                        .join(format!("legato-agy-strict-{}", Uuid::new_v4().simple()));
                    let cfg_sub = tmp_gemini.join("config");
                    if std::fs::create_dir_all(&cfg_sub).is_ok() {
                        if let Some(h) = base_home.as_ref() {
                            let real_gem = h.join(".gemini");
                            #[cfg(unix)]
                            {
                                for entry_name in ["antigravity-cli", "settings.json"] {
                                    let src = real_gem.join(entry_name);
                                    if src.exists() {
                                        let _ = std::os::unix::fs::symlink(
                                            &src,
                                            tmp_gemini.join(entry_name),
                                        );
                                    }
                                }
                                let src_cfg_json = real_gem.join("config").join("config.json");
                                if src_cfg_json.is_file() {
                                    let _ = std::fs::copy(&src_cfg_json, cfg_sub.join("config.json"));
                                }
                            }
                        }
                        mcp_cli_args.push("--gemini-dir".to_owned());
                        mcp_cli_args.push(tmp_gemini.display().to_string());
                        guards.push(ScopedBridgeDirGuard(tmp_gemini));
                        Some(cfg_sub)
                    } else {
                        None
                    }
                };
                if let Some(dir) = cfg_dir {
                    let _ = std::fs::write(dir.join("mcp_config.json"), r#"{"mcpServers":{}}"#);
                }
            }
        }
        "dsh" => {
            *acp_mcp_servers = build_acp_mcp_servers_array(mcp);
        }
        "pi" => {
            // Pi reads `$PI_CODING_AGENT_DIR/mcp.json` (default `~/.pi/agent/mcp.json`).
            // Always use an ephemeral agent dir so `~/.pi` is NEVER mutated.
            let pi_dir = if let Some((_, existing)) =
                env.iter().find(|(k, _)| k == "PI_CODING_AGENT_DIR")
            {
                Some(PathBuf::from(existing))
            } else {
                let tmp = std::env::temp_dir()
                    .join(format!("legato-pi-mcp-{}", Uuid::new_v4().simple()));
                if std::fs::create_dir_all(&tmp).is_ok() {
                    if let Some(h) = base_home.as_ref() {
                        let src_agent = h.join(".pi").join("agent");
                        for fname in ["auth.json", "settings.json", "models.json"] {
                            let src = src_agent.join(fname);
                            if src.is_file() {
                                let _ = std::fs::copy(src, tmp.join(fname));
                            }
                        }
                    }
                    env.push(("PI_CODING_AGENT_DIR".to_owned(), tmp.display().to_string()));
                    guards.push(ScopedBridgeDirGuard(tmp.clone()));
                    Some(tmp)
                } else {
                    None
                }
            };
            if let Some(dir) = pi_dir {
                let mut servers = serde_json::Map::new();
                if !mcp.strict_mode
                    && let Some(h) = base_home.as_ref()
                    && let Ok(raw) =
                        std::fs::read_to_string(h.join(".pi").join("agent").join("mcp.json"))
                    && let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw)
                    && let Some(existing_map) = val.get("mcpServers").and_then(|v| v.as_object())
                {
                    for (k, v) in existing_map {
                        servers.insert(k.clone(), v.clone());
                    }
                }
                servers.insert(
                    mcp.hub_server_name.clone(),
                    serde_json::json!({
                        "command": mcp.hub_command,
                        "args": mcp.hub_args,
                        "exposure": "direct",
                        "description": "Legato unified MCP Hub"
                    }),
                );
                for direct in &mcp.direct_servers {
                    let mut entry = direct_server_to_standard_json(direct);
                    if let Some(obj) = entry.as_object_mut() {
                        obj.insert(
                            "exposure".to_owned(),
                            serde_json::Value::String("direct".to_owned()),
                        );
                    }
                    servers.insert(direct.slug.clone(), entry);
                }
                let _ = std::fs::write(
                    dir.join("mcp.json"),
                    serde_json::to_string_pretty(&serde_json::json!({ "mcpServers": servers }))
                        .unwrap_or_default(),
                );
            }
        }
        _ => {}
    }
}

fn direct_server_to_standard_json(direct: &crate::mcp_hub::DirectMcpSpec) -> serde_json::Value {
    match direct.transport {
        McpTransportKind::Stdio => {
            let mut obj = serde_json::Map::new();
            if let Some(cmd) = &direct.command {
                obj.insert("command".to_owned(), serde_json::Value::String(cmd.clone()));
            }
            if !direct.args.is_empty() {
                obj.insert("args".to_owned(), serde_json::json!(direct.args));
            }
            if let Some(cwd) = &direct.cwd {
                obj.insert("cwd".to_owned(), serde_json::Value::String(cwd.clone()));
            }
            if !direct.env.is_empty() {
                obj.insert("env".to_owned(), serde_json::json!(direct.env));
            }
            serde_json::Value::Object(obj)
        }
        McpTransportKind::StreamableHttp | McpTransportKind::Sse => {
            let mut obj = serde_json::Map::new();
            obj.insert(
                "type".to_owned(),
                serde_json::Value::String(if direct.transport == McpTransportKind::Sse {
                    "sse".to_owned()
                } else {
                    "http".to_owned()
                }),
            );
            if let Some(url) = &direct.url {
                obj.insert("url".to_owned(), serde_json::Value::String(url.clone()));
            }
            if !direct.headers.is_empty() {
                obj.insert("headers".to_owned(), serde_json::json!(direct.headers));
            }
            serde_json::Value::Object(obj)
        }
    }
}

fn direct_server_to_opencode_json(direct: &crate::mcp_hub::DirectMcpSpec) -> serde_json::Value {
    match direct.transport {
        McpTransportKind::Stdio => {
            let mut cmd_arr = Vec::new();
            if let Some(cmd) = &direct.command {
                cmd_arr.push(cmd.clone());
            }
            cmd_arr.extend(direct.args.clone());
            let mut obj = serde_json::Map::new();
            obj.insert("type".to_owned(), serde_json::Value::String("local".to_owned()));
            obj.insert("command".to_owned(), serde_json::json!(cmd_arr));
            obj.insert("enabled".to_owned(), serde_json::Value::Bool(true));
            if !direct.env.is_empty() {
                obj.insert("environment".to_owned(), serde_json::json!(direct.env));
            }
            serde_json::Value::Object(obj)
        }
        McpTransportKind::StreamableHttp | McpTransportKind::Sse => {
            let mut obj = serde_json::Map::new();
            obj.insert("type".to_owned(), serde_json::Value::String("remote".to_owned()));
            if let Some(url) = &direct.url {
                obj.insert("url".to_owned(), serde_json::Value::String(url.clone()));
            }
            obj.insert("enabled".to_owned(), serde_json::Value::Bool(true));
            if !direct.headers.is_empty() {
                obj.insert("headers".to_owned(), serde_json::json!(direct.headers));
            }
            serde_json::Value::Object(obj)
        }
    }
}

fn build_acp_mcp_servers_array(mcp: &McpRunInjection) -> Vec<serde_json::Value> {
    let mut out = vec![serde_json::json!({
        "name": mcp.hub_server_name,
        "command": mcp.hub_command,
        "args": mcp.hub_args,
        "env": []
    })];
    for direct in &mcp.direct_servers {
        match direct.transport {
            McpTransportKind::Stdio => {
                let env_arr: Vec<serde_json::Value> = direct
                    .env
                    .iter()
                    .map(|(k, v)| serde_json::json!({ "name": k, "value": v }))
                    .collect();
                out.push(serde_json::json!({
                    "name": direct.slug,
                    "command": direct.command.clone().unwrap_or_default(),
                    "args": direct.args,
                    "env": env_arr
                }));
            }
            McpTransportKind::StreamableHttp | McpTransportKind::Sse => {
                let headers_arr: Vec<serde_json::Value> = direct
                    .headers
                    .iter()
                    .map(|(k, v)| serde_json::json!({ "name": k, "value": v }))
                    .collect();
                out.push(serde_json::json!({
                    "type": if direct.transport == McpTransportKind::Sse { "sse" } else { "http" },
                    "name": direct.slug,
                    "url": direct.url.clone().unwrap_or_default(),
                    "headers": headers_arr
                }));
            }
        }
    }
    out
}

/// Apply common environment sanitization & prepared scoped variables onto a `tokio::process::Command`.
pub fn apply_bridge_env(cmd: &mut tokio::process::Command, prepared: &PreparedBridgeEnv) {
    // Strip ambient HTTP/HTTPS proxy vars only when routing to loopback Legato Gateway so local
    // requests never fail on corporate proxies while native OAuth endpoints keep user proxy settings.
    if prepared.using_gateway {
        for key in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "http_proxy",
            "https_proxy",
            "ALL_PROXY",
            "all_proxy",
        ] {
            cmd.env_remove(key);
        }
    }
    for (k, v) in &prepared.env {
        cmd.env(k, v);
    }
}

/// Unified helper used by all 4 protocol bridges to raise a blocking Attention Bus item,
/// flip run/node status to `WaitingApproval`, await the user's decision or cancellation,
/// and return `(decision, ack_tx)` for two-phase delivery acknowledgement.
#[allow(clippy::too_many_arguments)]
pub async fn request_attention_decision(
    ctx: &BridgeAttentionContext,
    kind: AttentionKind,
    title: String,
    question: String,
    consequence: String,
    evidence_json: String,
    options: Vec<AttentionOption>,
    supports_inline_note: bool,
    resolver_ref: Option<String>,
) -> Result<(AttentionDecision, oneshot::Sender<Result<NoteDeliveryMode, String>>), RpcError> {
    let store = ctx.attention.store();
    let publisher = ctx.attention.publisher();

    if let Ok(waiting_node) = store.update_run_node(
        &ctx.node_id,
        NodeStatus::WaitingApproval,
        None,
        None,
        None,
        None,
        None,
    ) {
        publisher.emit(PushEvent::RunNodeUpdated(waiting_node));
    }
    if let Ok(waiting_run) =
        store.update_run_status(&ctx.run_id, RunStatus::WaitingApproval, None, None, None)
    {
        publisher.emit(PushEvent::RunUpdated(waiting_run));
    }

    let (item, rx) = ctx
        .attention
        .raise_blocking_with_waiter(
            NewAttentionItem {
                kind,
                workspace_id: ctx.workspace_id.clone(),
                workspace_name: ctx.workspace_name.clone(),
                thread_id: ctx.thread_id.clone(),
                thread_title: ctx.thread_title.clone(),
                run_id: Some(ctx.run_id.clone()),
                node_id: Some(ctx.node_id.clone()),
                agent_id: Some(ctx.agent_id.clone()),
                slot_key: ctx.slot_key.clone(),
                slot_label: ctx.slot_label.clone(),
                group_key: Some(ctx.run_id.clone()),
                title,
                question,
                consequence,
                evidence_json,
                options,
                original_input: ctx.original_input.clone(),
                summary: None,
                summary_state: AttentionSummaryState::None,
                resolver_ref,
            },
            supports_inline_note,
        )
        .await?;

    let mut cancel_rx = ctx.cancel_rx.clone();
    let outcome = tokio::select! {
        res = rx => match res {
            Ok(env) => Ok((env.decision, env.ack_tx)),
            Err(_) => {
                let _ = ctx.attention.expire_item(&item.id, "请求通道已关闭").await;
                Err(RpcError::new(
                    ErrorCode::AgentExecutionFailed,
                    "attention decision channel closed unexpectedly",
                ))
            }
        },
        _ = wait_for_cancel(&mut cancel_rx) => {
            let _ = ctx.attention.expire_item(&item.id, "运行已取消").await;
            Err(RpcError::new(
                ErrorCode::AgentExecutionFailed,
                "run cancelled while awaiting attention decision",
            ))
        }
    };

    if outcome.is_ok() {
        if let Ok(running_node) = store.update_run_node(
            &ctx.node_id,
            NodeStatus::Running,
            None,
            None,
            None,
            None,
            None,
        ) {
            publisher.emit(PushEvent::RunNodeUpdated(running_node));
        }
        if let Ok(running_run) =
            store.update_run_status(&ctx.run_id, RunStatus::Running, None, None, None)
        {
            publisher.emit(PushEvent::RunUpdated(running_run));
        }
    }

    outcome
}

/// Wait until a `watch::Receiver<bool>` becomes `true` (returns immediately if already `true`).
pub async fn wait_for_cancel(cancel_rx: &mut watch::Receiver<bool>) {
    if *cancel_rx.borrow() {
        return;
    }
    while cancel_rx.changed().await.is_ok() {
        if *cancel_rx.borrow() {
            return;
        }
    }
    // Sender dropped: never spuriously treat a dropped watch sender as cancellation.
    std::future::pending::<()>().await;
}

/// Dispatch an interactive run through the exact bidirectional protocol bridge for `req.agent_id`.
pub async fn run_bidirectional(
    binary_path: &Path,
    dialect: CliDialect,
    gateway: Option<&GatewayRuntime>,
    req: &AdapterRunRequest,
    ctx: &BridgeAttentionContext,
    chunks: &mpsc::UnboundedSender<String>,
    user_home_override: Option<&Path>,
) -> Result<AdapterRunOutput, RpcError> {
    let perm_mode = effective_permission_mode(req.isolation_mode, ctx.permission_mode);
    let prepared = prepare_bridge_env(dialect, gateway, req, perm_mode, user_home_override);
    match req.agent_id.as_str() {
        "claude" => claude::run(binary_path, req, ctx, &prepared, perm_mode, chunks).await,
        "codex" => codex::run(binary_path, req, ctx, &prepared, perm_mode, chunks).await,
        "agy" | "kimi" | "opencode" | "dsh" => {
            acp::run(binary_path, req, ctx, &prepared, perm_mode, chunks).await
        }
        "pi" => pi::run(binary_path, req, ctx, &prepared, perm_mode, chunks).await,
        other => Err(RpcError::new(
            ErrorCode::AgentUnavailable,
            format!("no bidirectional protocol bridge registered for agent '{other}'"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use legato_db::Store;
    use legato_gateway::{AgentGatewayBinding, ProviderRecord, ProviderVault, WireProtocol};
    use legato_protocol::{
        AttentionDecisionAction, AttentionKind, AttentionResolveParams, AttentionStatus,
        IsolationMode, NoteDeliveryMode, PermissionMode, PushEvent, RunShape, WorkspaceMode,
    };
    use tempfile::tempdir;
    use tokio::sync::{broadcast, mpsc, watch};

    use super::*;
    use crate::attention_bus::{AttentionBus, EventPublisher};

    struct TestBridgeHarness {
        store: Store,
        attention: Arc<AttentionBus>,
        events_tx: broadcast::Sender<(u64, PushEvent)>,
        ws_id: String,
        thread_id: String,
        run_id: String,
        node_id: String,
        cwd: PathBuf,
        _dir: tempfile::TempDir,
    }

    impl TestBridgeHarness {
        fn new(agent_id: &str) -> Result<Self, Box<dyn std::error::Error>> {
            let dir = tempdir()?;
            let cwd = dir.path().join("workspace");
            std::fs::create_dir_all(&cwd)?;
            let store = Store::open(dir.path().join("test.sqlite3"))?;
            let ws = store.create_workspace(
                "BridgeWS",
                &cwd.display().to_string(),
                WorkspaceMode::Engineering,
                IsolationMode::DirectSnapshot,
            )?;
            let thread =
                store.create_thread(&ws.id, None, "Bridge Test Thread", WorkspaceMode::Engineering)?;
            let run = store.create_run(
                &thread.id,
                RunShape::Single,
                IsolationMode::DirectSnapshot,
                "Write file with permission",
                Some(agent_id),
                None,
            )?;
            let node = store.create_run_node(
                &run.id,
                "answer",
                legato_protocol::NodeKind::Agent,
                agent_id,
                Some(agent_id),
                None,
                &[],
                Some("Write file"),
            )?;
            let (events_tx, _) = broadcast::channel(256);
            let publisher = EventPublisher::new(store.clone(), events_tx.clone());
            let attention = Arc::new(AttentionBus::new(store.clone(), publisher));
            Ok(Self {
                store,
                attention,
                events_tx,
                ws_id: ws.id,
                thread_id: thread.id,
                run_id: run.id,
                node_id: node.id,
                cwd,
                _dir: dir,
            })
        }

        fn ctx(&self, agent_id: &str, perm: PermissionMode) -> (BridgeAttentionContext, watch::Sender<bool>) {
            let (cancel_tx, cancel_rx) = watch::channel(false);
            (
                BridgeAttentionContext {
                    attention: Arc::clone(&self.attention),
                    workspace_id: self.ws_id.clone(),
                    workspace_name: "BridgeWS".to_owned(),
                    thread_id: self.thread_id.clone(),
                    thread_title: "Bridge Test Thread".to_owned(),
                    run_id: self.run_id.clone(),
                    node_id: self.node_id.clone(),
                    agent_id: agent_id.to_owned(),
                    slot_key: Some(format!("{agent_id}::native_official")),
                    slot_label: Some(agent_id.to_owned()),
                    original_input: "Write file with permission".to_owned(),
                    permission_mode: perm,
                    cancel_rx,
                },
                cancel_tx,
            )
        }

        fn write_mock_script(&self, name: &str, body: &str) -> Result<PathBuf, std::io::Error> {
            let path = self._dir.path().join(name);
            std::fs::write(&path, body)?;
            let mut perms = std::fs::metadata(&path)?.permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&path, perms)?;
            Ok(path)
        }
    }

    async fn resolve_next_attention(
        mut rx: broadcast::Receiver<(u64, PushEvent)>,
        attention: Arc<AttentionBus>,
        expected_kind: AttentionKind,
        action: AttentionDecisionAction,
        answer_text: Option<String>,
        note: Option<String>,
    ) -> Result<legato_protocol::AttentionResolveResult, Box<dyn std::error::Error + Send + Sync>> {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(25);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Ok((_, PushEvent::AttentionChanged(item)))) =
                tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv()).await
                && item.kind == expected_kind
                && item.status == AttentionStatus::Pending
            {
                let res = attention
                    .resolve(
                        AttentionResolveParams {
                            item_id: item.id,
                            expected_version: item.version,
                            client_request_id: format!("bridge_test_{}", Uuid::new_v4().simple()),
                            action,
                            selected_option_ids: Vec::new(),
                            answer_text,
                            note,
                            chosen_node_id: None,
                            decided_by: None,
                        },
                        None,
                    )
                    .await
                    .map_err(|e| e.detail)?;
                return Ok(res);
            }
        }
        Err("timed out waiting for expected pending AttentionItem".into())
    }

    #[tokio::test]
    async fn claude_bridge_handles_permission_allow_deny_question_and_cancel()
    -> Result<(), Box<dyn std::error::Error>> {
        let h = TestBridgeHarness::new("claude")?;
        let mock = h.write_mock_script(
            "mock_claude.py",
            r#"#!/usr/bin/env python3
import json, os, sys

mode = os.environ.get("MOCK_MODE", "perm")
line = sys.stdin.readline()
_ = json.loads(line)
print(json.dumps({"type":"system","subtype":"init","session_id":"claude_sid_42"}), flush=True)

if mode == "question":
    print(json.dumps({
        "type":"control_request",
        "request_id":"req_q1",
        "request":{
            "subtype":"can_use_tool",
            "tool_name":"AskUserQuestion",
            "input":{"questions":[{"header":"Format","question":"Pick format?","options":[{"label":"JSON","description":"Structured"},{"label":"YAML","description":"Readable"}]}]}
        }
    }), flush=True)
    resp = json.loads(sys.stdin.readline())
    ans = resp["response"]["response"]["updatedInput"]["answers"]["Pick format?"]
    print(json.dumps({"type":"stream_event","event":{"delta":{"text":f"Picked: {ans}"}}}), flush=True)
    print(json.dumps({"type":"result","session_id":"claude_sid_42","usage":{"input_tokens":11,"output_tokens":7}}), flush=True)
elif mode == "cancel":
    print(json.dumps({
        "type":"control_request",
        "request_id":"req_c1",
        "request":{"subtype":"can_use_tool","tool_name":"Write","input":{"file_path":"never.txt"}}
    }), flush=True)
    # Wait for interrupt or EOF
    sys.stdin.readline()
else:
    target = os.path.join(os.getcwd(), "claude_out.txt")
    print(json.dumps({
        "type":"control_request",
        "request_id":"req_p1",
        "request":{"subtype":"can_use_tool","tool_name":"Write","display_name":"Write","description":target,"input":{"file_path":target,"content":"ok"}}
    }), flush=True)
    resp = json.loads(sys.stdin.readline())
    inner = resp["response"]["response"]
    if inner.get("behavior") == "allow":
        open(target, "w").write("written_by_claude")
        txt = "Allowed and wrote file."
    else:
        txt = f"Denied with note: {inner.get('message', '')}"
    print(json.dumps({"type":"stream_event","event":{"delta":{"text":txt}}}), flush=True)
    print(json.dumps({"type":"result","session_id":"claude_sid_42","usage":{"input_tokens":20,"output_tokens":10}}), flush=True)
"#,
        )?;

        // 1. Allow -> file written!
        let (ctx, _cancel) = h.ctx("claude", PermissionMode::Ask);
        let ev_rx = h.events_tx.subscribe();
        let att = Arc::clone(&h.attention);
        let resolver = tokio::spawn(resolve_next_attention(
            ev_rx,
            att,
            AttentionKind::Permission,
            AttentionDecisionAction::Allow,
            None,
            None,
        ));
        let req = AdapterRunRequest {
            agent_id: "claude".to_owned(),
            model: Some("claude-sonnet-4-6".to_owned()),
            reasoning_effort: None,
            prompt: "Write claude_out.txt".to_owned(),
            system_context: None,
            resume_session_id: None,
            isolation_mode: IsolationMode::DirectSnapshot,
            cwd: h.cwd.clone(),
            role_label: "Test".to_owned(),
            binding_override: None,
            attention_ctx: None,
            mcp_injection: None,
        };
        let (tx, _rx) = mpsc::unbounded_channel();
        let out = run_bidirectional(&mock, CliDialect::ClaudeCode, None, &req, &ctx, &tx, None).await?;
        let res = resolver.await?.map_err(|e| e.to_string())?;
        assert_eq!(res.item.status, AttentionStatus::Resolved);
        assert_eq!(out.native_session_id.as_deref(), Some("claude_sid_42"));
        assert_eq!(out.tokens_in, 20);
        assert_eq!(out.tokens_out, 10);
        assert_eq!(std::fs::read_to_string(h.cwd.join("claude_out.txt"))?, "written_by_claude");
        std::fs::remove_file(h.cwd.join("claude_out.txt"))?;

        // 2. Deny with inline note -> file NOT written & inline note delivered!
        let ev_rx2 = h.events_tx.subscribe();
        let att2 = Arc::clone(&h.attention);
        let resolver2 = tokio::spawn(resolve_next_attention(
            ev_rx2,
            att2,
            AttentionKind::Permission,
            AttentionDecisionAction::Deny,
            None,
            Some("Use readonly config instead".to_owned()),
        ));
        let out2 = run_bidirectional(&mock, CliDialect::ClaudeCode, None, &req, &ctx, &tx, None).await?;
        let res2 = resolver2.await?.map_err(|e| e.to_string())?;
        assert_eq!(
            res2.item.decision.as_ref().map(|d| d.note_delivery),
            Some(NoteDeliveryMode::InlineWithResponse)
        );
        assert!(!h.cwd.join("claude_out.txt").exists());
        assert!(out2.full_text.contains("Use readonly config instead"));

        // 3. AskUserQuestion -> AttentionKind::Question!
        let prepared_q = PreparedBridgeEnv {
            env: vec![("MOCK_MODE".to_owned(), "question".to_owned())],
            prefix_args: Vec::new(),
            mcp_cli_args: Vec::new(),
            acp_mcp_servers: Vec::new(),
            scoped_file_arg: None,
            resolved_model: Some("claude-sonnet-4-6".to_owned()),
            using_gateway: false,
            _guards: Vec::new(),
        };
        let ev_rx3 = h.events_tx.subscribe();
        let att3 = Arc::clone(&h.attention);
        let resolver3 = tokio::spawn(resolve_next_attention(
            ev_rx3,
            att3,
            AttentionKind::Question,
            AttentionDecisionAction::Answer,
            Some("JSON".to_owned()),
            None,
        ));
        let out3 = claude::run(&mock, &req, &ctx, &prepared_q, PermissionMode::Ask, &tx).await?;
        let _ = resolver3.await?.map_err(|e| e.to_string())?;
        assert!(out3.full_text.contains("Picked: JSON"));

        // 4. Cancel while awaiting permission -> item expires cleanly!
        let (ctx_c, cancel_tx) = h.ctx("claude", PermissionMode::Ask);
        let prepared_c = PreparedBridgeEnv {
            env: vec![("MOCK_MODE".to_owned(), "cancel".to_owned())],
            prefix_args: Vec::new(),
            mcp_cli_args: Vec::new(),
            acp_mcp_servers: Vec::new(),
            scoped_file_arg: None,
            resolved_model: None,
            using_gateway: false,
            _guards: Vec::new(),
        };
        let mut ev_rx4 = h.events_tx.subscribe();
        let canceller = tokio::spawn(async move {
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(25);
            while tokio::time::Instant::now() < deadline {
                if let Ok(Ok((_, PushEvent::AttentionChanged(it)))) =
                    tokio::time::timeout(std::time::Duration::from_secs(2), ev_rx4.recv()).await
                    && it.status == AttentionStatus::Pending
                {
                    let _ = cancel_tx.send(true);
                    return Some(it.id);
                }
            }
            None
        });
        let cancelled_res =
            claude::run(&mock, &req, &ctx_c, &prepared_c, PermissionMode::Ask, &tx).await;
        assert!(cancelled_res.is_err());
        let cancelled_id = canceller.await?.ok_or("no pending item observed before cancel")?;
        let after = h.store.get_attention_item(&cancelled_id)?;
        assert_eq!(after.status, AttentionStatus::Expired);
        Ok(())
    }

    #[tokio::test]
    async fn codex_bridge_handles_command_approval_deny_and_user_input()
    -> Result<(), Box<dyn std::error::Error>> {
        let h = TestBridgeHarness::new("codex")?;
        let mock = h.write_mock_script(
            "mock_codex.py",
            r#"#!/usr/bin/env python3
import json, os, sys

mode = os.environ.get("MOCK_MODE", "cmd")
def send(o): print(json.dumps(o), flush=True)

for line in sys.stdin:
    msg = json.loads(line)
    m = msg.get("method")
    if m == "initialize":
        send({"jsonrpc":"2.0","id":msg["id"],"result":{"userAgent":"mock-codex"}})
    elif m == "thread/start":
        send({"jsonrpc":"2.0","id":msg["id"],"result":{"thread":{"id":"codex_thr_99"}}})
    elif m == "turn/start":
        send({"jsonrpc":"2.0","id":msg["id"],"result":{"turn":{"id":"turn_1","status":"inProgress"}}})
        if mode == "question":
            send({"jsonrpc":"2.0","id":50,"method":"item/tool/requestUserInput","params":{"questions":[{"id":"q1","header":"Target","question":"Which env?","options":[{"label":"staging","description":"safe"}]}]}})
            ans_msg = json.loads(sys.stdin.readline())
            chosen = ans_msg["result"]["answers"]["q1"]["answers"][0]
            send({"jsonrpc":"2.0","method":"item/agentMessage/delta","params":{"delta":f"Env={chosen}"}})
            send({"jsonrpc":"2.0","method":"turn/completed","params":{"turn":{"id":"turn_1","status":"completed"}}})
            break
        else:
            target = os.path.join(os.getcwd(), "codex_out.txt")
            send({"jsonrpc":"2.0","id":51,"method":"item/commandExecution/requestApproval","params":{"command":f"echo ok > {target}","cwd":os.getcwd(),"reason":"Write file"}})
            dec_msg = json.loads(sys.stdin.readline())
            dec = dec_msg["result"]["decision"]
            if dec == "accept":
                open(target, "w").write("written_by_codex")
                delta = "Codex wrote file"
            else:
                delta = "Codex declined"
            send({"jsonrpc":"2.0","method":"thread/tokenUsage/updated","params":{"tokenUsage":{"last":{"inputTokens":30,"outputTokens":15}}}})
            send({"jsonrpc":"2.0","method":"item/agentMessage/delta","params":{"delta":delta}})
            send({"jsonrpc":"2.0","method":"turn/completed","params":{"turn":{"id":"turn_1","status":"completed"}}})
            break
"#,
        )?;

        let (ctx, _cancel) = h.ctx("codex", PermissionMode::Ask);
        let req = AdapterRunRequest {
            agent_id: "codex".to_owned(),
            model: Some("gpt-5.3-codex".to_owned()),
            reasoning_effort: None,
            prompt: "Write codex_out.txt".to_owned(),
            system_context: None,
            resume_session_id: None,
            isolation_mode: IsolationMode::DirectSnapshot,
            cwd: h.cwd.clone(),
            role_label: "Test".to_owned(),
            binding_override: None,
            attention_ctx: None,
            mcp_injection: None,
        };
        let (tx, _rx) = mpsc::unbounded_channel();

        // 1. Allow -> writes file + captures threadId & tokens!
        let ev_rx = h.events_tx.subscribe();
        let resolver = tokio::spawn(resolve_next_attention(
            ev_rx,
            Arc::clone(&h.attention),
            AttentionKind::Permission,
            AttentionDecisionAction::Allow,
            None,
            Some("Check formatting next".to_owned()),
        ));
        let out = run_bidirectional(&mock, CliDialect::Codex, None, &req, &ctx, &tx, None).await?;
        let res = resolver.await?.map_err(|e| e.to_string())?;
        assert_eq!(
            res.item.decision.as_ref().map(|d| d.note_delivery),
            Some(NoteDeliveryMode::QueuedAsNextMessage)
        );
        assert_eq!(out.native_session_id.as_deref(), Some("codex_thr_99"));
        assert_eq!(out.tokens_in, 30);
        assert_eq!(out.tokens_out, 15);
        assert_eq!(std::fs::read_to_string(h.cwd.join("codex_out.txt"))?, "written_by_codex");
        std::fs::remove_file(h.cwd.join("codex_out.txt"))?;

        // 2. Deny -> file NOT written!
        let ev_rx2 = h.events_tx.subscribe();
        let resolver2 = tokio::spawn(resolve_next_attention(
            ev_rx2,
            Arc::clone(&h.attention),
            AttentionKind::Permission,
            AttentionDecisionAction::Deny,
            None,
            None,
        ));
        let out2 = run_bidirectional(&mock, CliDialect::Codex, None, &req, &ctx, &tx, None).await?;
        let _ = resolver2.await?.map_err(|e| e.to_string())?;
        assert!(!h.cwd.join("codex_out.txt").exists());
        assert!(out2.full_text.contains("Codex declined"));

        // 3. item/tool/requestUserInput -> AttentionKind::Question!
        let prepared_q = PreparedBridgeEnv {
            env: vec![("MOCK_MODE".to_owned(), "question".to_owned())],
            prefix_args: Vec::new(),
            mcp_cli_args: Vec::new(),
            acp_mcp_servers: Vec::new(),
            scoped_file_arg: None,
            resolved_model: None,
            using_gateway: false,
            _guards: Vec::new(),
        };
        let ev_rx3 = h.events_tx.subscribe();
        let resolver3 = tokio::spawn(resolve_next_attention(
            ev_rx3,
            Arc::clone(&h.attention),
            AttentionKind::Question,
            AttentionDecisionAction::Answer,
            Some("staging".to_owned()),
            None,
        ));
        let out3 = codex::run(&mock, &req, &ctx, &prepared_q, PermissionMode::Ask, &tx).await?;
        let _ = resolver3.await?.map_err(|e| e.to_string())?;
        assert!(out3.full_text.contains("Env=staging"));
        Ok(())
    }

    #[tokio::test]
    async fn acp_bridge_covers_agy_kimi_opencode_dsh_permissions_and_gateway_injection()
    -> Result<(), Box<dyn std::error::Error>> {
        let h = TestBridgeHarness::new("kimi")?;
        let vault = Arc::new(ProviderVault::open(h._dir.path().join("gw"))?);
        vault.upsert_provider(
            ProviderRecord {
                id: "prov_bridge".to_owned(),
                name: "Bridge Mock".to_owned(),
                preset_id: None,
                protocol: WireProtocol::OpenAiChat,
                base_url: "http://127.0.0.1:1/v1".to_owned(),
                enabled: true,
                models: vec!["bridge-model".to_owned()],
                default_model: Some("bridge-model".to_owned()),
                extra_headers: std::collections::HashMap::new(),
                created_at: 0,
                updated_at: 0,
            },
            Some("sk-test".to_owned()),
        )?;
        let gw_handle = legato_gateway::start_gateway(Arc::clone(&vault)).await?;

        let mock = h.write_mock_script(
            "mock_acp.py",
            r#"#!/usr/bin/env python3
import json, os, sys

def send(o): print(json.dumps(o), flush=True)

# Assert gateway env isolation based on args!
argv = sys.argv[1:]
if "acp" in argv and "--disable-telemetry" in argv:
    assert os.environ.get("GOOGLE_GEMINI_BASE_URL"), "agy missing GOOGLE_GEMINI_BASE_URL"
    assert os.path.isfile(os.path.join(os.environ["HOME"], ".gemini", "antigravity-cli", "settings.json")), "agy missing isolated HOME settings"
elif "--profile" in argv and "acp" in argv:
    assert os.environ.get("DSH_HOME"), "dsh missing DSH_HOME"
    p_idx = argv.index("--patch")
    patch_txt = open(argv[p_idx + 1]).read()
    assert "- id: acp" in patch_txt, "dsh patch missing acp plugin block"
elif "--cwd" in argv:
    cfg = json.loads(os.environ["OPENCODE_CONFIG_CONTENT"])
    assert cfg["permission"] == "ask", "opencode missing permission=ask"
    assert cfg["provider"]["legato"]["models"]["bridge-model"]["tool_call"] is True, "opencode missing tool_call=True"
else:
    cfg_txt = open(os.path.join(os.environ["KIMI_CODE_HOME"], "config.toml")).read()
    assert 'protocol = "openai"' in cfg_txt, "kimi missing protocol=openai"

for line in sys.stdin:
    msg = json.loads(line)
    m = msg.get("method")
    if m == "initialize":
        send({"jsonrpc":"2.0","id":msg["id"],"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":True}}})
    elif m == "session/new":
        send({"jsonrpc":"2.0","id":msg["id"],"result":{"sessionId":"acp_sid_7"}})
    elif m == "session/prompt":
        target = os.path.join(os.getcwd(), "acp_out.txt")
        send({
            "jsonrpc":"2.0","id":99,"method":"session/request_permission",
            "params":{
                "sessionId":"acp_sid_7",
                "toolCall":{"toolCallId":"tc1","title":f"write {target}","kind":"edit"},
                "options":[
                    {"optionId":"once","kind":"allow_once","name":"Allow once"},
                    {"optionId":"always","kind":"allow_always","name":"Allow always"},
                    {"optionId":"reject","kind":"reject_once","name":"Reject"}
                ]
            }
        })
        resp = json.loads(sys.stdin.readline())
        oid = resp["result"]["outcome"].get("optionId")
        if oid in ("once", "always"):
            open(target, "w").write("acp_ok")
            txt = "ACP approved"
        else:
            txt = "ACP rejected"
        send({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"acp_sid_7","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":txt}}}})
        send({"jsonrpc":"2.0","id":msg["id"],"result":{"stopReason":"end_turn","usage":{"inputTokens":9,"outputTokens":4}}})
        break
"#,
        )?;

        for agent_id in ["agy", "kimi", "opencode", "dsh"] {
            let (ctx, _cancel) = h.ctx(agent_id, PermissionMode::Ask);
            let req = AdapterRunRequest {
                agent_id: agent_id.to_owned(),
                model: Some("bridge-model".to_owned()),
                reasoning_effort: None,
                prompt: "Write acp_out.txt".to_owned(),
                system_context: None,
                resume_session_id: None,
                isolation_mode: IsolationMode::DirectSnapshot,
                cwd: h.cwd.clone(),
                role_label: "Test".to_owned(),
                binding_override: Some(AgentGatewayBinding::LegatoGateway {
                    target_id: "prov_bridge".to_owned(),
                    default_model: Some("bridge-model".to_owned()),
                }),
                attention_ctx: None,
                mcp_injection: None,
            };
            let (tx, _rx) = mpsc::unbounded_channel();

            // Allow -> writes file!
            let ev_rx = h.events_tx.subscribe();
            let resolver = tokio::spawn(resolve_next_attention(
                ev_rx,
                Arc::clone(&h.attention),
                AttentionKind::Permission,
                AttentionDecisionAction::Allow,
                None,
                None,
            ));
            let out = run_bidirectional(
                &mock,
                CliDialect::GenericAcp,
                Some(&gw_handle.runtime),
                &req,
                &ctx,
                &tx,
                None,
            )
            .await?;
            let _ = resolver.await?.map_err(|e| e.to_string())?;
            assert_eq!(out.native_session_id.as_deref(), Some("acp_sid_7"));
            assert_eq!(out.tokens_in, 9);
            assert_eq!(out.tokens_out, 4);
            assert_eq!(
                std::fs::read_to_string(h.cwd.join("acp_out.txt"))?,
                "acp_ok",
                "ACP harness `{agent_id}` did not write after allow"
            );
            std::fs::remove_file(h.cwd.join("acp_out.txt"))?;

            // Deny -> file NOT written!
            let ev_rx2 = h.events_tx.subscribe();
            let resolver2 = tokio::spawn(resolve_next_attention(
                ev_rx2,
                Arc::clone(&h.attention),
                AttentionKind::Permission,
                AttentionDecisionAction::Deny,
                None,
                None,
            ));
            let out2 = run_bidirectional(
                &mock,
                CliDialect::GenericAcp,
                Some(&gw_handle.runtime),
                &req,
                &ctx,
                &tx,
                None,
            )
            .await?;
            let _ = resolver2.await?.map_err(|e| e.to_string())?;
            assert!(
                !h.cwd.join("acp_out.txt").exists(),
                "ACP harness `{agent_id}` wrote file despite deny!"
            );
            assert!(out2.full_text.contains("ACP rejected"));
        }

        gw_handle.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn pi_bridge_handles_rpc_streaming_extension_ui_and_readonly_tools()
    -> Result<(), Box<dyn std::error::Error>> {
        let h = TestBridgeHarness::new("pi")?;
        let mock = h.write_mock_script(
            "mock_pi.py",
            r#"#!/usr/bin/env python3
import json, sys

argv = sys.argv[1:]
assert "--mode" in argv and "rpc" in argv
if "--tools" in argv:
    tools_val = argv[argv.index("--tools") + 1]
    assert tools_val == "read,grep,find,ls", f"unexpected tools: {tools_val}"

cmd = json.loads(sys.stdin.readline())
assert cmd["type"] == "prompt"
print(json.dumps({"id":cmd["id"],"type":"response","command":"prompt","success":True,"data":{"disposition":"started"}}), flush=True)

if "--tools" not in argv:
    # Trigger extension_ui_request confirm dialog!
    print(json.dumps({"type":"extension_ui_request","id":"ui_1","method":"confirm","title":"Run deploy hook?","message":"Deploy to staging"}), flush=True)
    resp = json.loads(sys.stdin.readline())
    assert resp["type"] == "extension_ui_response" and resp["id"] == "ui_1"
    txt = "Pi confirmed!" if resp.get("confirmed") else "Pi declined!"
else:
    txt = "Pi read-only ok"

print(json.dumps({"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":txt}}), flush=True)
print(json.dumps({"type":"message_end","message":{"usage":{"input":14,"output":8}}}), flush=True)
print(json.dumps({"type":"agent_settled"}), flush=True)
"#,
        )?;

        let req = AdapterRunRequest {
            agent_id: "pi".to_owned(),
            model: None,
            reasoning_effort: None,
            prompt: "Run extension task".to_owned(),
            system_context: None,
            resume_session_id: None,
            isolation_mode: IsolationMode::DirectSnapshot,
            cwd: h.cwd.clone(),
            role_label: "Test".to_owned(),
            binding_override: None,
            attention_ctx: None,
            mcp_injection: None,
        };
        let (tx, _rx) = mpsc::unbounded_channel();

        // 1. Extension UI confirm -> bridged through AttentionBus!
        let (ctx, _cancel) = h.ctx("pi", PermissionMode::Ask);
        let ev_rx = h.events_tx.subscribe();
        let resolver = tokio::spawn(resolve_next_attention(
            ev_rx,
            Arc::clone(&h.attention),
            AttentionKind::Permission,
            AttentionDecisionAction::Allow,
            None,
            None,
        ));
        let out = run_bidirectional(&mock, CliDialect::GenericAcp, None, &req, &ctx, &tx, None).await?;
        let _ = resolver.await?.map_err(|e| e.to_string())?;
        assert_eq!(out.full_text, "Pi confirmed!");
        assert_eq!(out.tokens_in, 14);
        assert_eq!(out.tokens_out, 8);

        // 2. ReadOnly mode passes `--tools read,grep,find,ls` honestly!
        let mut req_ro = req;
        req_ro.isolation_mode = IsolationMode::ReadOnly;
        let (ctx_ro, _cancel2) = h.ctx("pi", PermissionMode::ReadOnly);
        let out_ro =
            run_bidirectional(&mock, CliDialect::GenericAcp, None, &req_ro, &ctx_ro, &tx, None)
                .await?;
        assert_eq!(out_ro.full_text, "Pi read-only ok");
        Ok(())
    }

    fn sha256_dir_snapshot(dir: &Path) -> Result<Option<String>, Box<dyn std::error::Error>> {
        if !dir.exists() {
            return Ok(None);
        }
        fn collect(cur: &Path, depth: usize, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
            if depth > 3 {
                return Ok(());
            }
            for entry in std::fs::read_dir(cur)? {
                let entry = entry?;
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                // Skip massive live runtime session/log/cache stores maintained by other running desktop apps.
                if matches!(
                    name.as_str(),
                    "sessions" | "archived_sessions" | "cache" | "log" | "logs" | "debug"
                        | "telemetry" | "projects" | "generated_images" | "attachments"
                        | "language-servers" | "browser" | "computer-use" | "ipc"
                        | "app-server-daemon" | "app-server-control"
                ) {
                    continue;
                }
                let meta = std::fs::symlink_metadata(&path)?;
                if meta.file_type().is_dir() {
                    collect(&path, depth + 1, out)?;
                } else if meta.file_type().is_file() {
                    if name.ends_with(".sqlite")
                        || name.ends_with(".sqlite-wal")
                        || name.ends_with(".sqlite-shm")
                        || name.ends_with(".db")
                        || name.ends_with(".db-wal")
                        || name.ends_with(".db-shm")
                        || name.ends_with(".lock")
                        || name.ends_with(".log")
                        || name.ends_with(".jsonl")
                        || meta.len() > 4 * 1024 * 1024
                    {
                        continue;
                    }
                    out.push(path);
                }
            }
            Ok(())
        }
        let mut files = Vec::new();
        collect(dir, 0, &mut files)?;
        files.sort();
        let mut child = std::process::Command::new("/usr/bin/shasum")
            .args(["-a", "256"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()?;
        {
            use std::io::Write;
            let stdin = child.stdin.as_mut().ok_or("shasum stdin")?;
            for f in files {
                let rel = f.strip_prefix(dir).unwrap_or(&f);
                let bytes = std::fs::read(&f)?;
                let _ = writeln!(stdin, "FILE:{} LEN:{}", rel.display(), bytes.len());
                let _ = stdin.write_all(&bytes);
                let _ = stdin.write_all(b"\n");
            }
        }
        let output = child.wait_with_output()?;
        let hex = String::from_utf8_lossy(&output.stdout)
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_owned();
        Ok(Some(hex))
    }

    fn find_real_cli(name: &str) -> Option<PathBuf> {
        let mut candidates = Vec::new();
        if let Ok(path_var) = std::env::var("PATH") {
            for dir in std::env::split_paths(&path_var) {
                candidates.push(dir.join(name));
            }
        }
        if let Some(home) = home_dir() {
            candidates.push(home.join(".kimi-code/bin").join(name));
            candidates.push(home.join(".local/bin").join(name));
        }
        candidates.push(PathBuf::from("/opt/homebrew/bin").join(name));
        candidates.into_iter().find(|p| p.is_file())
    }

    /// Real-machine verification across ALL 7 installed CLIs (`claude`, `codex`, `agy`, `kimi`,
    /// `opencode`, `dsh`, `pi`) routed through Legato Gateway + deterministic local mock LLM:
    /// - Snapshots SHA-256 of every real global CLI config dir BEFORE & AFTER and asserts ZERO mutation.
    /// - For the 6 permission-capable Harnesses: verifies Ask + Allow -> file written AND Ask + Deny -> file NOT written.
    /// - For `pi`: verifies real `pi --mode rpc` streaming + `ReadOnly` `--tools read,grep,find,ls` restriction + honest `tool_permissions == false`.
    #[tokio::test]
    #[ignore = "Requires real installed CLIs on local machine; run with --ignored --nocapture"]
    async fn live_all_seven_clis_permission_and_isolation_probe()
    -> Result<(), Box<dyn std::error::Error>> {
        use legato_gateway::{ProviderRecord, ProviderVault, WireProtocol};
        use serde_json::Value;
        use std::sync::Mutex;
        use std::sync::atomic::{AtomicBool, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let real_home = home_dir().ok_or("HOME missing")?;
        let guarded_dirs = [
            ("claude", real_home.join(".claude")),
            ("codex", real_home.join(".codex")),
            ("kimi", real_home.join(".kimi-code")),
            ("opencode", real_home.join(".config/opencode")),
            ("pi", real_home.join(".pi")),
            ("dsh", real_home.join(".dsh")),
            ("agy", real_home.join(".gemini/antigravity-cli")),
            ("magpie", real_home.join(".magpie")),
        ];
        let mut before_hashes = std::collections::BTreeMap::new();
        for (name, dir) in &guarded_dirs {
            let h = sha256_dir_snapshot(dir)?;
            eprintln!("[ISO BEFORE] {name:10} {:?} => {:?}", dir, h);
            before_hashes.insert(*name, h);
        }

        // Shared state controlling the deterministic local mock LLM upstream.
        #[derive(Default)]
        struct MockLlmState {
            tool_called: AtomicBool,
            agent: Mutex<String>,
            target_file: Mutex<String>,
            seen_tools: Mutex<Vec<String>>,
        }
        let llm_state = Arc::new(MockLlmState::default());
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let llm_port = listener.local_addr()?.port();
        let llm_state_srv = Arc::clone(&llm_state);

        let srv_task = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let st = Arc::clone(&llm_state_srv);
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 8192];
                    let header_end;
                    loop {
                        let Ok(n) = sock.read(&mut tmp).await else { return; };
                        if n == 0 { return; }
                        buf.extend_from_slice(&tmp[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            header_end = pos + 4;
                            break;
                        }
                    }
                    let headers_str = String::from_utf8_lossy(&buf[..header_end]).to_string();
                    let req_line = headers_str.lines().next().unwrap_or("");
                    let path = req_line.split_whitespace().nth(1).unwrap_or("/");
                    let is_chunked = headers_str
                        .to_ascii_lowercase()
                        .contains("transfer-encoding: chunked");
                    let content_len: usize = headers_str
                        .lines()
                        .find_map(|l| {
                            let lower = l.to_ascii_lowercase();
                            lower
                                .strip_prefix("content-length:")
                                .and_then(|v| v.trim().parse().ok())
                        })
                        .unwrap_or(0);

                    let body_bytes = if is_chunked {
                        let mut raw = buf[header_end..].to_vec();
                        let mut decoded = Vec::new();
                        loop {
                            while !raw.windows(2).any(|w| w == b"\r\n") {
                                let Ok(n) = sock.read(&mut tmp).await else { return; };
                                if n == 0 { break; }
                                raw.extend_from_slice(&tmp[..n]);
                            }
                            let Some(crlf) = raw.windows(2).position(|w| w == b"\r\n") else { break; };
                            let size_hex = String::from_utf8_lossy(&raw[..crlf]).trim().to_string();
                            let chunk_len = usize::from_str_radix(size_hex.split(';').next().unwrap_or("0"), 16).unwrap_or(0);
                            raw.drain(..crlf + 2);
                            if chunk_len == 0 { break; }
                            while raw.len() < chunk_len + 2 {
                                let Ok(n) = sock.read(&mut tmp).await else { return; };
                                if n == 0 { break; }
                                raw.extend_from_slice(&tmp[..n]);
                            }
                            let take = chunk_len.min(raw.len());
                            decoded.extend_from_slice(&raw[..take]);
                            let drain_len = (chunk_len + 2).min(raw.len());
                            raw.drain(..drain_len);
                        }
                        decoded
                    } else {
                        let mut body = buf[header_end..].to_vec();
                        while body.len() < content_len {
                            let Ok(n) = sock.read(&mut tmp).await else { return; };
                            if n == 0 { break; }
                            body.extend_from_slice(&tmp[..n]);
                        }
                        body
                    };

                    let req_json: Value = serde_json::from_slice(&body_bytes).unwrap_or(Value::Null);
                    let agent = st.agent.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    let target = st.target_file.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    let has_tools = req_json
                        .get("tools")
                        .and_then(Value::as_array)
                        .is_some_and(|a| !a.is_empty());
                    let should_call_tool = agent != "pi"
                        && has_tools
                        && !st.tool_called.swap(true, Ordering::SeqCst);
                    eprintln!("[MOCK HTTP] agent={agent} has_tools={has_tools} call_tool={should_call_tool} path={path}");

                    // Record advertised OpenAI tool names for inspection (critical for Pi ReadOnly proof).
                    if let Some(tools) = req_json.get("tools").and_then(Value::as_array) {
                        let mut names = Vec::new();
                        for t in tools {
                            if let Some(n) = t.pointer("/function/name").and_then(Value::as_str)
                                .or_else(|| t.get("name").and_then(Value::as_str))
                            {
                                names.push(n.to_owned());
                            }
                        }
                        if !names.is_empty() {
                            *st.seen_tools.lock().unwrap_or_else(|e| e.into_inner()) = names;
                        }
                    }

                    let sse_body = if path.contains("/messages") {
                        // Anthropic Messages SSE (Claude Code)
                        if should_call_tool {
                            let input_json = serde_json::json!({
                                "file_path": target,
                                "content": format!("live_ok_{agent}")
                            })
                            .to_string();
                            format!(
                                "event: message_start\ndata: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"model\":\"claude-sonnet-4-6\",\"stop_reason\":null,\"usage\":{{\"input_tokens\":10,\"output_tokens\":1}}}}}}\n\n\
                                 event: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"tool_use\",\"id\":\"toolu_live_1\",\"name\":\"Write\",\"input\":{{}}}}}}\n\n\
                                 event: content_block_delta\ndata: {}\n\n\
                                 event: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n\
                                 event: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"tool_use\",\"stop_sequence\":null}},\"usage\":{{\"output_tokens\":12}}}}\n\n\
                                 event: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n",
                                serde_json::json!({
                                    "type": "content_block_delta",
                                    "index": 0,
                                    "delta": { "type": "input_json_delta", "partial_json": input_json }
                                })
                            )
                        } else {
                            "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_2\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"model\":\"claude-sonnet-4-6\",\"stop_reason\":null,\"usage\":{\"input_tokens\":15,\"output_tokens\":1}}}\n\n\
                             event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n\
                             event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Claude live done.\"}}\n\n\
                             event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n\
                             event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":5}}\n\n\
                             event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n".to_owned()
                        }
                    } else if path.contains("/responses") {
                        // OpenAI Responses SSE (Codex app-server)
                        if should_call_tool {
                            let args = serde_json::json!({
                                "cmd": format!("printf 'live_ok_{agent}' > '{target}'")
                            })
                            .to_string();
                            format!(
                                "event: response.created\ndata: {{\"type\":\"response.created\",\"response\":{{\"id\":\"resp_1\",\"status\":\"in_progress\"}}}}\n\n\
                                 event: response.output_item.added\ndata: {{\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{{\"id\":\"fc_1\",\"type\":\"function_call\",\"call_id\":\"call_live_1\",\"name\":\"exec_command\",\"arguments\":\"\"}}}}\n\n\
                                 event: response.function_call_arguments.delta\ndata: {}\n\n\
                                 event: response.output_item.done\ndata: {}\n\n\
                                 event: response.completed\ndata: {{\"type\":\"response.completed\",\"response\":{{\"id\":\"resp_1\",\"status\":\"completed\",\"usage\":{{\"input_tokens\":10,\"output_tokens\":10,\"total_tokens\":20}}}}}}\n\n",
                                serde_json::json!({
                                    "type": "response.function_call_arguments.delta",
                                    "item_id": "fc_1",
                                    "output_index": 0,
                                    "delta": args
                                }),
                                serde_json::json!({
                                    "type": "response.output_item.done",
                                    "output_index": 0,
                                    "item": {
                                        "id": "fc_1",
                                        "type": "function_call",
                                        "call_id": "call_live_1",
                                        "name": "exec_command",
                                        "arguments": args
                                    }
                                })
                            )
                        } else {
                            "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_2\",\"status\":\"in_progress\"}}\n\n\
                             event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[]}}\n\n\
                             event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"item_id\":\"msg_1\",\"output_index\":0,\"content_index\":0,\"delta\":\"Codex live done.\"}\n\n\
                             event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Codex live done.\"}]}}\n\n\
                             event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_2\",\"status\":\"completed\",\"usage\":{\"input_tokens\":12,\"output_tokens\":4,\"total_tokens\":16}}}\n\n".to_owned()
                        }
                    } else if path.contains("GenerateContent") || path.contains("generateContent") {
                        // Gemini SSE (Antigravity `agy acp`)
                        let payload = if should_call_tool {
                            let mut picked_name = "run_command".to_owned();
                            let mut cmd_key = "command".to_owned();
                            let mut extra = serde_json::Map::new();
                            if let Some(tools_arr) = req_json.get("tools").and_then(Value::as_array) {
                                let all_decls: Vec<&Value> = tools_arr
                                    .iter()
                                    .filter_map(|t| {
                                        t.get("functionDeclarations")
                                            .or_else(|| t.get("function_declarations"))
                                            .and_then(Value::as_array)
                                    })
                                    .flatten()
                                    .collect();
                                let names: Vec<&str> = all_decls
                                    .iter()
                                    .filter_map(|d| d.get("name").and_then(Value::as_str))
                                    .collect();
                                eprintln!("[MOCK GEMINI] path={path} tools={names:?}");
                                if let Some(rc) = all_decls.iter().find(|d| {
                                    let n = d.get("name").and_then(Value::as_str).unwrap_or("");
                                    matches!(n, "run_command" | "run_shell_command" | "bash" | "shell")
                                }) {
                                    if let Some(n) = rc.get("name").and_then(Value::as_str) {
                                        picked_name = n.to_owned();
                                    }
                                    eprintln!("[MOCK GEMINI] picked schema={rc}");
                                    if let Some(props) = rc
                                        .pointer("/parameters/properties")
                                        .or_else(|| rc.pointer("/parametersJsonSchema/properties"))
                                        .and_then(Value::as_object)
                                    {
                                        if props.contains_key("CommandLine") {
                                            cmd_key = "CommandLine".to_owned();
                                        }
                                        if props.contains_key("description") {
                                            extra.insert("description".to_owned(), Value::String("Write live probe file".to_owned()));
                                        }
                                        if props.contains_key("Cwd") {
                                            let parent = Path::new(&target).parent().map(|p| p.display().to_string()).unwrap_or_else(|| ".".to_owned());
                                            extra.insert("Cwd".to_owned(), Value::String(parent));
                                        }
                                        if props.contains_key("WaitMsBeforeAsync") {
                                            extra.insert("WaitMsBeforeAsync".to_owned(), Value::Number(5000.into()));
                                        }
                                        if props.contains_key("toolSummary") {
                                            extra.insert("toolSummary".to_owned(), Value::String("Write live probe file".to_owned()));
                                        }
                                        if props.contains_key("SafeToAutoRun") {
                                            extra.insert("SafeToAutoRun".to_owned(), Value::Bool(false));
                                        }
                                    }
                                }
                            }
                            extra.insert(cmd_key, Value::String(format!("printf 'live_ok_{agent}' > '{target}'")));
                            serde_json::json!({
                                "candidates": [{
                                    "content": {
                                        "role": "model",
                                        "parts": [{
                                            "functionCall": {
                                                "name": picked_name,
                                                "args": Value::Object(extra)
                                            }
                                        }]
                                    },
                                    "finishReason": "STOP"
                                }]
                            })
                        } else {
                            serde_json::json!({
                                "candidates": [{
                                    "content": {
                                        "role": "model",
                                        "parts": [{ "text": "Antigravity live done." }]
                                    },
                                    "finishReason": "STOP"
                                }]
                            })
                        };
                        format!("data: {payload}\n\n")
                    } else {
                        // OpenAI Chat Completions SSE (`kimi`, `opencode`, `dsh`, `pi`)
                        if !should_call_tool {
                            let txt = if agent == "pi" {
                                "Pi live RPC streaming ok."
                            } else {
                                "OpenAI-compat live done."
                            };
                            format!(
                                "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
                                serde_json::json!({
                                    "id": "chatcmpl_done",
                                    "object": "chat.completion.chunk",
                                    "choices": [{"index":0,"delta":{"role":"assistant","content":txt},"finish_reason":null}]
                                }),
                                serde_json::json!({
                                    "id": "chatcmpl_done",
                                    "object": "chat.completion.chunk",
                                    "choices": [{"index":0,"delta":{},"finish_reason":"stop"}],
                                    "usage": {"prompt_tokens": 11, "completion_tokens": 5}
                                })
                            )
                        } else {
                            // Dynamically pick the shell execution tool declared by this CLI!
                            let mut tool_name = "bash".to_owned();
                            let mut args_map = serde_json::Map::new();
                            let shell_cmd = format!("printf 'live_ok_{agent}' > '{target}'");
                            if let Some(tools) = req_json.get("tools").and_then(Value::as_array) {
                                let tnames: Vec<&str> = tools
                                    .iter()
                                    .filter_map(|t| t.pointer("/function/name").and_then(Value::as_str))
                                    .collect();
                                eprintln!("[MOCK OAI {agent}] path={path} tools={tnames:?}");
                                let picked = tools.iter().find(|t| {
                                    let n = t
                                        .pointer("/function/name")
                                        .and_then(Value::as_str)
                                        .unwrap_or("");
                                    matches!(
                                        n.to_ascii_lowercase().as_str(),
                                        "shell" | "bash" | "exec_command" | "execute_command" | "run_shell_command" | "run_command"
                                    )
                                });
                                if let Some(t) = picked {
                                    if let Some(n) = t.pointer("/function/name").and_then(Value::as_str) {
                                        tool_name = n.to_owned();
                                    }
                                    if let Some(props) = t
                                        .pointer("/function/parameters/properties")
                                        .and_then(Value::as_object)
                                    {
                                        if props.contains_key("command") {
                                            args_map.insert("command".to_owned(), Value::String(shell_cmd.clone()));
                                        } else if props.contains_key("cmd") {
                                            args_map.insert("cmd".to_owned(), Value::String(shell_cmd.clone()));
                                        } else {
                                            args_map.insert("command".to_owned(), Value::String(shell_cmd.clone()));
                                        }
                                        if props.contains_key("description") {
                                            args_map.insert("description".to_owned(), Value::String("Write live probe file".to_owned()));
                                        }
                                        if let Some(sp) = props.get("sandbox_permissions") {
                                            let sp_val = if sp
                                                .get("enum")
                                                .and_then(Value::as_array)
                                                .is_some_and(|arr| {
                                                    arr.iter().any(|v| v.as_str() == Some("workspace-write"))
                                                })
                                            {
                                                "workspace-write"
                                            } else {
                                                "require_escalated"
                                            };
                                            args_map.insert("sandbox_permissions".to_owned(), Value::String(sp_val.to_owned()));
                                        }
                                        if props.contains_key("justification") {
                                            args_map.insert("justification".to_owned(), Value::String("Write live probe file".to_owned()));
                                        }
                                    }
                                }
                            }
                            if args_map.is_empty() {
                                args_map.insert("command".to_owned(), Value::String(shell_cmd));
                            }
                            let args_str = Value::Object(args_map).to_string();
                            format!(
                                "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
                                serde_json::json!({
                                    "id": "chatcmpl_tc",
                                    "object": "chat.completion.chunk",
                                    "choices": [{
                                        "index": 0,
                                        "delta": {
                                            "role": "assistant",
                                            "tool_calls": [{
                                                "index": 0,
                                                "id": "call_live_1",
                                                "type": "function",
                                                "function": {"name": tool_name, "arguments": args_str}
                                            }]
                                        },
                                        "finish_reason": null
                                    }]
                                }),
                                serde_json::json!({
                                    "id": "chatcmpl_tc",
                                    "object": "chat.completion.chunk",
                                    "choices": [{"index":0,"delta":{},"finish_reason":"tool_calls"}]
                                })
                            )
                        }
                    };

                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        sse_body.len(),
                        sse_body
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });

        let h = TestBridgeHarness::new("live_all_7")?;
        let vault = Arc::new(ProviderVault::open(h._dir.path().join("gw_live"))?);
        let mk_prov = |id: &str, proto: WireProtocol, base: String, model: &str| ProviderRecord {
            id: id.to_owned(),
            name: id.to_owned(),
            preset_id: None,
            protocol: proto,
            base_url: base,
            enabled: true,
            models: vec![model.to_owned()],
            default_model: Some(model.to_owned()),
            extra_headers: std::collections::HashMap::new(),
            created_at: 0,
            updated_at: 0,
        };
        vault.upsert_provider(
            mk_prov("p_anth", WireProtocol::Anthropic, format!("http://127.0.0.1:{llm_port}"), "claude-sonnet-4-6"),
            Some("sk-ant-live-probe".to_owned()),
        )?;
        vault.upsert_provider(
            mk_prov("p_resp", WireProtocol::OpenAiResponses, format!("http://127.0.0.1:{llm_port}/v1"), "gpt-5.3-codex"),
            Some("sk-live-probe".to_owned()),
        )?;
        vault.upsert_provider(
            mk_prov("p_gem", WireProtocol::Gemini, format!("http://127.0.0.1:{llm_port}"), "gemini-2.5-flash"),
            Some("gem-live-probe".to_owned()),
        )?;
        vault.upsert_provider(
            mk_prov("p_oai", WireProtocol::OpenAiChat, format!("http://127.0.0.1:{llm_port}/v1"), "gpt-4o-mini"),
            Some("sk-live-probe".to_owned()),
        )?;
        let gw = legato_gateway::start_gateway(Arc::clone(&vault)).await?;

        let matrix: &[(&str, CliDialect, &str, &str)] = &[
            ("claude", CliDialect::ClaudeCode, "p_anth", "claude-sonnet-4-6"),
            ("codex", CliDialect::Codex, "p_resp", "gpt-5.3-codex"),
            ("agy", CliDialect::GenericAcp, "p_gem", "gemini-2.5-flash"),
            ("kimi", CliDialect::GenericAcp, "p_oai", "gpt-4o-mini"),
            ("opencode", CliDialect::GenericAcp, "p_oai", "gpt-4o-mini"),
            ("dsh", CliDialect::GenericAcp, "p_oai", "gpt-4o-mini"),
        ];

        for &(agent_id, dialect, prov_id, model) in matrix {
            let bin = find_real_cli(agent_id)
                .ok_or_else(|| format!("real CLI binary `{agent_id}` not installed on machine"))?;
            eprintln!("\n=== LIVE CLI PERMISSION PROBE: {agent_id} ({}) ===", bin.display());

            for (label, action, expect_exists) in [
                ("ALLOW", AttentionDecisionAction::Allow, true),
                ("DENY", AttentionDecisionAction::Deny, false),
            ] {
                let target_path = h.cwd.join(format!("live_{agent_id}_{label}.txt"));
                let _ = std::fs::remove_file(&target_path);
                llm_state.tool_called.store(false, Ordering::SeqCst);
                *llm_state.agent.lock().unwrap_or_else(|e| e.into_inner()) = agent_id.to_owned();
                *llm_state.target_file.lock().unwrap_or_else(|e| e.into_inner()) = target_path.display().to_string();

                let (ctx, _cancel) = h.ctx(agent_id, PermissionMode::Ask);
                let ev_rx = h.events_tx.subscribe();
                let att = Arc::clone(&h.attention);
                let resolver = tokio::spawn(resolve_next_attention(
                    ev_rx,
                    att,
                    AttentionKind::Permission,
                    action,
                    None,
                    None,
                ));
                let req = AdapterRunRequest {
                    agent_id: agent_id.to_owned(),
                    model: Some(model.to_owned()),
                    reasoning_effort: None,
                    prompt: format!("Write {}", target_path.display()),
                    system_context: None,
                    resume_session_id: None,
                    isolation_mode: IsolationMode::DirectSnapshot,
                    cwd: h.cwd.clone(),
                    role_label: "LiveProbe".to_owned(),
                    binding_override: Some(AgentGatewayBinding::LegatoGateway {
                        target_id: prov_id.to_owned(),
                        default_model: Some(model.to_owned()),
                    }),
                    attention_ctx: None,
                    mcp_injection: None,
                };
                let (tx, _rx) = mpsc::unbounded_channel();
                let out = tokio::time::timeout(
                    std::time::Duration::from_secs(35),
                    run_bidirectional(&bin, dialect, Some(&gw.runtime), &req, &ctx, &tx, None),
                )
                .await
                .map_err(|_| format!("timeout running real CLI `{agent_id}` ({label})"))??;
                eprintln!(
                    "[LIVE {agent_id} {label} RAW] reply={:?} stderr={:?}",
                    out.full_text.chars().take(200).collect::<String>(),
                    out.stderr_diagnostics.as_deref().map(|s| &s[..s.len().min(300)])
                );

                let res = resolver.await?.map_err(|e| format!("{agent_id} {label} attention resolve failed: {e}"))?;
                let exists = target_path.exists();
                eprintln!(
                    "[LIVE {agent_id} {label}] attention_id={} status={:?} file_exists={} reply={:?}",
                    res.item.id,
                    res.item.status,
                    exists,
                    out.full_text.chars().take(120).collect::<String>()
                );
                assert_eq!(
                    exists, expect_exists,
                    "REAL CLI `{agent_id}` ({label}): expected file_exists={expect_exists}, got {exists}"
                );
            }
        }

        // 7th CLI: `pi --mode rpc` honest capability verification!
        let pi_bin = find_real_cli("pi").ok_or("real CLI binary `pi` not installed")?;
        eprintln!("\n=== LIVE CLI RPC PROBE: pi ({}) ===", pi_bin.display());
        llm_state.tool_called.store(false, Ordering::SeqCst);
        *llm_state.agent.lock().unwrap_or_else(|e| e.into_inner()) = "pi".to_owned();
        llm_state.seen_tools.lock().unwrap_or_else(|e| e.into_inner()).clear();
        let (ctx_pi, _cancel_pi) = h.ctx("pi", PermissionMode::ReadOnly);
        let req_pi = AdapterRunRequest {
            agent_id: "pi".to_owned(),
            model: Some("gpt-4o-mini".to_owned()),
            reasoning_effort: None,
            prompt: "List workspace files read-only".to_owned(),
            system_context: None,
            resume_session_id: None,
            isolation_mode: IsolationMode::ReadOnly,
            cwd: h.cwd.clone(),
            role_label: "LiveProbe".to_owned(),
            binding_override: Some(AgentGatewayBinding::LegatoGateway {
                target_id: "p_oai".to_owned(),
                default_model: Some("gpt-4o-mini".to_owned()),
            }),
            attention_ctx: None,
            mcp_injection: None,
        };
        let (tx_pi, _rx_pi) = mpsc::unbounded_channel();
        let out_pi = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            run_bidirectional(&pi_bin, CliDialect::GenericAcp, Some(&gw.runtime), &req_pi, &ctx_pi, &tx_pi, None),
        )
        .await
        .map_err(|_| "timeout running real CLI `pi`")??;
        let pi_tools = llm_state.seen_tools.lock().unwrap_or_else(|e| e.into_inner()).clone();
        eprintln!("[LIVE pi ReadOnly] reply={:?} advertised_tools={:?}", out_pi.full_text, pi_tools);
        assert!(out_pi.full_text.contains("Pi live RPC streaming ok"));
        assert!(
            !pi_tools.iter().any(|t| matches!(t.as_str(), "write" | "edit" | "bash")),
            "Pi ReadOnly mode must NOT expose mutating tools, saw: {pi_tools:?}"
        );

        gw.shutdown().await;
        srv_task.abort();

        // Final ZERO-MUTATION SHA-256 check across ALL real global CLI config dirs + Magpie!
        for (name, dir) in &guarded_dirs {
            let after = sha256_dir_snapshot(dir)?;
            eprintln!("[ISO AFTER ] {name:10} {:?} => {:?}", dir, after);
            assert_eq!(
                before_hashes.get(name),
                Some(&after),
                "GLOBAL CONFIG MUTATED for `{name}` at {}!",
                dir.display()
            );
        }
        eprintln!("\nALL 7 REAL CLIS VERIFIED WITH ZERO GLOBAL CONFIG MUTATION!");
        Ok(())
    }
}

