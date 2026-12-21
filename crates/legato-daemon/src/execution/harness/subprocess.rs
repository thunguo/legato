use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use legato_gateway::GatewayRuntime;
use legato_protocol::{AgentBinding, ErrorCode, IsolationMode, RpcError};
use tokio::sync::mpsc;

use super::injection::{
    ScopedDirGuard, build_scoped_gateway_injection, copy_kimi_non_secret_user_settings,
};
use crate::execution::types::{AdapterRunOutput, AdapterRunRequest, CliDialect};
use crate::infra::sandbox::home_dir;

pub(crate) fn execute_cli_subprocess(
    binary_path: &Path,
    dialect: CliDialect,
    gateway: Option<&GatewayRuntime>,
    req: &AdapterRunRequest,
    chunks: &mpsc::UnboundedSender<String>,
) -> Result<AdapterRunOutput, RpcError> {
    execute_cli_subprocess_with_home(binary_path, dialect, gateway, req, chunks, None)
}

pub(crate) fn execute_cli_subprocess_with_home(
    binary_path: &Path,
    dialect: CliDialect,
    gateway: Option<&GatewayRuntime>,
    req: &AdapterRunRequest,
    chunks: &mpsc::UnboundedSender<String>,
    user_home_override: Option<&Path>,
) -> Result<AdapterRunOutput, RpcError> {
    let mut cmd = Command::new(binary_path);
    cmd.current_dir(if req.cwd.is_dir() {
        req.cwd.as_path()
    } else {
        Path::new(".")
    })
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());

    if let Some(fake_home) = user_home_override {
        cmd.env("HOME", fake_home);
    }
    if req.agent_id == "claude" && req.disable_claude_auto_memory {
        cmd.env("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1");
    }

    // Scoped zero-pollution Legato Gateway injection (respects per-run `binding_override`
    // for Auto-Routing / Failover slots, falling back to agent's default binding).
    let mut resolved_model = req.model.clone();
    let mut using_gateway = false;
    let mut _scoped_guards: Vec<ScopedDirGuard> = Vec::new();
    let mut scoped_file_arg: Option<(String, PathBuf)> = None;
    let mut deferred_prefix_args: Vec<String> = Vec::new();

    if let Some(gw) = gateway {
        let effective_binding = req
            .binding_override
            .clone()
            .unwrap_or(AgentBinding::NativeOfficial);
        if let AgentBinding::LegatoGateway {
            target_id,
            default_model,
        } = effective_binding
        {
            using_gateway = true;
            if resolved_model
                .as_deref()
                .is_none_or(|m| m.is_empty() || m == "default")
            {
                resolved_model = default_model;
            }
            let target_url = if req.agent_id == "agy" {
                gw.target_base_url_with_model(&target_id, resolved_model.as_deref())
            } else {
                gw.target_base_url(&target_id)
            };
            let inj = build_scoped_gateway_injection(
                dialect,
                &req.agent_id,
                &target_url,
                &gw.token,
                resolved_model.as_deref(),
            );
            for (k, v) in inj.env {
                cmd.env(k, v);
            }
            deferred_prefix_args = inj.prefix_args;
            if let Some((env_key, filename, content)) = inj.scoped_config_env {
                let unique = format!(
                    "legato_scoped_{}_{}_{}",
                    req.agent_id,
                    std::process::id(),
                    chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
                );
                let dir = std::env::temp_dir().join(unique);
                if std::fs::create_dir_all(&dir).is_ok() {
                    if req.agent_id == "kimi" {
                        let base_home = user_home_override.map(Path::to_path_buf).or_else(home_dir);
                        if let Some(home) = base_home {
                            let kimi_src = if home.join(".kimi-code").is_dir() {
                                home.join(".kimi-code")
                            } else {
                                home.join(".kimi")
                            };
                            copy_kimi_non_secret_user_settings(&kimi_src, &dir);
                        }
                    }
                    let file_path = dir.join(&filename);
                    if std::fs::write(&file_path, content).is_ok() {
                        cmd.env(env_key, &dir);
                        if let Some(flag) = inj.scoped_file_flag {
                            scoped_file_arg = Some((flag, file_path));
                        }
                        _scoped_guards.push(ScopedDirGuard(dir));
                    }
                }
            }
        }
    }

    for arg in deferred_prefix_args {
        cmd.arg(arg);
    }

    let combined_prompt = match &req.system_context {
        Some(ctx) if dialect != CliDialect::ClaudeCode => {
            format!("{ctx}\n\n---\n\nUser request:\n{}", req.prompt)
        }
        _ => req.prompt.clone(),
    };

    match dialect {
        CliDialect::ClaudeCode => {
            cmd.args(["-p", "--output-format", "stream-json", "--verbose"]);
            if req.isolation_mode == IsolationMode::ReadOnly {
                cmd.args(["--permission-mode", "plan", "--permission-prompts", "none"]);
            }
            if let Some(model) = &resolved_model
                && !model.is_empty()
                && model != "default"
            {
                cmd.args(["--model", model]);
            }
            if let Some(effort) = &req.reasoning_effort
                && !effort.is_empty()
            {
                cmd.args(["--effort", effort]);
            }
            if let Some(sid) = &req.resume_session_id {
                cmd.args(["--resume", sid]);
            }
            if let Some(ctx) = &req.system_context {
                cmd.args(["--append-system-prompt", ctx]);
            }
            cmd.arg(&req.prompt);
        }
        CliDialect::Codex => {
            if let Some(sid) = &req.resume_session_id {
                cmd.args(["exec", "resume", sid, "--json"]);
            } else {
                cmd.args(["exec", "--json", "--skip-git-repo-check"]);
                let sandbox = match req.isolation_mode {
                    IsolationMode::ReadOnly => "read-only",
                    IsolationMode::DirectSnapshot | IsolationMode::WorktreeCow => "workspace-write",
                };
                cmd.args(["-s", sandbox]);
            }
            cmd.arg("-C").arg(&req.cwd);
            if let Some(model) = &resolved_model
                && !model.is_empty()
            {
                cmd.args(["-m", model]);
            }
            if let Some(effort) = &req.reasoning_effort
                && !effort.is_empty()
            {
                cmd.args(["-c", &format!("model_reasoning_effort=\"{effort}\"")]);
            }
            cmd.arg(&combined_prompt);
        }
        CliDialect::GenericAcp => {
            // Isolate XDG state/cache/data per run so custom ACP binaries never touch user home.
            let xdg_tmp = std::env::temp_dir().join(format!(
                "legato_xdg_{}_{}_{}",
                req.agent_id,
                std::process::id(),
                chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
            ));
            if std::fs::create_dir_all(&xdg_tmp).is_ok() {
                cmd.env("XDG_STATE_HOME", &xdg_tmp);
                cmd.env("XDG_CACHE_HOME", &xdg_tmp);
                cmd.env("XDG_DATA_HOME", &xdg_tmp);
                if using_gateway && req.agent_id == "opencode" {
                    // OpenCode auto-rewrites `$XDG_CONFIG_HOME/opencode/opencode.json` on boot to
                    // inject `$schema`; isolating `XDG_CONFIG_HOME` when using `OPENCODE_CONFIG_CONTENT`
                    // guarantees zero mutation of the user's global `~/.config/opencode/opencode.json`.
                    cmd.env("XDG_CONFIG_HOME", &xdg_tmp);
                }
                _scoped_guards.push(ScopedDirGuard(xdg_tmp));
            }
            match req.agent_id.as_str() {
                "agy" => {
                    cmd.args(["--output-format", "text"]);
                    if !using_gateway
                        && let Some(model) = &resolved_model
                        && !model.is_empty()
                    {
                        cmd.args(["--model", model]);
                    }
                    if let Some(effort) = &req.reasoning_effort
                        && !effort.is_empty()
                    {
                        cmd.args(["--effort", effort]);
                    }
                    cmd.args(["-p", &combined_prompt]);
                }
                "kimi" => {
                    if let Some(model) = &resolved_model
                        && !model.is_empty()
                        && model != "default"
                        && !using_gateway
                    {
                        cmd.args(["-m", model]);
                    }
                    cmd.args(["-p", &combined_prompt]);
                }
                "opencode" => {
                    cmd.arg("run");
                    if using_gateway {
                        let m = resolved_model
                            .as_deref()
                            .filter(|s| !s.is_empty() && *s != "default")
                            .unwrap_or("default");
                        cmd.args(["--model", &format!("legato/{m}")]);
                    } else if let Some(model) = &resolved_model
                        && !model.is_empty()
                        && model != "default"
                    {
                        cmd.args(["--model", model]);
                    }
                    cmd.arg(&combined_prompt);
                }
                "pi" => {
                    if let Some(sid) = &req.resume_session_id {
                        cmd.args(["--session", sid]);
                    } else {
                        cmd.arg("--no-session");
                    }
                    if req.isolation_mode == IsolationMode::ReadOnly {
                        cmd.args(["--tools", "read,grep,find,ls"]);
                    }
                    if using_gateway {
                        let m = resolved_model
                            .as_deref()
                            .filter(|s| !s.is_empty() && *s != "default")
                            .unwrap_or("default");
                        cmd.args(["--provider", "legato", "--model", m]);
                    } else if let Some(model) = &resolved_model
                        && !model.is_empty()
                        && model != "default"
                    {
                        cmd.args(["--model", model]);
                    }
                    cmd.args(["-p", &combined_prompt]);
                }
                "dsh" => {
                    if req.isolation_mode == IsolationMode::ReadOnly {
                        cmd.env("DSH_PERMISSION_MODE", "read-only");
                    }
                    cmd.args(["--profile", "headless"]);
                    if let Some((flag, path)) = &scoped_file_arg {
                        cmd.arg(flag).arg(path);
                    }
                    cmd.arg(&combined_prompt);
                }
                _ => {
                    cmd.arg(&combined_prompt);
                }
            }
        }
    }

    let mut wrap = process_wrap::std::CommandWrap::from(cmd);
    #[cfg(unix)]
    {
        wrap.wrap(process_wrap::std::ProcessGroup::leader());
    }
    #[cfg(windows)]
    {
        wrap.wrap(process_wrap::std::JobObject);
    }
    wrap.wrap(process_wrap::std::KillOnDrop);
    let mut child = wrap
        .spawn()
        .map_err(|err| RpcError::new(ErrorCode::AgentUnavailable, err.to_string()))?;

    let stderr_handle = child.stderr().take().map(|stderr| {
        std::thread::spawn(move || {
            let mut buf = String::new();
            let reader = BufReader::new(stderr);
            for line in reader.lines().map_while(Result::ok) {
                buf.push_str(&line);
                buf.push('\n');
            }
            buf
        })
    });

    let mut full_text = String::new();
    let mut native_session_id: Option<String> = req.resume_session_id.clone();
    let mut tokens_in = 0i64;
    let mut tokens_out = 0i64;

    if let Some(stdout) = child.stdout().take() {
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let parsed = match dialect {
                CliDialect::ClaudeCode => parse_claude_stream_line(trimmed),
                CliDialect::Codex => parse_codex_stream_line(trimmed),
                CliDialect::GenericAcp => ParsedStreamLine {
                    text: Some(format!("{line}\n")),
                    session_id: None,
                    tokens_in: None,
                    tokens_out: None,
                },
            };
            if let Some(sid) = parsed.session_id {
                native_session_id = Some(sid);
            }
            if let Some(tin) = parsed.tokens_in {
                tokens_in = tin;
            }
            if let Some(tout) = parsed.tokens_out {
                tokens_out = tout;
            }
            if let Some(text) = parsed.text
                && !text.is_empty()
            {
                full_text.push_str(&text);
                let _ = chunks.send(text);
            }
        }
    }

    let status = child
        .wait()
        .map_err(|err| RpcError::new(ErrorCode::AgentExecutionFailed, err.to_string()))?;
    let stderr_text = stderr_handle
        .and_then(|h| h.join().ok())
        .filter(|s| !s.trim().is_empty());

    if !status.success() {
        let detail = stderr_text.unwrap_or_else(|| {
            format!(
                "{} exited with status {}",
                binary_path.display(),
                status.code().unwrap_or(-1)
            )
        });
        return Err(RpcError::new(ErrorCode::AgentExecutionFailed, detail));
    }

    Ok(AdapterRunOutput {
        full_text,
        native_session_id,
        tokens_in,
        tokens_out,
        stderr_diagnostics: stderr_text,
        discovered_acp_modes: None,
    })
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ParsedStreamLine {
    pub text: Option<String>,
    pub session_id: Option<String>,
    pub tokens_in: Option<i64>,
    pub tokens_out: Option<i64>,
}

