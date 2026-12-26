use super::*;
use crate::infra::small_model::test_support::{TestResult, daemon};
use legato_client::DaemonClient;
use legato_protocol::{NodeKind, RunActivityEvent, RunDeltaEvent, RunShape};
use serde_json::{Value, json};
use std::time::Duration;
use tempfile::tempdir;

fn action(id: &str, call: Option<&str>, done: bool) -> TestResult<RunActivityEvent> {
    Ok(serde_json::from_value(
        json!({"id":id,"tool_call_id":call,"run_id":"r","thread_id":"t","node_id":"n","kind":if done{"tool_finished"}else{"tool_started"},"label":if done{"commandExecution"}else{"Shell"},"command":"cargo test --token private","status":if done{"failed"}else{"running"},"created_at":3}),
    )?)
}

#[test]
fn interleaved_calls_and_duplicate_starts_never_steal_receipts() -> TestResult {
    let mut b = Board::default();
    for (id, call, done) in [
        ("1", "x", false),
        ("2", "x", false),
        ("3", "y", false),
        ("4", "y", true),
        ("5", "y", false),
    ] {
        b.observe(&PushEvent::RunActivity(action(id, Some(call), done)?), true);
    }
    assert_eq!(b.facts.len(), 2);
    assert_eq!(b.facts["t1"].status, "running");
    assert_eq!(b.facts["t2"].status, "failed");
    assert_eq!(b.view(1, false).pending[0].status, "failed");
    b.drain_local();
    let mut retry = action("6", Some("y"), false)?;
    retry.attempt_count = Some(2);
    b.observe(&PushEvent::RunActivity(retry), false);
    b.observe(
        &PushEvent::RunActivity(action("7", Some("y"), true)?),
        false,
    );
    assert_eq!(b.facts["t3"].status, "running");
    for done in [true, false] {
        b.observe(
            &PushEvent::RunActivity(action(if done { "8" } else { "9" }, None, done)?),
            false,
        );
    }
    assert_eq!(b.facts.len(), 5);
    assert!(!serde_json::to_string(&b.view(1, true))?.contains("private"));
    Ok(())
}

#[test]
fn five_mixed_frames_keep_facts_separate() -> TestResult {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/mixed.json"))?;
    let mut board = Board::default();
    for (i, row) in fixture["frames"]
        .as_array()
        .ok_or("frames")?
        .iter()
        .enumerate()
    {
        if i == 0 || i == 4 {
            board.observe(
                &PushEvent::RunActivity(action("1", Some("x"), i == 4)?),
                true,
            );
            if i == 0 {
                board.cards[0].objects[0].id = "test".into();
            }
        } else {
            board.note("n", row["event"]["text"].as_str().ok_or("text")?, true);
            let s = board.pending.pop_front().ok_or("missing step")?;
            assert!(board.place(&s, Some(serde_json::from_value(row["decision"].clone())?)));
        }
    }
    assert_eq!(board.cards.len(), 1);
    let c = &board.cards[0];
    let mid = c.objects.iter().find(|o| o.id == "mid").ok_or("marker")?;
    assert_eq!(mid.at["above"], "n6");
    assert!(mid.illustration);
    assert_eq!(board.facts["t1"].status, "failed");
    Ok(())
}

#[test]
fn invalid_step_is_atomic_and_cannot_forge_a_receipt() -> TestResult {
    let mut b = Board::default();
    b.observe(
        &PushEvent::RunActivity(action("1", Some("a"), false)?),
        false,
    );
    for bad in [
        json!({"op":"add","id":"x","shape":"rect","source":"missing"}),
        json!({"op":"add","id":"x","shape":"rect","source":"t1","role":"illustration"}),
        json!({"op":"add","id":"x","shape":"text","role":"illustration","label":"<svg>"}),
        json!({"op":"add","id":"x","shape":"path","parent":"g","segments":[["M",2001,0]]}),
        json!({"op":"connect","id":"x","from":"g","to":"fact_t1","relation":"depends_on"}),
    ] {
        b.note("n", &format!("新说明 {}", b.facts.len()), true);
        let s = b.pending.pop_front().ok_or("step")?;
        let d = json!({"step_id":s.id,"action":"extend","evidence_ids":[s.evidence],
        "operations":[{"op":"add","shape":"group","layout":"plane","role":"illustration","id":"g"},bad]});
        assert!(!b.place(&s, Some(serde_json::from_value(d)?)));
        assert!(!b.cards[0].objects.iter().any(|o| o.id == "g"));
    }
    assert!(!model::safe_label("测试通过", 50));
    assert!(!model::clean("API_KEY=test-secret", 100).contains("test-secret"));
    Ok(())
}

