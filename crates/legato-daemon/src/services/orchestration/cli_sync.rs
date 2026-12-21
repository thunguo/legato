use std::fs;
use std::path::{Path, PathBuf};

use crate::infra::orchestration_store::{OrchestrationError, write_text_atomic};

/// Roll back the most recent global CLI config backup for `agent_id` (legacy recovery helper).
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
