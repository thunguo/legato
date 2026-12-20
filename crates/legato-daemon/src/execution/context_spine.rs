use std::path::Path;

use chrono::Utc;
use legato_db::Store;
use legato_protocol::{
    BindingScopeKind, EntityReference, HandoffMode, HandoffReceipt, MemoryItem, MemoryKind,
    MemoryPreviewInjectionResult, MemoryScope, MemoryState, MemoryStorage, MessageRole,
    ReferenceKind, RpcError,
};

use crate::execution::isolation::git_diff_stat;
use crate::execution::ledger::{
    compute_workspace_fingerprint, detect_external_workspace_drift, format_away_delta_markdown,
    format_ledger_markdown,
};
use crate::infra::harness_specs::find_harness;
use crate::infra::memory_support::agents_md::{strip_managed_block, sync_workspace_from_agents_md};
use crate::infra::memory_support::ranking::{
    estimate_memory_tokens, rank_active_memories_for_prompt,
};
use crate::infra::sandbox::{is_safe_workspace_rel_path, stays_within_workspace};

const MAX_DOC_EXCERPT_CHARS: usize = 2_400;
const MAX_REF_FILE_CHARS: usize = 3_000;
const MAX_RECENT_TURNS: usize = 6;

pub const RULES_TOKEN_WARNING_THRESHOLD: usize = 2_000;
pub const MEMORY_RECALL_MAX_ITEMS: usize = 8;
pub const MEMORY_RECALL_TOKEN_BUDGET: usize = 1_500;

#[derive(Debug, Clone)]
pub struct PreparedContext {
    pub resume_session_id: Option<String>,
    pub system_context: Option<String>,
    pub receipt: HandoffReceipt,
    pub injected_memory_rev: i64,
    pub injected_ledger_rev: i64,
    #[allow(dead_code)]
    pub external_drift_summary: Option<String>,
}

/// Harnesses that automatically read `<workspace>/AGENTS.md` from disk on startup.
/// For these harnesses, `SharedAgentsMd` rules are already read from the file so we do not
/// duplicate them inside the injected system prompt when `AGENTS.md` exists on disk.
pub fn harness_reads_agents_md_natively(agent_id: &str) -> bool {
    find_harness(agent_id).is_some_and(|spec| spec.reads_agents_md_natively)
}

/// Preview exactly which rules, recalled memories, and repository docs will be injected for a turn.
pub fn preview_memory_injection(
    store: &Store,
    workspace_id: &str,
    _agent_id: Option<&str>,
    cwd: Option<&Path>,
    prompt: &str,
    excluded_memory_ids: &[String],
) -> Result<MemoryPreviewInjectionResult, RpcError> {
    if let Some(dir) = cwd {
        let _ = sync_workspace_from_agents_md(store, workspace_id, dir);
    }
    let rules = store
        .list_active_rules_for_workspace(workspace_id, excluded_memory_ids)
        .map_err(RpcError::from)?;
    let memories = rank_active_memories_for_prompt(
        store,
        workspace_id,
        prompt,
        excluded_memory_ids,
        MEMORY_RECALL_MAX_ITEMS,
        MEMORY_RECALL_TOKEN_BUDGET,
    )
    .map_err(RpcError::from)?;

    let rules_tokens_est: usize = rules
        .iter()
        .map(|r| estimate_memory_tokens(&r.content_md))
        .sum();
    let memories_tokens_est: usize = memories
        .iter()
        .map(|m| estimate_memory_tokens(&m.content_md))
        .sum();
    let repo_docs: Vec<String> = cwd
        .map(|dir| {
            discover_repo_instructions(dir)
                .into_iter()
                .map(|(name, _)| name.to_owned())
                .collect()
        })
        .unwrap_or_default();

    Ok(MemoryPreviewInjectionResult {
        rules,
        memories,
        repo_docs,
        rules_tokens_est,
        memories_tokens_est,
        rules_over_budget: rules_tokens_est > RULES_TOKEN_WARNING_THRESHOLD,
    })
}

