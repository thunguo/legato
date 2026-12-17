use crate::{
    continuity::{self, control},
    db::Store,
    tasks,
};
use anyhow::Result;
use rusqlite::params;
use serde_json::{Value, json};
use tempfile::TempDir;
fn setup() -> Result<(TempDir, Store)> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(&dir.path().join("store"))?;
    let project = dir.path().join("project");
    std::fs::create_dir(&project)?;
    db.create("Login", Some(&project))?;
    Ok((dir, db))
}
fn stage(db: &mut Store, text: &str) -> Result<()> {
    db.dispatch(
        1,
        "codex",
        text,
        text,
        true,
        false,
        &json!({"staged":true,"access":"read"}),
    )?;
    Ok(())
}
fn queue(db: &mut Store, t: i64, a: &str) -> Result<Value> {
    let token = db.show(1)?["queue"]["token"].clone();
    control(db, &json!({"session":1,"turn":t,"action":a,"token":token}))
}
#[test]
fn release_only_review_preserves_blocked_fix_and_marks_missing_test() -> Result<()> {
    let (_dir, mut db) = setup()?;
    db.enqueue(1, "claude", "run tests", "run", false, false)?;
    db.claim()?.unwrap();
    db.enqueue(1, "codex", "review", "review", true, false)?;
    db.enqueue(1, "claude", "fix", "fix", true, false)?;
    db.end(1, "unknown", "lost final", true)?;
    assert!(db.claim()?.is_none());
    queue(&mut db, 2, "one")?;
    let j = db.claim()?.unwrap();
    assert_eq!(j.id, 2);
    let plan = db.plan(&j, "test")?;
    assert!(plan.quoted_prompt("review").contains("缺少的测试结论"));
    db.commit(&j, "test", "ok", "reviewed")?;
    assert!(db.claim()?.is_none());
    assert_eq!(db.show(1)?["turns"][2]["state"], "blocked");
    queue(&mut db, 3, "all")?;
    assert_eq!(db.claim()?.unwrap().id, 3);
    Ok(())
}
#[test]
fn reordered_queue_pauses_after_failure_even_with_lower_turn_id() -> Result<()> {
    let (_dir, mut db) = setup()?;
    stage(&mut db, "one")?;
    stage(&mut db, "two")?;
    let token = db.show(1)?["queue"]["token"].clone();
    queue(&mut db, 2, "before")?;
    assert!(
        control(
            &mut db,
            &json!({"session":1,"action":"convert","turn":1,"token":token})
        )
        .is_err()
    );
    queue(&mut db, 2, "all")?;
    assert_eq!(db.claim()?.unwrap().id, 2);
    db.end(2, "failed", "failure", false)?;
    assert!(db.claim()?.is_none());
    assert_eq!(db.show(1)?["turns"][0]["state"], "blocked");
    queue(&mut db, 1, "one")?;
    assert_eq!(db.claim()?.unwrap().id, 1);
    let shown = db.show(1)?;
    assert!(
        shown["turns"][1]["dispatchOrder"].as_i64().unwrap()
            < shown["turns"][0]["dispatchOrder"].as_i64().unwrap()
    );
    Ok(())
}
#[test]
fn recovery_uses_recorded_reply_once_and_never_resends() -> Result<()> {
    let (_dir, mut db) = setup()?;
    db.enqueue(1, "codex", "A", "one", false, false)?;
    db.claim()?;
    db.db.execute(
        "INSERT INTO final_replies VALUES(1,'cli','native','recorded')",
        [],
    )?;
    db.recover()?;
    db.recover()?;
    let v = db.show(1)?;
    assert_eq!(v["turns"][0]["state"], "done");
    assert_eq!(v["messages"].as_array().unwrap().len(), 2);
    assert_eq!(v["messages"][1]["body"], "recorded");
    assert!(db.claim()?.is_none());
    Ok(())
}
#[test]
fn recovery_interruption_cas_survives_restart_without_replaying_grant() -> Result<()> {
    let (_dir, mut db) = setup()?;
    control(
        &mut db,
        &json!({"session":1,"action":"policy","revision":0,"mode":"suggest","target":"codex"}),
    )?;
    db.dispatch(
        1,
        "claude",
        "original",
        "test",
        false,
        false,
        &json!({"access":"full"}),
    )?;
    db.claim()?;
    db.event(1, "delta", &json!("unfinished"))?;
    db.enqueue(1, "codex", "fix", "two", true, false)?;
    db.recover()?;
    assert_eq!(continuity::pending(&db.db)?.len(), 1);
    let ev = control(&mut db, &json!({"session":1,"action":"inspect","turn":1}))?;
    assert_eq!(ev["partial"], "unfinished");
    let mut v = json!({"session":1,"action":"resume","turn":1,"evidence":"stale","confirmed":true,"target":"codex"});
    assert!(control(&mut db, &v).is_err());
    v["evidence"] = ev["token"].clone();
    control(&mut db, &v)?;
    assert!(control(&mut db, &v).is_err());
    assert!(continuity::pending(&db.db)?.is_empty());
    let j = db.claim()?.unwrap();
    assert_eq!(j.harness, "codex");
    assert!(j.prompt.contains("unfinished"));
    assert_eq!(j.options["access"], "ask");
    db.commit(&j, "cli", "n", "ok")?;
    assert!(db.claim()?.is_none());
    Ok(())
}
#[test]
fn user_stops_are_never_suggested_and_policy_change_revokes_pending_switch() -> Result<()> {
    let (_dir, mut db) = setup()?;
    let mut v = json!({"session":1,"action":"policy","revision":0,"mode":"auto","target":"codex"});
    assert!(control(&mut db, &v).is_err());
    v["allow"] = json!(true);
    control(&mut db, &v)?;
    db.enqueue(1, "claude", "review", "one", false, false)?;
    let j = db.claim()?.unwrap();
    assert_eq!(continuity::fallback(&db.db, &j)?.as_deref(), Some("codex"));
    v["mode"] = json!("suggest");
    v["revision"] = json!(1);
    control(&mut db, &v)?;
    assert!(continuity::fallback(&db.db, &j)?.is_none());
    db.cancel(j.id)?;
    db.recover()?;
    assert!(continuity::pending(&db.db)?.is_empty());
    assert_eq!(db.show(1)?["turns"][0]["state"], "cancelled");
    Ok(())
}
#[test]
fn task_history_preserves_user_changes_and_separates_branch() -> Result<()> {
    let (_dir, mut db) = setup()?;
    db.enqueue(1, "codex", "plan", "p", false, false)?;
    let j = db.claim()?.unwrap();
    db.event(1, "plan", &json!([{"step":"check V1","status":"pending"}]))?;
    let mut v = json!({"session":1,"action":"rename","id":db.show(1)?["tasks"]["items"][0]["id"],"revision":1,"title":"check V1 and V2"});
    control(&mut db, &v)?;
    assert!(control(&mut db, &v).is_err());
    db.event(
        1,
        "plan",
        &json!([{"step":"check V1","status":"completed"}]),
    )?;
    let a = db.show(1)?;
    assert_eq!(a["tasks"]["items"][0]["step"], "check V1 and V2");
    assert_eq!(a["tasks"]["items"][0]["suggestion"]["status"], "completed");
    db.commit(&j, "cli", "n", "ok")?;
    db.enqueue(1, "claude", "review", "r", false, false)?;
    let next = db.claim()?.unwrap();
    assert!(
        db.plan(&next, "x")?
            .quoted_prompt("review")
            .contains("check V1 and V2")
    );
    db.create("branch", None)?;
    tasks::fork(&db.db, 1, 2, 0, &json!([]), &Default::default())?;
    assert_eq!(tasks::current(&db.db, 2)?["rev"], 0);
    tasks::fork(&db.db, 1, 2, 2, &json!([]), &Default::default())?;
    v["action"] = json!("accept");
    v["revision"] = json!(3);
    control(&mut db, &v)?;
    assert_eq!(tasks::current(&db.db, 2)?["items"][0]["status"], "pending");
    assert_eq!(
        tasks::current(&db.db, 1)?["items"][0]["status"],
        "completed"
    );
    assert_eq!(
        db.db
            .query_row("SELECT count(*) FROM checks", [], |r| r.get::<_, i64>(0))?,
        0
    );
    Ok(())
}
#[test]
fn transfer_keeps_running_task_and_requires_fresh_preview() -> Result<()> {
    let (_dir, mut db) = setup()?;
    db.enqueue(1, "claude", "active", "active", false, false)?;
    let j = db.claim()?.unwrap();
    stage(&mut db, "review")?;
    stage(&mut db, "fix")?;
    let v = json!({"session":1,"turn":2,"action":"convert","token":db.show(1)?["queue"]["token"]});
    let f = control(&mut db, &v)?;
    assert!(control(&mut db, &v).is_err());
    let g: Value = db
        .db
        .query_row("SELECT doc FROM workflows WHERE id=?", [&f["flow"]], |r| {
            r.get(0)
        })?;
    assert_eq!(g["versions"][0]["nodes"][1]["deps"][0], "q2");
    assert_eq!(g["versions"][0]["nodes"].as_array().unwrap().len(), 2);
    let run = json!({"session":1,"flow":f["flow"],"rev":g["rev"],"base":1,"action":"run"});
    assert!(db.flow(&run).is_err());
    db.commit(&j, "cli", "n", "done")?;
    assert!(db.claim()?.is_none());
    db.flow(&run)?;
    db.advance()?;
    let x = db.claim()?.unwrap();
    assert_ne!(x.sid, 1);
    assert!(x.prompt.contains("review"));
    assert!(db.claim()?.is_none());
    Ok(())
}
#[test]
fn edited_queue_and_side_branch_claim_exactly_once() -> Result<()> {
    let (_dir, mut db) = setup()?;
    stage(&mut db, "review")?;
    let cmd = json!({"action":"edit","session":1,"turn":1,"token":db.show(1)?["queue"]["token"],"target":"claude","model":"test","effort":"medium","text":"compare"});
    control(&mut db, &cmd)?;
    assert!(control(&mut db, &cmd).is_err());
    queue(&mut db, 1, "side")?;
    let j = db.claim()?.unwrap();
    assert_eq!(j.harness, "claude");
    assert!(j.prompt.contains("compare"));
    assert_ne!(j.sid, 1);
    assert!(db.claim()?.is_none());
    Ok(())
}
#[test]
fn capacity_changes_the_actual_transfer_without_changing_original_text() -> Result<()> {
    let (_dir, mut db) = setup()?;
    for i in 0..6 {
        db.enqueue(1, "codex", "input", &format!("k{i}"), false, false)?;
        let j = db.claim()?.unwrap();
        db.commit(&j, "x", "n", &"x".repeat(8000))?;
    }
    db.db.execute(
        "INSERT INTO events(turn,kind,data) VALUES(6,'usage',?)",
        params![json!({"window":8192})],
    )?;
    let j = crate::db::Job {
        id: 0,
        sid: 1,
        harness: "codex".into(),
        options: json!({}),
        prompt: "review".into(),
        cwd: db.show(1)?["cwd"].as_str().unwrap().into(),
        plan_mode: false,
    };
    let preview = crate::context::meter(
        &db,
        &json!({"session":1,"targets":[{"harness":"codex","window":8192}],"multi":true}),
    )?;
    assert_eq!(preview[0]["compressed"], true);
    assert!(crate::db::compact_for(crate::context::history(&db.db, j.sid, 0)?, Some(8192)).1);
    assert_eq!(
        db.show(1)?["messages"][1]["body"].as_str().unwrap().len(),
        8000
    );
    Ok(())
}

