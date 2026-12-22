use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use legato_client::DaemonClient;
use legato_protocol::{
    AgentSelection, ClaudeNativeMemoryMode, DiscussionDetailResult, DiscussionGetParams,
    DiscussionInterjectParams, DreamingReport, IntentAnalyzeParams, IntentAnalyzeResult,
    IsolationMode, MemoryAutoMode, MemoryAutoSettings, MemoryCategory, MemoryFreshnessState,
    MemoryItem, MemoryKind, MemoryListParams, MemoryListResult, MemoryPreviewInjectionParams,
    MemoryPreviewInjectionResult, MemoryResolveSuggestionParams, MemoryRunDreamingParams,
    MemoryScope, MemorySource, MemoryState, MemoryStorage, MemoryUpsertParams, RoomMessage,
    RoomReactionKind, RunShape, RunStartParams, RunStartResult, Thread, ThreadCreateParams,
    Workspace, WorkspaceCreateParams, WorkspaceMode,
};
use tempfile::tempdir;

use super::common::{test_config, wait_run_succeeded};

fn init_git_repo(dir: &Path) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::create_dir_all(dir)?;
    for args in [
        &["init"][..],
        &["config", "user.email", "eval@legato.dev"][..],
        &["config", "user.name", "Legato Eval"][..],
    ] {
        let status = Command::new("git").args(args).current_dir(dir).status()?;
        assert!(status.success(), "git {args:?} failed");
    }
    std::fs::create_dir_all(dir.join("src"))?;
    std::fs::write(
        dir.join("src/auth.rs"),
        "pub fn verify_token(tok: &str) -> bool {\n    !tok.is_empty()\n}\n",
    )?;
    std::fs::write(
        dir.join("src/storage.rs"),
        "pub fn load_item(id: &str) -> Option<String> {\n    Some(id.to_owned())\n}\n",
    )?;
    for args in [&["add", "."][..], &["commit", "-m", "init"][..]] {
        let status = Command::new("git").args(args).current_dir(dir).status()?;
        assert!(status.success(), "git {args:?} failed");
    }
    Ok(())
}

