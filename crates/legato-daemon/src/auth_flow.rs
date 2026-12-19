use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use legato_gateway::{AgentGatewayBinding, GatewayRuntime, ProviderRecord, WireProtocol};
use legato_protocol::{
    AgentAuthEvent, AgentAuthStage, ErrorCode, PushEvent, RpcError, SetupPtyOutputEvent,
    SetupPtyStartResult,
};
use serde_json::{Value, json};
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::adapter::{AgentRegistry, extract_https_url};
use crate::sandbox::home_dir;

/// Minimal zero-`unsafe` Python 3 PTY bridge (stdlib only: `pty`, `termios`, `fcntl`, `select`).
/// Emits JSONL frames on stdout:
///   `{"o": "<base64-bytes>"}` for raw PTY output
///   `{"e": <exit_code>}` on process exit
/// Reads JSONL frames on stdin:
///   `{"w": "<base64-bytes>"}` to write keystrokes into the PTY
///   `{"r": [cols, rows]}` to resize (`TIOCSWINSZ` + `SIGWINCH`)
///   `{"k": 1}` to terminate the process group cleanly
const PTY_BRIDGE_PY: &str = r#"
import base64, errno, fcntl, json, os, pty, select, signal, struct, sys, termios

cmd = sys.argv[1]
cols = max(20, int(sys.argv[2]))
rows = max(6, int(sys.argv[3]))

master, slave = pty.openpty()
try:
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
except Exception:
    pass

pid = os.fork()
if pid == 0:
    os.close(master)
    os.setsid()
    try:
        fcntl.ioctl(slave, termios.TIOCSCTTY, 0)
    except Exception:
        pass
    os.dup2(slave, 0)
    os.dup2(slave, 1)
    os.dup2(slave, 2)
    if slave > 2:
        os.close(slave)
    env = os.environ.copy()
    env.setdefault("TERM", "xterm-256color")
    env.setdefault("COLORTERM", "truecolor")
    shell = env.get("SHELL", "/bin/zsh")
    if not os.path.exists(shell):
        shell = "/bin/sh"
    os.execvpe(shell, [shell, "-lc", cmd], env)

os.close(slave)
os.set_blocking(master, False)
stdin_fd = sys.stdin.fileno()
os.set_blocking(stdin_fd, False)
stdin_buf = b""
stdin_eof = False

def emit(obj):
    sys.stdout.write(json.dumps(obj, separators=(",", ":")) + "\n")
    sys.stdout.flush()

exit_code = None
while True:
    watch = [master]
    if not stdin_eof:
        watch.append(stdin_fd)
    try:
        rlist, _, _ = select.select(watch, [], [], 0.08)
    except InterruptedError:
        continue

    if master in rlist:
        try:
            chunk = os.read(master, 8192)
            if chunk:
                emit({"o": base64.b64encode(chunk).decode("ascii")})
            else:
                break
        except OSError as e:
            if e.errno in (errno.EIO, errno.EBADF):
                break
            if e.errno != errno.EAGAIN:
                break

    if stdin_fd in rlist:
        try:
            data = os.read(stdin_fd, 4096)
            if not data:
                stdin_eof = True
            else:
                stdin_buf += data
                while b"\n" in stdin_buf:
                    line, stdin_buf = stdin_buf.split(b"\n", 1)
                    if not line.strip():
                        continue
                    try:
                        msg = json.loads(line.decode("utf-8", errors="ignore"))
                    except Exception:
                        continue
                    if "w" in msg:
                        try:
                            os.write(master, base64.b64decode(msg["w"]))
                        except Exception:
                            pass
                    elif "r" in msg and isinstance(msg["r"], list) and len(msg["r"]) == 2:
                        c2, r2 = max(20, int(msg["r"][0])), max(6, int(msg["r"][1]))
                        try:
                            fcntl.ioctl(master, termios.TIOCSWINSZ, struct.pack("HHHH", r2, c2, 0, 0))
                            os.killpg(pid, signal.SIGWINCH)
                        except Exception:
                            pass
                    elif "k" in msg:
                        try:
                            os.killpg(pid, signal.SIGTERM)
                        except Exception:
                            pass
        except OSError as e:
            if e.errno != errno.EAGAIN:
                stdin_eof = True

    try:
        wpid, st = os.waitpid(pid, os.WNOHANG)
        if wpid == pid:
            exit_code = os.waitstatus_to_exitcode(st)
            # Drain remaining PTY buffer before exiting
            for _ in range(16):
                try:
                    rem = os.read(master, 8192)
                    if not rem:
                        break
                    emit({"o": base64.b64encode(rem).decode("ascii")})
                except OSError:
                    break
            break
    except ChildProcessError:
        exit_code = 0
        break