#[test]
fn meter_accounts_for_pinned_files_in_each_targets_budget() -> Result<()> {
    let (dir, mut db) = setup()?;
    for i in 0..6 {
        db.enqueue(1, "codex", "input", &format!("k{i}"), false, false)?;
        let j = db.claim()?.unwrap();
        db.commit(&j, "x", "n", &"x".repeat(4000))?;
    }
    let root = dir.path().join("project").canonicalize()?;
    std::fs::write(root.join("notes.md"), "y".repeat(24000))?;
    let pin = db.cite(&json!({"action":"pin","source":{
        "kind":"file","session":1,"root":root,"path":"notes.md"
    }}))?;
    let mut args = json!({"session":1,"prompt":"review","multi":true,"targets":[
        {"harness":"codex","window":10000},{"harness":"codex","window":100000}
    ]});
    assert_eq!(crate::context::meter(&db, &args)?[0]["compressed"], false);
    args["refs"] = json!([{"id":pin["id"]}]);
    let preview = crate::context::meter(&db, &args)?;
    assert_eq!(preview[0]["compressed"], true);
    assert_eq!(preview[1]["compressed"], false);
    assert!(preview[0]["inputTokens"].as_u64().unwrap() > 6000);
    assert_eq!(preview[0]["inputTokens"], preview[1]["inputTokens"]);
    Ok(())
}