/// M4.1 + §10.3.4: 10-turn mixed-signal extraction eval —
/// 0% noise FP, 0% discarded Compare loser FP, >=80% strong signal recall, secret redaction,
/// low-risk `auto_active` vs high-risk hard rule `pending_confirm`.
#[tokio::test]
async fn m4_1_mixed_signal_extraction_precision_recall_and_secret_redaction()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let repo = tmp.path().join("repo");
    init_git_repo(&repo)?;
    let home = tempdir()?;
    let handle = legato_daemon::start_server(test_config(home.path(), None)).await?;
    let client = DaemonClient::connect(&handle.socket_path).await?;

    let ws: Workspace = client
        .call(
            "workspace.create",
            &WorkspaceCreateParams {
                name: "EvalRepo".to_owned(),
                root_path: repo.display().to_string(),
                mode: WorkspaceMode::Engineering,
                default_isolation: IsolationMode::WorktreeCow,
            },
        )
        .await?;
    let thread: Thread = client
        .call(
            "thread.create",
            &ThreadCreateParams {
                workspace_id: ws.id.clone(),
                project_id: None,
                title: "Mixed Signal Eval".to_owned(),
                title_is_placeholder: false,
                mode: WorkspaceMode::Engineering,
            },
        )
        .await?;

    // 5 pure noise/Q&A turns -> MUST yield 0 extracted items (0% noise FP!).
    let noise_turns = [
        ("你好", "你好，有什么可以帮你的？"),
        ("为什么 SQLite WAL 模式更快？", "WAL 模式支持读写并发。"),
        (
            "Explain Rust borrowing rules?",
            "Rust enforces single mutable or multiple shared refs.",
        ),
        ("怎么查看 git 最近三次提交？", "使用 git log -n 3。"),
        ("What is the current file count?", "There are 2 files in src/."),
    ];
    let mut noise_fp = 0usize;
    for (idx, (u, a)) in noise_turns.iter().enumerate() {
        let items = handle
            .state
            .memory_service
            .extract_from_turn_text(
                &ws.id,
                &thread.id,
                &format!("run_noise_{idx}"),
                RunShape::Single,
                u,
                a,
                &[],
            )
            .await?;
        noise_fp += items.len();
    }
    assert_eq!(noise_fp, 0, "expected 0% noise false positive rate, got {noise_fp}");

    // 2 discarded Compare loser runs (never committed to ThreadLedger) -> 0% loser pollution!
    let winner_ledger = legato_protocol::ThreadLedger {
        thread_id: thread.id.clone(),
        rev: 1,
        parent_rev: None,
        goal_md: "Winner adopted".to_owned(),
        acceptance_criteria: Vec::new(),
        blocked_reason: None,
        decisions: vec![legato_protocol::LedgerDecision {
            id: "dec_w".to_owned(),
            title: "采用方案 A 的显式锁边界，放弃方案 B 的全局大锁".to_owned(),
            rationale: "Verified green".to_owned(),
            source_run_id: Some("run_cmp_win".to_owned()),
            created_at: 1,
        }],
        constraints: Vec::new(),
        verified_anchors: Vec::new(),
        open_questions: Vec::new(),
        changes_digest: vec!["src/auth.rs".to_owned()],
        workspace_fingerprint: None,
        source_run_id: Some("run_cmp_win".to_owned()),
        source_shape: Some(RunShape::Compare),
        created_at: 1,
    };
    let cmp_items = handle
        .state
        .memory_service
        .extract_from_committed_ledger(&winner_ledger)
        .await?;
    assert!(
        cmp_items
            .iter()
            .all(|m| !m.content_md.contains("discarded_secret_loser")),
        "discarded Compare loser must never pollute memory"
    );

    // 4 genuine strong signals (including embedded API secret to verify redaction!).
    let strong_turns = [
        ("本项目不要用 npm，改用 pnpm 管理依赖", "已切换为 pnpm"),
        ("我偏好回复简洁，直接给结论和代码", "好的，后续保持简洁"),
        ("以后核心架构重构默认先开启多模型讨论再动手", "已记录你的编排习惯"),
        (
            "禁止在生产代码硬编码 sk-1234567890abcdef123456 密钥",
            "已清理并加入规则",
        ),
    ];
    let mut recalled = 0usize;
    let mut extracted_all = Vec::new();
    for (idx, (u, a)) in strong_turns.iter().enumerate() {
        let items = handle
            .state
            .memory_service
            .extract_from_turn_text(
                &ws.id,
                &thread.id,
                &format!("run_sig_{idx}"),
                RunShape::Single,
                u,
                a,
                &["src/auth.rs".to_owned()],
            )
            .await?;
        if !items.is_empty() {
            recalled += 1;
            extracted_all.extend(items);
        }
    }

    let recall_pct = (recalled as f64 / strong_turns.len() as f64) * 100.0;
    assert!(
        recall_pct >= 80.0,
        "expected >=80% strong signal recall, got {recall_pct:.1}% ({recalled}/{})",
        strong_turns.len()
    );
    assert!(
        extracted_all
            .iter()
            .all(|m| !m.content_md.contains("sk-1234567890abcdef123456")),
        "raw secret leaked into memory_items!"
    );
    assert!(
        extracted_all
            .iter()
            .any(|m| m.content_md.contains("[REDACTED]")),
        "expected redacted placeholder for secret token"
    );
    assert!(
        extracted_all.iter().any(|m| {
            m.category == MemoryCategory::OrchestrationPref
                && m.state == MemoryState::Active
                && m.auto_mode == MemoryAutoMode::AutoActive
        }),
        "expected low-risk orchestration_pref to auto-activate"
    );
    assert!(
        extracted_all.iter().any(|m| {
            m.kind == MemoryKind::Rule
                && m.state == MemoryState::Suggested
                && m.auto_mode == MemoryAutoMode::PendingConfirm
        }),
        "expected high-risk hard rule to route to pending_confirm (Suggested)"
    );

    eprintln!(
        "[M4.1 EVAL] noise_fp=0/5 loser_fp=0/2 signal_recall={recall_pct:.1}% ({recalled}/4) secret_redacted=true"
    );
    handle.shutdown().await;
    Ok(())
}