/// Live Context Spine:
/// 1. Same-agent continuation -> native hot thread resume (`HotResume`) + compact incremental delta
///    whenever Personal or Workspace rules/memories changed since `last_injected_memory_rev` (fixes B5).
/// 2. Fresh turn or Cross-agent / Cross-source handoff -> structured context packet with:
///    - Full active Personal + Workspace Rules (strictly isolated by `workspace_id`, fixes B1/B2/B6)
///    - Relevance-ranked active Memories within N<=8 / ~1.5k token budget (fixes B4)
///    - Both `AGENTS.md` and `CLAUDE.md` repo docs without duplicating Legato managed blocks (fixes B7)
///    - Recent turns on handoff, workspace diff summary, explicit `@` references, and MCP hint.
#[derive(Debug, Clone, Copy)]
pub struct ContextSpineInput<'a> {
    pub run_id: &'a str,
    pub thread_id: &'a str,
    pub workspace_id: &'a str,
    pub target_agent_id: &'a str,
    pub target_slot_key: Option<&'a str>,
    pub binding_scope_kind: BindingScopeKind,
    pub binding_scope_id: &'a str,
    pub cwd: &'a Path,
    pub prompt: &'a str,
    pub references: &'a [EntityReference],
    pub excluded_memory_ids: &'a [String],
}

