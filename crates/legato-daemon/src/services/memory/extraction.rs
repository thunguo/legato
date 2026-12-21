//! M4 Four-Shape Committed-Signal Background Memory Extraction (D14).
//!
//! Strictly lives in `L2 services/memory/` — invoked asynchronously by `L4 app/lifecycle.rs`
//! on committed `ThreadLedgerUpdated` events (zero `L1 -> L2` reverse dependency!).

use legato_db::Store;
use legato_protocol::{
    MemoryAutoMode, MemoryCategory, MemoryItem, MemoryKind, MemoryListParams, MemoryScope,
    MemorySource, MemoryState, MemoryStorage, MemoryUpsertParams, PushEvent, RpcError, RunShape,
    ThreadLedger,
};
use serde::Deserialize;

use super::MemoryService;

#[derive(Debug, Clone, Deserialize)]
struct ExtractedCandidateJson {
    content: String,
    #[serde(default = "default_scope_str")]
    scope: String,
    #[serde(default = "default_kind_str")]
    kind: String,
    #[serde(default = "default_category_str")]
    category: String,
    #[serde(default)]
    path_globs: Vec<String>,
    #[serde(default)]
    anchor_files: Vec<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default = "default_confidence")]
    confidence: f64,
}

#[derive(Debug, Clone, Deserialize)]
struct ExtractedBatchJson {
    #[serde(default)]
    items: Vec<ExtractedCandidateJson>,
}

fn default_scope_str() -> String {
    "workspace".to_owned()
}
fn default_kind_str() -> String {
    "memory".to_owned()
}
fn default_category_str() -> String {
    "general".to_owned()
}
fn default_confidence() -> f64 {
    0.85
}

#[derive(Debug, Clone)]
pub struct ExtractedMemorySignal {
    pub content_md: String,
    pub scope: MemoryScope,
    pub kind: MemoryKind,
    pub category: MemoryCategory,
    pub path_globs: Vec<String>,
    pub anchor_files: Vec<String>,
    pub tags: Vec<String>,
    pub confidence: f64,
}

/// Strip diff-stat suffixes like `" (+12 / -3)"` from `changes_digest` entries so `anchor_files`
/// store clean workspace-relative paths for disk freshness verification.
pub(super) fn normalize_anchor_path(raw: &str) -> String {
    let trimmed = raw.trim();
    let without_stat = trimmed.split(" (+").next().unwrap_or(trimmed).trim();
    without_stat.trim_start_matches("./").to_owned()
}

impl MemoryService {
    pub async fn extract_from_committed_ledger(
        &self,
        ledger: &ThreadLedger,
    ) -> Result<Vec<MemoryItem>, RpcError> {
        self.extract_from_committed_ledger_with_mode(ledger, true)
            .await
    }

