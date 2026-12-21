use chrono::Utc;
use legato_db::{DbResult, Store};
use legato_protocol::{MemoryFreshnessState, MemoryItem, MemoryScope};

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
    let mentioned_paths = extract_mentioned_paths(trimmed_prompt);
    let now = Utc::now().timestamp_millis();

    let mut scored: Vec<(MemoryItem, f64, f64)> = candidates
        .into_iter()
        .filter(|item| item.freshness_state != MemoryFreshnessState::DecayedArchived)
        .map(|item| {
            let fts = fts_scores.get(&item.id).copied().unwrap_or(0.0);
            let lex = compute_lexical_overlap(&prompt_terms, &item.content_md);
            let tag_boost = compute_tags_overlap(&prompt_terms, &item.tags);
            let path_boost = compute_path_glob_boost(&mentioned_paths, &item.path_globs);
            let relevance = fts + lex + tag_boost + path_boost.max(0.0);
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
            let stale_penalty = if item.freshness_state == MemoryFreshnessState::StaleSuspect {
                -1.2
            } else {
                0.0
            };
            let scope_mismatch_penalty = if path_boost < 0.0 { path_boost } else { 0.0 };
            let total =
                relevance + ws_bonus + use_bonus + recency_bonus + stale_penalty + scope_mismatch_penalty;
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

fn compute_tags_overlap(terms: &[String], tags: &[String]) -> f64 {
    if terms.is_empty() || tags.is_empty() {
        return 0.0;
    }
    let mut score = 0.0;
    for tag in tags {
        let tl = tag.to_lowercase();
        if terms
            .iter()
            .any(|term| tl == *term || tl.contains(term.as_str()) || term.contains(tl.as_str()))
        {
            score += 1.8;
        }
    }
    score
}

/// Extract relative path tokens mentioned in a prompt (e.g. `src/auth.rs`, `crates/legato-db/src/pool.rs`).
#[must_use]
pub fn extract_mentioned_paths(prompt: &str) -> Vec<String> {
    let mut paths = Vec::new();
    for raw in prompt.split_whitespace() {
        let cleaned = raw
            .trim_matches(|c: char| matches!(c, '`' | '\'' | '"' | ',' | ';' | '(' | ')' | '[' | ']' | ':' | '.' | '#' | '@'))
            .split(':')
            .next()
            .unwrap_or("");
        if cleaned.contains('/') && !cleaned.starts_with("http") && cleaned.len() >= 3 {
            let norm = cleaned.trim_start_matches("./").to_owned();
            if !paths.contains(&norm) {
                paths.push(norm);
            }
        }
    }
    paths
}

/// Segment-aware deterministic glob matcher supporting `**` (zero or more directory segments),
/// `*` (within a segment), `?` (single char within a segment), and directory prefix scopes.
#[must_use]
pub fn glob_matches_path(glob: &str, path: &str) -> bool {
    let g = glob.trim().trim_start_matches("./");
    let p = path.trim().trim_start_matches("./");
    if g.is_empty() || p.is_empty() {
        return false;
    }
    if g == "**" || g == "*" || g == p {
        return true;
    }
    if !g.contains('*') && !g.contains('?') {
        return p == g || p.starts_with(&format!("{g}/"));
    }
    let g_segs: Vec<&str> = g.split('/').filter(|s| !s.is_empty()).collect();
    let p_segs: Vec<&str> = p.split('/').filter(|s| !s.is_empty()).collect();
    match_glob_segments(&g_segs, &p_segs)
}

fn match_glob_segments(g: &[&str], p: &[&str]) -> bool {
    let mut dp = vec![vec![false; p.len() + 1]; g.len() + 1];
    dp[0][0] = true;
    for i in 1..=g.len() {
        if g[i - 1] == "**" {
            dp[i][0] = dp[i - 1][0];
        }
    }
    for i in 1..=g.len() {
        for j in 1..=p.len() {
            if g[i - 1] == "**" {
                dp[i][j] = dp[i - 1][j] || dp[i][j - 1];
            } else if dp[i - 1][j - 1] && match_segment_wildcard(g[i - 1], p[j - 1]) {
                dp[i][j] = true;
            }
        }
    }
    dp[g.len()][p.len()]
}

fn match_segment_wildcard(pattern: &str, text: &str) -> bool {
    let pat: Vec<char> = pattern.chars().collect();
    let txt: Vec<char> = text.chars().collect();
    let mut dp = vec![vec![false; txt.len() + 1]; pat.len() + 1];
    dp[0][0] = true;
    for i in 1..=pat.len() {
        if pat[i - 1] == '*' {
            dp[i][0] = dp[i - 1][0];
        }
    }
    for i in 1..=pat.len() {
        for j in 1..=txt.len() {
            dp[i][j] = match pat[i - 1] {
                '*' => dp[i - 1][j] || dp[i][j - 1],
                '?' => dp[i - 1][j - 1],
                c => dp[i - 1][j - 1] && c == txt[j - 1],
            };
        }
    }
    dp[pat.len()][txt.len()]
}

fn compute_path_glob_boost(mentioned_paths: &[String], path_globs: &[String]) -> f64 {
    if path_globs.is_empty() || mentioned_paths.is_empty() {
        return 0.0;
    }
    let matched = mentioned_paths
        .iter()
        .any(|path| path_globs.iter().any(|g| glob_matches_path(g, path)));
    if matched {
        3.0
    } else {
        -0.8
    }
}

#[cfg(test)]
mod tests {
    use legato_db::{DbError, DbResult, Store};
    use legato_protocol::{
        IsolationMode, MemoryKind, MemoryResolveSuggestionParams, MemoryScope, MemorySource,
        MemoryState, MemoryStorage, MemoryUpsertParams, WorkspaceMode,
    };

    use super::{estimate_memory_tokens, glob_matches_path, rank_active_memories_for_prompt};

    #[test]
    fn glob_matches_recursive_extensions_and_multi_wildcards() {
        assert!(glob_matches_path("**/*.rs", "lib.rs"));
        assert!(glob_matches_path("**/*.rs", "crates/legato-daemon/src/lib.rs"));
        assert!(!glob_matches_path("**/*.rs", "ui/chat.tsx"));
        assert!(glob_matches_path("src/**/*.ts", "src/a/b/c.ts"));
        assert!(glob_matches_path("src/**/*.ts", "src/index.ts"));
        assert!(glob_matches_path("crates/*/src/*.rs", "crates/foo/src/bar.rs"));
        assert!(!glob_matches_path("crates/*/src/*.rs", "crates/foo/src/sub/bar.rs"));
        assert!(glob_matches_path("docs/**", "docs/design/components.md"));
        assert!(glob_matches_path("src/*", "src/app.ts"));
        assert!(!glob_matches_path("src/*", "src/nested/app.ts"));
    }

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
                    scope: MemoryScope::Workspace,
                    workspace_id: Some(ws_a.id.clone()),
                    kind: MemoryKind::Memory,
                    storage: Some(MemoryStorage::Local),
                    content_md: format!(
                        "Unrelated architecture note #{idx} about legacy billing tables and CSS themes"
                    ),
                    ..Default::default()
                },
                "user",
            )?;
        }
        let target_mem = store.upsert_memory_item(
            &MemoryUpsertParams {
                scope: MemoryScope::Workspace,
                workspace_id: Some(ws_a.id.clone()),
                kind: MemoryKind::Memory,
                storage: Some(MemoryStorage::Local),
                content_md: "前端打包命令使用 pnpm build，测试命令是 cargo test -p legato-daemon"
                    .to_owned(),
                ..Default::default()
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