pub fn prepare_agent_context(
    store: &Store,
    input: ContextSpineInput<'_>,
) -> Result<PreparedContext, RpcError> {
    let ContextSpineInput {
        run_id,
        thread_id,
        workspace_id,
        target_agent_id,
        target_slot_key,
        binding_scope_kind,
        binding_scope_id,
        cwd,
        prompt,
        references,
        excluded_memory_ids,
    } = input;
    let from_agent_id = store
        .last_assistant_agent(thread_id)
        .map_err(RpcError::from)?;
    let binding_row = store
        .get_scoped_native_binding(
            thread_id,
            binding_scope_kind,
            binding_scope_id,
            target_agent_id,
        )
        .map_err(RpcError::from)?;
    let (stored_session_id, stored_slot_key, stored_memory_rev, stored_ledger_rev) =
        match binding_row {
            Some((sid, meta_json, ledger_rev)) => {
                let meta = serde_json::from_str::<serde_json::Value>(&meta_json).ok();
                let slot = meta
                    .as_ref()
                    .and_then(|v| v.get("slot_key").and_then(|s| s.as_str()))
                    .map(str::to_owned);
                let mem_rev = meta
                    .as_ref()
                    .and_then(|v| v.get("last_injected_memory_rev").and_then(|n| n.as_i64()));
                (Some(sid), slot, mem_rev, ledger_rev)
            }
            None => (None, None, None, 0),
        };

    // Never reuse a native CLI session across different compute sources (e.g. Official <-> Gateway
    // or Provider A <-> Provider B); cross-source native session resumption is unreliable.
    let source_switched = match (
        stored_session_id.is_some(),
        stored_slot_key.as_deref(),
        target_slot_key,
    ) {
        (true, Some(prev_key), Some(cur_key)) => prev_key != cur_key,
        (true, None, Some(cur_key)) => !cur_key.ends_with("::native_official"),
        _ => false,
    };
    let native_session = if source_switched {
        None
    } else {
        stored_session_id
    };

    let _ = sync_workspace_from_agents_md(store, workspace_id, cwd);
    let current_memory_rev = store.current_memory_rev().map_err(RpcError::from)?;
    let latest_ledger = store
        .get_latest_thread_ledger(thread_id)
        .map_err(RpcError::from)?;
    let current_ledger_rev = latest_ledger.as_ref().map_or(0, |l| l.rev);

    // G8: <10ms pre-turn disk fingerprint check to catch external human edits or branch switches.
    let current_fp = compute_workspace_fingerprint(cwd);
    let external_drift = latest_ledger.as_ref().and_then(|l| {
        detect_external_workspace_drift(l.workspace_fingerprint.as_ref(), &current_fp, cwd)
    });

    let rules = store
        .list_active_rules_for_workspace(workspace_id, excluded_memory_ids)
        .map_err(RpcError::from)?;
    let memories = rank_active_memories_for_prompt(
        store,
        workspace_id,
        prompt,
        excluded_memory_ids,
        MEMORY_RECALL_MAX_ITEMS,
        MEMORY_RECALL_TOKEN_BUDGET,
    )
    .map_err(RpcError::from)?;
    let (diff_files_count, diff_stat_text) = git_diff_stat(cwd);

    let active_memory_ids: Vec<String> = rules
        .iter()
        .chain(memories.iter())
        .map(|item| item.id.clone())
        .collect();

    // 1. Hot resume (same agent & compute source, OR A -> B -> A returning to A's warm native session
    //    with compact Away-Delta injected when `stored_ledger_rev < current_ledger_rev`).
    let can_hot_resume = !source_switched
        && native_session.is_some()
        && references.is_empty()
        && binding_scope_kind == BindingScopeKind::Main
        && (from_agent_id.as_deref() == Some(target_agent_id)
            || latest_ledger
                .as_ref()
                .is_some_and(|l| l.rev > stored_ledger_rev && stored_ledger_rev > 0));

    if can_hot_resume {
        let baseline_rev = stored_memory_rev.unwrap_or(0);
        let mut deltas = if current_memory_rev > baseline_rev {
            store
                .list_memory_changes_since(workspace_id, baseline_rev)
                .map_err(RpcError::from)?
        } else {
            Vec::new()
        };
        if !excluded_memory_ids.is_empty() {
            deltas.retain(|(item, _)| !excluded_memory_ids.iter().any(|e| e == &item.id));
        }

        let mut combined_delta = String::new();
        // A -> B -> A Away-Delta injection when other agents/shapes advanced the Thread Ledger!
        let mut has_away_delta = false;
        if let Some(ref ledger) = latest_ledger
            && ledger.rev > stored_ledger_rev
            && let Some(away_md) =
                format_away_delta_markdown(store, thread_id, stored_ledger_rev, ledger)
        {
            combined_delta.push_str(&away_md);
            has_away_delta = true;
        }
        if let Some(ref drift) = external_drift {
            combined_delta.push_str("## External Workspace Changes (Edited Outside Legato)\n");
            combined_delta.push_str(drift);
            combined_delta.push_str("\n\n");
        }
        if let Some(mem_delta) =
            build_hot_resume_delta_context(&deltas, excluded_memory_ids, store)
        {
            combined_delta.push_str(&mem_delta);
        }

        let delta_ctx = if combined_delta.trim().is_empty() {
            None
        } else {
            Some(combined_delta)
        };
        let _ = store.record_memory_usage(&active_memory_ids);

        let summary_preview = if has_away_delta {
            format!(
                "Resumed native {target_agent_id} session (+Away-Delta rev {stored_ledger_rev} -> {current_ledger_rev})"
            )
        } else if delta_ctx.is_some() {
            format!(
                "Resumed native {target_agent_id} session (+{} updated context items)",
                deltas.len() + usize::from(external_drift.is_some())
            )
        } else {
            format!("Resumed native {target_agent_id} session")
        };

        let receipt = HandoffReceipt {
            run_id: run_id.to_owned(),
            thread_id: thread_id.to_owned(),
            from_agent_id,
            to_agent_id: target_agent_id.to_owned(),
            mode: HandoffMode::HotResume,
            rules_count: active_memory_ids.len(),
            memory_ids: active_memory_ids,
            diff_files_count,
            summary_preview,
            created_at: Utc::now().timestamp_millis(),
        };
        return Ok(PreparedContext {
            resume_session_id: native_session,
            system_context: delta_ctx,
            receipt,
            injected_memory_rev: current_memory_rev,
            injected_ledger_rev: current_ledger_rev,
            external_drift_summary: external_drift,
        });
    }

    // 2. Cross-agent / cross-source handoff or fresh turn with rules/memories/repo docs/ledger/references.
    let is_cross_agent = from_agent_id
        .as_deref()
        .is_some_and(|prev| prev != target_agent_id);
    let is_handoff = is_cross_agent || source_switched;
    let mode = if is_handoff {
        HandoffMode::CrossAgentPacket
    } else {
        HandoffMode::Fresh
    };

    let mut packet = String::new();
    packet.push_str("# Legato Live Context Spine\n");
    packet.push_str(
        "Truth Priority: Current Disk Code > Project Hard Rules (AGENTS.md / CLAUDE.md) > Thread Ledger > Workspace Memory > Personal Memory.\n\n",
    );

    if source_switched {
        packet.push_str(&format!(
            "Continuing thread `{thread_id}` on `{target_agent_id}` with a new compute source (fresh native session).\n\n"
        ));
    } else if let Some(prev) = &from_agent_id
        && is_cross_agent
    {
        packet.push_str(&format!(
            "Continuing thread `{thread_id}` handed off from `{prev}` to `{target_agent_id}`.\n\n"
        ));
    }

    // Avoid duplicating SharedAgentsMd rules into harnesses that natively read AGENTS.md from disk.
    let agents_md_on_disk = cwd.join("AGENTS.md").is_file();
    let skip_shared_agents_md =
        agents_md_on_disk && harness_reads_agents_md_natively(target_agent_id);
    let rules_to_render: Vec<&MemoryItem> = rules
        .iter()
        .filter(|r| !(skip_shared_agents_md && r.storage == MemoryStorage::SharedAgentsMd))
        .collect();

    if !rules_to_render.is_empty() {
        packet.push_str("## Rules (Always Apply)\n");
        for rule in &rules_to_render {
            let scope_tag = match rule.scope {
                MemoryScope::Personal => "Personal",
                MemoryScope::Workspace => "Workspace",
            };
            packet.push_str(&format!("- [{scope_tag}] {}\n", rule.content_md.trim()));
        }
        packet.push('\n');
    }

    if !memories.is_empty() {
        packet.push_str("## Relevant Memory\n");
        for mem in &memories {
            let scope_tag = match mem.scope {
                MemoryScope::Personal => "Personal",
                MemoryScope::Workspace => "Workspace",
            };
            packet.push_str(&format!("- [{scope_tag}] {}\n", mem.content_md.trim()));
        }
        packet.push('\n');
    }

    // Discover BOTH repo AGENTS.md and CLAUDE.md if present (fixes B7).
    // When SharedAgentsMd rules were already rendered above, strip the managed block from AGENTS.md excerpt.
    for (doc_name, raw_excerpt) in discover_repo_instructions(cwd) {
        let excerpt = if doc_name == "AGENTS.md" && !skip_shared_agents_md {
            strip_managed_block(&raw_excerpt)
        } else {
            raw_excerpt
        };
        let trimmed = excerpt.trim();
        if !trimmed.is_empty() {
            packet.push_str(&format!("## Repository Instructions ({doc_name})\n"));
            packet.push_str(trimmed);
            packet.push_str("\n\n");
        }
    }

    // Layer 1: Inject structured Thread Ledger on handoff (or whenever a ledger exists) instead
    // of blindly truncating 6x500 raw chat turns.
    if let Some(ref ledger) = latest_ledger {
        packet.push_str(&format_ledger_markdown(ledger));
    }

    if let Some(ref drift) = external_drift {
        packet.push_str("## External Workspace Changes (Edited Outside Legato)\n");
        packet.push_str(drift);
        packet.push_str("\n\n");
    }

    // Include concise recent main-line turns (excluding unchosen Compare placeholders).
    if is_handoff {
        let messages = store.list_messages(thread_id).map_err(RpcError::from)?;
        let turn_cap = if latest_ledger.is_some() {
            2
        } else {
            MAX_RECENT_TURNS
        };
        let recent: Vec<_> = messages
            .iter()
            .filter(|m| m.tag.as_deref() != Some("compare_pending"))
            .rev()
            .take(turn_cap)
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
        "Tip: Use `legato_context` MCP tools (`legato_search_history`, `legato_get_thread_context`, `legato_get_patch_diff`, `legato_recall`, `legato_list_memory`). When you discover a durable repository fact or user preference worth remembering long-term, propose it via `legato_remember` (the user will review before saving).\n",
    );

    // Record usage metrics without bumping memory_revisions.
    let _ = store.record_memory_usage(&active_memory_ids);

    let total_count = active_memory_ids.len();
    let summary_preview = if source_switched {
        format!(
            "Switched compute source for {target_agent_id} -> fresh session ({total_count} memory items, {diff_files_count} diff files)"
        )
    } else {
        match (&from_agent_id, mode) {
            (Some(prev), HandoffMode::CrossAgentPacket) => format!(
                "Synced context {prev} -> {target_agent_id} ({total_count} memory items, {diff_files_count} diff files)"
            ),
            _ => format!(
                "Prepared fresh context for {target_agent_id} ({total_count} memory items, {diff_files_count} diff files)"
            ),
        }
    };

    let receipt = HandoffReceipt {
        run_id: run_id.to_owned(),
        thread_id: thread_id.to_owned(),
        from_agent_id,
        to_agent_id: target_agent_id.to_owned(),
        mode,
        rules_count: total_count,
        memory_ids: active_memory_ids,
        diff_files_count,
        summary_preview,
        created_at: Utc::now().timestamp_millis(),
    };

    Ok(PreparedContext {
        resume_session_id: None,
        system_context: Some(packet),
        receipt,
        injected_memory_rev: current_memory_rev,
        injected_ledger_rev: current_ledger_rev,
        external_drift_summary: external_drift,
    })
}