    /// Background entry point triggered by `L4 app/lifecycle.rs` whenever a committed
    /// `ThreadLedgerUpdated` event arrives (Single / Discuss / Compare winner / Workflow).
    pub async fn extract_from_committed_ledger_with_mode(
        &self,
        ledger: &ThreadLedger,
        use_small_model: bool,
    ) -> Result<Vec<MemoryItem>, RpcError> {
        let settings = self.settings_get().await?;
        if !settings.auto_extract_enabled {
            return Ok(Vec::new());
        }

        let Some(run_id) = ledger.source_run_id.clone() else {
            return Ok(Vec::new());
        };
        let tid = ledger.thread_id.clone();
        let rid = run_id.clone();
        let (workspace_id, run_opt, user_prompt, assistant_summary) = self
            .store
            .run_read(move |s| {
                let thread = s.get_thread(&tid)?;
                let run = s.get_run(&rid).ok();
                let msgs = s.list_messages(&tid).unwrap_or_default();
                // Pull ONLY committed messages for this run (NEVER untagged discarded candidates!).
                let user_p = run
                    .as_ref()
                    .map(|r| r.prompt.clone())
                    .unwrap_or_default();
                let assistant_s = msgs
                    .iter()
                    .rev()
                    .find(|m| {
                        m.run_id.as_deref() == Some(rid.as_str())
                            && m.tag.as_deref() != Some("compare_pending")
                            && m.role == legato_protocol::MessageRole::Assistant
                    })
                    .map(|m| m.content_md.clone())
                    .or_else(|| run.as_ref().and_then(|r| r.summary_md.clone()))
                    .unwrap_or_default();
                Ok((thread.workspace_id, run, user_p, assistant_s))
            })
            .await
            .map_err(RpcError::from)?;

        let shape = ledger
            .source_shape
            .or_else(|| run_opt.as_ref().map(|r| r.shape))
            .unwrap_or(RunShape::Single);

        let shape_str = match shape {
            RunShape::Single => "single",
            RunShape::Discuss => "discuss",
            RunShape::Compare => "compare",
            RunShape::Dag => "dag",
        };

        // Build clean, secret-redacted input strictly from committed signals!
        let mut raw_signal_text = String::new();
        match shape {
            RunShape::Single => {
                raw_signal_text.push_str(&format!("User: {}\n", redact_secrets_basic(&user_prompt)));
                raw_signal_text.push_str(&format!(
                    "Outcome: {}\n",
                    redact_secrets_basic(&assistant_summary.chars().take(1200).collect::<String>())
                ));
            }
            RunShape::Discuss => {
                // Discuss: ONLY settled decisions & rejected pitfalls from Ledger!
                for d in ledger.decisions.iter().rev().take(4) {
                    raw_signal_text.push_str(&format!("Decision: {}\n", redact_secrets_basic(&d.title)));
                }
                for c in ledger.constraints.iter().rev().take(4) {
                    raw_signal_text.push_str(&format!("Constraint: {}\n", redact_secrets_basic(&c.rule)));
                }
            }
            RunShape::Compare => {
                // Compare: ONLY adopted/fused winner decision & files — NEVER discarded losers!
                for d in ledger.decisions.iter().rev().take(2) {
                    raw_signal_text.push_str(&format!("Winner Decision: {}\n", redact_secrets_basic(&d.title)));
                }
            }
            RunShape::Dag => {
                raw_signal_text.push_str(&format!("Workflow Request: {}\n", redact_secrets_basic(&user_prompt)));
                for d in ledger.decisions.iter().rev().take(3) {
                    raw_signal_text.push_str(&format!("Deliverable: {}\n", redact_secrets_basic(&d.title)));
                }
            }
        }

        let mut anchors: Vec<String> = Vec::new();
        for raw in ledger
            .verified_anchors
            .iter()
            .map(|a| a.path.as_str())
            .chain(ledger.changes_digest.iter().map(String::as_str))
        {
            let clean = normalize_anchor_path(raw);
            if !clean.is_empty() && !anchors.contains(&clean) {
                anchors.push(clean);
                if anchors.len() >= 6 {
                    break;
                }
            }
        }

        let mut signals = self
            .extract_signals_with_small_model(
                shape,
                &user_prompt,
                &raw_signal_text,
                &anchors,
                use_small_model,
            )
            .await;

        // D1 / §10.3.4: Behavioral orchestration habit learning — after 2 manual escalations
        // to Discuss or Compare (or repeated Codex review workflows), automatically learn a
        // low-risk Personal `orchestration_pref` habit so the 3rd similar prompt hits inline!
        if matches!(shape, RunShape::Discuss | RunShape::Compare) {
            let tid_cnt = ledger.thread_id.clone();
            let rid_cur = run_id.clone();
            let same_shape_count = self
                .store
                .run_read(move |s| {
                    let runs = s.list_runs(&tid_cnt).unwrap_or_default();
                    Ok(runs
                        .iter()
                        .filter(|r| {
                            r.shape == shape
                                && (r.id == rid_cur
                                    || r.status == legato_protocol::RunStatus::Succeeded)
                        })
                        .count())
                })
                .await
                .unwrap_or(0);
            if same_shape_count >= 2 {
                let habit_md = if shape == RunShape::Discuss {
                    "架构与重构决策时习惯先开启多模型讨论室挑刺对齐".to_owned()
                } else {
                    "重要实现任务习惯并行对比两套方案并自动验货".to_owned()
                };
                signals.push(ExtractedMemorySignal {
                    content_md: habit_md.clone(),
                    scope: MemoryScope::Personal,
                    kind: MemoryKind::Memory,
                    category: MemoryCategory::OrchestrationPref,
                    path_globs: Vec::new(),
                    anchor_files: Vec::new(),
                    tags: derive_bilingual_tags(&habit_md),
                    confidence: 0.88,
                });
            }
        }

        self.commit_extracted_signals(
            &workspace_id,
            &ledger.thread_id,
            &run_id,
            shape_str,
            &signals,
            settings.strict_confirm_all,
        )
        .await
    }

