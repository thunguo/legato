use std::path::{Path, PathBuf};

use legato_protocol::McpTransportKind;
use uuid::Uuid;

use super::ScopedBridgeDirGuard;
use crate::execution::harness::injection::copy_kimi_non_secret_user_settings;
use crate::infra::runtime_contracts::{DirectMcpSpec, McpRunInjection};
use crate::infra::sandbox::home_dir;

pub(super) fn apply_scoped_mcp_injection(
    agent_id: &str,
    mcp: &McpRunInjection,
    user_home_override: Option<&Path>,
    env: &mut Vec<(String, String)>,
    prefix_args: &mut Vec<String>,
    mcp_cli_args: &mut Vec<String>,
    acp_mcp_servers: &mut Vec<serde_json::Value>,
    guards: &mut Vec<ScopedBridgeDirGuard>,
) {
    let base_home = user_home_override.map(Path::to_path_buf).or_else(home_dir);

    match agent_id {
        "claude" => {
            let tmp_dir =
                std::env::temp_dir().join(format!("legato-claude-mcp-{}", Uuid::new_v4().simple()));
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
            let args_toml =
                serde_json::to_string(&mcp.hub_args).unwrap_or_else(|_| "[]".to_owned());
            prefix_args.push("-c".to_owned());
            prefix_args.push(format!(
                "mcp_servers.{}.command={cmd_toml}",
                mcp.hub_server_name
            ));
            prefix_args.push("-c".to_owned());
            prefix_args.push(format!(
                "mcp_servers.{}.args={args_toml}",
                mcp.hub_server_name
            ));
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
                            let a_t = serde_json::to_string(&direct.args)
                                .unwrap_or_else(|_| "[]".to_owned());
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
                .unwrap_or_else(
                    || serde_json::json!({ "$schema": "https://opencode.ai/config.json" }),
                );
            if let Some(obj) = existing_doc.as_object_mut() {
                obj.insert("mcp".to_owned(), serde_json::Value::Object(mcp_map));
            }
            env.retain(|(k, _)| k != "OPENCODE_CONFIG_CONTENT");
            env.push((
                "OPENCODE_CONFIG_CONTENT".to_owned(),
                existing_doc.to_string(),
            ));

            if mcp.strict_mode && !env.iter().any(|(k, _)| k == "XDG_CONFIG_HOME") {
                let tmp_cfg = std::env::temp_dir().join(format!(
                    "legato-opencode-strict-{}",
                    Uuid::new_v4().simple()
                ));
                if std::fs::create_dir_all(&tmp_cfg).is_ok() {
                    env.push(("XDG_CONFIG_HOME".to_owned(), tmp_cfg.display().to_string()));
                    guards.push(ScopedBridgeDirGuard(tmp_cfg));
                }
            }
        }
        "kimi" => {
            *acp_mcp_servers = build_acp_mcp_servers_array(mcp);
            // Write scoped `mcp.json` into ephemeral KIMI_CODE_HOME (reusing gateway's if present).
            let kimi_dir =
                if let Some((_, existing)) = env.iter().find(|(k, _)| k == "KIMI_CODE_HOME") {
                    Some(PathBuf::from(existing))
                } else {
                    let tmp = std::env::temp_dir()
                        .join(format!("legato-kimi-mcp-{}", Uuid::new_v4().simple()));
                    if std::fs::create_dir_all(&tmp).is_ok() {
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::PermissionsExt;
                            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o700));
                        }
                        if let Some(h) = base_home.as_ref() {
                            for cand in [h.join(".kimi-code"), h.join(".kimi")] {
                                copy_kimi_non_secret_user_settings(&cand, &tmp);
                                // In NativeOfficial mode (no Gateway override), preserve user's read-only
                                // native auth/config inside the 0o700 ephemeral dir so Kimi stays logged in
                                // without ever mutating `~/.kimi-code`!
                                for auth_file in [
                                    "config.toml",
                                    "credentials.json",
                                    "auth.json",
                                    "oauth.json",
                                ] {
                                    let src = cand.join(auth_file);
                                    let dst = tmp.join(auth_file);
                                    if src.is_file() && !dst.exists() {
                                        let _ = std::fs::copy(&src, &dst);
                                    }
                                }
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
                let cfg_dir = if let Some((_, existing_home)) =
                    env.iter().find(|(k, _)| k == "HOME")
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
                                    let _ =
                                        std::fs::copy(&src_cfg_json, cfg_sub.join("config.json"));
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
            let pi_dir =
                if let Some((_, existing)) = env.iter().find(|(k, _)| k == "PI_CODING_AGENT_DIR") {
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

fn direct_server_to_standard_json(direct: &DirectMcpSpec) -> serde_json::Value {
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

fn direct_server_to_opencode_json(direct: &DirectMcpSpec) -> serde_json::Value {
    match direct.transport {
        McpTransportKind::Stdio => {
            let mut cmd_arr = Vec::new();
            if let Some(cmd) = &direct.command {
                cmd_arr.push(cmd.clone());
            }
            cmd_arr.extend(direct.args.clone());
            let mut obj = serde_json::Map::new();
            obj.insert(
                "type".to_owned(),
                serde_json::Value::String("local".to_owned()),
            );
            obj.insert("command".to_owned(), serde_json::json!(cmd_arr));
            obj.insert("enabled".to_owned(), serde_json::Value::Bool(true));
            if !direct.env.is_empty() {
                obj.insert("environment".to_owned(), serde_json::json!(direct.env));
            }
            serde_json::Value::Object(obj)
        }
        McpTransportKind::StreamableHttp | McpTransportKind::Sse => {
            let mut obj = serde_json::Map::new();
            obj.insert(
                "type".to_owned(),
                serde_json::Value::String("remote".to_owned()),
            );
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
