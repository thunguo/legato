mod acp;
mod claude;
mod codex;
mod pi;

pub use acp::{parse_acp_session_modes, probe_custom_acp_live};
#[cfg(test)]
pub use acp::parse_acp_session_models;
#[cfg(test)]
pub use claude::parse_claude_initialize_models;
#[cfg(test)]
pub use codex::{apply_codex_config_defaults, parse_codex_model_pages};

pub(super) const VALID_EFFORTS: &[&str] = &[
    "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
];

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::Instant;

use legato_protocol::{AgentAvailability, AuthMethodInfo, AuthMethodKind, ModelInfo};
use serde_json::Value;
use uuid::Uuid;

pub(super) struct ScratchDir(PathBuf);

impl ScratchDir {
    pub(super) fn new(prefix: &str) -> Option<Self> {
        let dir = std::env::temp_dir().join(format!("legato_{prefix}_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).ok()?;
        let canon = dir.canonicalize().unwrap_or(dir);
        Some(Self(canon))
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = crate::infra::sandbox::safe_remove_temp_dir(&self.0);
    }
}

/// Result of a live protocol handshake + model catalog read against an installed CLI.
#[derive(Debug, Clone)]
pub struct LiveProbeOutcome {
    pub availability: AgentAvailability,
    pub version: Option<String>,
    pub auth_source: Option<String>,
    pub models: Vec<ModelInfo>,
    pub auth_methods: Vec<AuthMethodInfo>,
    pub diagnostics: Option<String>,
    pub acp_modes: Vec<crate::infra::harness_permissions::DiscoveredAcpMode>,
    pub acp_current_mode_id: Option<String>,
}

/// Default structured authentication methods offered in-app for each known CLI.
#[must_use]
pub fn default_auth_methods_for_agent(agent_id: &str) -> Vec<AuthMethodInfo> {
    match agent_id {
        "claude" => vec![
            AuthMethodInfo {
                id: "claudeai".to_owned(),
                name: "Claude.ai (Browser OAuth)".to_owned(),
                description: Some("Sign in with Claude Pro / Max subscription".to_owned()),
                kind: AuthMethodKind::OauthBrowser,
            },
            AuthMethodInfo {
                id: "console".to_owned(),
                name: "Anthropic Console".to_owned(),
                description: Some("Sign in with Anthropic Console API billing".to_owned()),
                kind: AuthMethodKind::OauthBrowser,
            },
            AuthMethodInfo {
                id: "api_key".to_owned(),
                name: "Anthropic API Key".to_owned(),
                description: Some(
                    "Store encrypted in Legato Vault (zero global pollution)".to_owned(),
                ),
                kind: AuthMethodKind::ApiKey,
            },
        ],
        "codex" => vec![
            AuthMethodInfo {
                id: "chatgpt".to_owned(),
                name: "ChatGPT (Browser OAuth)".to_owned(),
                description: Some("Official Codex app-server OAuth flow".to_owned()),
                kind: AuthMethodKind::OauthBrowser,
            },
            AuthMethodInfo {
                id: "chatgptDeviceCode".to_owned(),
                name: "ChatGPT Device Code".to_owned(),
                description: Some("Sign in with a one-time verification code".to_owned()),
                kind: AuthMethodKind::DeviceCode,
            },
            AuthMethodInfo {
                id: "apiKey".to_owned(),
                name: "OpenAI API Key".to_owned(),
                description: Some(
                    "Store encrypted in Legato Vault (zero global pollution)".to_owned(),
                ),
                kind: AuthMethodKind::ApiKey,
            },
        ],
        "agy" => vec![
            AuthMethodInfo {
                id: "oauth-personal".to_owned(),
                name: "Continue with Google".to_owned(),
                description: Some("ACP Google OAuth sign-in".to_owned()),
                kind: AuthMethodKind::OauthBrowser,
            },
            AuthMethodInfo {
                id: "gemini-api-key".to_owned(),
                name: "Gemini API Key".to_owned(),
                description: Some(
                    "Store encrypted in Legato Vault (zero global pollution)".to_owned(),
                ),
                kind: AuthMethodKind::ApiKey,
            },
        ],
        "dsh" => vec![AuthMethodInfo {
            id: "api_key".to_owned(),
            name: "DeepSeek API Key".to_owned(),
            description: Some("Store encrypted in Legato Vault".to_owned()),
            kind: AuthMethodKind::ApiKey,
        }],
        "kimi" => vec![
            AuthMethodInfo {
                id: "interactive_pty".to_owned(),
                name: "In-App Terminal Login".to_owned(),
                description: Some("Run `kimi login` inside embedded terminal".to_owned()),
                kind: AuthMethodKind::InteractivePty,
            },
            AuthMethodInfo {
                id: "api_key".to_owned(),
                name: "Moonshot API Key".to_owned(),
                description: Some("Store encrypted in Legato Vault".to_owned()),
                kind: AuthMethodKind::ApiKey,
            },
        ],
        _ => vec![AuthMethodInfo {
            id: "interactive_pty".to_owned(),
            name: "In-App Terminal Login".to_owned(),
            description: Some("Complete login inside embedded terminal".to_owned()),
            kind: AuthMethodKind::InteractivePty,
        }],
    }
}

/// Probe one installed CLI binary for real auth status, version, and full dynamic model catalog.
#[must_use]
pub fn probe_cli_live(agent_id: &str, binary_path: &Path) -> Option<LiveProbeOutcome> {
    match agent_id {
        "codex" => codex::probe_codex_live(binary_path),
        "claude" => claude::probe_claude_live(binary_path),
        "pi" => pi::probe_pi_live(binary_path),
        "agy" | "opencode" | "kimi" | "dsh" => acp::probe_acp_live(agent_id, binary_path),
        _ => None,
    }
}

pub(super) struct JsonlChild {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<String>,
}

impl JsonlChild {
    pub(super) fn spawn(cmd: &mut Command) -> Option<Self> {
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let stdin = child.stdin.take()?;
        let stdout = child.stdout.take()?;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Some(Self { child, stdin, rx })
    }

    pub(super) fn send(&mut self, msg: &Value) -> bool {
        let Ok(encoded) = serde_json::to_string(msg) else {
            return false;
        };
        if self.stdin.write_all(encoded.as_bytes()).is_err() {
            return false;
        }
        if self.stdin.write_all(b"\n").is_err() {
            return false;
        }
        self.stdin.flush().is_ok()
    }

    pub(super) fn recv_json(&self, deadline: Instant) -> Option<Value> {
        loop {
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            let line = self
                .rx
                .recv_timeout(deadline.saturating_duration_since(now))
                .ok()?;
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
                return Some(val);
            }
        }
    }
}

impl Drop for JsonlChild {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(super) fn str_val(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

pub(super) fn list_val(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

pub(super) fn normalize_efforts(raw: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for item in list_val(raw) {
        let candidate = item
            .as_str()
            .unwrap_or_else(|| str_val(&item["reasoningEffort"]));
        if VALID_EFFORTS.contains(&candidate) && !out.iter().any(|x| x == candidate) {
            out.push(candidate.to_owned());
        }
    }
    out
}

pub(super) fn extract_release_date(raw: &Value) -> Option<String> {
    ["releaseDate", "release_date", "releasedAt", "released_at"]
        .iter()
        .find_map(|key| {
            raw[*key]
                .as_str()
                .filter(|v| !v.is_empty() && v.len() <= 40)
                .map(ToOwned::to_owned)
        })
}

pub(super) fn dedup_models(mut rows: Vec<ModelInfo>) -> Vec<ModelInfo> {
    let mut seen = HashSet::new();
    rows.retain(|m| !m.id.trim().is_empty() && seen.insert(m.id.clone()));
    for m in &mut rows {
        if m.display_name.trim().is_empty() {
            m.display_name = m.id.clone();
        }
    }
    rows
}

#[cfg(test)]
mod tests;