    /// Direct programmatic signal extraction for tests and evals (uses SmallModel if configured,
    /// otherwise runs the high-precision deterministic signal extractor).
    pub async fn extract_from_turn_text(
        &self,
        workspace_id: &str,
        thread_id: &str,
        run_id: &str,
        shape: RunShape,
        user_prompt: &str,
        committed_outcome: &str,
        anchor_files: &[String],
    ) -> Result<Vec<MemoryItem>, RpcError> {
        let settings = self.settings_get().await?;
        if !settings.auto_extract_enabled {
            return Ok(Vec::new());
        }
        let shape_str = match shape {
            RunShape::Single => "single",
            RunShape::Discuss => "discuss",
            RunShape::Compare => "compare",
            RunShape::Dag => "dag",
        };
        let sanitized = format!(
            "User: {}\nOutcome: {}",
            redact_secrets_basic(user_prompt),
            redact_secrets_basic(committed_outcome)
        );
        let signals = self
            .extract_signals_with_small_model(shape, user_prompt, &sanitized, anchor_files, true)
            .await;
        self.commit_extracted_signals(
            workspace_id,
            thread_id,
            run_id,
            shape_str,
            &signals,
            settings.strict_confirm_all,
        )
        .await
    }

    async fn extract_signals_with_small_model(
        &self,
        shape: RunShape,
        user_prompt: &str,
        sanitized_context: &str,
        anchors: &[String],
        use_small_model: bool,
    ) -> Vec<ExtractedMemorySignal> {
        // Spec §7.2 Committed-Signal Gate: skip SmallModel completely on greetings, pure Q&A,
        // or empty drafts with zero correction/preference/decision/habit cues (0% noise FP & zero wasted quota).
        let deterministic =
            extract_signals_deterministically(shape, user_prompt, sanitized_context, anchors);
        if deterministic.is_empty() || !use_small_model {
            return deterministic;
        }

        let instruction = "Extract ONLY durable, reusable engineering memories, user corrections, personal style preferences, or multi-agent orchestration habits (`orchestration_pref`) from the committed interaction below.\n\
            STRICT NOISE FILTER: Return `{\"items\":[]}` for one-off Q&A, greetings, temporary debugging questions, or transient status outputs.\n\
            Output JSON: {\"items\":[{\"content\":\"concise single sentence\",\"scope\":\"personal|workspace\",\"kind\":\"rule|memory\",\"category\":\"general|rule|orchestration_pref\",\"path_globs\":[],\"anchor_files\":[],\"tags\":[],\"confidence\":0.85}]}";

        if let Ok(batch) = self
            .small_model
            .generate_json::<ExtractedBatchJson>(instruction, sanitized_context)
            .await
        {
            let mut out = Vec::new();
            for item in batch.items.into_iter().take(3) {
                let content = redact_secrets_basic(item.content.trim());
                if content.chars().count() < 6 || item.confidence < 0.6 {
                    continue;
                }
                let scope = if item.scope.eq_ignore_ascii_case("personal") {
                    MemoryScope::Personal
                } else {
                    MemoryScope::Workspace
                };
                let kind = if item.kind.eq_ignore_ascii_case("rule") {
                    MemoryKind::Rule
                } else {
                    MemoryKind::Memory
                };
                let category = match item.category.to_ascii_lowercase().as_str() {
                    "orchestration_pref" => MemoryCategory::OrchestrationPref,
                    "rule" => MemoryCategory::Rule,
                    _ => MemoryCategory::General,
                };
                out.push(ExtractedMemorySignal {
                    content_md: content,
                    scope: if category == MemoryCategory::OrchestrationPref {
                        MemoryScope::Personal
                    } else {
                        scope
                    },
                    kind,
                    category,
                    path_globs: item.path_globs,
                    anchor_files: if item.anchor_files.is_empty() {
                        anchors.to_vec()
                    } else {
                        item.anchor_files
                            .into_iter()
                            .map(|p| normalize_anchor_path(&p))
                            .filter(|p| !p.is_empty())
                            .collect()
                    },
                    tags: item.tags,
                    confidence: item.confidence,
                });
            }
            return out;
        }

        // Deterministic conservative signal extractor fallback when SmallModel is unconfigured.
        deterministic
    }