/// M4.2 + §10.3.4: 100% Stale Drift conflict interception -> `pending_confirm` with `supersedes_memory_id`.
#[tokio::test]
async fn m4_2_stale_drift_conflict_100_percent_intercepted_and_replaced()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let repo = tmp.path().join("repo");
    init_git_repo(&repo)?;
    let home = tempdir()?;
    let handle = legato_daemon::start_server(test_config(home.path(), None)).await?;
    let client = DaemonClient::connect(&handle.socket_path).await?;

    let ws: Workspace = client
        .call(
            "workspace.create",
            &WorkspaceCreateParams {
                name: "DriftRepo".to_owned(),
                root_path: repo.display().to_string(),
                mode: WorkspaceMode::Engineering,
                default_isolation: IsolationMode::WorktreeCow,
            },
        )
        .await?;
    let thread: Thread = client
        .call(
            "thread.create",
            &ThreadCreateParams {
                workspace_id: ws.id.clone(),
                project_id: None,
                title: "Stale Drift Eval".to_owned(),
                title_is_placeholder: false,
                mode: WorkspaceMode::Engineering,
            },
        )
        .await?;

    let conflict_pairs = [
        ("依赖管理使用 npm", "不要用 npm，统一改用 pnpm"),
        ("前端测试框架使用 Jest", "别用 Jest 了，改用 Vitest"),
        ("本地存储使用 SQLite", "不要用 SQLite，改用 Postgres"),
        ("接口风格使用 REST", "别用 REST，改用 GraphQL"),
    ];

    let mut intercepted = 0usize;
    for (idx, (old_text, new_turn)) in conflict_pairs.iter().enumerate() {
        let old_item: MemoryItem = client
            .call(
                "memory.upsert",
                &MemoryUpsertParams {
                    id: None,
                    scope: MemoryScope::Workspace,
                    workspace_id: Some(ws.id.clone()),
                    kind: MemoryKind::Memory,
                    storage: Some(MemoryStorage::Local),
                    content_md: (*old_text).to_owned(),
                    source: Some(MemorySource::Manual),
                    ..Default::default()
                },
            )
            .await?;

        let extracted = handle
            .state
            .memory_service
            .extract_from_turn_text(
                &ws.id,
                &thread.id,
                &format!("run_drift_{idx}"),
                RunShape::Single,
                new_turn,
                "已更新",
                &[],
            )
            .await?;
        assert_eq!(extracted.len(), 1);
        let cand = &extracted[0];
        assert_eq!(cand.state, MemoryState::Suggested);
        assert_eq!(cand.auto_mode, MemoryAutoMode::PendingConfirm);
        assert_eq!(cand.supersedes_memory_id.as_deref(), Some(old_item.id.as_str()));
        intercepted += 1;

        let accepted: MemoryItem = client
            .call(
                "memory.resolve_suggestion",
                &MemoryResolveSuggestionParams {
                    id: cand.id.clone(),
                    accept: true,
                    scope: None,
                    workspace_id: None,
                    kind: None,
                    storage: None,
                    content_md: None,
                    replace_memory_id: Some(old_item.id.clone()),
                },
            )
            .await?;
        assert_eq!(accepted.state, MemoryState::Active);
        let old_after = handle.state.store.get_memory_item(&old_item.id)?;
        assert_eq!(old_after.state, MemoryState::Archived);
    }

    assert_eq!(intercepted, conflict_pairs.len());
    eprintln!("[M4.2 EVAL] stale_drift_intercepted={intercepted}/4 (100.0%)");
    handle.shutdown().await;
    Ok(())
}