try:
    os.close(master)
except Exception:
    pass
emit({"e": 0 if exit_code is None else exit_code})
"#;

/// Strip ANSI CSI / OSC escape sequences so OAuth URLs printed by interactive CLIs parse cleanly.
#[must_use]
pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    for ch in chars.by_ref() {
                        if ('@'..='~').contains(&ch) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(ch) = chars.next() {
                        if ch == '\x07' {
                            break;
                        }
                        if ch == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[derive(Debug)]
struct ActiveAuthHandle {
    cancelled: Arc<AtomicBool>,
    child_pid: Arc<Mutex<Option<u32>>>,
}

impl ActiveAuthHandle {
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        if let Ok(guard) = self.child_pid.lock()
            && let Some(pid) = *guard
        {
            let _ = Command::new("/bin/kill")
                .args(["-TERM", &pid.to_string()])
                .status();
        }
    }
}

/// Manages structured zero-leave native authentication flows (`agy` ACP `authenticate`,
/// `codex app-server` `account/login/start`, `claude auth login` PTY OAuth, and encrypted
/// Legato Vault API-key bindings).
#[derive(Debug)]
pub struct AuthFlowManager {
    active: Mutex<HashMap<String, Arc<ActiveAuthHandle>>>,
    events_tx: broadcast::Sender<(u64, PushEvent)>,
    event_seq: Arc<AtomicU64>,
}

impl AuthFlowManager {
    #[must_use]
    pub fn new(events_tx: broadcast::Sender<(u64, PushEvent)>, event_seq: Arc<AtomicU64>) -> Self {
        Self {
            active: Mutex::new(HashMap::new()),
            events_tx,
            event_seq,
        }
    }

    fn emit(&self, ev: PushEvent) {
        let seq = self.event_seq.fetch_add(1, Ordering::Relaxed) + 1;
        let _ = self.events_tx.send((seq, ev));
    }

    fn emit_auth(&self, ev: AgentAuthEvent) {
        self.emit(PushEvent::AgentAuthUpdated(ev));
    }

    /// Cancel any in-flight login flow for `agent_id`.
    pub fn cancel(&self, agent_id: &str) -> bool {
        let handle = self
            .active
            .lock()
            .ok()
            .and_then(|mut map| map.remove(agent_id));
        if let Some(h) = handle {
            h.cancel();
            self.emit_auth(AgentAuthEvent {
                agent_id: agent_id.to_owned(),
                method_id: String::new(),
                stage: AgentAuthStage::Cancelled,
                message: "已取消登录流程".to_owned(),
                auth_url: None,
                device_code: None,
                verification_uri: None,
            });
            true
        } else {
            false
        }
    }

    pub fn cancel_all(&self) {
        let handles: Vec<Arc<ActiveAuthHandle>> = self
            .active
            .lock()
            .ok()
            .map(|mut m| m.drain().map(|(_, v)| v).collect())
            .unwrap_or_default();
        for h in handles {
            h.cancel();
        }
    }

    /// Start a structured zero-leave authentication flow for `agent_id`.
    #[allow(clippy::too_many_arguments)]
    pub async fn start_auth(
        self: &Arc<Self>,
        agent_id: String,
        method_id: String,
        api_key: Option<String>,
        base_url: Option<String>,
        gateway: Arc<GatewayRuntime>,
        agents: Arc<AgentRegistry>,
    ) -> Result<AgentAuthEvent, RpcError> {
        // Cancel any previous in-flight flow for this agent.
        let _ = self.cancel(&agent_id);

        // 1. Inline API Key method -> encrypted Legato Vault + live probe + zero-pollution binding!
        let lower_m = method_id.to_ascii_lowercase();
        if lower_m == "api_key"
            || lower_m == "apikey"
            || lower_m == "gemini-api-key"
            || lower_m.contains("api_key")
        {
            return self
                .complete_api_key_binding(agent_id, method_id, api_key, base_url, gateway, agents)
                .await;
        }

        let Some(binary_path) = agents.binary_path_for(&agent_id) else {
            return Err(RpcError::new(
                ErrorCode::AgentUnavailable,
                format!("agent '{agent_id}' CLI is not installed yet"),
            ));
        };

        let cancelled = Arc::new(AtomicBool::new(false));
        let child_pid = Arc::new(Mutex::new(None));
        let handle = Arc::new(ActiveAuthHandle {
            cancelled: Arc::clone(&cancelled),
            child_pid: Arc::clone(&child_pid),
        });
        if let Ok(mut map) = self.active.lock() {
            map.insert(agent_id.clone(), Arc::clone(&handle));
        }

        let starting = AgentAuthEvent {
            agent_id: agent_id.clone(),
            method_id: method_id.clone(),
            stage: AgentAuthStage::Starting,
            message: format!("正在启动 {agent_id} 登录流程…"),
            auth_url: None,
            device_code: None,
            verification_uri: None,
        };
        self.emit_auth(starting.clone());

        let mgr = Arc::clone(self);
        tokio::task::spawn_blocking(move || {
            match agent_id.as_str() {
                "codex" => run_codex_app_server_login(
                    &mgr,
                    &binary_path,
                    &agent_id,
                    &method_id,
                    &cancelled,
                    &child_pid,
                    &agents,
                ),
                "claude" => run_claude_pty_login(
                    &mgr,
                    &binary_path,
                    &agent_id,
                    &method_id,
                    &cancelled,
                    &child_pid,
                    &agents,
                ),
                "agy" | "opencode" | "kimi" | "dsh" => run_acp_authenticate(
                    &mgr,
                    &binary_path,
                    &agent_id,
                    &method_id,
                    &cancelled,
                    &child_pid,
                    &agents,
                ),
                _ => {
                    mgr.emit_auth(AgentAuthEvent {
                        agent_id: agent_id.clone(),
                        method_id: method_id.clone(),
                        stage: AgentAuthStage::Failed,
                        message: "请使用下方「内嵌终端」完成登录".to_owned(),
                        auth_url: None,
                        device_code: None,
                        verification_uri: None,
                    });
                }
            }
            if let Ok(mut map) = mgr.active.lock() {
                map.remove(&agent_id);
            }
        });

        Ok(starting)
    }

    async fn complete_api_key_binding(
        &self,
        agent_id: String,
        method_id: String,
        api_key: Option<String>,
        base_url: Option<String>,
        gateway: Arc<GatewayRuntime>,
        agents: Arc<AgentRegistry>,
    ) -> Result<AgentAuthEvent, RpcError> {
        let key = api_key
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| RpcError::new(ErrorCode::InvalidParams, "API Key cannot be empty"))?;

        let (protocol, default_url, provider_name, fallback_models) = match agent_id.as_str() {
            "claude" => (
                WireProtocol::Anthropic,
                "https://api.anthropic.com",
                "Claude API Key",
                vec![
                    "claude-sonnet-4-6".to_owned(),
                    "claude-opus-4-6".to_owned(),
                    "claude-haiku-4-5".to_owned(),
                ],
            ),
            "codex" => (
                WireProtocol::OpenAiResponses,
                "https://api.openai.com/v1",
                "OpenAI API Key",
                vec![
                    "gpt-5.4".to_owned(),
                    "gpt-5.3-codex".to_owned(),
                    "o4-mini".to_owned(),
                ],
            ),
            "agy" => (
                WireProtocol::Gemini,
                "https://generativelanguage.googleapis.com",
                "Gemini API Key",
                vec!["gemini-2.5-pro".to_owned(), "gemini-2.5-flash".to_owned()],
            ),
            "dsh" => (
                WireProtocol::OpenAiChat,
                "https://api.deepseek.com/v1",
                "DeepSeek API Key",
                vec!["deepseek-reasoner".to_owned(), "deepseek-chat".to_owned()],
            ),
            "kimi" => (
                WireProtocol::OpenAiChat,
                "https://api.moonshot.cn/v1",
                "Moonshot Kimi API Key",
                vec!["kimi-k2-0711-preview".to_owned()],
            ),
            _ => (
                WireProtocol::OpenAiChat,
                "https://api.openai.com/v1",
                "Custom API Key",
                Vec::new(),
            ),
        };

        let resolved_url = base_url
            .map(|s| s.trim().trim_end_matches('/').to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| default_url.to_owned());

        let probe = gateway
            .probe_provider_models(protocol, &resolved_url, Some(&key), &HashMap::new())
            .await;

        let models = if probe.models.is_empty() {
            fallback_models
        } else {
            probe.models.clone()
        };
        let default_model = models.first().cloned();
        let provider_id = format!("direct-{agent_id}");
        let record = ProviderRecord {
            id: provider_id.clone(),
            name: provider_name.to_owned(),
            preset_id: None,
            protocol,
            base_url: resolved_url,
            enabled: true,
            models,
            default_model: default_model.clone(),
            extra_headers: HashMap::new(),
            created_at: 0,
            updated_at: 0,
        };
        gateway
            .vault
            .upsert_provider(record, Some(key))
            .map_err(|e| RpcError::new(ErrorCode::InvalidParams, e.to_string()))?;
        gateway
            .vault
            .set_agent_binding(
                &agent_id,
                AgentGatewayBinding::LegatoGateway {
                    target_id: provider_id,
                    default_model,
                },
            )
            .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))?;

        if let Some(updated) = agents.info_for(&agent_id) {
            self.emit(PushEvent::AgentStatusChanged(updated));
        }
        let msg = if probe.ok {
            format!(
                "已安全加密存入 Legato Vault 并隔离绑定（发现 {} 个模型，延迟 {}ms）",
                probe.models.len(),
                probe.latency_ms
            )
        } else {
            "已安全加密存入 Legato Vault 并隔离绑定（未自动拉取到模型列表，可稍后在供应商页测试）"
                .to_owned()
        };
        let done = AgentAuthEvent {
            agent_id,
            method_id,
            stage: AgentAuthStage::Succeeded,
            message: msg,
            auth_url: None,
            device_code: None,
            verification_uri: None,
        };
        self.emit_auth(done.clone());
        Ok(done)
    }
}