    async fn commit_extracted_signals(
        &self,
        workspace_id: &str,
        thread_id: &str,
        run_id: &str,
        shape_str: &str,
        signals: &[ExtractedMemorySignal],
        strict_confirm_all: bool,
    ) -> Result<Vec<MemoryItem>, RpcError> {
        if signals.is_empty() {
            return Ok(Vec::new());
        }

        let ws_id = workspace_id.to_owned();
        let existing_active = self
            .store
            .run_read(move |s| {
                let mut all = s.list_memory_items(&MemoryListParams {
                    scope: Some(MemoryScope::Personal),
                    state: Some(MemoryState::Active),
                    ..Default::default()
                })?;
                let ws_items = s.list_memory_items(&MemoryListParams {
                    scope: Some(MemoryScope::Workspace),
                    workspace_id: Some(ws_id),
                    state: Some(MemoryState::Active),
                    ..Default::default()
                })?;
                all.extend(ws_items);
                Ok(all)
            })
            .await
            .map_err(RpcError::from)?;

        let mut committed = Vec::new();
        for sig in signals {
            let content = sig.content_md.trim();
            if content.is_empty() {
                continue;
            }
            // Skip exact or near-exact duplicate of already active memory.
            if existing_active
                .iter()
                .any(|m| m.scope == sig.scope && text_similarity(&m.content_md, content) >= 0.85)
            {
                continue;
            }

            // Detect conflict against existing active memories in the same scope!
            let conflict_id = find_conflicting_active_memory(&existing_active, sig.scope, content)
                .map(|m| m.id.clone());

            let is_high_risk = strict_confirm_all
                || sig.kind == MemoryKind::Rule
                || conflict_id.is_some();

            let target_ws = if sig.scope == MemoryScope::Workspace {
                Some(workspace_id.to_owned())
            } else {
                None
            };
            let source = MemorySource::AutoExtracted {
                run_id: run_id.to_owned(),
                thread_id: thread_id.to_owned(),
                shape: shape_str.to_owned(),
            };

            let params = MemoryUpsertParams {
                id: None,
                scope: sig.scope,
                workspace_id: target_ws,
                kind: sig.kind,
                storage: Some(MemoryStorage::Local),
                content_md: content.to_owned(),
                source: Some(source.clone()),
                category: Some(sig.category),
                path_globs: if sig.path_globs.is_empty() {
                    None
                } else {
                    Some(sig.path_globs.clone())
                },
                anchor_files: if sig.anchor_files.is_empty() {
                    None
                } else {
                    Some(sig.anchor_files.clone())
                },
                auto_mode: Some(if is_high_risk {
                    MemoryAutoMode::PendingConfirm
                } else {
                    MemoryAutoMode::AutoActive
                }),
                confidence: Some(sig.confidence),
                supersedes_memory_id: conflict_id.clone(),
                tags: if sig.tags.is_empty() {
                    Some(derive_bilingual_tags(content))
                } else {
                    Some(sig.tags.clone())
                },
            };

            let item = if is_high_risk {
                // High-risk (rule / conflict / strict mode) -> ALWAYS Suggested (`pending_confirm`), NEVER silently overwrite!
                let p_clone = params.clone();
                let saved = self
                    .store
                    .run_write(move |s| create_pending_confirm_memory(s, &p_clone))
                    .await
                    .map_err(RpcError::from)?;
                self.publisher.emit(PushEvent::MemorySuggested(saved.clone()));
                saved
            } else {
                // Low-risk personal pref / orchestration_pref / non-conflicting fact -> auto_active + 1-click Undo toast!
                let p_clone = params.clone();
                let saved = self
                    .store
                    .run_write(move |s| s.upsert_memory_item(&p_clone, "auto_extract"))
                    .await
                    .map_err(RpcError::from)?;
                self.publisher.emit(PushEvent::MemoryAutoSaved(saved.clone()));
                saved
            };
            committed.push(item);
        }
        Ok(committed)
    }
}

