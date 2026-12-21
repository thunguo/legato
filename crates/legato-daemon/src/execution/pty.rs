use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use legato_protocol::{ErrorCode, PushEvent, RpcError, SetupPtyOutputEvent, SetupPtyStartResult};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use uuid::Uuid;

use crate::execution::AgentRegistry;
use crate::infra::EventPublisher;
use crate::infra::sandbox::home_dir;

/// Maximum circular replay buffer retained per active PTY session (128 KiB).
pub const PTY_RING_BUFFER_MAX: usize = 128 * 1024;

struct PtySession {
    master: Mutex<Box<dyn MasterPty + Send>>,
    writer: Mutex<Box<dyn Write + Send>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    ring: Arc<Mutex<VecDeque<u8>>>,
}

impl std::fmt::Debug for PtySession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let buffered = self.ring.lock().map(|r| r.len()).unwrap_or(0);
        f.debug_struct("PtySession")
            .field("buffered_bytes", &buffered)
            .finish()
    }
}

impl PtySession {
    fn write_bytes(&self, data: &[u8]) -> bool {
        let Ok(mut writer) = self.writer.lock() else {
            return false;
        };
        writer.write_all(data).is_ok() && writer.flush().is_ok()
    }

    fn resize(&self, cols: u16, rows: u16) -> bool {
        let Ok(master) = self.master.lock() else {
            return false;
        };
        master
            .resize(PtySize {
                rows: rows.clamp(6, 120),
                cols: cols.clamp(20, 400),
                pixel_width: 0,
                pixel_height: 0,
            })
            .is_ok()
    }

    fn terminate(&self) {
        if let Ok(mut killer) = self.killer.lock() {
            let _ = killer.kill();
        }
    }

    fn snapshot_replay(&self) -> String {
        let Ok(ring) = self.ring.lock() else {
            return String::new();
        };
        let mut bytes: Vec<u8> = ring.iter().copied().collect();
        // If ring buffer wrapped mid-rune, drop up to 3 leading UTF-8 continuation bytes (`10xxxxxx`).
        let mut skip = 0usize;
        while skip < bytes.len() && skip < 3 && (bytes[skip] & 0b1100_0000) == 0b1000_0000 {
            skip += 1;
        }
        if skip > 0 {
            bytes.drain(..skip);
        }
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

/// Append raw bytes to a bounded circular replay buffer (evicting oldest bytes past `max_bytes`).
pub(crate) fn push_ring_bytes(ring: &mut VecDeque<u8>, bytes: &[u8], max_bytes: usize) {
    if bytes.len() >= max_bytes {
        ring.clear();
        ring.extend(&bytes[bytes.len() - max_bytes..]);
        return;
    }
    let overflow = ring.len().saturating_add(bytes.len()).saturating_sub(max_bytes);
    if overflow > 0 {
        ring.drain(..overflow);
    }
    ring.extend(bytes);
}

/// Decode a raw PTY byte chunk without splitting multi-byte UTF-8 runes (e.g. CJK / emoji)
/// across arbitrary OS `read()` boundaries. Incomplete trailing sequence bytes are carried in
/// `pending` until the next chunk arrives.
pub(crate) fn decode_utf8_stream_chunk(pending: &mut Vec<u8>, incoming: &[u8]) -> String {
    pending.extend_from_slice(incoming);
    let mut out = String::new();
    let mut cursor = 0usize;

    while cursor < pending.len() {
        match std::str::from_utf8(&pending[cursor..]) {
            Ok(valid) => {
                out.push_str(valid);
                cursor = pending.len();
                break;
            }
            Err(err) => {
                let valid_len = err.valid_up_to();
                if valid_len > 0
                    && let Ok(valid) = std::str::from_utf8(&pending[cursor..cursor + valid_len])
                {
                    out.push_str(valid);
                }
                cursor += valid_len;
                match err.error_len() {
                    Some(invalid_len) => {
                        out.push('\u{FFFD}');
                        cursor += invalid_len;
                    }
                    None => {
                        // Incomplete multi-byte sequence at end of chunk: carry over to next read!
                        break;
                    }
                }
            }
        }
    }

    if cursor > 0 {
        pending.drain(..cursor);
    }
    out
}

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

fn resolve_interactive_shell() -> String {
    if let Ok(shell) = std::env::var("SHELL")
        && !shell.trim().is_empty()
        && PathBuf::from(&shell).is_file()
    {
        return shell;
    }
    if PathBuf::from("/bin/zsh").is_file() {
        return "/bin/zsh".to_owned();
    }
    "/bin/sh".to_owned()
}

/// Pure-Rust `portable-pty` manager for interactive terminal & CLI setup sessions rendered inside
/// NSH's native `<Terminal />` (zero Python bridge dependency, 128 KiB circular replay buffer,
/// UTF-8 chunk-boundary safe streaming, native `TIOCSWINSZ` resize).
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
        let clamped_cols = cols.clamp(20, 400);
        let clamped_rows = rows.clamp(6, 120);
        let cwd = cwd
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
            .or_else(home_dir)
            .unwrap_or_else(|| PathBuf::from("."));

        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows: clamped_rows,
                cols: clamped_cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| {
                RpcError::new(ErrorCode::InternalError, format!("open native PTY failed: {e}"))
            })?;

