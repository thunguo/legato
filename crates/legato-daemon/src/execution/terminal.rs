use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;

use chrono::Utc;
use legato_protocol::{ErrorCode, PushEvent, RpcError, TerminalBlock, TerminalOutputEvent};
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::infra::EventPublisher;

const MAX_OUTPUT_CHARS: usize = 32_000;

/// Manages native login-shell command blocks with OSC-133 metadata and live output streaming.
#[derive(Debug)]
pub struct TerminalManager {
    blocks: Mutex<HashMap<String, TerminalBlock>>,
    order: Mutex<Vec<String>>,
    publisher: EventPublisher,
}

impl TerminalManager {
    #[must_use]
    pub fn new(publisher: EventPublisher) -> Self {
        Self {
            blocks: Mutex::new(HashMap::new()),
            order: Mutex::new(Vec::new()),
            publisher,
        }
    }

    fn emit(&self, event: PushEvent) {
        self.publisher.emit(event);
    }

    pub async fn list_blocks(&self, workspace_id: &str) -> Vec<TerminalBlock> {
        let order = self.order.lock().await;
        let map = self.blocks.lock().await;
        order
            .iter()
            .filter_map(|id| map.get(id))
            .filter(|b| b.workspace_id == workspace_id)
            .cloned()
            .collect()
    }

    pub async fn get_block(&self, block_id: &str) -> Result<TerminalBlock, RpcError> {
        self.blocks
            .lock()
            .await
            .get(block_id)
            .cloned()
            .ok_or_else(|| RpcError::new(ErrorCode::NotFound, format!("terminal block {block_id}")))
    }

    /// Execute a command in the user's real `$SHELL`, streaming output chunks live as PushEvents
    /// and finalizing the OSC-133 `TerminalBlock` with exit code and duration.
    pub async fn run_command(
        self: &Arc<Self>,
        store: legato_db::Store,
        workspace_id: String,
        cwd: PathBuf,
        command: String,
    ) -> Result<TerminalBlock, RpcError> {
        if command.trim().is_empty() {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "terminal command must not be empty",
            ));
        }

        let mut cmd_str = command.clone();
        let ws_scope = workspace_id.clone();
        let (effects, cmd_str) = store
            .run_write(move |db| {
                let effects = super::external_effects::CommandEffects::reserve(
                    db,
                    legato_db::EffectScope::Workspace(&ws_scope),
                    &mut cmd_str,
                )?;
                Ok((effects, cmd_str))
            })
            .await?;
        let block_id = format!("term_{}", Uuid::new_v4().simple());
        let initial = TerminalBlock {
            id: block_id.clone(),
            workspace_id: workspace_id.clone(),
            command: command.clone(),
            output: String::new(),
            exit_code: None,
            running: true,
            started_at: Utc::now().timestamp_millis(),
            finished_at: None,
        };

        self.blocks
            .lock()
            .await
            .insert(block_id.clone(), initial.clone());
        self.order.lock().await.push(block_id.clone());
        self.emit(PushEvent::TerminalBlockUpdated(initial.clone()));

        let mgr = Arc::clone(self);
        let ws_id = workspace_id.clone();
        let bid = block_id.clone();

        tokio::spawn(async move {
            let mgr_exec = Arc::clone(&mgr);
            let bid_exec = bid.clone();
            let ws_exec = ws_id.clone();

            let result = tokio::task::spawn_blocking(move || {
                let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_owned());
                let mut child = Command::new(&shell)
                    .args(["-c", &cmd_str])
                    .current_dir(if cwd.is_dir() {
                        cwd.as_path()
                    } else {
                        std::path::Path::new(".")
                    })
                    .env("LEGATO_OSC133", "1")
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()?;

                let stderr_thread = child.stderr.take().map(|stderr| {
                    let mgr_err = Arc::clone(&mgr_exec);
                    let bid_err = bid_exec.clone();
                    let ws_err = ws_exec.clone();
                    std::thread::spawn(move || {
                        let mut acc = String::new();
                        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                            let chunk = format!("{line}\n");
                            acc.push_str(&chunk);
                            mgr_err.emit(PushEvent::TerminalOutput(TerminalOutputEvent {
                                block_id: bid_err.clone(),
                                workspace_id: ws_err.clone(),
                                chunk,
                                done: false,
                            }));
                        }
                        acc
                    })
                });

                let mut stdout_acc = String::new();
                if let Some(stdout) = child.stdout.take() {
                    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                        let chunk = format!("{line}\n");
                        stdout_acc.push_str(&chunk);
                        mgr_exec.emit(PushEvent::TerminalOutput(TerminalOutputEvent {
                            block_id: bid_exec.clone(),
                            workspace_id: ws_exec.clone(),
                            chunk,
                            done: false,
                        }));
                    }
                }

                let stderr_acc = stderr_thread
                    .and_then(|h| h.join().ok())
                    .unwrap_or_default();
                let status = child.wait()?;
                let combined = if stderr_acc.is_empty() {
                    stdout_acc
                } else if stdout_acc.is_empty() {
                    stderr_acc
                } else {
                    format!("{stdout_acc}{stderr_acc}")
                };
                Ok::<_, std::io::Error>((combined, status.code().unwrap_or(-1)))
            })
            .await;

            let success = match &result {
                Ok(Ok((_, code))) => Some(*code == 0),
                Ok(Err(_)) => None,
                Err(_) => Some(false),
            };
            if let Err(err) = store.run_write(move |db| effects.finish(db, success)).await {
                tracing::warn!(%err, "could not finalize terminal operation audit");
            }
            let (output_raw, exit_code) = match result {
                Ok(Ok((out, code))) => (out, code),
                Ok(Err(err)) => (format!("terminal spawn failed: {err}\n"), -1),
                Err(err) => (format!("terminal worker failed: {err}\n"), -1),
            };

            let truncated: String = output_raw.chars().take(MAX_OUTPUT_CHARS).collect();
            mgr.emit(PushEvent::TerminalOutput(TerminalOutputEvent {
                block_id: bid.clone(),
                workspace_id: ws_id,
                chunk: String::new(),
                done: true,
            }));

            let mut guard = mgr.blocks.lock().await;
            if let Some(block) = guard.get_mut(&bid) {
                block.output = truncated;
                block.exit_code = Some(exit_code);
                block.running = false;
                block.finished_at = Some(Utc::now().timestamp_millis());
                let updated = block.clone();
                drop(guard);
                mgr.emit(PushEvent::TerminalBlockUpdated(updated));
            }
        });

        Ok(initial)
    }
}

