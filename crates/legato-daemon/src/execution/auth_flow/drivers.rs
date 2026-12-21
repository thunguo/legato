use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use legato_protocol::{AgentAuthEvent, AgentAuthStage, PushEvent};
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{AuthFlowManager, finish_auth_and_refresh};
use crate::execution::pty::{decode_utf8_stream_chunk, strip_ansi};
use crate::execution::{AgentRegistry, extract_https_url};
use crate::infra::sandbox::home_dir;

pub(super) fn run_codex_app_server_login(
    mgr: &AuthFlowManager,
    binary_path: &Path,
    agent_id: &str,
    method_id: &str,
    cancelled: &AtomicBool,
    child_pid: &Mutex<Option<u32>>,
    agents: &AgentRegistry,
) {
    let home = home_dir().unwrap_or_else(|| PathBuf::from("."));
    let mut child = match Command::new(binary_path)
        .arg("app-server")
        .current_dir(&home)
        .env("NO_COLOR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(err) => {
            mgr.emit_auth(AgentAuthEvent {
                agent_id: agent_id.to_owned(),
                method_id: method_id.to_owned(),
                stage: AgentAuthStage::Failed,
                message: format!("无法启动 codex app-server: {err}"),
                auth_url: None,
                device_code: None,
                verification_uri: None,
            });
            return;
        }
    };
    if let Ok(mut g) = child_pid.lock() {
        *g = Some(child.id());
    }

    let Some(mut stdin) = child.stdin.take() else {
        let _ = child.kill();
        return;
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        return;
    };

    let send_line = |stdin: &mut ChildStdin, val: &Value| -> bool {
        if let Ok(s) = serde_json::to_string(val) {
            stdin.write_all(s.as_bytes()).is_ok()
                && stdin.write_all(b"\n").is_ok()
                && stdin.flush().is_ok()
        } else {
            false
        }
    };

    let _ = send_line(
        &mut stdin,
        &json!({
            "id": 1,
            "method": "initialize",
            "params": {"clientInfo": {"name": "legato", "version": env!("CARGO_PKG_VERSION")}}
        }),
    );

    let login_type = if method_id == "chatgptDeviceCode" {
        "chatgptDeviceCode"
    } else {
        "chatgpt"
    };
    let mut login_sent = false;
    let reader = BufReader::new(stdout);
    for line in reader.lines().map_while(Result::ok) {
        if cancelled.load(Ordering::SeqCst) {
            break;
        }
        let Ok(msg) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };

        if msg["id"].as_i64() == Some(1) && !login_sent {
            login_sent = true;
            let _ = send_line(&mut stdin, &json!({"method": "initialized", "params": {}}));
            let _ = send_line(
                &mut stdin,
                &json!({
                    "id": 2,
                    "method": "account/login/start",
                    "params": {"type": login_type}
                }),
            );
            continue;
        }

        if msg["id"].as_i64() == Some(2) {
            if !msg["error"].is_null() {
                let err_msg = msg["error"]["message"]
                    .as_str()
                    .unwrap_or("Codex 登录启动失败")
                    .to_owned();
                mgr.emit_auth(AgentAuthEvent {
                    agent_id: agent_id.to_owned(),
                    method_id: method_id.to_owned(),
                    stage: AgentAuthStage::Failed,
                    message: err_msg,
                    auth_url: None,
                    device_code: None,
                    verification_uri: None,
                });
                break;
            }
            let res = &msg["result"];
            let auth_url = res["authUrl"]
                .as_str()
                .or_else(|| res["auth_url"].as_str())
                .or_else(|| res["verificationUri"].as_str())
                .or_else(|| res["verification_uri"].as_str())
                .map(ToOwned::to_owned);
            let device_code = res["userCode"]
                .as_str()
                .or_else(|| res["user_code"].as_str())
                .or_else(|| res["deviceCode"].as_str())
                .map(ToOwned::to_owned);
            let verification_uri = res["verificationUri"]
                .as_str()
                .or_else(|| res["verification_uri"].as_str())
                .map(ToOwned::to_owned)
                .or_else(|| auth_url.clone());

            if device_code.is_some() {
                mgr.emit_auth(AgentAuthEvent {
                    agent_id: agent_id.to_owned(),
                    method_id: method_id.to_owned(),
                    stage: AgentAuthStage::AwaitingDeviceCode,
                    message: "请在浏览器中输入一次性设备码完成 ChatGPT 授权".to_owned(),
                    auth_url: auth_url.clone(),
                    device_code,
                    verification_uri,
                });
            } else {
                mgr.emit_auth(AgentAuthEvent {
                    agent_id: agent_id.to_owned(),
                    method_id: method_id.to_owned(),
                    stage: AgentAuthStage::AwaitingBrowser,
                    message: "请在浏览器中完成 ChatGPT 授权，授权完成后将自动返回 Legato"
                        .to_owned(),
                    auth_url,
                    device_code: None,
                    verification_uri: None,
                });
            }
            continue;
        }

        if msg["method"].as_str() == Some("account/login/completed") {
            let ok = msg["params"]["success"].as_bool().unwrap_or(false);
            if ok {
                let _ = child.kill();
                let _ = child.wait();
                finish_auth_and_refresh(mgr, agents, agent_id, method_id, "Codex 登录已完成！");
                return;
            }
            let err_msg = msg["params"]["error"]
                .as_str()
                .unwrap_or("Codex 登录未完成")
                .to_owned();
            mgr.emit_auth(AgentAuthEvent {
                agent_id: agent_id.to_owned(),
                method_id: method_id.to_owned(),
                stage: AgentAuthStage::Failed,
                message: err_msg,
                auth_url: None,
                device_code: None,
                verification_uri: None,
            });
            break;
        }
    }

    let _ = child.kill();
    let _ = child.wait();
}

