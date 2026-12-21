use std::env;
use std::path::{Path, PathBuf};

use crate::execution::types::CliDialect;

/// Pure, testable zero-pollution scoped environment variables, prefix CLI args, and optional
/// ephemeral scoped config file injected ONLY into Legato-spawned child processes
/// (never mutates global `~/.claude`, `~/.codex`, `~/.kimi-code`, `~/.config/opencode`, `~/.pi`, or `~/.dsh`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScopedGatewayInjection {
    pub env: Vec<(String, String)>,
    pub prefix_args: Vec<String>,
    /// Optional `(env_var_name, relative_file_name, file_content)` materialized into a per-run
    /// ephemeral directory that is automatically deleted when the child process exits.
    pub scoped_config_env: Option<(String, String, String)>,
    /// Optional CLI flag (e.g. `"--patch"` for `dsh`) passed with the materialized scoped config file path.
    pub scoped_file_flag: Option<String>,
}

fn merged_loopback_no_proxy() -> String {
    let existing = env::var("NO_PROXY")
        .or_else(|_| env::var("no_proxy"))
        .unwrap_or_default();
    let mut parts: Vec<String> = existing
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    for host in ["127.0.0.1", "localhost"] {
        if !parts.iter().any(|p| p.eq_ignore_ascii_case(host)) {
            parts.push(host.to_owned());
        }
    }
    parts.join(",")
}