/// Automatically redact common API keys, Bearer tokens, and secret env assignments
/// before sending terminal command output to an AI Agent for troubleshooting.
#[must_use]
pub fn redact_secrets(input: &str) -> String {
    let mut lines_out = Vec::new();
    for line in input.lines() {
        lines_out.push(redact_line(line));
    }
    lines_out.join("\n")
}

fn redact_line(line: &str) -> String {
    // 1. Redact `KEY=VALUE` assignments for sensitive variable names.
    if let Some((lhs, rhs)) = line.split_once('=') {
        let upper = lhs.trim().to_ascii_uppercase();
        if (upper.contains("API_KEY")
            || upper.contains("SECRET")
            || upper.contains("TOKEN")
            || upper.contains("PASSWORD"))
            && !rhs.trim().is_empty()
        {
            return format!("{lhs}=[REDACTED]");
        }
    }

    // 2. Redact `Bearer <token>` segments.
    let mut result = redact_bearer_tokens(line);

    // 3. Redact known provider key prefixes token-by-token.
    let prefixes = [
        "sk-ant-",
        "sk-proj-",
        "sk-",
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "github_pat_",
        "AKIA",
        "AIza",
        "xoxb-",
        "xoxp-",
    ];
    for prefix in prefixes {
        result = redact_prefixed_tokens(&result, prefix);
    }

    result
}

fn redact_bearer_tokens(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(idx) = rest.find("Bearer ") {
        out.push_str(&rest[..idx]);
        out.push_str("Bearer [REDACTED]");
        let after = &rest[idx + "Bearer ".len()..];
        let token_len = after
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ';'))
            .unwrap_or(after.len());
        rest = &after[token_len..];
    }
    out.push_str(rest);
    out
}

fn redact_prefixed_tokens(line: &str, prefix: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(idx) = rest.find(prefix) {
        let after = &rest[idx..];
        let token_len = after
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')))
            .unwrap_or(after.len());
        if token_len >= prefix.len() + 8 {
            out.push_str(&rest[..idx]);
            out.push_str("[REDACTED]");
            rest = &after[token_len..];
        } else {
            out.push_str(&rest[..idx + prefix.len()]);
            rest = &rest[idx + prefix.len()..];
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_api_keys_bearer_tokens_and_env_secrets_while_preserving_errors() {
        let sample = "\
OPENAI_API_KEY=sk-proj-1234567890abcdef123456
Authorization: Bearer eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.payload.sig
Using token ghp_1234567890abcdefghijklmnop in request
error[E0425]: cannot find value `foo` in `crates/legato-daemon/src/lib.rs:42`";

        let cleaned = redact_secrets(sample);
        assert!(!cleaned.contains("sk-proj-"));
        assert!(!cleaned.contains("eyJhbGci"));
        assert!(!cleaned.contains("ghp_12345"));
        assert!(cleaned.contains("OPENAI_API_KEY=[REDACTED]"));
        assert!(cleaned.contains("Bearer [REDACTED]"));
        assert!(cleaned.contains("error[E0425]: cannot find value `foo`"));
    }
}