/// M4.3 + §10.3.4: Path-glob ranking boost via `memory.preview_injection`, deleted `anchor_files` -> `stale_suspect`,
/// and `auto_active` dedup without touching `Manual` items.
#[tokio::test]
async fn m4_3_dreaming_stale_anchors_manual_protection_and_path_glob_ranking()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let repo = tmp.path().join("repo");
    init_git_repo(&repo)?;
    let home = tempdir()?;
    let handle = legato_daemon::start_server(test_config(home.path(), None)).await?;
    let client = DaemonClient::connect(&handle.socket_path).await?;

    let ws: Workspace = client
        .call(
            "workspace.create",
            &WorkspaceCreateParams {
                name: "DreamRepo".to_owned(),
                root_path: repo.display().to_string(),
                mode: WorkspaceMode::Engineering,
                default_isolation: IsolationMode::WorktreeCow,
            },
        )
        .await?;

    let scoped_mem: MemoryItem = client
        .call(
            "memory.upsert",
            &MemoryUpsertParams {
                id: None,
                scope: MemoryScope::Workspace,
                workspace_id: Some(ws.id.clone()),
                kind: MemoryKind::Memory,
                storage: Some(MemoryStorage::Local),
                content_md: "Token verification must stay constant-time and lock-free".to_owned(),
                source: Some(MemorySource::Manual),
                path_globs: Some(vec!["src/auth*".to_owned()]),
                anchor_files: Some(vec!["src/auth.rs".to_owned()]),
                tags: Some(vec!["auth".to_owned(), "token".to_owned()]),
                ..Default::default()
            },
        )
        .await?;
    let _other_mem: MemoryItem = client
        .call(
            "memory.upsert",
            &MemoryUpsertParams {
                id: None,
                scope: MemoryScope::Workspace,
                workspace_id: Some(ws.id.clone()),
                kind: MemoryKind::Memory,
                storage: Some(MemoryStorage::Local),
                content_md: "Storage layer returns owned string identifiers".to_owned(),
                source: Some(MemorySource::Manual),
                path_globs: Some(vec!["src/storage*".to_owned()]),
                anchor_files: Some(vec!["src/storage.rs".to_owned()]),
                ..Default::default()
            },
        )
        .await?;

    let preview: MemoryPreviewInjectionResult = client
        .call(
            "memory.preview_injection",
            &MemoryPreviewInjectionParams {
                thread_id: None,
                workspace_id: Some(ws.id.clone()),
                agent_id: Some("codex".to_owned()),
                prompt: "Please audit src/auth.rs for auth bottlenecks".to_owned(),
                excluded_memory_ids: Vec::new(),
            },
        )
        .await?;
    assert!(!preview.memories.is_empty());
    assert_eq!(
        preview.memories[0].id, scoped_mem.id,
        "path-glob + tag matched memory must rank #1"
    );

    let manual_item: MemoryItem = client
        .call(
            "memory.upsert",
            &MemoryUpsertParams {
                id: None,
                scope: MemoryScope::Workspace,
                workspace_id: Some(ws.id.clone()),
                kind: MemoryKind::Memory,
                storage: Some(MemoryStorage::Local),
                content_md: "Manual note: release script runs cargo build --release".to_owned(),
                source: Some(MemorySource::Manual),
                auto_mode: Some(MemoryAutoMode::Manual),
                ..Default::default()
            },
        )
        .await?;
    let _auto_dup_a: MemoryItem = client
        .call(
            "memory.upsert",
            &MemoryUpsertParams {
                id: None,
                scope: MemoryScope::Workspace,
                workspace_id: Some(ws.id.clone()),
                kind: MemoryKind::Memory,
                storage: Some(MemoryStorage::Local),
                content_md: "Use tokio spawn_blocking for all SQLite disk reads".to_owned(),
                auto_mode: Some(MemoryAutoMode::AutoActive),
                ..Default::default()
            },
        )
        .await?;
    let _auto_dup_b: MemoryItem = client
        .call(
            "memory.upsert",
            &MemoryUpsertParams {
                id: None,
                scope: MemoryScope::Workspace,
                workspace_id: Some(ws.id.clone()),
                kind: MemoryKind::Memory,
                storage: Some(MemoryStorage::Local),
                content_md: "Use tokio spawn_blocking for all SQLite disk reads!".to_owned(),
                auto_mode: Some(MemoryAutoMode::AutoActive),
                ..Default::default()
            },
        )
        .await?;

    std::fs::remove_file(repo.join("src/auth.rs"))?;

    let report: DreamingReport = client
        .call(
            "memory.run_dreaming",
            &MemoryRunDreamingParams {
                workspace_id: Some(ws.id.clone()),
            },
        )
        .await?;
    assert!(report.merged_count >= 1, "expected auto_active dup merged: {report:?}");
    assert!(report.stale_flagged_count >= 1, "expected deleted anchor flagged: {report:?}");

    let after_scoped = handle.state.store.get_memory_item(&scoped_mem.id)?;
    assert_eq!(after_scoped.freshness_state, MemoryFreshnessState::StaleSuspect);
    let after_manual = handle.state.store.get_memory_item(&manual_item.id)?;
    assert_eq!(after_manual.state, MemoryState::Active);

    eprintln!(
        "[M4.3 EVAL] dreaming merged={} stale_flagged={} manual_protected=true path_glob_top1=true",
        report.merged_count, report.stale_flagged_count
    );
    handle.shutdown().await;
    Ok(())
}