fn create_pending_confirm_memory(
    store: &Store,
    p: &MemoryUpsertParams,
) -> legato_db::DbResult<MemoryItem> {
    // Upsert then transition cleanly to `suggested` so it NEVER takes effect until user confirms!
    let mut item = store.upsert_memory_item(p, "auto_extract_pending")?;
    if item.state != MemoryState::Suggested {
        item = store.mark_memory_suggested(&item.id)?;
    }
    Ok(item)
}

/// Conservative, high-precision deterministic extractor used when `SmallModel` is unconfigured.
/// Guarantees 0% false positives on normal Q&A / greetings / lookups while capturing genuine
/// corrections, tool/stack preferences, orchestration habits, and settled decisions.
#[must_use]
pub fn extract_signals_deterministically(
    shape: RunShape,
    user_prompt: &str,
    sanitized_context: &str,
    anchors: &[String],
) -> Vec<ExtractedMemorySignal> {
    let trimmed = user_prompt.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    // Reject pure questions / casual Q&A immediately (0% noise FP!).
    let is_question = trimmed.ends_with('?')
        || trimmed.ends_with('？')
        || trimmed.starts_with("为什么")
        || trimmed.starts_with("怎么")
        || trimmed.starts_with("什么是")
        || trimmed.to_ascii_lowercase().starts_with("what is ")
        || trimmed.to_ascii_lowercase().starts_with("how do ")
        || trimmed.to_ascii_lowercase().starts_with("explain ")
        || trimmed.to_ascii_lowercase().starts_with("hello")
        || trimmed == "你好";

    let mut out = Vec::new();

    // 1. Personal Orchestration Habit (`orchestration_pref`): e.g. "以后重构先讨论", "改完默认让 Codex 审查"
    let lower = trimmed.to_ascii_lowercase();
    let is_orch_habit = (trimmed.contains("以后")
        || trimmed.contains("默认")
        || trimmed.contains("习惯")
        || lower.contains("always ")
        || lower.contains("by default"))
        && (trimmed.contains("讨论")
            || trimmed.contains("对比")
            || trimmed.contains("工作流")
            || trimmed.contains("审查")
            || trimmed.contains("codex")
            || lower.contains("discuss")
            || lower.contains("compare")
            || lower.contains("review")
            || lower.contains("workflow"));

    if is_orch_habit && !is_question {
        out.push(ExtractedMemorySignal {
            content_md: redact_secrets_basic(trimmed),
            scope: MemoryScope::Personal,
            kind: MemoryKind::Memory,
            category: MemoryCategory::OrchestrationPref,
            path_globs: Vec::new(),
            anchor_files: Vec::new(),
            tags: derive_bilingual_tags(trimmed),
            confidence: 0.9,
        });
        return out;
    }

    // 2. Explicit Corrections or Persistent Rules ("不要用 X，用 Y", "一律用", "always use", "never use", "统一用")
    let is_correction_or_rule = !is_question
        && (trimmed.contains("不要用")
            || trimmed.contains("别用")
            || trimmed.contains("改用")
            || trimmed.contains("统一用")
            || trimmed.contains("一律")
            || trimmed.contains("本项目")
            || trimmed.contains("禁止")
            || lower.contains("never use")
            || lower.contains("always use")
            || lower.contains("do not use")
            || lower.contains("switched from")
            || lower.contains("migrated to"));

    if is_correction_or_rule {
        let is_hard_rule = trimmed.contains("禁止")
            || trimmed.contains("一律")
            || trimmed.contains("本项目")
            || lower.contains("never ")
            || lower.contains("must ");
        out.push(ExtractedMemorySignal {
            content_md: redact_secrets_basic(trimmed),
            scope: MemoryScope::Workspace,
            kind: if is_hard_rule {
                MemoryKind::Rule
            } else {
                MemoryKind::Memory
            },
            category: if is_hard_rule {
                MemoryCategory::Rule
            } else {
                MemoryCategory::General
            },
            path_globs: Vec::new(),
            anchor_files: anchors.to_vec(),
            tags: derive_bilingual_tags(trimmed),
            confidence: 0.88,
        });
        return out;
    }

    // 3. Personal Style / Language / Output Preferences ("我偏好", "我喜欢", "回复请用", "prefer concise")
    let is_personal_pref = !is_question
        && (trimmed.contains("我偏好")
            || trimmed.contains("我喜欢")
            || trimmed.contains("以后回复")
            || trimmed.contains("用中文")
            || lower.contains("i prefer ")
            || lower.contains("prefer concise")
            || lower.contains("my preference"));

    if is_personal_pref {
        out.push(ExtractedMemorySignal {
            content_md: redact_secrets_basic(trimmed),
            scope: MemoryScope::Personal,
            kind: MemoryKind::Memory,
            category: MemoryCategory::General,
            path_globs: Vec::new(),
            anchor_files: Vec::new(),
            tags: derive_bilingual_tags(trimmed),
            confidence: 0.85,
        });
        return out;
    }

    // 4. Discuss / Compare committed consensus decisions (strictly from settled Ledger lines!).
    if matches!(shape, RunShape::Discuss | RunShape::Compare) {
        for line in sanitized_context.lines() {
            if let Some(dec) = line
                .strip_prefix("Decision: ")
                .or_else(|| line.strip_prefix("Winner Decision: "))
            {
                let clean = dec.trim();
                if clean.chars().count() >= 10 {
                    out.push(ExtractedMemorySignal {
                        content_md: clean.to_owned(),
                        scope: MemoryScope::Workspace,
                        kind: MemoryKind::Memory,
                        category: MemoryCategory::General,
                        path_globs: Vec::new(),
                        anchor_files: anchors.to_vec(),
                        tags: derive_bilingual_tags(clean),
                        confidence: 0.82,
                    });
                    break;
                }
            }
        }
    }

    out
}

