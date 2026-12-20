use std::path::Path;

use chrono::{Datelike, TimeZone, Timelike, Utc};
use legato_protocol::{ErrorCode, RpcError, WorkflowDef, WorkflowTemplate};

use crate::infra::sandbox::is_safe_workspace_rel_path;

const TEMPLATE_IMPLEMENT_REVIEW: &str = r#"name: Implement, Verify & Cross-Review
description: Draft changes, run tests, cross-review with a second agent, then pause at a human gate.
isolation: worktree_cow
nodes:
  - id: implement
    kind: agent
    label: Implement Changes
    agent: claude
    prompt: Implement the requested change cleanly with focused tests.
  - id: verify
    kind: command
    label: Run Test Suite
    deps: [implement]
    command: cargo test --workspace
  - id: review
    kind: agent
    label: Cross-Review Patch
    deps: [verify]
    agent: codex
    prompt: Review the implementation for correctness, edge cases, and regressions.
  - id: approve
    kind: gate
    label: Approve & Merge
    deps: [review]
    gate_prompt: Review test results and cross-review findings before applying.
"#;

const TEMPLATE_PARALLEL_COMPARE: &str = r#"name: Parallel Dual-Agent Design & Gate
description: Run two agents independently in parallel to prevent anchoring bias, then pick at a gate.
isolation: worktree_cow
nodes:
  - id: option_a
    kind: agent
    label: Proposal A (Claude)
    agent: claude
    prompt: Propose a clean, minimal design and implementation plan.
  - id: option_b
    kind: agent
    label: Proposal B (Codex)
    agent: codex
    prompt: Propose an alternative high-reliability design and edge-case checklist.
  - id: decide
    kind: gate
    label: Choose & Proceed
    deps: [option_a, option_b]
    gate_prompt: Compare both proposals and approve the chosen direction.
"#;

const TEMPLATE_NIGHTLY_HEALTH: &str = r#"name: Nightly Repo Health Check
description: Run formatter, linter, and test checks, then ask an agent to triage any issues.
isolation: read_only
nodes:
  - id: lint
    kind: command
    label: Lint & Format Check
    command: cargo clippy --workspace --all-targets -- -D warnings
  - id: tests
    kind: command
    label: Full Test Suite
    command: cargo test --workspace
  - id: triage
    kind: agent
    label: Triage Report
    deps: [lint, tests]
    agent: claude
    prompt: Summarize check status and list any regressions or tech debt to fix first.
"#;

/// Return built-in flagship templates plus any repo-stored `.legato/workflows/*.yaml` definitions.
#[must_use]
pub fn list_workflow_templates(workspace_root: Option<&Path>) -> Vec<WorkflowTemplate> {
    let mut out = vec![
        WorkflowTemplate {
            id: "builtin:implement-verify-review".to_owned(),
            name: "Implement, Verify & Cross-Review".to_owned(),
            description: "Implement → Test → Cross-Review → Human Gate".to_owned(),
            source: "builtin".to_owned(),
            rel_path: None,
            yaml_source: TEMPLATE_IMPLEMENT_REVIEW.to_owned(),
        },
        WorkflowTemplate {
            id: "builtin:parallel-compare-gate".to_owned(),
            name: "Parallel Dual-Agent Design & Gate".to_owned(),
            description: "Two independent parallel agents → Human decision gate".to_owned(),
            source: "builtin".to_owned(),
            rel_path: None,
            yaml_source: TEMPLATE_PARALLEL_COMPARE.to_owned(),
        },
        WorkflowTemplate {
            id: "builtin:nightly-health".to_owned(),
            name: "Nightly Repo Health Check".to_owned(),
            description: "Parallel Lint & Test commands → Agent Triage Summary".to_owned(),
            source: "builtin".to_owned(),
            rel_path: None,
            yaml_source: TEMPLATE_NIGHTLY_HEALTH.to_owned(),
        },
    ];

    if let Some(root) = workspace_root {
        out.extend(discover_repo_workflows(root));
    }
    out
}

/// Discover declarative workflows stored in `<workspace>/.legato/workflows/*.yaml`.
#[must_use]
pub fn discover_repo_workflows(workspace_root: &Path) -> Vec<WorkflowTemplate> {
    let wf_dir = workspace_root.join(".legato/workflows");
    let Ok(entries) = std::fs::read_dir(&wf_dir) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if ext != "yaml" && ext != "yml" {
            continue;
        }
        let Ok(yaml_source) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(def) = WorkflowDef::from_yaml(&yaml_source) else {
            continue;
        };
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("workflow.yaml");
        let rel_path = format!(".legato/workflows/{file_name}");
        found.push(WorkflowTemplate {
            id: format!("repo:{rel_path}"),
            name: def.name,
            description: def.description,
            source: "repo".to_owned(),
            rel_path: Some(rel_path),
            yaml_source,
        });
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found
}

