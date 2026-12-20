use std::fs;
use std::path::{Path, PathBuf};

use crate::infra::orchestration_store::{OrchestrationError, write_text_atomic};

/// Explicit user action: surgically sync a Legato gateway endpoint into global CLI config
/// (`~/.claude/settings.json` or `~/.codex/config.toml`) with timestamped backup for 1-click rollback.
pub fn sync_global_cli_config(
    home_dir: &Path,
    agent_id: &str,
    gateway_base_url: &str,
    gateway_token: &str,
    default_model: Option<&str>,
) -> Result<PathBuf, OrchestrationError> {
    let user_home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| OrchestrationError::Invalid("HOME environment variable unset".to_owned()))?;
    let backup_dir = home_dir.join("cli-backups");
    fs::create_dir_all(&backup_dir)?;
    let ts = chrono::Utc::now().timestamp();

    match agent_id {
        "claude" => {
            let target = user_home.join(".claude").join("settings.json");
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            let backup = backup_dir.join(format!("claude-settings-{ts}.json"));
            let mut doc: serde_json::Value = if target.is_file() {
                let raw = fs::read_to_string(&target)?;
                fs::write(&backup, &raw)?;
                serde_json::from_str(&raw).unwrap_or_else(|_| serde_json::json!({}))
            } else {
                serde_json::json!({})
            };
            let env_obj = doc
                .as_object_mut()
                .ok_or_else(|| {
                    OrchestrationError::Invalid("settings.json root is not object".to_owned())
                })?
                .entry("env")
                .or_insert_with(|| serde_json::json!({}));
            if let Some(map) = env_obj.as_object_mut() {
                map.insert(
                    "ANTHROPIC_BASE_URL".to_owned(),
                    serde_json::json!(gateway_base_url),
                );
                map.insert(
                    "ANTHROPIC_AUTH_TOKEN".to_owned(),
                    serde_json::json!(gateway_token),
                );
                if let Some(mdl) = default_model.filter(|m| !m.is_empty()) {
                    map.insert("ANTHROPIC_MODEL".to_owned(), serde_json::json!(mdl));
                }
            }
            write_text_atomic(&target, &serde_json::to_string_pretty(&doc)?, false)?;
            Ok(backup)
        }
        "codex" => {
            let target = user_home.join(".codex").join("config.toml");
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            let backup = backup_dir.join(format!("codex-config-{ts}.toml"));
            let raw = if target.is_file() {
                let content = fs::read_to_string(&target)?;
                fs::write(&backup, &content)?;
                content
            } else {
                String::new()
            };
            let mut doc = raw
                .parse::<toml_edit::DocumentMut>()
                .map_err(|e| OrchestrationError::Invalid(format!("invalid config.toml: {e}")))?;
            doc["model_provider"] = toml_edit::value("legato");
            if let Some(mdl) = default_model.filter(|m| !m.is_empty()) {
                doc["model"] = toml_edit::value(mdl);
            }
            let providers = doc
                .entry("model_providers")
                .or_insert_with(|| toml_edit::Item::Table(toml_edit::Table::new()));
            if let Some(tbl) = providers.as_table_mut() {
                let mut legato = toml_edit::Table::new();
                legato["name"] = toml_edit::value("Legato Gateway");
                legato["base_url"] = toml_edit::value(format!("{gateway_base_url}/v1"));
                legato["wire_api"] = toml_edit::value("responses");
                legato["env_key"] = toml_edit::value("LEGATO_GATEWAY_TOKEN");
                tbl["legato"] = toml_edit::Item::Table(legato);
            }
            write_text_atomic(&target, &doc.to_string(), false)?;
            Ok(backup)
        }
        other => Err(OrchestrationError::Invalid(format!(
            "global CLI sync not applicable for '{other}'"
        ))),
    }
}

/// Roll back the most recent global CLI config backup for `agent_id`.
pub fn rollback_global_cli_config(
    home_dir: &Path,
    agent_id: &str,
) -> Result<PathBuf, OrchestrationError> {
    let user_home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| OrchestrationError::Invalid("HOME environment variable unset".to_owned()))?;
    let backup_dir = home_dir.join("cli-backups");
    let (prefix, target) = match agent_id {
        "claude" => ("claude-settings-", user_home.join(".claude/settings.json")),
        "codex" => ("codex-config-", user_home.join(".codex/config.toml")),
        other => {
            return Err(OrchestrationError::Invalid(format!(
                "no global CLI backup target for '{other}'"
            )));
        }
    };
    let mut matches: Vec<PathBuf> = fs::read_dir(&backup_dir)?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(prefix))
        })
        .collect();
    matches.sort();
    let latest = matches
        .pop()
        .ok_or_else(|| OrchestrationError::NotFound(format!("no backup found for {agent_id}")))?;
    let content = fs::read_to_string(&latest)?;
    write_text_atomic(&target, &content, false)?;
    Ok(latest)
}