#[test]
fn gap_receipt_compares_bytes_without_claiming_unattributed_changes() -> Result<()> {
    let (dir, mut db) = setup()?;
    db.enqueue(1, "codex", "please check", "start", false, false)?;
    db.claim()?;
    let path = dir.path().join("project").join("result.txt");
    std::fs::write(&path, "before")?;
    crate::timeline::before(&db.db, 1, Some(1))?;
    db.event(
        1,
        "process",
        &json!({"pid":0,"command":"check.py","ended":false}),
    )?;
    db.event(1, "action", &json!({"tail":"STARTED_123"}))?;
    std::fs::write(&path, "after")?;
    db.recover()?;
    let inspect = json!({"action":"inspect","session":1,"turn":1});
    let ev = control(&mut db, &inspect)?;
    assert_eq!(ev["observed"]["paths"], json!(["project/result.txt"]));
    assert_eq!(ev["files"], json!([]));
    assert_eq!(ev["checks"], json!([]));
    let mut resume = json!({"session":1,"action":"resume","turn":1,"evidence":ev["token"],"confirmed":true,"target":"claude"});
    std::fs::write(&path, "human")?;
    assert!(control(&mut db, &resume).is_err());
    resume["evidence"] = control(&mut db, &inspect)?["token"].clone();
    control(&mut db, &resume)?;
    let j = db.claim()?.unwrap();
    for needle in ["STARTED_123", "check.py", "project/result.txt"] {
        assert!(j.prompt.contains(needle));
    }
    assert_eq!(std::fs::read_to_string(path)?, "human");
    assert_eq!(
        db.db
            .query_row("SELECT count(*) FROM points", [], |r| r.get::<_, i64>(0))?,
        1
    );
    Ok(())
}