        let shell = resolve_interactive_shell();
        let mut cmd = CommandBuilder::new(&shell);
        if command.trim().is_empty() {
            cmd.arg("-l");
        } else {
            cmd.args(["-lc", &command]);
        }
        cmd.cwd(&cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");

        let mut child = pair.slave.spawn_command(cmd).map_err(|e| {
            RpcError::new(
                ErrorCode::InternalError,
                format!("spawn PTY shell failed: {e}"),
            )
        })?;
        // Drop slave end immediately in parent so master reader receives EOF once child exits.
        drop(pair.slave);

        let killer = child.clone_killer();
        let mut reader = pair.master.try_clone_reader().map_err(|e| {
            RpcError::new(ErrorCode::InternalError, format!("PTY reader clone failed: {e}"))
        })?;
        let writer = pair.master.take_writer().map_err(|e| {
            RpcError::new(ErrorCode::InternalError, format!("PTY writer open failed: {e}"))
        })?;

        let ring = Arc::new(Mutex::new(VecDeque::with_capacity(8192)));
        let session = Arc::new(PtySession {
            master: Mutex::new(pair.master),
            writer: Mutex::new(writer),
            killer: Mutex::new(killer),
            ring: Arc::clone(&ring),
        });
        if let Ok(mut map) = self.sessions.lock() {
            map.insert(session_id.clone(), session);
        }

        let sessions = Arc::clone(&self.sessions);
        let publisher = self.publisher.clone();
        let sid = session_id.clone();
        let aid = agent_id.clone();

        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            let mut utf8_pending = Vec::new();
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        let raw = &buf[..n];
                        if let Ok(mut r) = ring.lock() {
                            push_ring_bytes(&mut r, raw, PTY_RING_BUFFER_MAX);
                        }
                        let chunk = decode_utf8_stream_chunk(&mut utf8_pending, raw);
                        if !chunk.is_empty() {
                            publisher.emit(PushEvent::SetupPtyOutput(SetupPtyOutputEvent {
                                session_id: sid.clone(),
                                agent_id: aid.clone(),
                                chunk,
                                exited: false,
                                exit_code: None,
                            }));
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }

            if !utf8_pending.is_empty() {
                let tail = String::from_utf8_lossy(&utf8_pending).into_owned();
                publisher.emit(PushEvent::SetupPtyOutput(SetupPtyOutputEvent {
                    session_id: sid.clone(),
                    agent_id: aid.clone(),
                    chunk: tail,
                    exited: false,
                    exit_code: None,
                }));
            }

            let exit_code = child
                .wait()
                .ok()
                .map(|status| i32::try_from(status.exit_code()).unwrap_or(-1));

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
        Ok(session.write_bytes(data.as_bytes()))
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
        Ok(session.resize(cols, rows))
    }

    /// Snapshot the active session's 128 KiB circular replay buffer (useful for instant re-attach).
    #[must_use]
    pub fn replay_snapshot(&self, session_id: &str) -> Option<String> {
        let session = self
            .sessions
            .lock()
            .ok()
            .and_then(|m| m.get(session_id).cloned())?;
        Some(session.snapshot_replay())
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
    use crate::infra::sandbox::safe_remove_temp_dir;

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
    fn utf8_stream_decoder_preserves_split_cjk_and_ring_caps_at_128kib() {
        let mut pending = Vec::new();
        let bytes = "你好Legato🚀".as_bytes();
        // Split right in the middle of the first 3-byte Chinese character!
        let part1 = decode_utf8_stream_chunk(&mut pending, &bytes[..2]);
        assert!(part1.is_empty());
        assert_eq!(pending.len(), 2);
        let part2 = decode_utf8_stream_chunk(&mut pending, &bytes[2..]);
        assert_eq!(part2, "你好Legato🚀");
        assert!(pending.is_empty());

        // Circular ring buffer caps strictly at PTY_RING_BUFFER_MAX.
        let mut ring = VecDeque::new();
        let big = vec![b'A'; PTY_RING_BUFFER_MAX + 1024];
        push_ring_bytes(&mut ring, &big, PTY_RING_BUFFER_MAX);
        assert_eq!(ring.len(), PTY_RING_BUFFER_MAX);
        push_ring_bytes(&mut ring, b"TAIL", PTY_RING_BUFFER_MAX);
        assert_eq!(ring.len(), PTY_RING_BUFFER_MAX);
        let tail: Vec<u8> = ring.iter().rev().take(4).copied().collect();
        assert_eq!(tail, vec![b'L', b'I', b'A', b'T']);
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
        let _ = safe_remove_temp_dir(&dir);
        let clean = strip_ansi(&collected);
        assert!(
            clean.contains(&canonical.to_string_lossy().into_owned()),
            "expected PTY output to contain cwd {}, got: {clean:?}",
            canonical.display()
        );
        Ok(())
    }

    #[test]
    fn interactive_pty_supports_write_resize_and_replay_snapshot()
    -> Result<(), Box<dyn std::error::Error>> {
        let store = legato_db::Store::open_in_memory()?;
        let (tx, mut rx) = tokio::sync::broadcast::channel(128);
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
            "cat".to_owned(),
            None,
            80,
            24,
            agents,
        )?;

        assert!(mgr.resize(&res.session_id, 120, 40)?);
        assert!(mgr.write(&res.session_id, "HELLO_PORTABLE_PTY\n")?);

        let mut collected = String::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(4);
        while std::time::Instant::now() < deadline {
            match rx.try_recv() {
                Ok((_, PushEvent::SetupPtyOutput(ev))) if ev.session_id == res.session_id => {
                    collected.push_str(&ev.chunk);
                    if collected.contains("HELLO_PORTABLE_PTY") {
                        break;
                    }
                }
                Ok(_) => {}
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }

        assert!(
            collected.contains("HELLO_PORTABLE_PTY"),
            "expected echoed text from portable-pty, got {collected:?}"
        );
        let snap = mgr.replay_snapshot(&res.session_id).unwrap_or_default();
        assert!(
            snap.contains("HELLO_PORTABLE_PTY"),
            "expected 128KiB replay ring to retain output"
        );
        assert!(mgr.close(&res.session_id));
        Ok(())
    }
}
