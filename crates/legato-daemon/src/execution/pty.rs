use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use legato_protocol::{ErrorCode, PushEvent, RpcError, SetupPtyOutputEvent, SetupPtyStartResult};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::execution::AgentRegistry;
use crate::infra::EventPublisher;
use crate::infra::sandbox::home_dir;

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

/// Minimal zero-`unsafe` Python 3 PTY bridge (stdlib only: `pty`, `termios`, `fcntl`, `select`).
/// Emits JSONL frames on stdout:
///   `{"o": "<base64-bytes>"}` for raw PTY output
///   `{"e": <exit_code>}` on process exit
/// Reads JSONL frames on stdin:
///   `{"w": "<base64-bytes>"}` to write keystrokes into the PTY
///   `{"r": [cols, rows]}` to resize (`TIOCSWINSZ` + `SIGWINCH`)
///   `{"k": 1}` to terminate the process group cleanly
pub(crate) const PTY_BRIDGE_PY: &str = r#"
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
    if cmd:
        os.execvpe(shell, [shell, "-lc", cmd], env)
    else:
        os.execvpe(shell, [shell, "-l"], env)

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

/// Manages interactive mini-PTY sessions rendered inside NSH's native `<Terminal />`
/// so users can install CLIs or run interactive TUI logins without leaving Legato.
#[derive(Debug)]
pub struct SetupPtyManager {
    sessions: Arc<Mutex<HashMap<String, Arc<PtySession>>>>,
    publisher: EventPublisher,
}

impl SetupPtyManager {
    #[must_use]
    pub fn new(publisher: EventPublisher) -> Self {
        Self {
            sessions: Arc::new(Mutex::new(HashMap::new())),
            publisher,
        }
    }

    pub fn start(
        &self,
        agent_id: String,
        command: String,
        cwd: Option<String>,
        cols: u16,
        rows: u16,
        agents: Arc<AgentRegistry>,
    ) -> Result<SetupPtyStartResult, RpcError> {
        let session_id = format!("pty_{}", Uuid::new_v4().simple());
        let cols_s = cols.clamp(20, 400).to_string();
        let rows_s = rows.clamp(6, 120).to_string();
        let cwd = cwd
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
            .or_else(home_dir)
            .unwrap_or_else(|| PathBuf::from("."));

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
        let publisher = self.publisher.clone();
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
                    publisher.emit(PushEvent::SetupPtyOutput(SetupPtyOutputEvent {
                        session_id: sid.clone(),
                        agent_id: aid.clone(),
                        chunk,
                        exited: false,
                        exit_code: None,
                    }));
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

            publisher.emit(PushEvent::SetupPtyOutput(SetupPtyOutputEvent {
                session_id: sid,
                agent_id: aid.clone(),
                chunk: String::new(),
                exited: true,
                exit_code,
            }));

            // Automatically re-probe agents on setup PTY completion so the UI flips to Ready immediately.
            // Skip re-probing for ordinary workspace interactive shell sessions.
            if aid != "shell" {
                std::thread::sleep(Duration::from_millis(120));
                for info in agents.refresh() {
                    publisher.emit(PushEvent::AgentStatusChanged(info));
                }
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
    use crate::execution::extract_https_url;

    #[test]
    fn strip_ansi_preserves_oauth_urls() {
        let raw = "\x1b[36mOpen this link:\x1b[0m \x1b[4mhttps://claude.ai/oauth/authorize?code=abc123\x1b[0m\r\n";
        let clean = strip_ansi(raw);
        assert_eq!(
            extract_https_url(&clean),
            Some("https://claude.ai/oauth/authorize?code=abc123".to_owned())
        );
    }

    #[test]
    fn interactive_shell_pty_respects_workspace_cwd() -> Result<(), Box<dyn std::error::Error>> {
        let dir = std::env::temp_dir().join(format!("legato_pty_cwd_{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir)?;
        let canonical = std::fs::canonicalize(&dir)?;

        let store = legato_db::Store::open_in_memory()?;
        let (tx, mut rx) = tokio::sync::broadcast::channel(64);
        let publisher = EventPublisher::new(store, tx);
        let mgr = SetupPtyManager::new(publisher);
        let agents = Arc::new(AgentRegistry::discover(
            true,
            false,
            Duration::ZERO,
            None,
            None,
        ));
        let res = mgr.start(
            "shell".to_owned(),
            "pwd".to_owned(),
            Some(canonical.to_string_lossy().into_owned()),
            80,
            24,
            agents,
        )?;
        assert_eq!(res.agent_id, "shell");

        let mut collected = String::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            match rx.try_recv() {
                Ok((_, PushEvent::SetupPtyOutput(ev))) if ev.session_id == res.session_id => {
                    collected.push_str(&ev.chunk);
                    if ev.exited {
                        break;
                    }
                }
                Ok(_) => {}
                Err(_) => std::thread::sleep(Duration::from_millis(25)),
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
        let clean = strip_ansi(&collected);
        assert!(
            clean.contains(&canonical.to_string_lossy().into_owned()),
            "expected PTY output to contain cwd {}, got: {clean:?}",
            canonical.display()
        );
        Ok(())
    }
}