#[test]
fn legacy_release_never_approves_unconfirmed_plans() -> Result<()> {
    let (_dir, mut db) = setup()?;
    stage(&mut db, "A")?;
    stage(&mut db, "B")?;
    assert!(db.release(1).is_err());
    assert!(db.claim()?.is_none());
    queue(&mut db, 1, "all")?;
    assert_eq!(db.claim()?.unwrap().prompt, "A");
    Ok(())
}

#[test]
fn cancelled_draft_is_neither_a_flow_anchor_nor_a_failed_prerequisite() -> Result<()> {
    let (_dir, mut db) = setup()?;
    stage(&mut db, "draft")?;
    stage(&mut db, "real")?;
    queue(&mut db, 1, "cancel")?;
    queue(&mut db, 2, "all")?;
    let active = db.claim()?.unwrap();
    assert!(
        !db.plan(&active, "cli")?
            .quoted_prompt("real")
            .contains("缺少的测试结论")
    );
    db.commit(&active, "cli", "a", "answer")?;
    stage(&mut db, "cancel from activity")?;
    db.cancel(3)?;
    stage(&mut db, "review")?;
    queue(&mut db, 4, "convert")?;
    assert_eq!(db.flows(1)?["items"][0]["after"], 2);
    Ok(())
}

#[test]
fn reordered_failure_reaches_next_harness_even_after_newer_id_succeeded() -> Result<()> {
    let (_dir, mut db) = setup()?;
    stage(&mut db, "test")?;
    stage(&mut db, "implement")?;
    stage(&mut db, "review")?;
    queue(&mut db, 2, "before")?;
    queue(&mut db, 2, "all")?;
    let j = db.claim()?.unwrap();
    db.commit(&j, "cli", "a", "ready")?;
    assert_eq!(db.claim()?.unwrap().id, 1);
    db.end(1, "failed", "lost exit", true)?;
    queue(&mut db, 3, "one")?;
    let review = db.claim()?.unwrap();
    assert!(
        db.plan(&review, "cli")?
            .quoted_prompt("review")
            .contains("lost exit")
    );
    Ok(())
}

#[test]
fn first_checklist_on_an_existing_codex_thread_registers_the_tool_once() -> Result<()> {
    let (_dir, mut db) = setup()?;
    db.create("scratch", None)?;
    db.enqueue(2, "codex", "first", "a", false, false)?;
    let j = db.claim()?.unwrap();
    db.plan(&j, "cli")?;
    db.commit(&j, "cli", "no-tools", "hello")?;
    control(
        &mut db,
        &json!({"session":2,"action":"add","title":"keep V1","revision":0}),
    )?;
    db.enqueue(2, "codex", "follow", "b", false, false)?;
    let j = db.claim()?.unwrap();
    let p = db.plan(&j, "cli")?;
    assert!(p.native.is_none());
    assert!(p.quoted_prompt("follow").contains("hello"));
    db.commit(&j, "cli", "with-tools", "done")?;
    db.enqueue(2, "codex", "next", "c", false, false)?;
    let j = db.claim()?.unwrap();
    assert_eq!(db.plan(&j, "cli")?.native.as_deref(), Some("with-tools"));
    Ok(())
}