/// Parse one JSONL event emitted by `claude -p --output-format stream-json --verbose`.
#[must_use]
pub fn parse_claude_stream_line(line: &str) -> ParsedStreamLine {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(line) else {
        return ParsedStreamLine {
            text: Some(format!("{line}\n")),
            ..Default::default()
        };
    };

    let mut out = ParsedStreamLine {
        session_id: val
            .get("session_id")
            .and_then(|v| v.as_str())
            .map(str::to_owned),
        ..Default::default()
    };

    match val.get("type").and_then(|v| v.as_str()) {
        Some("content_block_delta") => {
            out.text = val
                .pointer("/delta/text")
                .and_then(|v| v.as_str())
                .map(str::to_owned);
        }
        Some("assistant") => {
            if let Some(parts) = val.pointer("/message/content").and_then(|v| v.as_array()) {
                let joined: String = parts
                    .iter()
                    .filter_map(|p| {
                        (p.get("type").and_then(|t| t.as_str()) == Some("text"))
                            .then(|| p.get("text").and_then(|t| t.as_str()))
                            .flatten()
                    })
                    .collect();
                if !joined.is_empty() {
                    out.text = Some(joined);
                }
            }
        }
        Some("result") => {
            out.tokens_in = val.pointer("/usage/input_tokens").and_then(|v| v.as_i64());
            out.tokens_out = val.pointer("/usage/output_tokens").and_then(|v| v.as_i64());
        }
        _ => {}
    }

    out
}