fn seed(db: &Store) -> TestResult<(String, String, String)> {
    seed_with_mode(db, None)
}

pub(super) fn seed_with_mode(
    db: &Store,
    mode: Option<bool>,
) -> TestResult<(String, String, String)> {
    let ws = db.create_workspace("board", "/tmp", Default::default(), Default::default())?;
    let t = db.create_thread(&ws.id, None, "board", ws.mode)?;
    let run = db.create_run(
        &t.id,
        RunShape::Single,
        Default::default(),
        "hidden prompt",
        Some("codex"),
        None,
    )?;
    db.append_run_prompt(&t.id, &run.id, "hidden prompt", Some("演示二分查找的原理"))?;
    db.set_thread_active_run(&t.id, Some(&run.id))?;
    if mode.is_some() {
        db.save_run_context(
            &run.id,
            &legato_protocol::RunStartParams {
                board_enabled: mode,
                ..Default::default()
            },
        )?;
    }
    db.update_run_status(&run.id, RunStatus::Running, None, None, None)?;
    let n = db.create_run_node(
        &run.id,
        "answer",
        NodeKind::Agent,
        "检查二分查找",
        Some("codex"),
        None,
        &[],
        None,
    )?;
    if mode.is_some() {
        db.update_run_node(
            &n.id,
            legato_protocol::NodeStatus::Running,
            None,
            None,
            None,
            None,
            None,
        )?;
    }
    Ok((t.id, run.id, n.id))
}

async fn watch(c: &DaemonClient, run: &str, enabled: bool) -> TestResult<Option<BoardView>> {
    let res: RunBoardWatchResult = c
        .call("run.board.watch", &json!({"run_id":run,"enabled":enabled}))
        .await?;
    Ok(res.board)
}

