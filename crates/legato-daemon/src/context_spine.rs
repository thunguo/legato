use std::path::Path;

use chrono::Utc;
use legato_db::Store;
use legato_protocol::{
    EntityReference, HandoffMode, HandoffReceipt, MessageRole, ReferenceKind, RpcError, RuleMemory,
    RuleScope,
};

use crate::isolation::git_diff_stat;
use crate::sandbox::{is_safe_workspace_rel_path, stays_within_workspace};

const MAX_DOC_EXCERPT_CHARS: usize = 2_400;
const MAX_REF_FILE_CHARS: usize = 3_000;
const MAX_RECENT_TURNS: usize = 6;

#[derive(Debug, Clone)]
pub struct PreparedContext {
    pub mode: HandoffMode,
    pub resume_session_id: Option<String>,
    pub system_context: Option<String>,
    pub receipt: HandoffReceipt,
}

/// Live Context Spine:
/// 1. Same-agent continuation -> zero-overhead native hot thread resume (`HotResume`)
/// 2. Cross-agent switch (e.g. Claude -> Codex) -> compact structured handoff packet
///    carrying active Rules & Memory, repo `AGENTS.md`/`CLAUDE.md`, recent turns,
///    live workspace diff summary, explicit `@` references, and `legato_context` MCP hint.
pub fn prepare_agent_context(
    store: &Store,
    run_id: &str,
    thread_id: &str,
    project_id: Option<&str>,
    target_agent_id: &str,
    cwd: &Path,
    references: &[EntityReference],
) -> Result<PreparedContext, RpcError> {
    let from_agent_id = store
        .last_assistant_agent(thread_id)
        .map_err(RpcError::from)?;
    let native_session = store
        .get_native_session_id(thread_id, target_agent_id)
        .map_err(RpcError::from)?;

    let rules = collect_active_rules(store, project_id, thread_id)?;
    let (diff_files_count, diff_stat_text) = git_diff_stat(cwd);

    // 1. Hot resume when continuing with the exact same agent and no new explicit @ chips.
    if from_agent_id.as_deref() == Some(target_agent_id)
        && native_session.is_some()
        && references.is_empty()
    {
        let receipt = HandoffReceipt {
            run_id: run_id.to_owned(),
            thread_id: thread_id.to_owned(),
            from_agent_id,
            to_agent_id: target_agent_id.to_owned(),
            mode: HandoffMode::HotResume,
            rules_count: rules.len(),
            diff_files_count,
            summary_preview: format!("Resumed native {target_agent_id} session"),
            created_at: Utc::now().timestamp_millis(),
        };
        return Ok(PreparedContext {
            mode: HandoffMode::HotResume,
            resume_session_id: native_session,
            system_context: None,
            receipt,
        });
    }

    // 2. Cross-agent handoff or fresh turn with rules/repo instructions/references.
    let is_cross_agent = from_agent_id
        .as_deref()
        .is_some_and(|prev| prev != target_agent_id);
    let mode = if is_cross_agent {
        HandoffMode::CrossAgentPacket
    } else {
        HandoffMode::Fresh
    };

    let mut packet = String::new();
    packet.push_str("# Legato Live Context Spine\n\n");

    if let Some(prev) = &from_agent_id
        && is_cross_agent
    {
        packet.push_str(&format!(
            "Continuing thread `{thread_id}` handed off from `{prev}` to `{target_agent_id}`.\n\n"
        ));
    }

    if !rules.is_empty() {
        packet.push_str("## Active Rules & Decisions\n");
        for rule in rules.iter().take(12) {
            packet.push_str(&format!(
                "- **{}**: {}\n",
                rule.title,
                rule.content_md.trim()
            ));
        }
        packet.push('\n');
    }

    // Automatically discover repo AGENTS.md / CLAUDE.md if present.
    if let Some((doc_name, excerpt)) = discover_repo_instructions(cwd) {
        packet.push_str(&format!("## Repository Instructions ({doc_name})\n"));
        packet.push_str(&excerpt);
        packet.push_str("\n\n");
    }

    // Include incremental recent conversation turns for cross-agent continuity.
    if is_cross_agent {
        let messages = store.list_messages(thread_id).map_err(RpcError::from)?;
        let recent: Vec<_> = messages
            .iter()
            .rev()
            .take(MAX_RECENT_TURNS)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        if !recent.is_empty() {
            packet.push_str("## Recent Thread Turns\n");
            for msg in recent {
                let speaker = match msg.role {
                    MessageRole::User => "User",
                    MessageRole::Assistant => msg.agent_id.as_deref().unwrap_or("Assistant"),
                    MessageRole::System => "System",
                    MessageRole::Tool => "Tool",
                };
                let snippet: String = msg.content_md.chars().take(500).collect();
                packet.push_str(&format!("### [{speaker}]\n{snippet}\n\n"));
            }
        }
    }

    if diff_files_count > 0 && !diff_stat_text.is_empty() {
        packet.push_str("## Current Workspace Changes\n```\n");
        packet.push_str(&diff_stat_text);
        packet.push_str("\n```\n\n");
    }

    // Attach explicitly selected `@` entity references (safe sandbox-verified only).
    if !references.is_empty() {
        packet.push_str("## Attached References\n");
        for reference in references.iter().take(8) {
            match reference.kind {
                ReferenceKind::File => {
                    let rel = Path::new(&reference.id);
                    let full = cwd.join(rel);
                    if is_safe_workspace_rel_path(rel)
                        && stays_within_workspace(cwd, &full)
                        && let Ok(content) = std::fs::read_to_string(&full)
                    {
                        let snippet: String = content.chars().take(MAX_REF_FILE_CHARS).collect();
                        packet.push_str(&format!(
                            "### File: `{}`\n```\n{}\n```\n\n",
                            reference.id, snippet
                        ));
                    }
                }
                ReferenceKind::Patch => {
                    if let Ok(patch) = store.get_patch(&reference.id)
                        && let Ok(bytes) = store.get_blob(&patch.diff_blob_hash)
                    {
                        let diff: String = String::from_utf8_lossy(&bytes)
                            .chars()
                            .take(MAX_REF_FILE_CHARS)
                            .collect();
                        packet.push_str(&format!(
                            "### Patch `{}` ({})\n```diff\n{}\n```\n\n",
                            patch.title, patch.id, diff
                        ));
                    }
                }
                ReferenceKind::Thread | ReferenceKind::Rule => {
                    packet.push_str(&format!("- {} (`{}`)\n", reference.label, reference.id));
                }
            }
        }
    }

    packet.push_str(
        "Tip: Use `legato_context` MCP tools (`legato_search_history`, `legato_get_thread_context`, `legato_get_patch_diff`) for deeper history.\n",
    );

    let summary_preview = match (&from_agent_id, mode) {
        (Some(prev), HandoffMode::CrossAgentPacket) => format!(
            "Synced context {prev} -> {target_agent_id} ({} rules, {diff_files_count} diff files)",
            rules.len()
        ),
        _ => format!(
            "Prepared fresh context for {target_agent_id} ({} rules, {diff_files_count} diff files)",
            rules.len()
        ),
    };

    let receipt = HandoffReceipt {
        run_id: run_id.to_owned(),
        thread_id: thread_id.to_owned(),
        from_agent_id,
        to_agent_id: target_agent_id.to_owned(),
        mode,
        rules_count: rules.len(),
        diff_files_count,
        summary_preview,
        created_at: Utc::now().timestamp_millis(),
    };

    Ok(PreparedContext {
        mode,
        resume_session_id: None,
        system_context: Some(packet),
        receipt,
    })
}

fn collect_active_rules(
    store: &Store,
    project_id: Option<&str>,
    thread_id: &str,
) -> Result<Vec<RuleMemory>, RpcError> {
    let mut all = Vec::new();
    all.extend(
        store
            .list_rules(Some(RuleScope::Global), None)
            .map_err(RpcError::from)?,
    );
    if let Some(pid) = project_id {
        all.extend(
            store
                .list_rules(Some(RuleScope::Project), Some(pid))
                .map_err(RpcError::from)?,
        );
    }
    all.extend(
        store
            .list_rules(Some(RuleScope::Thread), Some(thread_id))
            .map_err(RpcError::from)?,
    );
    Ok(all)
}

fn discover_repo_instructions(cwd: &Path) -> Option<(&'static str, String)> {
    for name in ["AGENTS.md", "CLAUDE.md"] {
        let candidate = cwd.join(name);
        if candidate.is_file()
            && stays_within_workspace(cwd, &candidate)
            && let Ok(text) = std::fs::read_to_string(&candidate)
        {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                let excerpt: String = trimmed.chars().take(MAX_DOC_EXCERPT_CHARS).collect();
                return Some((name, excerpt));
            }
        }
    }
    None
}
