use chrono::Utc;
use legato_db::{DbResult, Store};
use legato_protocol::{MemoryItem, MemoryScope};

/// Conservative token estimator covering mixed ASCII + CJK text (~3 chars/token + bullet overhead).
#[must_use]
pub fn estimate_memory_tokens(text: &str) -> usize {
    let chars = text.chars().count();
    (chars / 3) + 8
}

/// Strict workspace-isolated active memories ranked by FTS5 + CJK/token overlap + recency/usage,
/// capped at `max_items` and `token_budget`.
pub fn rank_active_memories_for_prompt(
    store: &Store,
    workspace_id: &str,
    prompt: &str,
    excluded_ids: &[String],
    max_items: usize,
    token_budget: usize,
) -> DbResult<Vec<MemoryItem>> {
    if max_items == 0 || token_budget == 0 {
        return Ok(Vec::new());
    }
    let (candidates, fts_scores) =
        store.query_active_memory_candidates(workspace_id, excluded_ids, prompt)?;
    if candidates.is_empty() {
        return Ok(Vec::new());
    }

    let trimmed_prompt = prompt.trim();
    let prompt_terms = extract_relevance_terms(trimmed_prompt);
    let now = Utc::now().timestamp_millis();

    let mut scored: Vec<(MemoryItem, f64, f64)> = candidates
        .into_iter()
        .map(|item| {
            let fts = fts_scores.get(&item.id).copied().unwrap_or(0.0);
            let lex = compute_lexical_overlap(&prompt_terms, &item.content_md);
            let relevance = fts + lex;
            let ws_bonus = if relevance > 0.0 && item.scope == MemoryScope::Workspace {
                0.35
            } else {
                0.0
            };
            let use_bonus = ((1.0 + f64::from(item.use_count)).ln()) * 0.12;
            let recency_bonus = item
                .last_used_at
                .or(Some(item.updated_at))
                .map(|ts| {
                    let age_days = ((now - ts).max(0) as f64) / 86_400_000.0;
                    0.25 / (1.0 + age_days / 7.0)
                })
                .unwrap_or(0.0);
            let total = relevance + ws_bonus + use_bonus + recency_bonus;
            (item, relevance, total)
        })
        .collect();

    scored.sort_by(|a, b| {
        b.2.partial_cmp(&a.2)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.0.updated_at.cmp(&a.0.updated_at))
    });

    let has_prompt = !trimmed_prompt.is_empty();
    let any_relevant = scored.iter().any(|(_, rel, _)| *rel > 0.0);

    let mut selected = Vec::new();
    let mut used_tokens = 0usize;
    for (item, relevance, _) in scored {
        if selected.len() >= max_items {
            break;
        }
        if has_prompt && any_relevant && relevance <= 0.0 {
            break;
        }
        if has_prompt && !any_relevant && selected.len() >= 3 {
            break;
        }
        let est = estimate_memory_tokens(&item.content_md);
        if used_tokens + est > token_budget {
            continue;
        }
        used_tokens += est;
        selected.push(item);
    }
    Ok(selected)
}

/// Extract sanitized ASCII words and CJK bigrams for bilingual recall.
fn extract_relevance_terms(text: &str) -> Vec<String> {
    let mut terms = Vec::new();
    let mut ascii_buf = String::new();
    let mut cjk_run: Vec<char> = Vec::new();

    let flush_ascii = |buf: &mut String, out: &mut Vec<String>| {
        if buf.len() >= 2 {
            let lower = buf.to_lowercase();
            if !is_stopword(&lower) && !out.contains(&lower) {
                out.push(lower);
            }
        }
        buf.clear();
    };
    let flush_cjk = |run: &mut Vec<char>, out: &mut Vec<String>| {
        if run.len() == 1 {
            let s = run[0].to_string();
            if !out.contains(&s) {
                out.push(s);
            }
        } else if run.len() >= 2 {
            for w in run.windows(2) {
                let s: String = w.iter().collect();
                if !out.contains(&s) {
                    out.push(s);
                }
            }
        }
        run.clear();
    };

    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '/' {
            flush_cjk(&mut cjk_run, &mut terms);
            ascii_buf.push(ch);
        } else if is_cjk(ch) {
            flush_ascii(&mut ascii_buf, &mut terms);
            cjk_run.push(ch);
        } else {
            flush_ascii(&mut ascii_buf, &mut terms);
            flush_cjk(&mut cjk_run, &mut terms);
        }
    }
    flush_ascii(&mut ascii_buf, &mut terms);
    flush_cjk(&mut cjk_run, &mut terms);
    terms.truncate(32);
    terms
}