#[tokio::test]
async fn ordinary_codex_watch_does_not_enable_drawing_and_queue_preserves_source() -> TestResult {
    let dir = tempdir()?;
    let h = daemon(dir.path()).await?;
    let db = &h.state.store;
    let (tid, id, _) = seed_with_mode(db, Some(false))?;
    let c = DaemonClient::connect(&h.socket_path).await?;
    let initial = watch(&c, &id, true).await?.ok_or("snapshot")?;
    assert!(initial.native_board && !initial.board_enabled && initial.cards.is_empty());
    let sender = h.state.board_tx.clone();
    let key = id.clone();
    let rejected =
        tokio::spawn(async move { submit_drawing(&sender, &key, Ok(json!({}))).await }).await?;
    assert_eq!(rejected, Err("inactive_board".into()));
    assert_eq!(watch(&c, &id, true).await?, Some(initial));
    let opts = DrawingOptions {
        model: Some("artist".into()),
        reasoning_effort: Some("low".into()),
        binding: None,
    };
    let params = json!({"run_id":id,"drawing":opts});
    let enabled: RunBoardWatchResult = c.call("run.board.enable", &params).await?;
    let enabled = enabled.board.ok_or("missing board")?;
    assert_eq!(enabled.drawing_state, Some(DrawingState::Active));
    let again: RunBoardWatchResult = c.call("run.board.enable", &json!({"run_id":id})).await?;
    assert_eq!(again.board, Some(enabled));
    watch(&c, &id, false).await?;
    let resumed = Session::load(db, &id)?;
    assert!(resumed.drawing.is_some());
    assert_eq!(resumed.board.drawing, Some(opts.clone()));
    let queued = db.enqueue_composer_message(
        &tid,
        "draw",
        Some("draw"),
        &[],
        &[],
        true,
        Some(opts.clone()),
    )?;
    let entry = db.get_queued_thread_message(&queued.id)?;
    assert!(entry.board_enabled);
    assert_eq!(entry.drawing, Some(opts));
    db.enqueue_thread_message(&tid, "ordinary", &[], &[])?;
    let list = db.list_queued_thread_messages(&tid)?;
    assert_eq!(
        list.iter().map(|m| m.board_enabled).collect::<Vec<_>>(),
        [true, false]
    );
    h.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn two_connections_restore_closed_history_and_preserve_user_goal() -> TestResult {
    let dir = tempdir()?;
    let h = daemon(dir.path()).await?;
    let db = &h.state.store;
    let (tid, run, node) = seed(db)?;
    let c = DaemonClient::connect(&h.socket_path).await?;
    let other = DaemonClient::connect(&h.socket_path).await?;
    let mut events = other.subscribe();
    let mut a = action("1", Some("x"), false)?;
    a.run_id = run.clone();
    a.thread_id = tid.clone();
    a.node_id = node;
    h.state.publisher.emit(PushEvent::RunActivity(a.clone()));
    db.record_live_input(&run, "先别提交")?;
    assert_eq!(
        db.board_inputs(&run)?,
        (Some("演示二分查找的原理".into()), Some("先别提交".into()))
    );
    let stamp = db.get_thread(&tid)?.updated_at;
    assert!(db.load_board(&run)?.is_none());
    let initial = watch(&c, &run, true).await?.ok_or("snapshot")?;
    assert_eq!(initial.cards.len(), 1);
    assert_eq!(watch(&other, &run, true).await?, Some(initial.clone()));
    watch(&c, &run, true).await?;
    watch(&c, &run, false).await?;
    a.kind = legato_protocol::RunActivityKind::ToolFinished;
    a.id = "2".into();
    a.status = Some("failed".into());
    h.state.publisher.emit(PushEvent::RunActivity(a));
    let update = tokio::time::timeout(Duration::from_secs(4), async {
        loop {
            if let (0, PushEvent::RunBoardChanged(view)) = events.recv().await? {
                break Ok::<_, broadcast::error::RecvError>(view);
            }
        }
    })
    .await??;
    assert_eq!(update.revision, initial.revision + 1);
    assert_eq!(update.cards[0].facts[0].status, "failed");
    watch(&other, &run, false).await?;
    assert_eq!(
        watch(&c, &run, true).await?.ok_or("missing")?.revision,
        update.revision
    );
    assert_eq!(db.get_thread(&tid)?.updated_at, stamp);
    assert_eq!(Session::load(db, &run)?.board.cards.len(), 1);
    h.shutdown().await;
    Ok(())
}

#[tokio::test]
#[ignore = "uses the signed-in Codex CLI and real quota"]
async fn live_codex_run_board() -> TestResult {
    let dir = tempdir()?;
    let home = dir.path();
    let h = crate::start_server(crate::DaemonConfig {
        home_dir: home.to_owned(),
        socket_path: home.join("live.sock"),
        db_path: home.join("live.db"),
        ws_port: None,
        allow_mock_fallback: false,
        live_cli_execution: true,
        mock_chunk_delay: Duration::ZERO,
    })
    .await?;
    assert!(h.state.gateway.vault.has_no_providers());
    let (thread_id, run_id, node_id) = seed(&h.state.store)?;
    let c = DaemonClient::connect(&h.socket_path).await?;
    let mut events = c.subscribe();
    let _ = watch(&c, &run_id, true).await?;
    let start = Instant::now();
    h.state.publisher.emit(PushEvent::RunDelta(RunDeltaEvent {
        run_id:run_id.clone(),
        thread_id,
        node_id,
        agent_id:Some("codex".into()),
        chunk:"二分查找原理：在有序数组 1、3、5 中查找 5，先比较中点 3，再查右半区。请用三个格子示意。".into(),
        done:true,
    }));
    let result = tokio::time::timeout(Duration::from_secs(18), async {
        loop {
            if let (0, PushEvent::RunBoardChanged(v)) = events.recv().await? {
                eprintln!(
                    "board {:?} {} cards, {} pending",
                    start.elapsed(),
                    v.cards.len(),
                    v.pending.len()
                );
                if !v.cards.is_empty() && v.pending.is_empty() {
                    break Ok::<_, broadcast::error::RecvError>(v);
                }
            }
        }
    })
    .await??;
    let saved = watch(&c, &run_id, true).await?.ok_or("snapshot")?;
    assert_eq!(saved.revision, result.revision);
    let labels = result
        .cards
        .iter()
        .flat_map(|c| &c.objects)
        .filter(|o| o.illustration)
        .map(|o| &o.label)
        .collect::<Vec<_>>();
    eprintln!("Actual Codex drawing {:?} {labels:?}", start.elapsed());
    assert!(
        ["1", "3", "5"]
            .iter()
            .all(|number| labels.iter().any(|label| label.contains(number))),
        "local fallback must never pass the model test"
    );
    // Require accepted, evidence-bound suggestions as well as an illustration.
    let mut session = Session::load(&h.state.store, &run_id)?;
    let mut command = action("2", Some("cmd"), false)?;
    command.command = Some("cargo test binary_search".into());
    session
        .board
        .observe(&PushEvent::RunActivity(command.clone()), true);
    let input = session.ctx.input(&session.board).ok_or("input")?;
    let started = Instant::now();
    let decisions = model::draw(&h.state.small_model, &h.state.store, input).await;
    command.kind = legato_protocol::RunActivityKind::ToolFinished;
    command.status = Some("failed".into());
    session
        .board
        .observe(&PushEvent::RunActivity(command), true);
    let step = session.board.pending.pop_front().ok_or("no action")?;
    let reply = decisions
        .into_iter()
        .next()
        .flatten()
        .ok_or("no decision")?;
    assert!(session.board.place(&step, Some(reply)));
    let view = session.board.view(1, true);
    assert!(
        view.cards
            .iter()
            .flat_map(|c| &c.facts)
            .any(|f| f.id == step.source && f.status == "failed")
    );
    eprintln!("Actual Codex action {:?}", started.elapsed());
    h.shutdown().await;
    Ok(())
}

#[test]
fn permission_status_changes_do_not_duplicate_nodes_and_terminal_runs_stop_work() -> TestResult {
    let db = Store::open_in_memory()?;
    let (_, run, node) = seed(&db)?;
    let mut session = Session::load(&db, &run)?;
    let (tx, _) = mpsc::unbounded_channel();
    session.watchers.insert(Uuid::new_v4(), tx);
    let mut n = db.get_run_node(&node)?;
    n.status = legato_protocol::NodeStatus::Running;
    session.apply(&PushEvent::RunNodeUpdated(n.clone()), true);
    let original = session.board.epoch;
    let mut req = action("1", Some("first"), false)?;
    req.run_epoch = Some(original);
    session.apply(&PushEvent::RunActivity(req.clone()), true);
    assert_eq!(session.board.pending.len(), 1);
    let update = |status| {
        db.update_run_status(&run, status, None, None, None)
            .map(PushEvent::RunUpdated)
    };
    session.apply(&update(RunStatus::WaitingApproval)?, true);
    assert!(session.board.pending.is_empty());
    session.apply(&update(RunStatus::Running)?, true);
    req.tool_call_id = Some("second".into());
    session.apply(&PushEvent::RunActivity(req), true);
    assert_eq!(session.board.pending.len(), 1);
    n.status = legato_protocol::NodeStatus::Cancelled;
    session.apply(&PushEvent::RunNodeUpdated(n.clone()), true);
    session.apply(&update(RunStatus::Cancelled)?, true);
    session.apply(&PushEvent::RunNodeUpdated(n), false);
    assert_eq!(session.board.facts.len(), 3);
    assert!(
        session
            .board
            .facts
            .values()
            .all(|f| f.status == "cancelled")
    );
    assert!(session.board.pending.is_empty());
    Ok(())
}

#[test]
fn old_events_and_private_reasoning_do_not_trigger_draws() -> TestResult {
    let mut s = Session::default();
    s.board.status = RunStatus::Running;
    let (tx, _rx) = mpsc::unbounded_channel();
    s.watchers.insert(Uuid::new_v4(), tx);
    let mut a = action("1", Some("a"), false)?;
    a.kind = legato_protocol::RunActivityKind::ThinkingDelta;
    a.detail = Some("二分查找原理：隐藏的推理不能被引用。".into());
    s.apply(&PushEvent::RunActivity(a), true);
    assert!(s.ctx.input(&s.board).is_none());
    for i in 0..140 {
        let id = i.to_string();
        s.apply(
            &PushEvent::RunActivity(action(&id, Some(&id), false)?),
            false,
        );
    }
    assert!(s.board.pending.is_empty());
    assert_eq!(s.board.facts.len(), 140);
    assert!(s.board.cards.iter().all(|c| c.objects.len() <= OBJECTS));
    let before = s.board.cards.len();
    s.ctx
        .public(&mut s.board, "n", "数组 1, 3, 7 的二分查找原理。", true);
    assert_eq!(s.board.pending.len(), 1);
    s.board.pending.front_mut().ok_or("pending")?.at = Instant::now() - DEADLINE;
    s.finish(Answer {
        run: "r".into(),
        card: s.board.cards.last().map(|c| c.id.clone()),
        steps: vec!["s141".into()],
        decisions: vec![Some(serde_json::from_value(json!({
        "step_id":"s141","evidence_ids":["e141"],"action":"new","title":"late",
        "operations":[{"op":"add","id":"g","shape":"group","role":"illustration"}]}))?)],
    });
    assert_eq!(s.board.cards.len(), before);
    assert!(s.board.pending.is_empty());
    Ok(())
}

#[tokio::test]
async fn replay_pages_interleaved_runs_without_charging_and_restores_the_last_receipt() -> TestResult
{
    let db = Store::open_in_memory()?;
    let (tid, id, nid) = seed(&db)?;
    let other = db
        .create_run(
            &tid,
            RunShape::Single,
            Default::default(),
            "other",
            None,
            None,
        )?
        .id;
    for i in 0..142 {
        let key = i.to_string();
        let mut a = action(&key, Some(&key), false)?;
        a.run_id = id.clone();
        a.node_id = nid.clone();
        a.thread_id = tid.clone();
        let event = PushEvent::RunActivity(a);
        db.persist_push_event(Some(&id), Some(&nid), Some(&tid), &event)?;
        db.persist_push_event(Some(&other), None, None, &event)?;
    }
    let mut s = Session::load(&db, &id)?;
    assert_eq!(s.board.facts.len(), 142);
    assert_eq!(s.seq, db.max_event_seq()?);
    assert!(s.board.pending.is_empty());
    s.save(&db).await?;
    let mut a = action("done", Some("0"), true)?;
    a.run_id = id.clone();
    a.node_id = nid.clone();
    a.thread_id = tid.clone();
    db.persist_push_event(
        Some(&id),
        Some(&nid),
        Some(&tid),
        &PushEvent::RunActivity(a),
    )?;
    let restored = Session::load(&db, &id)?;
    assert_eq!(restored.board.facts.len(), 142);
    assert_eq!(restored.board.facts["t1"].status, "failed");
    assert_eq!(restored.board.facts["t142"].status, "running");
    assert_eq!(restored.board.dirty.len(), 1);
    assert!(restored.board.pending.is_empty());
    assert!(db.load_board(&other)?.is_none());
    Ok(())
}