/// Parse one JSONL event emitted by `codex exec --json`.
#[must_use]
pub fn parse_codex_stream_line(line: &str) -> ParsedStreamLine {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(line) else {
        return ParsedStreamLine {
            text: Some(format!("{line}\n")),
            ..Default::default()
        };
    };

    let mut out = ParsedStreamLine {
        session_id: val
            .get("thread_id")
            .or_else(|| val.get("session_id"))
            .and_then(|v| v.as_str())
            .map(str::to_owned),
        ..Default::default()
    };

    match val.get("type").and_then(|v| v.as_str()) {
        Some("item.completed") => {
            if val.pointer("/item/type").and_then(|v| v.as_str()) == Some("agent_message") {
                out.text = val
                    .pointer("/item/text")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned);
            }
        }
        Some("agent_message_delta") | Some("item.delta") => {
            out.text = val
                .get("delta")
                .or_else(|| val.pointer("/item/text"))
                .and_then(|v| v.as_str())
                .map(str::to_owned);
        }
        Some("turn.completed") => {
            out.tokens_in = val.pointer("/usage/input_tokens").and_then(|v| v.as_i64());
            out.tokens_out = val.pointer("/usage/output_tokens").and_then(|v| v.as_i64());
        }
        _ => {}
    }

    out
}