#[test]
fn deleted_step_stays_deleted_across_late_reports_and_other_harnesses() -> Result<()> {
    let (_dir, mut db) = setup()?;
    db.enqueue(1, "codex", "first", "a", false, false)?;
    let j = db.claim()?.unwrap();
    let plan = json!([{"step":"skip obsolete endpoint","status":"pending"}]);
    db.event(1, "plan", &plan)?;
    let id = db.show(1)?["tasks"]["items"][0]["id"].clone();
    control(
        &mut db,
        &json!({"session":1,"action":"delete","id":id,"revision":1}),
    )?;
    db.event(1, "plan", &json!([]))?;
    db.event(1, "plan", &plan)?;
    assert_eq!(tasks::current(&db.db, 1)?["items"], json!([]));
    db.commit(&j, "cli", "a", "done")?;
    db.enqueue(1, "claude", "review", "b", false, false)?;
    db.claim()?.unwrap();
    db.event(2, "plan", &plan)?;
    assert_eq!(tasks::current(&db.db, 1)?["items"], json!([]));
    control(
        &mut db,
        &json!({"session":1,"action":"add","title":"skip obsolete endpoint","revision":2}),
    )?;
    assert_eq!(
        tasks::current(&db.db, 1)?["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    Ok(())
}

#[test]
fn converted_flow_waits_for_the_actual_process_after_worker_loss() -> Result<()> {
    let (_dir, mut db) = setup()?;
    db.enqueue(1, "codex", "first", "a", false, false)?;
    db.claim()?.unwrap();
    #[cfg(unix)]
    db.event(
        1,
        "process",
        &json!({"pid":unsafe{libc::getpgrp()},"ended":false,"command":"check"}),
    )?;
    stage(&mut db, "later")?;
    queue(&mut db, 2, "convert")?;
    db.recover()?;
    let run = json!({"session":1,"flow":1,"rev":1,"base":1,"action":"run"});
    #[cfg(unix)]
    assert!(db.flow(&run).is_err());
    db.db.execute("UPDATE events SET data=json_set(data,'$.ended',json('true')) WHERE turn=1 AND kind='process'",[])?;
    db.flow(&run)?;
    db.advance()?;
    let job = db.claim()?.unwrap();
    assert!(job.prompt.contains("未核实"));
    Ok(())
}

#[test]
fn recovery_rejects_a_different_primary_directory() -> Result<()> {
    let (dir, mut db) = setup()?;
    db.enqueue(1, "codex", "check", "a", false, false)?;
    db.claim()?.unwrap();
    db.recover()?;
    let evidence = control(&mut db, &json!({"session":1,"action":"inspect","turn":1}))?;
    let other = dir.path().join("other");
    std::fs::create_dir(&other)?;
    db.db.execute(
        "UPDATE sessions SET cwd=? WHERE id=1",
        [other.to_str().unwrap()],
    )?;
    let res = control(
        &mut db,
        &json!({"session":1,"action":"resume","turn":1,"evidence":evidence["token"],"target":"claude","confirmed":true}),
    );
    assert!(res.unwrap_err().to_string().contains("主项目已变化"));
    assert!(db.claim()?.is_none());
    Ok(())
}

#[test]
fn converting_already_blocked_queue_preserves_the_gap() -> Result<()> {
    let (_dir, mut db) = setup()?;
    db.enqueue(1, "codex", "test", "a", false, false)?;
    db.claim()?.unwrap();
    db.enqueue(1, "claude", "review", "b", true, false)?;
    db.end(1, "unknown", "exit not recorded", true)?;
    queue(&mut db, 2, "convert")?;
    db.flow(&json!({"session":1,"flow":1,"rev":1,"base":1,"action":"run"}))?;
    db.advance()?;
    let review = db.claim()?.unwrap();
    assert!(review.prompt.contains("未核实"));
    Ok(())
}
