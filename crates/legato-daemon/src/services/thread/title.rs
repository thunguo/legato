//! Title inference has no database or event dependencies.
mod config;
#[cfg(test)]
mod tests;

use crate::execution::terminal::redact_secrets;
use crate::infra::SmallModel;

fn clean_input(raw: &str) -> String {
    // Only a separately supplied composer draft is accepted. Also discard known
    // attachment blocks if a client accidentally includes an assembled message.
    let text = config::ATTACHMENT_MARKERS.iter().fold(raw, |text, marker| {
        text.split_once(marker).map_or(text, |(prefix, _)| prefix)
    });
    redact_secrets(text.trim())
}

pub(super) fn placeholder(raw: &str) -> String {
    clean_input(raw)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(config::PLACEHOLDER_CHARS)
        .collect()
}

pub(super) async fn generate(model: &SmallModel, raw: &str) -> Option<String> {
    let input: String = clean_input(raw).chars().take(config::INPUT_CHARS).collect();
    if input.trim().is_empty() {
        return None;
    }
    let output = model.generate(config::PROMPT, &input).await.ok()?;
    clean_output(&output)
}

fn clean_output(output: &str) -> Option<String> {
    let line = output.trim();
    if line.chars().any(char::is_control) || line.starts_with("```") {
        return None;
    }
    let line = line.trim_start_matches('#').trim_start();
    let line = config::LABELS
        .iter()
        .find_map(|label| line.strip_prefix(label))
        .unwrap_or(line);
    let title = line
        .trim()
        .trim_matches(config::WRAPPERS)
        .trim()
        .trim_end_matches(config::END_MARKS)
        .trim_end_matches(config::WRAPPERS)
        .trim();
    if title.starts_with(['{', '[', '<'])
        || !title.chars().any(char::is_alphanumeric)
        || title.chars().count() > config::MAX_TITLE_CHARS
        || title.contains("[REDACTED]")
        || redact_secrets(title) != title
    {
        return None;
    }
    Some(title.to_owned())
}