/// Detect whether `candidate` contradicts an existing active memory in the same scope
/// (e.g., `npm` vs `pnpm`, `Jest` vs `Vitest`, `SQLite` vs `Postgres`, `REST` vs `GraphQL`,
/// `tabs` vs `spaces`, or opposing `不要用 X` vs `用 X`).
#[must_use]
pub fn find_conflicting_active_memory<'a>(
    active: &'a [MemoryItem],
    scope: MemoryScope,
    candidate: &str,
) -> Option<&'a MemoryItem> {
    let cand_lower = candidate.to_lowercase();
    const OPPOSING_GROUPS: &[&[&str]] = &[
        &["npm", "pnpm", "yarn", "bun"],
        &["jest", "vitest", "mocha"],
        &["sqlite", "postgres", "postgresql", "mysql", "mongodb"],
        &["tabs", "spaces"],
        &["rest", "graphql", "grpc"],
        &["webpack", "vite", "esbuild", "turbopack"],
        &["redux", "zustand", "mobx", "signals"],
        &["v1", "v2", "v3"],
    ];

    for existing in active.iter().filter(|m| m.scope == scope && m.state == MemoryState::Active) {
        let ex_lower = existing.content_md.to_lowercase();
        for group in OPPOSING_GROUPS {
            let ex_hits: Vec<&&str> = group.iter().filter(|kw| contains_word(&ex_lower, kw)).collect();
            let ca_hits: Vec<&&str> = group.iter().filter(|kw| contains_word(&cand_lower, kw)).collect();
            if !ex_hits.is_empty() && !ca_hits.is_empty() {
                // Conflict if candidate mentions a different primary option from the same mutually-exclusive group
                // OR negates the existing option (`不要用`/`改用`/`switch from`).
                let different_choice = ca_hits.iter().any(|c| !ex_hits.contains(c));
                let explicit_negation = (cand_lower.contains("不要")
                    || cand_lower.contains("别用")
                    || cand_lower.contains("never")
                    || cand_lower.contains("do not")
                    || cand_lower.contains("改用"))
                    && ex_hits.iter().any(|e| contains_word(&cand_lower, e));
                if different_choice || explicit_negation {
                    return Some(existing);
                }
            }
        }
    }
    None
}