fn finish_auth_and_refresh(
    mgr: &AuthFlowManager,
    agents: &AgentRegistry,
    agent_id: &str,
    method_id: &str,
    success_msg: &str,
) {
    let refreshed = agents.refresh();
    for info in refreshed {
        mgr.emit(PushEvent::AgentStatusChanged(info));
    }
    mgr.emit_auth(AgentAuthEvent {
        agent_id: agent_id.to_owned(),
        method_id: method_id.to_owned(),
        stage: AgentAuthStage::Succeeded,
        message: success_msg.to_owned(),
        auth_url: None,
        device_code: None,
        verification_uri: None,
    });
}

fn run_codex_app_server_login(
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

fn run_acp_authenticate(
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
            let _ = std::fs::remove_dir_all(&cwd);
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
        let _ = std::fs::remove_dir_all(&cwd);
        return;
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = std::fs::remove_dir_all(&cwd);
        return;
    };

    // Scan stderr concurrently for OAuth URLs emitted by ACP CLIs.
    if let Some(stderr) = child.stderr.take() {
        let events_tx = mgr.events_tx.clone();
        let event_seq = Arc::clone(&mgr.event_seq);
        let aid = agent_id.to_owned();
        let mid = method_id.to_owned();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let clean = strip_ansi(&line);
                if let Some(url) = extract_https_url(&clean) {
                    let seq = event_seq.fetch_add(1, Ordering::Relaxed) + 1;
                    let _ = events_tx.send((
                        seq,
                        PushEvent::AgentAuthUpdated(AgentAuthEvent {
                            agent_id: aid.clone(),
                            method_id: mid.clone(),
                            stage: AgentAuthStage::AwaitingBrowser,
                            message: "请在浏览器中完成授权，授权完成后将自动同步状态".to_owned(),
                            auth_url: Some(url),
                            device_code: None,
                            verification_uri: None,
                        }),
                    ));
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
            let _ = std::fs::remove_dir_all(&cwd);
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
    let _ = std::fs::remove_dir_all(&cwd);
}

fn run_claude_pty_login(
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
    let bin = binary_path.display().to_string();
    let cmd_str = format!("'{}' auth login {flag}", bin.replace('\'', "'\\''"));

    let mut child = match Command::new("/usr/bin/python3")
        .args(["-u", "-c", PTY_BRIDGE_PY, &cmd_str, "100", "30"])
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
                message: format!("无法启动 Claude 登录进程: {err}"),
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

    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        return;
    };
    let mut accumulated = String::new();
    let mut url_emitted = false;
    let mut exit_code = -1i32;

    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        if cancelled.load(Ordering::SeqCst) {
            break;
        }
        let Ok(val) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        if let Some(b64) = val["o"].as_str()
            && let Ok(bytes) = B64.decode(b64)
        {
            let text = strip_ansi(&String::from_utf8_lossy(&bytes));
            accumulated.push_str(&text);
            if !url_emitted && let Some(url) = extract_https_url(&accumulated) {
                url_emitted = true;
                mgr.emit_auth(AgentAuthEvent {
                    agent_id: agent_id.to_owned(),
                    method_id: method_id.to_owned(),
                    stage: AgentAuthStage::AwaitingBrowser,
                    message: "请在浏览器中完成 Claude 登录授权，授权完成后将自动生效".to_owned(),
                    auth_url: Some(url),
                    device_code: None,
                    verification_uri: None,
                });
            }
        }
        if let Some(code) = val["e"].as_i64() {
            exit_code = i32::try_from(code).unwrap_or(-1);
            break;
        }
    }

    let _ = child.kill();
    let _ = child.wait();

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

// ---------------------------------------------------------------------------
// Embedded Zero-`unsafe` Mini-PTY Manager (`SetupPtyManager`)
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct PtySession {
    stdin: Mutex<ChildStdin>,
    child_pid: u32,
}

impl PtySession {
    fn send_json(&self, val: &Value) -> bool {
        let Ok(mut stdin) = self.stdin.lock() else {
            return false;
        };
        let Ok(encoded) = serde_json::to_string(val) else {
            return false;
        };
        stdin.write_all(encoded.as_bytes()).is_ok()
            && stdin.write_all(b"\n").is_ok()
            && stdin.flush().is_ok()
    }

    fn terminate(&self) {
        let _ = self.send_json(&json!({"k": 1}));
        let _ = Command::new("/bin/kill")
            .args(["-TERM", &self.child_pid.to_string()])
            .status();
    }
}

/// Manages interactive mini-PTY sessions rendered inside NSH's native `<Terminal />`
/// so users can install CLIs or run interactive TUI logins without leaving Legato.
#[derive(Debug)]
pub struct SetupPtyManager {
    sessions: Arc<Mutex<HashMap<String, Arc<PtySession>>>>,
    events_tx: broadcast::Sender<(u64, PushEvent)>,
    event_seq: Arc<AtomicU64>,
}

impl SetupPtyManager {
    #[must_use]
    pub fn new(events_tx: broadcast::Sender<(u64, PushEvent)>, event_seq: Arc<AtomicU64>) -> Self {
        Self {
            sessions: Arc::new(Mutex::new(HashMap::new())),
            events_tx,
            event_seq,
        }
    }

    pub fn start(
        &self,
        agent_id: String,
        command: String,
        cols: u16,
        rows: u16,
        agents: Arc<AgentRegistry>,
    ) -> Result<SetupPtyStartResult, RpcError> {
        let session_id = format!("pty_{}", Uuid::new_v4().simple());
        let cols_s = cols.clamp(20, 400).to_string();
        let rows_s = rows.clamp(6, 120).to_string();
        let cwd = home_dir().unwrap_or_else(|| PathBuf::from("."));

        let mut child: Child = Command::new("/usr/bin/python3")
            .args(["-u", "-c", PTY_BRIDGE_PY, &command, &cols_s, &rows_s])
            .current_dir(&cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| {
                RpcError::new(ErrorCode::InternalError, format!("spawn PTY failed: {e}"))
            })?;

        let pid = child.id();
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| RpcError::new(ErrorCode::InternalError, "PTY stdin missing"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| RpcError::new(ErrorCode::InternalError, "PTY stdout missing"))?;

        let session = Arc::new(PtySession {
            stdin: Mutex::new(stdin),
            child_pid: pid,
        });
        if let Ok(mut map) = self.sessions.lock() {
            map.insert(session_id.clone(), session);
        }

        let sessions = Arc::clone(&self.sessions);
        let events_tx = self.events_tx.clone();
        let event_seq = Arc::clone(&self.event_seq);
        let sid = session_id.clone();
        let aid = agent_id.clone();

        std::thread::spawn(move || {
            let mut exit_code: Option<i32> = None;
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let Ok(val) = serde_json::from_str::<Value>(line.trim()) else {
                    continue;
                };
                if let Some(b64) = val["o"].as_str()
                    && let Ok(bytes) = B64.decode(b64)
                {
                    let chunk = String::from_utf8_lossy(&bytes).into_owned();
                    let seq = event_seq.fetch_add(1, Ordering::Relaxed) + 1;
                    let _ = events_tx.send((
                        seq,
                        PushEvent::SetupPtyOutput(SetupPtyOutputEvent {
                            session_id: sid.clone(),
                            agent_id: aid.clone(),
                            chunk,
                            exited: false,
                            exit_code: None,
                        }),
                    ));
                }
                if let Some(code) = val["e"].as_i64() {
                    exit_code = Some(i32::try_from(code).unwrap_or(-1));
                    break;
                }
            }

            let _ = child.wait();
            if let Ok(mut map) = sessions.lock() {
                map.remove(&sid);
            }

            let seq = event_seq.fetch_add(1, Ordering::Relaxed) + 1;
            let _ = events_tx.send((
                seq,
                PushEvent::SetupPtyOutput(SetupPtyOutputEvent {
                    session_id: sid,
                    agent_id: aid.clone(),
                    chunk: String::new(),
                    exited: true,
                    exit_code,
                }),
            ));

            // Automatically re-probe agents on PTY completion so the UI flips to Ready immediately!
            std::thread::sleep(Duration::from_millis(120));
            for info in agents.refresh() {
                let seq2 = event_seq.fetch_add(1, Ordering::Relaxed) + 1;
                let _ = events_tx.send((seq2, PushEvent::AgentStatusChanged(info)));
            }
        });

        Ok(SetupPtyStartResult {
            session_id,
            agent_id,
            command,
        })
    }

    pub fn write(&self, session_id: &str, data: &str) -> Result<bool, RpcError> {
        let session = self
            .sessions
            .lock()
            .ok()
            .and_then(|m| m.get(session_id).cloned())
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::NotFound,
                    format!("PTY session '{session_id}' not active"),
                )
            })?;
        Ok(session.send_json(&json!({"w": B64.encode(data.as_bytes())})))
    }

    pub fn resize(&self, session_id: &str, cols: u16, rows: u16) -> Result<bool, RpcError> {
        let session = self
            .sessions
            .lock()
            .ok()
            .and_then(|m| m.get(session_id).cloned())
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::NotFound,
                    format!("PTY session '{session_id}' not active"),
                )
            })?;
        Ok(session.send_json(&json!({"r": [cols.clamp(20, 400), rows.clamp(6, 120)]})))
    }

    pub fn close(&self, session_id: &str) -> bool {
        let removed = self
            .sessions
            .lock()
            .ok()
            .and_then(|mut m| m.remove(session_id));
        if let Some(session) = removed {
            session.terminate();
            true
        } else {
            false
        }
    }

    pub fn shutdown_all(&self) {
        let all: Vec<Arc<PtySession>> = self
            .sessions
            .lock()
            .ok()
            .map(|mut m| m.drain().map(|(_, v)| v).collect())
            .unwrap_or_default();
        for s in all {
            s.terminate();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_ansi_preserves_oauth_urls() {
        let raw = "\x1b[36mOpen this link:\x1b[0m \x1b[4mhttps://claude.ai/oauth/authorize?code=abc123\x1b[0m\r\n";
        let clean = strip_ansi(raw);
        assert_eq!(
            extract_https_url(&clean),
            Some("https://claude.ai/oauth/authorize?code=abc123".to_owned())
        );
    }
}