fn is_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0x3040..=0x30FF | 0xAC00..=0xD7AF
    )
}

fn is_stopword(w: &str) -> bool {
    matches!(
        w,
        "the"
            | "and"
            | "for"
            | "with"
            | "this"
            | "that"
            | "from"
            | "have"
            | "will"
            | "should"
            | "please"
            | "help"
            | "make"
    )
}

fn compute_lexical_overlap(terms: &[String], content: &str) -> f64 {
    if terms.is_empty() {
        return 0.0;
    }
    let lower = content.to_lowercase();
    let mut score = 0.0;
    for term in terms {
        if lower.contains(term.as_str()) {
            score += if term.is_ascii() && term.len() >= 4 {
                2.0
            } else {
                1.2
            };
        }
    }
    score
}

#[cfg(test)]
mod tests {
    use legato_db::{DbError, DbResult, Store};
    use legato_protocol::{
        IsolationMode, MemoryKind, MemoryResolveSuggestionParams, MemoryScope, MemorySource,
        MemoryState, MemoryStorage, MemoryUpsertParams, WorkspaceMode,
    };

    use super::{estimate_memory_tokens, rank_active_memories_for_prompt};

    #[test]
    fn ranks_bilingual_memories_respecting_budget_and_suggested_filter() -> DbResult<()> {
        let store = Store::open_in_memory()?;
        let ws_a = store.create_workspace(
            "Alpha",
            "/tmp/alpha",
            WorkspaceMode::Engineering,
            IsolationMode::DirectSnapshot,
        )?;
        let s1 = store
            .create_suggested_memory(
                MemoryScope::Workspace,
                Some(&ws_a.id),
                MemoryKind::Memory,
                "Test suite runs via cargo test -p legato-daemon",
                MemorySource::AgentSuggested {
                    agent_id: "claude".to_owned(),
                    run_id: "run_1".to_owned(),
                    thread_id: "thr_1".to_owned(),
                },
                Some("run_1"),
            )?
            .ok_or_else(|| DbError::NotFound("suggested item".into()))?;
        let before_accept =
            rank_active_memories_for_prompt(&store, &ws_a.id, "cargo test", &[], 8, 1500)?;
        assert!(before_accept.is_empty());

        let accepted = store.resolve_memory_suggestion(&MemoryResolveSuggestionParams {
            id: s1.id,
            accept: true,
            scope: None,
            workspace_id: None,
            kind: None,
            storage: None,
            content_md: None,
            replace_memory_id: None,
        })?;
        assert_eq!(accepted.state, MemoryState::Active);

        for idx in 0..55 {
            store.upsert_memory_item(
                &MemoryUpsertParams {
                    id: None,
                    scope: MemoryScope::Workspace,
                    workspace_id: Some(ws_a.id.clone()),
                    kind: MemoryKind::Memory,
                    storage: Some(MemoryStorage::Local),
                    content_md: format!(
                        "Unrelated architecture note #{idx} about legacy billing tables and CSS themes"
                    ),
                    source: None,
                },
                "user",
            )?;
        }
        let target_mem = store.upsert_memory_item(
            &MemoryUpsertParams {
                id: None,
                scope: MemoryScope::Workspace,
                workspace_id: Some(ws_a.id.clone()),
                kind: MemoryKind::Memory,
                storage: Some(MemoryStorage::Local),
                content_md: "前端打包命令使用 pnpm build，测试命令是 cargo test -p legato-daemon"
                    .to_owned(),
                source: None,
            },
            "user",
        )?;

        let ranked = rank_active_memories_for_prompt(
            &store,
            &ws_a.id,
            "怎么跑 legato-daemon 的 cargo test 以及 pnpm build",
            &[],
            8,
            1500,
        )?;
        assert!(ranked.len() <= 8);
        let total_tokens: usize = ranked
            .iter()
            .map(|m| estimate_memory_tokens(&m.content_md))
            .sum();
        assert!(total_tokens <= 1500);
        assert_eq!(ranked[0].id, target_mem.id);
        Ok(())
    }
}