fn build_hot_resume_delta_context(
    deltas: &[(MemoryItem, String)],
    excluded_memory_ids: &[String],
    store: &Store,
) -> Option<String> {
    if deltas.is_empty() && excluded_memory_ids.is_empty() {
        return None;
    }
    let mut out = String::from("# Legato Updated Rules & Memory\n\n");
    if !deltas.is_empty() {
        out.push_str("Changes since your previous turn (apply immediately):\n");
        for (item, action) in deltas {
            let scope_tag = match item.scope {
                MemoryScope::Personal => "Personal",
                MemoryScope::Workspace => "Workspace",
            };
            let kind_tag = match item.kind {
                MemoryKind::Rule => "Rule",
                MemoryKind::Memory => "Memory",
            };
            let verb = if item.state == MemoryState::Archived || action == "removed" {
                "Removed"
            } else if action == "added" {
                "Added"
            } else {
                "Updated"
            };
            out.push_str(&format!(
                "- [{scope_tag} {kind_tag} · {verb}] {}\n",
                item.content_md.trim()
            ));
        }
        out.push('\n');
    }
    if !excluded_memory_ids.is_empty() {
        let excluded_texts: Vec<String> = excluded_memory_ids
            .iter()
            .filter_map(|id| store.get_memory_item(id).ok())
            .map(|item| item.content_md.trim().to_owned())
            .collect();
        if !excluded_texts.is_empty() {
            out.push_str("For this turn only, ignore these temporarily excluded items:\n");
            for text in excluded_texts {
                out.push_str(&format!("- {text}\n"));
            }
            out.push('\n');
        }
    }
    Some(out)
}

pub fn discover_repo_instructions(cwd: &Path) -> Vec<(&'static str, String)> {
    let mut docs = Vec::new();
    for name in ["AGENTS.md", "CLAUDE.md"] {
        let candidate = cwd.join(name);
        if candidate.is_file()
            && stays_within_workspace(cwd, &candidate)
            && let Ok(text) = std::fs::read_to_string(&candidate)
        {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                let excerpt: String = trimmed.chars().take(MAX_DOC_EXCERPT_CHARS).collect();
                docs.push((name, excerpt));
            }
        }
    }
    docs
}