#[must_use]
pub fn build_scoped_gateway_injection(
    dialect: CliDialect,
    agent_id: &str,
    target_base_url: &str,
    gateway_token: &str,
    model_hint: Option<&str>,
) -> ScopedGatewayInjection {
    let mut env = Vec::new();
    let mut prefix_args = Vec::new();
    let mut scoped_config_env = None;
    let mut scoped_file_flag = None;
    let effective_model = model_hint
        .map(str::trim)
        .filter(|m| !m.is_empty() && *m != "default")
        .unwrap_or("default");
    let v1 = format!("{target_base_url}/v1");
    let no_proxy = merged_loopback_no_proxy();
    env.push(("NO_PROXY".to_owned(), no_proxy.clone()));
    env.push(("no_proxy".to_owned(), no_proxy));

    match dialect {
        CliDialect::ClaudeCode => {
            env.push(("ANTHROPIC_BASE_URL".to_owned(), target_base_url.to_owned()));
            env.push(("ANTHROPIC_AUTH_TOKEN".to_owned(), gateway_token.to_owned()));
            env.push(("ANTHROPIC_API_KEY".to_owned(), String::new()));
            env.push((
                "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC".to_owned(),
                "1".to_owned(),
            ));
        }
        CliDialect::Codex => {
            prefix_args.extend([
                "-c".to_owned(),
                "model_provider=\"legato\"".to_owned(),
                "-c".to_owned(),
                "model_providers.legato.name=\"Legato Gateway\"".to_owned(),
                "-c".to_owned(),
                format!("model_providers.legato.base_url=\"{v1}\""),
                "-c".to_owned(),
                "model_providers.legato.env_key=\"LEGATO_GATEWAY_TOKEN\"".to_owned(),
                "-c".to_owned(),
                "model_providers.legato.wire_api=\"responses\"".to_owned(),
            ]);
            env.push(("LEGATO_GATEWAY_TOKEN".to_owned(), gateway_token.to_owned()));
        }
        CliDialect::GenericAcp => match agent_id {
            "agy" => {
                // Live-verified against `agy` v1.5.3: `--no-server` isolates process env and
                // `--settings '{"modelProvider":"gemini"}'` routes Gemini API calls directly to
                // `GOOGLE_GEMINI_BASE_URL` with `x-goog-api-key: GEMINI_API_KEY`.
                prefix_args.extend([
                    "--no-server".to_owned(),
                    "--settings".to_owned(),
                    r#"{"modelProvider":"gemini"}"#.to_owned(),
                ]);
                env.push((
                    "GOOGLE_GEMINI_BASE_URL".to_owned(),
                    target_base_url.to_owned(),
                ));
                env.push(("GEMINI_API_KEY".to_owned(), gateway_token.to_owned()));
            }
            "kimi" => {
                // Live-verified against `kimi` (Kimi Code CLI v2.10.1):
                // Scoped ephemeral `KIMI_CODE_HOME/config.toml` declaring explicit `protocol = "openai"`,
                // plus non-secret user settings copied from `~/.kimi-code` without mutating global config.
                let escaped_url = v1.replace('"', "\\\"");
                let escaped_model = effective_model.replace('"', "\\\"");
                let toml_cfg = format!(
                    "default_model = \"legato_default\"\n\n\
                     [providers.legato]\n\
                     type = \"openai_legacy\"\n\
                     base_url = \"{escaped_url}\"\n\
                     api_key_env = \"LEGATO_GATEWAY_TOKEN\"\n\n\
                     [models.legato_default]\n\
                     provider = \"legato\"\n\
                     model = \"{escaped_model}\"\n\
                     protocol = \"openai\"\n\
                     max_context_size = 128000\n"
                );
                scoped_config_env = Some((
                    "KIMI_CODE_HOME".to_owned(),
                    "config.toml".to_owned(),
                    toml_cfg,
                ));
                // Do NOT set legacy `KIMI_BASE_URL` / `KIMI_MODEL_NAME` here: Kimi Code v2.10+
                // treats those as a synthetic `__kimi_env__` provider that overrides `config.toml`
                // and rejects `api_key_env` resolution.
                env.push(("LEGATO_GATEWAY_TOKEN".to_owned(), gateway_token.to_owned()));
            }
            "opencode" => {
                // Live-verified against `opencode` v1.19.6:
                // Zero-pollution inline JSON override via official `OPENCODE_CONFIG_CONTENT`.
                let cfg_json = serde_json::json!({
                    "$schema": "https://opencode.ai/config.json",
                    "provider": {
                        "legato": {
                            "npm": "@ai-sdk/openai-compatible",
                            "name": "Legato Gateway",
                            "options": {
                                "baseURL": v1,
                                "apiKey": gateway_token,
                            },
                            "models": {
                                effective_model: { "name": effective_model }
                            }
                        }
                    },
                    "model": format!("legato/{effective_model}"),
                })
                .to_string();
                env.push(("OPENCODE_CONFIG_CONTENT".to_owned(), cfg_json));
                env.push(("OPENAI_BASE_URL".to_owned(), v1));
                env.push(("OPENAI_API_KEY".to_owned(), gateway_token.to_owned()));
            }
            "pi" => {
                // Live-verified against `pi` v1.10.0 (`@earendil-works/pi-coding-agent`):
                // Scoped ephemeral `PI_CODING_AGENT_DIR/models.json` — zero global `~/.pi` mutation.
                let models_json = serde_json::json!({
                    "providers": {
                        "legato": {
                            "baseUrl": v1,
                            "api": "openai-completions",
                            "apiKey": "$LEGATO_GATEWAY_TOKEN",
                            "models": [{
                                "id": effective_model,
                                "name": effective_model,
                                "contextWindow": 128_000
                            }]
                        }
                    }
                })
                .to_string();
                scoped_config_env = Some((
                    "PI_CODING_AGENT_DIR".to_owned(),
                    "models.json".to_owned(),
                    models_json,
                ));
                env.push(("LEGATO_GATEWAY_TOKEN".to_owned(), gateway_token.to_owned()));
                env.push(("OPENAI_BASE_URL".to_owned(), v1));
                env.push(("OPENAI_API_KEY".to_owned(), gateway_token.to_owned()));
            }
            "dsh" => {
                // Live-verified against `@deepseek-ai/dsh` v0.3.0-rc.4 (DeepSeek Harness):
                // Ephemeral `DSH_HOME` + Cordis `--patch` overlay configuring `llm-pi-ai` and
                // `agent-default-model` for this run only — zero global `~/.dsh` mutation.
                let escaped_url = v1.replace('"', "\\\"");
                let escaped_model = effective_model.replace('"', "\\\"");
                let patch_yaml = format!(
                    "- id: llm-pi-ai\n\
                     \x20\x20config:\n\
                     \x20\x20\x20\x20providers:\n\
                     \x20\x20\x20\x20\x20\x20legato:\n\
                     \x20\x20\x20\x20\x20\x20\x20\x20displayName: Legato Gateway\n\
                     \x20\x20\x20\x20\x20\x20\x20\x20apiKeyEnv: LEGATO_GATEWAY_TOKEN\n\
                     \x20\x20\x20\x20\x20\x20\x20\x20api: openai-completions\n\
                     \x20\x20\x20\x20\x20\x20\x20\x20baseURL: \"{escaped_url}\"\n\
                     \x20\x20\x20\x20\x20\x20\x20\x20models:\n\
                     \x20\x20\x20\x20\x20\x20\x20\x20\x20\x20- id: \"{escaped_model}\"\n\
                     \x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20contextWindow: 128000\n\
                     \x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20maxTokens: 16384\n\
                     - id: agent-default-model\n\
                     \x20\x20config:\n\
                     \x20\x20\x20\x20provider: legato\n\
                     \x20\x20\x20\x20model: \"{escaped_model}\"\n"
                );
                scoped_config_env = Some((
                    "DSH_HOME".to_owned(),
                    "legato-gateway.yml".to_owned(),
                    patch_yaml,
                ));
                scoped_file_flag = Some("--patch".to_owned());
                env.push(("LEGATO_GATEWAY_TOKEN".to_owned(), gateway_token.to_owned()));
                env.push(("DEEPSEEK_BASE_URL".to_owned(), v1.clone()));
                env.push(("DEEPSEEK_API_KEY".to_owned(), gateway_token.to_owned()));
                env.push(("OPENAI_BASE_URL".to_owned(), v1));
                env.push(("OPENAI_API_KEY".to_owned(), gateway_token.to_owned()));
            }
            _ => {
                env.push(("OPENAI_BASE_URL".to_owned(), v1));
                env.push(("OPENAI_API_KEY".to_owned(), gateway_token.to_owned()));
                env.push(("ANTHROPIC_BASE_URL".to_owned(), target_base_url.to_owned()));
                env.push(("ANTHROPIC_AUTH_TOKEN".to_owned(), gateway_token.to_owned()));
                env.push(("DEEPSEEK_API_KEY".to_owned(), gateway_token.to_owned()));
                env.push(("MOONSHOT_API_KEY".to_owned(), gateway_token.to_owned()));
            }
        },
    }
    ScopedGatewayInjection {
        env,
        prefix_args,
        scoped_config_env,
        scoped_file_flag,
    }
}