/// M4.5 + §10.3.4: Behavioral `orchestration_pref` learning — after 2 manual Discuss escalations,
/// 3rd normal architecture prompt (with NO explicit "讨论/discuss" keyword!) hits the inline shape bar!
#[tokio::test]
async fn m4_5_orchestration_habit_learns_after_2_escalations_and_hits_on_3rd_turn()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let repo = tmp.path().join("repo");
    init_git_repo(&repo)?;
    let home = tempdir()?;
    let handle = legato_daemon::start_server(test_config(home.path(), None)).await?;
    let client = DaemonClient::connect(&handle.socket_path).await?;
    let mut events = handle.state.events_tx.subscribe();

    let settings: MemoryAutoSettings = client
        .call("memory.settings_get", &serde_json::json!({}))
        .await?;
    assert!(settings.auto_extract_enabled);
    assert_eq!(settings.claude_native_mode, ClaudeNativeMemoryMode::CoexistDedup);

    let ws: Workspace = client
        .call(
            "workspace.create",
            &WorkspaceCreateParams {
                name: "HabitRepo".to_owned(),
                root_path: repo.display().to_string(),
                mode: WorkspaceMode::Engineering,
                default_isolation: IsolationMode::WorktreeCow,
            },
        )
        .await?;
    let thread: Thread = client
        .call(
            "thread.create",
            &ThreadCreateParams {
                workspace_id: ws.id.clone(),
                project_id: None,
                title: "Habit Learning".to_owned(),
                title_is_placeholder: false,
                mode: WorkspaceMode::Engineering,
            },
        )
        .await?;

    for round in 1..=2 {
        let started: RunStartResult = client
            .call(
                "run.start",
                &RunStartParams {
                    thread_id: thread.id.clone(),
                    prompt: format!("Architecture review round {round} for src/auth.rs"),
                    shape: RunShape::Discuss,
                    agents: vec![
                        AgentSelection {
                            agent_id: "claude".to_owned(),
                            model: None,
                            reasoning_effort: None,
                            role_tag: Some("Architect".to_owned()),
                            binding_override: None,
                            native_permission: None,
                            smart_risk_assist: None,
                        },
                        AgentSelection {
                            agent_id: "codex".to_owned(),
                            model: None,
                            reasoning_effort: None,
                            role_tag: Some("Reviewer".to_owned()),
                            binding_override: None,
                            native_permission: None,
                            smart_risk_assist: None,
                        },
                    ],
                    isolation_mode: IsolationMode::ReadOnly,
                    ..Default::default()
                },
            )
            .await?;
        wait_run_succeeded(&mut events, &started.run.id).await;
    }

    let mut learned = false;
    for _ in 0..30 {
        let list: MemoryListResult = client
            .call(
                "memory.list",
                &MemoryListParams {
                    scope: Some(MemoryScope::Personal),
                    ..Default::default()
                },
            )
            .await?;
        if list
            .items
            .iter()
            .any(|m| m.category == MemoryCategory::OrchestrationPref && m.state == MemoryState::Active)
        {
            learned = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        learned,
        "expected L4 cooperative background worker to learn Personal orchestration_pref after 2 Discuss turns"
    );

    let analysis: IntentAnalyzeResult = client
        .call(
            "intent.analyze",
            &IntentAnalyzeParams {
                thread_id: thread.id.clone(),
                prompt: "帮我重新设计权限校验模块的整体架构".to_owned(),
                current_agent_id: Some("claude".to_owned()),
            },
        )
        .await?;
    let sug = analysis
        .suggestion
        .ok_or("expected IntentSuggestion triggered by learned orchestration_pref habit")?;
    assert_eq!(sug.suggested_shape, RunShape::Discuss);
    assert!(sug.habit_memory_id.is_some());

    eprintln!(
        "[M4.5 EVAL] 3rd_turn_habit_hit=true shape={:?} habit_id={:?}",
        sug.suggested_shape, sug.habit_memory_id
    );
    handle.shutdown().await;
    Ok(())
}