/// Validate and persist a workflow YAML file into `<workspace>/.legato/workflows/<slug>.yaml`.
pub fn save_repo_workflow(
    workspace_root: &Path,
    slug: &str,
    yaml_source: &str,
) -> Result<(String, WorkflowDef), RpcError> {
    let sanitized: String = slug
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let clean_slug = sanitized.trim_matches('-');
    if clean_slug.is_empty() {
        return Err(RpcError::new(
            ErrorCode::InvalidParams,
            "workflow slug must contain alphanumeric characters",
        ));
    }

    let def = WorkflowDef::from_yaml(yaml_source)?;
    let validation = def.validate();
    if !validation.valid {
        let detail = validation
            .issues
            .iter()
            .map(|i| i.detail.as_str())
            .collect::<Vec<_>>()
            .join("; ");
        return Err(RpcError::new(ErrorCode::WorkflowInvalid, detail));
    }

    let rel_path = format!(".legato/workflows/{clean_slug}.yaml");
    if !is_safe_workspace_rel_path(Path::new(&rel_path)) {
        return Err(RpcError::new(
            ErrorCode::Unauthorized,
            "workflow path rejected by safety policy",
        ));
    }

    let full_path = workspace_root.join(&rel_path);
    if let Some(parent) = full_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;
    }
    std::fs::write(&full_path, yaml_source.as_bytes())
        .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;

    Ok((rel_path, def))
}

/// Validate a standard 5-field cron expression (`min hour dom month dow`) and compute
/// the next matching UTC timestamp in milliseconds after `from_ms`.
pub fn next_cron_run_ms(expr: &str, from_ms: i64) -> Result<i64, RpcError> {
    let parts: Vec<&str> = expr.split_whitespace().collect();
    if parts.len() != 5 {
        return Err(RpcError::new(
            ErrorCode::InvalidParams,
            "cron expression must have exactly 5 fields (min hour dom month dow)",
        ));
    }

    let minutes = parse_cron_field(parts[0], 0, 59)?;
    let hours = parse_cron_field(parts[1], 0, 23)?;
    let doms = parse_cron_field(parts[2], 1, 31)?;
    let months = parse_cron_field(parts[3], 1, 12)?;
    let dows = parse_cron_field(parts[4], 0, 6)?;

    let start_secs = (from_ms / 1000) + 60;
    let rounded_secs = start_secs - (start_secs % 60);
    let mut cursor = Utc
        .timestamp_opt(rounded_secs, 0)
        .single()
        .ok_or_else(|| RpcError::new(ErrorCode::InvalidParams, "invalid timestamp"))?;

    // Search forward up to 366 days minute-by-minute (fast jump over mismatched days/hours).
    for _ in 0..(366 * 24 * 60) {
        let month = cursor.month();
        let day = cursor.day();
        let dow = cursor.weekday().num_days_from_sunday();
        let hour = cursor.hour();
        let min = cursor.minute();

        if months.contains(&month)
            && doms.contains(&day)
            && dows.contains(&dow)
            && hours.contains(&hour)
            && minutes.contains(&min)
        {
            return Ok(cursor.timestamp_millis());
        }
        cursor += chrono::Duration::minutes(1);
    }

    Err(RpcError::new(
        ErrorCode::InvalidParams,
        "cron expression has no trigger within 366 days",
    ))
}

fn parse_cron_field(field: &str, min: u32, max: u32) -> Result<Vec<u32>, RpcError> {
    let mut values = Vec::new();
    for segment in field.split(',') {
        let (base, step) = if let Some((b, s)) = segment.split_once('/') {
            let parsed_step: u32 = s.parse().map_err(|_| {
                RpcError::new(ErrorCode::InvalidParams, format!("invalid cron step: {s}"))
            })?;
            if parsed_step == 0 {
                return Err(RpcError::new(
                    ErrorCode::InvalidParams,
                    "cron step must be > 0",
                ));
            }
            (b, parsed_step)
        } else {
            (segment, 1)
        };

        let (start, end) = if base == "*" {
            (min, max)
        } else if let Some((a, b)) = base.split_once('-') {
            let s: u32 = a.parse().map_err(|_| {
                RpcError::new(
                    ErrorCode::InvalidParams,
                    format!("invalid cron range: {base}"),
                )
            })?;
            let e: u32 = b.parse().map_err(|_| {
                RpcError::new(
                    ErrorCode::InvalidParams,
                    format!("invalid cron range: {base}"),
                )
            })?;
            (s, e)
        } else {
            let v: u32 = base.parse().map_err(|_| {
                RpcError::new(
                    ErrorCode::InvalidParams,
                    format!("invalid cron value: {base}"),
                )
            })?;
            (v, v)
        };

        if start < min || end > max || start > end {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                format!("cron field '{field}' out of bounds {min}..={max}"),
            ));
        }

        let mut cur = start;
        while cur <= end {
            if !values.contains(&cur) {
                values.push(cur);
            }
            cur = cur.saturating_add(step);
        }
    }
    Ok(values)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_templates_all_validate_and_cron_computes_next_trigger() -> Result<(), RpcError> {
        for tpl in list_workflow_templates(None) {
            let parsed = WorkflowDef::from_yaml(&tpl.yaml_source)?;
            let val = parsed.validate();
            assert!(val.valid, "template {} invalid: {:?}", tpl.id, val.issues);
        }

        // 2026-01-01 00:00:00 UTC
        let base_ms = 1_767_225_600_000i64;
        let next_5m = next_cron_run_ms("*/5 * * * *", base_ms)?;
        assert_eq!(next_5m, base_ms + 5 * 60 * 1000);

        let next_3am = next_cron_run_ms("0 3 * * *", base_ms)?;
        assert_eq!(next_3am, base_ms + 3 * 3600 * 1000);

        assert!(next_cron_run_ms("bad cron", base_ms).is_err());
        Ok(())
    }
}