pub(super) fn run_acp_authenticate(
    mgr: &AuthFlowManager,
    binary_path: &Path,
    agent_id: &str,
    method_id: &str,
    cancelled: &AtomicBool,
    child_pid: &Mutex<Option<u32>>,
    agents: &AgentRegistry,
) {
    let cwd = std::env::temp_dir().join(format!("legato_auth_{agent_id}_{}", Uuid::new_v4()));
    let _ = std::fs::create_dir_all(&cwd);

    let mut cmd = Command::new(binary_path);
    if agent_id == "dsh" {
        cmd.args(["--profile", "acp"]);
    } else {
        cmd.arg("acp");
    }
    // Note: intentionally do NOT set BROWSER=/usr/bin/false here so ACP OAuth can launch
    // the macOS browser cleanly when triggered, while we also inspect stdout/stderr for URLs.
    cmd.current_dir(&cwd)
        .env("NO_COLOR", "1")
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
        .env("OPENCODE_DISABLE_AUTOUPDATE", "true")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) => {
            let _ = crate::infra::sandbox::safe_remove_temp_dir(&cwd);
            mgr.emit_auth(AgentAuthEvent {
                agent_id: agent_id.to_owned(),
                method_id: method_id.to_owned(),
                stage: AgentAuthStage::Failed,
                message: format!("无法启动 {agent_id} acp: {err}"),
                auth_url: None,
                device_code: None,
                verification_uri: None,
            });
            return;
        }
    };
    if let Ok(mut g) = child_pid.lock() {
        *g = Some(child.id());
    }

    let Some(mut stdin) = child.stdin.take() else {
        let _ = child.kill();
        let _ = crate::infra::sandbox::safe_remove_temp_dir(&cwd);
        return;
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = crate::infra::sandbox::safe_remove_temp_dir(&cwd);
        return;
    };

    // Scan stderr concurrently for OAuth URLs emitted by ACP CLIs.
    if let Some(stderr) = child.stderr.take() {
        let publisher = mgr.publisher.clone();
        let aid = agent_id.to_owned();
        let mid = method_id.to_owned();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let clean = strip_ansi(&line);
                if let Some(url) = extract_https_url(&clean) {
                    publisher.emit(PushEvent::AgentAuthUpdated(AgentAuthEvent {
                        agent_id: aid.clone(),
                        method_id: mid.clone(),
                        stage: AgentAuthStage::AwaitingBrowser,
                        message: "请在浏览器中完成授权，授权完成后将自动同步状态".to_owned(),
                        auth_url: Some(url),
                        device_code: None,
                        verification_uri: None,
                    }));
                }
            }
        });
    }

    let send_line = |stdin: &mut ChildStdin, val: &Value| -> bool {
        if let Ok(s) = serde_json::to_string(val) {
            stdin.write_all(s.as_bytes()).is_ok()
                && stdin.write_all(b"\n").is_ok()
                && stdin.flush().is_ok()
        } else {
            false
        }
    };

    let _ = send_line(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": 1,
                "clientInfo": {"name": "legato", "version": env!("CARGO_PKG_VERSION")},
                "clientCapabilities": {"fs": {"readTextFile": true, "writeTextFile": false}, "terminal": false}
            }
        }),
    );

    let mut auth_sent = false;
    let reader = BufReader::new(stdout);
    for line in reader.lines().map_while(Result::ok) {
        if cancelled.load(Ordering::SeqCst) {
            break;
        }
        let trimmed = line.trim();
        let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
            let clean = strip_ansi(trimmed);
            if let Some(url) = extract_https_url(&clean) {
                mgr.emit_auth(AgentAuthEvent {
                    agent_id: agent_id.to_owned(),
                    method_id: method_id.to_owned(),
                    stage: AgentAuthStage::AwaitingBrowser,
                    message: "请在浏览器中完成授权，授权完成后将自动同步状态".to_owned(),
                    auth_url: Some(url),
                    device_code: None,
                    verification_uri: None,
                });
            }
            continue;
        };

        // Also check any JSON notification for embedded auth URLs.
        if let Some(s) = serde_json::to_string(&msg).ok()
            && let Some(url) = extract_https_url(&s)
            && msg["id"].is_null()
        {
            mgr.emit_auth(AgentAuthEvent {
                agent_id: agent_id.to_owned(),
                method_id: method_id.to_owned(),
                stage: AgentAuthStage::AwaitingBrowser,
                message: "请在浏览器中完成授权，授权完成后将自动同步状态".to_owned(),
                auth_url: Some(url),
                device_code: None,
                verification_uri: None,
            });
        }

        if msg["id"].as_i64() == Some(1) && !auth_sent {
            auth_sent = true;
            mgr.emit_auth(AgentAuthEvent {
                agent_id: agent_id.to_owned(),
                method_id: method_id.to_owned(),
                stage: AgentAuthStage::AwaitingBrowser,
                message: "正在拉起浏览器授权页面，请在浏览器中点击确认…".to_owned(),
                auth_url: None,
                device_code: None,
                verification_uri: None,
            });
            let _ = send_line(
                &mut stdin,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "authenticate",
                    "params": {"methodId": method_id}
                }),
            );
            continue;
        }

        if msg["id"].as_i64() == Some(2) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = crate::infra::sandbox::safe_remove_temp_dir(&cwd);
            if msg["error"].is_null() {
                finish_auth_and_refresh(
                    mgr,
                    agents,
                    agent_id,
                    method_id,
                    &format!("{agent_id} 授权登录已完成！"),
                );
            } else {
                let err_msg = msg["error"]["message"]
                    .as_str()
                    .unwrap_or("ACP 认证失败")
                    .to_owned();
                mgr.emit_auth(AgentAuthEvent {
                    agent_id: agent_id.to_owned(),
                    method_id: method_id.to_owned(),
                    stage: AgentAuthStage::Failed,
                    message: format!("{err_msg}（也可展开下方「内嵌终端」完成登录）"),
                    auth_url: None,
                    device_code: None,
                    verification_uri: None,
                });
            }
            return;
        }
    }

    let _ = child.kill();
    let _ = child.wait();
    let _ = crate::infra::sandbox::safe_remove_temp_dir(&cwd);
}