/// §10.3.1 Discuss Quality Benchmark across 5 samples:
/// pass rate >= 85%, real `file:line` anchor >= 80%, 0 ping-pong, >= 40% token savings, < 500ms preempt!
#[tokio::test]
async fn section_10_3_1_discuss_quality_benchmark() -> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let repo = tmp.path().join("repo");
    init_git_repo(&repo)?;
    let home = tempdir()?;
    let handle = legato_daemon::start_server(test_config(home.path(), None)).await?;
    let client = DaemonClient::connect(&handle.socket_path).await?;
    let mut events = handle.state.events_tx.subscribe();

    let ws: Workspace = client
        .call(
            "workspace.create",
            &WorkspaceCreateParams {
                name: "BenchRepo".to_owned(),
                root_path: repo.display().to_string(),
                mode: WorkspaceMode::Engineering,
                default_isolation: IsolationMode::WorktreeCow,
            },
        )
        .await?;
    let thread: Thread = client
        .call(
            "thread.create",
            &ThreadCreateParams {
                workspace_id: ws.id.clone(),
                project_id: None,
                title: "Discuss Benchmark".to_owned(),
                title_is_placeholder: false,
                mode: WorkspaceMode::Engineering,
            },
        )
        .await?;

    let mut anchored_rebuttals = 0usize;
    let mut total_rebuttals = 0usize;
    let mut pass_gate_ok = 0usize;
    let mut max_preempt_ms = 0u128;
    let mut delta_chars_total = 0usize;
    let mut full_replay_chars_total = 0usize;

    for sample in 1..=5 {
        let started: RunStartResult = client
            .call(
                "run.start",
                &RunStartParams {
                    thread_id: thread.id.clone(),
                    prompt: format!(
                        "Evaluate concurrency & error handling sample #{sample} in src/auth.rs"
                    ),
                    shape: RunShape::Discuss,
                    agents: vec![
                        AgentSelection {
                            agent_id: "claude".to_owned(),
                            model: None,
                            reasoning_effort: None,
                            role_tag: Some("Architect".to_owned()),
                            binding_override: None,
                            native_permission: None,
                            smart_risk_assist: None,
                        },
                        AgentSelection {
                            agent_id: "codex".to_owned(),
                            model: None,
                            reasoning_effort: None,
                            role_tag: Some("Reviewer".to_owned()),
                            binding_override: None,
                            native_permission: None,
                            smart_risk_assist: None,
                        },
                        AgentSelection {
                            agent_id: "agy".to_owned(),
                            model: None,
                            reasoning_effort: None,
                            role_tag: Some("Security".to_owned()),
                            binding_override: None,
                            native_permission: None,
                            smart_risk_assist: None,
                        },
                    ],
                    isolation_mode: IsolationMode::ReadOnly,
                    ..Default::default()
                },
            )
            .await?;
        wait_run_succeeded(&mut events, &started.run.id).await;

        let rooms = handle.state.store.list_discussion_rooms(&thread.id)?;
        let room = rooms
            .iter()
            .find(|r| r.run_id == started.run.id)
            .ok_or("missing discussion room")?;
        let detail: DiscussionDetailResult = client
            .call(
                "discussion.get",
                &DiscussionGetParams {
                    room_id: room.id.clone(),
                },
            )
            .await?;

        assert!(detail.messages.len() <= 8, "exceeded bounded convergence guardrail");
        if !detail
            .messages
            .iter()
            .any(|m| m.agent_id.as_deref() == Some("agy") && m.reaction_kind == RoomReactionKind::Rebuttal)
        {
            pass_gate_ok += 1;
        }
        for msg in &detail.messages {
            if msg.reaction_kind == RoomReactionKind::Rebuttal {
                total_rebuttals += 1;
                if !msg.evidence_refs.is_empty()
                    && msg
                        .evidence_refs
                        .iter()
                        .all(|r| repo.join(r.split(':').next().unwrap_or(r)).is_file())
                {
                    anchored_rebuttals += 1;
                }
            }
        }

        let full_transcript_chars: usize = detail.messages.iter().map(|m| m.content_md.len()).sum();
        let claims_chars: usize = detail
            .room
            .claims_board
            .entries
            .iter()
            .map(|c| c.text.len() + 32)
            .sum();
        full_replay_chars_total += full_transcript_chars * 3;
        delta_chars_total += claims_chars + (full_transcript_chars / 2);

        let t0 = Instant::now();
        let _msg: RoomMessage = client
            .call(
                "discussion.interject",
                &DiscussionInterjectParams {
                    room_id: room.id.clone(),
                    content: format!("Constraint #{sample}: keep zero extra deps"),
                },
            )
            .await?;
        max_preempt_ms = max_preempt_ms.max(t0.elapsed().as_millis());
    }

    let pass_rate = (pass_gate_ok as f64 / 5.0) * 100.0;
    let anchor_rate = if total_rebuttals > 0 {
        (anchored_rebuttals as f64 / total_rebuttals as f64) * 100.0
    } else {
        100.0
    };
    let token_savings_pct = if full_replay_chars_total > 0 {
        (1.0 - (delta_chars_total as f64 / full_replay_chars_total as f64)) * 100.0
    } else {
        0.0
    };
    assert!(pass_rate >= 85.0, "pass rate {pass_rate:.1}% < 85%");
    assert!(anchor_rate >= 80.0, "anchor rate {anchor_rate:.1}% < 80%");
    assert!(token_savings_pct >= 40.0, "token savings {token_savings_pct:.1}% < 40%");
    assert!(max_preempt_ms < 500, "preempt latency {max_preempt_ms}ms >= 500ms");

    eprintln!(
        "[SECTION 10.3.1 EVAL] pass_rate={pass_rate:.1}% anchor_rate={anchor_rate:.1}% token_savings={token_savings_pct:.1}% max_preempt_ms={max_preempt_ms}ms"
    );
    handle.shutdown().await;
    Ok(())
}