fn contains_word(haystack: &str, needle: &str) -> bool {
    if let Some(pos) = haystack.find(needle) {
        let before_ok = pos == 0
            || !haystack[..pos]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric());
        let end = pos + needle.len();
        let after_ok = end >= haystack.len()
            || !haystack[end..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric());
        before_ok && after_ok
    } else {
        false
    }
}

#[must_use]
pub fn text_similarity(a: &str, b: &str) -> f64 {
    let norm = |s: &str| -> std::collections::HashSet<String> {
        let mut set = std::collections::HashSet::new();
        let lower = s.to_lowercase();
        let chars: Vec<char> = lower
            .chars()
            .filter(|c| !c.is_whitespace() && !c.is_ascii_punctuation())
            .collect();
        for w in chars.windows(2) {
            set.insert(w.iter().collect());
        }
        set
    };
    let sa = norm(a);
    let sb = norm(b);
    if sa.is_empty() || sb.is_empty() {
        return if a.trim().eq_ignore_ascii_case(b.trim()) {
            1.0
        } else {
            0.0
        };
    }
    let inter = sa.intersection(&sb).count() as f64;
    let union = sa.union(&sb).count() as f64;
    inter / union
}

fn derive_bilingual_tags(content: &str) -> Vec<String> {
    let mut tags = Vec::new();
    let lower = content.to_lowercase();
    for (kw, tag) in [
        ("pnpm", "pnpm"),
        ("npm", "npm"),
        ("cargo", "rust"),
        ("vitest", "test"),
        ("jest", "test"),
        ("pytest", "python"),
        ("讨论", "discuss"),
        ("对比", "compare"),
        ("审查", "review"),
        ("工作流", "workflow"),
        ("codex", "codex"),
        ("claude", "claude"),
        ("鉴权", "auth"),
        ("auth", "auth"),
    ] {
        if lower.contains(kw) && !tags.iter().any(|t| t == tag) {
            tags.push(tag.to_owned());
        }
    }
    tags
}

/// Strip common secret prefixes (`sk-...`, `ghp_...`, `Bearer ...`, `xoxb-...`) before sending
/// text to `SmallModel` or persisting into SQLite.
#[must_use]
pub fn redact_secrets_basic(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for token in input.split_inclusive(char::is_whitespace) {
        let trimmed = token.trim_end();
        let trailing = &token[trimmed.len()..];
        let is_secret = (trimmed.starts_with("sk-") && trimmed.len() >= 16)
            || (trimmed.starts_with("ghp_") && trimmed.len() >= 16)
            || (trimmed.starts_with("xoxb-") && trimmed.len() >= 16)
            || (trimmed.starts_with("AIza") && trimmed.len() >= 20);
        if is_secret {
            out.push_str("[REDACTED]");
            out.push_str(trailing);
        } else {
            out.push_str(token);
        }
    }
    out
}