/// Safely copy non-secret Kimi Code user preferences (such as `tui.toml`, `theme.json`,
/// `preferences.json`, `keybindings.json`, `prompts/`) into an ephemeral `KIMI_CODE_HOME`
/// directory without copying `config.toml`, credentials, tokens, sessions, or symlinks,
/// and without ever mutating the user's real directory.
pub fn copy_kimi_non_secret_user_settings(src_dir: &Path, dst_dir: &Path) {
    const MAX_FILE_BYTES: u64 = 256 * 1024;
    if !src_dir.is_dir() {
        return;
    }
    copy_non_secret_dir_recursive(src_dir, dst_dir, 0, MAX_FILE_BYTES);
}

fn is_sensitive_or_excluded_kimi_entry(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower == "config.toml" || lower.starts_with('.') {
        return true;
    }
    if lower == "keybindings.json" || lower == "keybindings.toml" {
        return false;
    }
    const BLOCKED_SUBSTRINGS: &[&str] = &[
        "auth", "cred", "token", "secret", "key", "oauth", "session", "cookie", "env", "history",
        "log", "cache", "tmp", "bin", "mcp", "device", "region",
    ];
    if BLOCKED_SUBSTRINGS.iter().any(|s| lower.contains(s)) {
        return true;
    }
    const BLOCKED_EXTS: &[&str] = &[".pem", ".p12", ".crt", ".sqlite", ".db", ".lock", ".pid"];
    BLOCKED_EXTS.iter().any(|ext| lower.ends_with(ext))
}

fn copy_non_secret_dir_recursive(src_dir: &Path, dst_dir: &Path, depth: usize, max_bytes: u64) {
    if depth > 2 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(src_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name_os = entry.file_name();
        let Some(name) = name_os.to_str() else {
            continue;
        };
        if is_sensitive_or_excluded_kimi_entry(name) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        let dst_path = dst_dir.join(name);
        if file_type.is_file() {
            if meta.len() <= max_bytes && !dst_path.exists() {
                let _ = std::fs::copy(entry.path(), &dst_path);
            }
        } else if file_type.is_dir() && depth < 2 && name.eq_ignore_ascii_case("prompts") {
            let _ = std::fs::create_dir_all(&dst_path);
            copy_non_secret_dir_recursive(&entry.path(), &dst_path, depth + 1, max_bytes);
        }
    }
}

/// RAII cleanup guard for ephemeral per-run scoped CLI config directories.
pub(crate) struct ScopedDirGuard(pub(crate) PathBuf);

impl Drop for ScopedDirGuard {
    fn drop(&mut self) {
        let _ = crate::infra::sandbox::safe_remove_temp_dir(&self.0);
    }
}