pub(super) fn run_claude_pty_login(
    mgr: &AuthFlowManager,
    binary_path: &Path,
    agent_id: &str,
    method_id: &str,
    cancelled: &AtomicBool,
    child_pid: &Mutex<Option<u32>>,
    agents: &AgentRegistry,
) {
    let flag = match method_id {
        "console" => "--console",
        "sso" => "--sso",
        _ => "--claudeai",
    };

    let pty_system = native_pty_system();
    let pair = match pty_system.openpty(PtySize {
        rows: 30,
        cols: 420,
        pixel_width: 0,
        pixel_height: 0,
    }) {
        Ok(p) => p,
        Err(err) => {
            mgr.emit_auth(AgentAuthEvent {
                agent_id: agent_id.to_owned(),
                method_id: method_id.to_owned(),
                stage: AgentAuthStage::Failed,
                message: format!("无法打开 Claude 登录 PTY: {err}"),
                auth_url: None,
                device_code: None,
                verification_uri: None,
            });
            return;
        }
    };

    let mut cmd = CommandBuilder::new(binary_path);
    cmd.args(["auth", "login", flag]);
    if let Some(home) = home_dir() {
        cmd.cwd(home);
    }
    cmd.env("TERM", "xterm-256color");

    let mut child = match pair.slave.spawn_command(cmd) {
        Ok(c) => c,
        Err(err) => {
            mgr.emit_auth(AgentAuthEvent {
                agent_id: agent_id.to_owned(),
                method_id: method_id.to_owned(),
                stage: AgentAuthStage::Failed,
                message: format!("无法启动 Claude 登录进程: {err}"),
                auth_url: None,
                device_code: None,
                verification_uri: None,
            });
            return;
        }
    };
    drop(pair.slave);

    if let Ok(mut g) = child_pid.lock() {
        *g = child.process_id();
    }

    let mut killer = child.clone_killer();
    let Ok(mut reader) = pair.master.try_clone_reader() else {
        let _ = killer.kill();
        let _ = child.wait();
        return;
    };

    let mut accumulated = String::new();
    let mut url_emitted = false;
    let mut utf8_pending = Vec::new();
    let mut buf = [0u8; 4096];

    loop {
        if cancelled.load(Ordering::SeqCst) {
            let _ = killer.kill();
            break;
        }
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let decoded = decode_utf8_stream_chunk(&mut utf8_pending, &buf[..n]);
                let text = strip_ansi(&decoded);
                accumulated.push_str(&text);
                if !url_emitted && let Some(url) = extract_https_url(&accumulated) {
                    url_emitted = true;
                    mgr.emit_auth(AgentAuthEvent {
                        agent_id: agent_id.to_owned(),
                        method_id: method_id.to_owned(),
                        stage: AgentAuthStage::AwaitingBrowser,
                        message: "请在浏览器中完成 Claude 登录授权，授权完成后将自动生效"
                            .to_owned(),
                        auth_url: Some(url),
                        device_code: None,
                        verification_uri: None,
                    });
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }

    let exit_code = child
        .wait()
        .ok()
        .map(|st| i32::try_from(st.exit_code()).unwrap_or(-1))
        .unwrap_or(-1);

    if cancelled.load(Ordering::SeqCst) {
        return;
    }

    if exit_code == 0 {
        finish_auth_and_refresh(mgr, agents, agent_id, method_id, "Claude Code 登录已完成！");
    } else {
        mgr.emit_auth(AgentAuthEvent {
            agent_id: agent_id.to_owned(),
            method_id: method_id.to_owned(),
            stage: AgentAuthStage::Failed,
            message: format!(
                "Claude 登录退出 (code {exit_code})，也可使用下方「内嵌终端」完成登录"
            ),
            auth_url: None,
            device_code: None,
            verification_uri: None,
        });
    }
}
