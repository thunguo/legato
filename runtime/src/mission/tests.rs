use super::*;
use crate::outcomes;
use std::path::Path;
fn setup() -> Result<(tempfile::TempDir, Store)> {
    let tmp = tempfile::tempdir()?;
    let project = tmp.path().join("app");
    std::fs::create_dir(&project)?;
    std::fs::write(project.join("main.py"), "one\n")?;
    let db = Store::open(&tmp.path().join("db"))?;
    db.create("test", Some(&project))?;
    Ok((tmp, db))
}
fn send(db: &mut Store, p: Value) -> Result<Job> {
    db.dispatch(
        1,
        "claude",
        "本项目决定采用 pnpm",
        "main",
        false,
        false,
        &json!({"policy":p,"access":"read"}),
    )?;
    db.claim()?.context("未领取主任务")
}
fn status(db: &Store) -> Result<Value> {
    Ok(view(&db.db, 1)?["runs"][0].clone())
}
fn answer(db: &mut Store, m: &Value, op: &str) -> Result<Value> {
    action(
        db,
        &json!({"session":1,"id":m["id"],"rev":m["rev"],"action":op,"target":"codex"}),
    )
}
fn propose_review(db: &mut Store, j: &Job) -> Result<()> {
    let mut c = ContextRun {
        sessions: &crate::codex::Sessions::default(),
        job: j,
        db,
        sent: false,
        cancelled: false,
        terminal_error: false,
    };
    let args = json!({"kind":"review","target":"codex","task":"check compatibility","reason":"independent"});
    let one = tool(&mut c, "call", "legato_delegate", &args)?;
    assert_eq!(one["ok"], true, "{one}");
    assert_eq!(tool(&mut c, "call", "legato_delegate", &args)?, one);
    Ok(())
}
#[test]
fn suggestion_waits_for_consent_once_with_original_scope() -> Result<()> {
    let (_tmp, mut db) = setup()?;
    let j = send(
        &mut db,
        json!({"continuous":true,"background":true,"independent":true}),
    )?;
    propose_review(&mut db, &j)?;
    db.commit(&j, "fixture", "first", "new work")?;
    db.advance()?;
    let m = status(&db)?;
    assert_eq!(m["state"], "ask", "{m}");
    assert!(db.claim()?.is_none());
    answer(&mut db, &m, "approve")?;
    assert!(answer(&mut db, &m, "approve").is_err());
    let review = db.claim()?.unwrap();
    assert_eq!(review.harness, "codex");
    assert_eq!(review.options["access"], "read");
    assert!(review.prompt.contains("new work"));
    assert!(review.options["mission"].is_number());
    assert!(db.plan(&review, "fixture")?.history.is_empty());
    db.commit(
        &review,
        "fixture",
        "second",
        r#"{"pass":true,"evidence":"login matches"}"#,
    )?;
    db.advance()?;
    let end = status(&db)?;
    assert_eq!(end["state"], "done", "{end}");
    assert_eq!(end["calls"], 2);
    assert!(db.claim()?.is_none());
    Ok(())
}
#[test]
fn decision_versions_and_cross_agent_transfer() -> Result<()> {
    let (_tmp, mut db) = setup()?;
    let j = send(&mut db, Value::Null)?;
    let raw = json!({"topic":"package","body":j.prompt,"quote":j.prompt,"confidence":"explicit","scope":"project"});
    let item = mandates::propose(&db.db, &j, &raw)?;
    assert_eq!(item["state"], "active");
    let inferred = mandates::propose(
        &db.db,
        &j,
        &json!({"topic":"package","scope":"project","body":"use npm","quote":"pnpm","confidence":"high"}),
    )?;
    assert_eq!(inferred["state"], "pending");
    db.commit(&j, "fixture", "main", "ok")?;
    let other = db.create("other", None)?["session"].as_i64().unwrap();
    assert!(
        view(&db.db, other)?["records"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let edit = action(
        &mut db,
        &json!({"action":"edit","session":1,"id":item["id"],"body":"use yarn"}),
    )?;
    assert!(
        action(
            &mut db,
            &json!({"action":"confirm","session":1,"id":inferred["id"]})
        )
        .is_err()
    );
    db.enqueue(1, "codex", "which?", "next", false, false)?;
    let next = db.claim()?.unwrap();
    let sent = db.plan(&next, "fixture")?.history;
    let decisions = sent
        .iter()
        .filter(|m| m["role"] == "decision")
        .collect::<Vec<_>>();
    assert_eq!(decisions.len(), 1);
    assert!(s(&decisions[0]["body"]).contains("use yarn"));
    action(
        &mut db,
        &json!({"action":"withdraw","session":1,"id":edit["id"]}),
    )?;
    assert!(mandates::materials(&db.db, 1, 0, &Value::Null)?.is_empty());
    Ok(())
}
#[test]
fn disallow_stale_approval_and_block_double_dispatch() -> Result<()> {
    let (_tmp, mut db) = setup()?;
    let j = send(&mut db, json!({"mode":"manual","background":true}))?;
    propose_review(&mut db, &j)?;
    db.commit(&j, "fixture", "one", "ok")?;
    db.advance()?;
    let m = status(&db)?;
    assert_eq!(m["state"], "ask");
    assert_eq!(m["request"]["target"], "");
    std::fs::write(Path::new(&j.cwd).join("main.py"), "two")?;
    assert!(answer(&mut db, &m, "approve").is_err());
    answer(&mut db, &m, "decline")?;
    assert!(db.claim()?.is_none());
    Ok(())
}
#[test]
fn autonomous_review_cannot_outspend_its_budget() -> Result<()> {
    let (_tmp, mut db) = setup()?;
    let j = send(
        &mut db,
        json!({"continuous":true,"background":true,"independent":true,"mode":"auto","calls":1}),
    )?;
    db.commit(&j, "fixture", "one", "ok")?;
    db.advance()?;
    let m = status(&db)?;
    assert_eq!(m["state"], "limited", "{m}");
    assert!(db.claim()?.is_none());
    action(
        &mut db,
        &json!({"session":1,"id":m["id"],"rev":m["rev"],"action":"extend","calls":2}),
    )?;
    let r = db.claim()?.unwrap();
    assert_eq!(r.harness, "codex");
    assert!(!tools_allowed(&db.db, r.id)?);
    assert!(authorize(&db.db, &r, "legato_edit", &json!({"path":"main.py"})).is_err());
    db.commit(&r, "fixture", "review", "ok")?;
    db.advance()?;
    assert_eq!(status(&db)?["state"], "blocked");
    Ok(())
}

fn start_graph(db: &mut Store) -> Result<i64> {
    let g = json!({"title":"parallel","nodes":(["a","b"]).iter().map(|id|json!({"id":id,"title":id,"kind":"read","deps":[],"harness":"codex","prompt":"only read"})).collect::<Vec<_>>()});
    let saved = db.flow(&json!({"action":"save","session":1,"graph":g}))?;
    let fid = n(&saved["flow"]);
    let rev: i64 = db.db.query_row(
        "SELECT json_extract(doc,'$.rev') FROM workflows WHERE id=?",
        [fid],
        |r| r.get(0),
    )?;
    db.flow(&json!({"action":"run","session":1,"flow":fid,"rev":rev,"lead":"claude","policy":{"mode":"auto","continuous":true,"background":true,"calls":1,"independent":true}}))?;
    db.advance()?;
    Ok(fid)
}
#[test]
fn parallel_nodes_share_capacity_across_restart_and_review() -> Result<()> {
    let (tmp, mut db) = setup()?;
    start_graph(&mut db)?;
    let first = db.claim()?.context("expected one graph node")?;
    assert!(db.claim()?.is_none());
    let limited = status(&db)?;
    assert_eq!(limited["state"], "limited", "{limited}");
    assert_eq!(limited["used"], 1);
    guard(&db.db, first.id)?;
    db.commit(&first, "fixture", "first", "first result")?;
    db.advance()?;
    drop(db);
    let mut db = Store::open(&tmp.path().join("db"))?;
    assert!(db.claim()?.is_none());
    action(
        &mut db,
        &json!({"session":1,"id":limited["id"],"rev":limited["rev"],"action":"extend","calls":3}),
    )?;
    let second = db.claim()?.context("second node")?;
    assert_ne!(first.id, second.id);
    db.commit(&second, "fixture", "second", "second result")?;
    db.advance()?;
    db.advance()?;
    let m = status(&db)?;
    let review = db.claim()?.with_context(|| format!("missing review {m}"))?;
    assert!(
        review.prompt.contains("first result") && review.prompt.contains("second result"),
        "{}",
        review.prompt
    );
    db.commit(
        &review,
        "fixture",
        "review",
        "checking login\n\n{\"pass\":true,\"evidence\":\"ok\"}",
    )?;
    db.advance()?;
    assert_eq!(status(&db)?["state"], "done");
    assert_eq!(status(&db)?["calls"], 3);
    assert!(db.claim()?.is_none());
    Ok(())
}
#[test]
fn graph_pause_stop_and_no_replay() -> Result<()> {
    let (_tmp, mut db) = setup()?;
    let fid = start_graph(&mut db)?;
    for (op, expected) in [
        ("pause", "paused"),
        ("resume", "running"),
        ("stop", "stopped"),
    ] {
        let m = status(&db)?;
        answer(&mut db, &m, op)?;
        db.advance()?;
        let state: String = db.db.query_row(
            "SELECT json_extract(doc,'$.runs[0].state') FROM workflows WHERE id=?",
            [fid],
            |r| r.get(0),
        )?;
        assert_eq!(state, expected);
        if op != "resume" {
            assert!(db.claim()?.is_none());
        }
    }
    Ok(())
}
#[test]
fn changed_decision_stops_only_dependent_work() -> Result<()> {
    let (_tmp, mut db) = setup()?;
    let item = action(
        &mut db,
        &json!({"session":1,"action":"record","topic":"Cache","body":"Redis"}),
    )?;
    let j = send(
        &mut db,
        json!({"continuous":true,"background":true,"independent":true}),
    )?;
    db.plan(&j, "fixture")?;
    db.commit(&j, "fixture", "one", "ok")?;
    db.advance()?;
    let pending = status(&db)?;
    action(
        &mut db,
        &json!({"session":1,"action":"edit","body":"local","id":item["id"]}),
    )?;
    assert!(answer(&mut db, &pending, "approve").is_err());
    assert_eq!(status(&db)?["state"], "changed");
    let records = view(&db.db, 1)?["records"].clone();
    assert_eq!(records[1]["state"], "superseded");
    assert_eq!(records[1]["affected"], json!([j.id]));
    assert_eq!(
        db.db
            .query_row("SELECT count(*) FROM mandate_inputs", [], |r| r
                .get::<_, i64>(0))?,
        1
    );
    assert!(db.claim()?.is_none());
    Ok(())
}
#[test]
fn clarify_returns_to_consent_never_grants_permission() -> Result<()> {
    let (_tmp, mut db) = setup()?;
    let j = send(&mut db, json!({"background":true}))?;
    propose_review(&mut db, &j)?;
    db.commit(&j, "fixture", "one", "ready")?;
    db.advance()?;
    let ask = status(&db)?;
    action(
        &mut db,
        &json!({"session":1,"action":"clarify","text":"why codex?","id":ask["id"],"rev":ask["rev"]}),
    )?;
    let q = db.claim()?.unwrap();
    assert_eq!(q.harness, j.harness);
    assert_eq!(q.options["access"], "read");
    db.commit(&q, "fixture", "two", "independent reviewer")?;
    db.advance()?;
    let m = status(&db)?;
    assert_eq!(m["state"], "ask");
    assert_eq!(m["explanation"], "independent reviewer");
    assert!(db.claim()?.is_none());
    answer(&mut db, &m, "decline")?;
    assert_eq!(status(&db)?["state"], "stopped");
    Ok(())
}
#[test]
fn fixes_require_diff_and_a_fresh_check_and_review() -> Result<()> {
    let (_tmp, mut db) = setup()?;
    db.dispatch(1,"claude","test","main",false,false,&json!({"access":"ask","policy":{"mode":"auto","continuous":true,"independent":true,"background":true,"access":"ask","fixes":1,"path":"src","command":"npm test"}}))?;
    let main = db.claim()?.unwrap();
    assert!(
        authorize(
            &db.db,
            &main,
            "legato_edit",
            &json!({"path":"src/login.py"})
        )
        .is_ok()
    );
    for path in ["src2/x", "src/../x", "/src/x"] {
        assert!(authorize(&db.db, &main, "legato_edit", &json!({"path":path})).is_err());
    }
    db.commit(&main, "fixture", "first", "implemented")?;
    for pass in [false, true] {
        db.advance()?;
        let check = db.claim()?.context("missing check")?;
        assert_eq!(check.options["check"], "npm test");
        db.event(
            check.id,
            "check",
            &json!({"ok":true,"empty":false,"body":"8 passed"}),
        )?;
        db.commit(&check, "local", "check", "8 passed")?;
        db.advance()?;
        let reviewer = db.claim()?.context("missing reviewer")?;
        assert_eq!(reviewer.harness, "codex");
        db.commit(
            &reviewer,
            "fixture",
            "review",
            &json!({"pass":pass,"evidence":if pass{"ok"}else{"login.py needs legacy"}}).to_string(),
        )?;
        db.advance()?;
        if !pass {
            let repair = db.claim()?.context("missing repair")?;
            assert_eq!(repair.harness, "claude");
            assert!(repair.prompt.contains("login.py needs legacy"));
            db.event(
                repair.id,
                "diff",
                &json!({"path":"src/login.py","body":"legacy"}),
            )?;
            db.commit(&repair, "fixture", "repair", "updated")?;
        }
    }
    let m = status(&db)?;
    assert_eq!(m["state"], "done", "{m}");
    assert_eq!(m["fixes"], 1);
    assert_eq!(m["used"], 6);
    assert_eq!(m["calls"], 4);
    assert!(db.claim()?.is_none());
    Ok(())
}
#[test]
fn no_background_no_empty_checks_or_ambiguous_verdict() -> Result<()> {
    let (_tmp, mut db) = setup()?;
    db.dispatch(
        1,
        "claude",
        "test",
        "main",
        false,
        false,
        &json!({"access":"read","policy":{"continuous":true,"command":"npm test"}}),
    )?;
    assert!(db.claim()?.is_none());
    let paused = status(&db)?;
    assert_eq!(paused["state"], "paused");
    action(&mut db, &json!({"action":"pulse"}))?;
    answer(&mut db, &paused, "resume")?;
    let main = db.claim()?.unwrap();
    db.commit(&main, "fixture", "one", "done")?;
    db.advance()?;
    let check = db.claim()?.unwrap();
    db.event(
        check.id,
        "check",
        &json!({"ok":true,"empty":true,"body":"0 tests"}),
    )?;
    db.commit(&check, "fixture", "two", "done")?;
    db.advance()?;
    let m = status(&db)?;
    assert_eq!(m["state"], "blocked");
    assert!(s(&m["reason"]).contains("未发现用例"));
    assert!(db.claim()?.is_none());
    Ok(())
}

#[test]
fn select_one_issue_retest_and_acknowledge_deferral() -> Result<()> {
    let (_tmp, mut db) = setup()?;
    db.dispatch(1,"claude","compatibility","main",false,false,&json!({"access":"ask","policy":{"continuous":true,"independent":true,"background":true,"access":"ask","fixes":1,"mode":"auto"}}))?;
    let main = db.claim()?.unwrap();
    db.commit(&main, "fixture", "main", "implemented")?;
    db.advance()?;
    let reviewer = db.claim()?.unwrap();
    db.commit(
        &reviewer,
        "fixture",
        "first",
        &json!({"pass":false,"evidence":"- login.py legacy\n- logs"}).to_string(),
    )?;
    db.advance()?;
    let m = status(&db)?;
    assert_eq!(m["state"], "triage");
    assert!(db.claim()?.is_none());
    let select =
        |v: &str| json!({"action":"repair","id":m["id"],"session":1,"rev":m["rev"],"chosen":[v]});
    assert!(action(&mut db, &select("invented")).is_err());
    action(&mut db, &select("- login.py legacy"))?;
    let fix = db.claim()?.unwrap();
    assert!(fix.prompt.contains("仅修复用户本次选择"));
    db.event(fix.id, "diff", &json!({"path":"login.py","body":"legacy"}))?;
    db.commit(&fix, "fixture", "candidate", "fixed legacy")?;
    db.advance()?;
    let second = db.claim()?.unwrap();
    db.commit(
        &second,
        "fixture",
        "second",
        r#"{"pass":true,"evidence":"legacy ok"}"#,
    )?;
    db.advance()?;
    let review = status(&db)?;
    assert_eq!(review["deferred"], json!(["- logs"]));
    assert_eq!(review["state"], "blocked");
    answer(&mut db, &review, "accept")?;
    assert_eq!(status(&db)?["state"], "done");
    Ok(())
}
#[test]
fn autonomous_progress_and_explicit_scope_are_bounded() -> Result<()> {
    let (_tmp, mut db) = setup()?;
    let j = send(
        &mut db,
        json!({"continuous":true,"background":true,"rounds":2}),
    )?;
    progress(
        &db.db,
        &j,
        &json!({"status":"continue","detail":"check remaining item"}),
    )?;
    db.commit(&j, "fixture", "first", "partial work")?;
    db.advance()?;
    let second = db.claim()?.unwrap();
    assert!(second.prompt.contains("check remaining item"));
    assert_eq!(second.options["access"], "read");
    progress(
        &db.db,
        &second,
        &json!({"status":"continue","detail":"another step"}),
    )?;
    db.commit(&second, "fixture", "second", "still working")?;
    db.advance()?;
    let limited = status(&db)?;
    assert_eq!(limited["state"], "limited");
    assert!(db.claim()?.is_none());
    answer(&mut db, &limited, "stop")?;
    db.advance()?;
    assert!(db.claim()?.is_none());
    Ok(())
}
#[test]
fn raw_decision_does_not_capture_an_appended_task_or_a_hypothesis() -> Result<()> {
    let (_tmp, mut db) = setup()?;
    for (prompt, expected) in [
        ("本项目决定保留 LEGACY-Z23。请安排独立审查。", "active"),
        ("假如这个项目统一使用 yarn", "pending"),
        ("按第二个方案做", "pending"),
    ] {
        db.enqueue(1, "claude", prompt, prompt, false, false)?;
        let job = db.claim()?.unwrap();
        let item = mandates::propose(
            &db.db,
            &job,
            &json!({"scope":"project","topic":"protocol","quote":prompt,"body":prompt,"confidence":"explicit"}),
        )?;
        assert_eq!(item["state"], expected);
        db.commit(&job, "fixture", "test", "done")?;
    }
    let items = mandates::materials(&db.db, 1, 0, &json!([]))?;
    assert_eq!(items.len(), 1);
    assert!(!s(&items[0]["body"]).contains("独立审查"));
    assert!(mandates::materials(&db.db, 1, 0, &json!(["t:1"]))?.is_empty());
    Ok(())
}

#[test]
fn delegate_receives_complete_request_across_task_switch() -> Result<()> {
    let (_tmp, mut db) = setup()?;
    let text = format!("{} retain the final marker", "long ".repeat(100));
    db.dispatch(
        1,
        "claude",
        &text,
        "long",
        false,
        false,
        &json!({"access":"read","policy":{"continuous":true,"background":true,"independent":true}}),
    )?;
    let lead = db.claim()?.unwrap();
    db.commit(&lead, "test", "a", "ready")?;
    db.advance()?;
    let m = status(&db)?;
    assert!(!s(&m["title"]).contains("final marker"));
    objectives::action(
        &mut db,
        &json!({"action":"create","session":1,"title":"other task"}),
    )?;
    answer(&mut db, &m, "approve")?;
    let review = db.claim()?.unwrap();
    assert!(review.prompt.contains("final marker"));
    assert_eq!(objectives::assigned(&db.db, review.id)?, 0);
    db.commit(
        &review,
        "test",
        "b",
        r#"{"pass":true,"evidence":"verified"}"#,
    )?;
    db.advance()?;
    let m = load(&db.db, n(&m["id"]))?;
    assert_eq!(m["state"], "done");
    std::fs::write(Path::new(&lead.cwd).join("main.py"), "new version")?;
    answer(&mut db, &m, "recheck")?;
    assert_eq!(load(&db.db, n(&m["id"]))?["state"], "stale");
    Ok(())
}

#[test]
fn review_must_not_use_the_session_fallback_to_review_its_own_work() -> Result<()> {
    let (_tmp, mut db) = setup()?;
    crate::continuity::control(
        &mut db,
        &json!({"action":"policy","mode":"auto","target":"claude","session":1,"revision":0,"allow":true}),
    )?;
    let j = send(
        &mut db,
        json!({"continuous":true,"background":true,"mode":"auto","independent":true}),
    )?;
    db.commit(&j, "fixture", "lead", "implemented")?;
    db.advance()?;
    let review = db.claim()?.unwrap();
    assert_eq!(review.harness, "codex");
    assert_eq!(crate::continuity::fallback(&db.db, &review)?, None);
    Ok(())
}
#[test]
fn ordinary_queue_keeps_its_pre_mission_shape() -> Result<()> {
    let (_tmp, mut db) = setup()?;
    db.enqueue(1, "codex", "message", "ordinary", false, false)?;
    let q = crate::continuity::queue(&db.db, 1)?;
    assert_eq!(q["entries"].as_array().unwrap().len(), 1);
    assert!(q["entries"][0].get("mission").is_none());
    Ok(())
}
#[test]
fn queue_cannot_replace_the_confirmed_reviewer_or_rewrite_review_instructions() -> Result<()> {
    let (_tmp, mut db) = setup()?;
    let j = send(
        &mut db,
        json!({"continuous":true,"background":true,"independent":true}),
    )?;
    db.commit(&j, "fixture", "lead", "implemented")?;
    db.advance()?;
    let ask = status(&db)?;
    answer(&mut db, &ask, "approve")?;
    let q = crate::continuity::queue(&db.db, 1)?;
    assert_eq!(q["entries"][0]["mission"], ask["id"]);
    let t = &q["entries"][0]["turn"];
    assert!(crate::continuity::control(&mut db,&json!({"action":"edit","session":1,"turn":t,"token":q["token"],"target":"claude","text":"review yourself"})).is_err());
    for op in ["convert", "side"] {
        assert!(
            crate::continuity::control(
                &mut db,
                &json!({"action":op,"session":1,"turn":t,"token":q["token"]})
            )
            .is_err()
        );
    }
    let reviewer = db.claim()?.unwrap();
    assert_eq!(reviewer.harness, "codex");
    Ok(())
}
#[test]
fn adding_materials_after_proposal_cannot_silently_expand_delivery() -> Result<()> {
    let (_tmp, mut db) = setup()?;
    let j = send(
        &mut db,
        json!({"continuous":true,"background":true,"independent":true}),
    )?;
    db.commit(&j, "fixture", "lead", "done")?;
    db.advance()?;
    let ask = status(&db)?;
    action(
        &mut db,
        &json!({"action":"record","session":1,"scope":"project","topic":"client","body":"support v2"}),
    )?;
    assert!(answer(&mut db, &ask, "approve").is_err());
    assert!(db.claim()?.is_none());
    let updated = status(&db)?;
    assert_eq!(updated["shared"][0]["body"], "support v2");
    answer(&mut db, &updated, "approve")?;
    let r = db.claim()?.unwrap();
    assert!(r.prompt.contains("support v2"));
    Ok(())
}
#[test]
fn waiting_in_another_workspace_counts_delegate_and_inferred_decisions() -> Result<()> {
    let (_tmp, mut db) = setup()?;
    let j = send(
        &mut db,
        json!({"continuous":true,"background":true,"independent":true}),
    )?;
    mandates::propose(
        &db.db,
        &j,
        &json!({"scope":"task","topic":"client","body":"use pnpm","quote":"pnpm","confidence":"high"}),
    )?;
    db.commit(&j, "fixture", "lead", "done")?;
    db.advance()?;
    let desk = crate::spaces::info(&db, 1)?;
    assert_eq!(desk["places"][0]["waiting"], 2);
    Ok(())
}

#[test]
fn policy_inherits_effective_access_and_rejects_plan_or_conflicting_authority() -> Result<()> {
    let (_tmp, mut db) = setup()?;
    for (plan, access) in [(true, "read"), (false, "ask")] {
        assert!(db.dispatch(1,"codex","test","conflict",false,plan,&json!({"access":"read","policy":{"continuous":true,"access":access,"background":true}})).is_err());
    }
    assert_eq!(
        db.db
            .query_row("SELECT count(*) FROM turns", [], |r| r.get::<_, i64>(0))?,
        0
    );
    db.dispatch(
        1,
        "codex",
        "test",
        "default",
        false,
        false,
        &json!({"policy":{"continuous":true,"background":true}}),
    )?;
    let j = db.claim()?.unwrap();
    assert_eq!(status(&db)?["policy"]["access"], "read");
    db.commit(&j, "fixture", "default", "ready")?;
    db.advance()?;
    db.dispatch(
        1,
        "codex",
        "test",
        "explicit",
        false,
        false,
        &json!({"access":"ask","policy":{"continuous":true,"background":true}}),
    )?;
    assert_eq!(status(&db)?["policy"]["access"], "ask");
    Ok(())
}
#[test]
fn suggestion_and_recovery_text_are_not_explicit_user_decisions() -> Result<()> {
    let (_tmp, mut db) = setup()?;
    for (prompt, opts) in [
        ("这个项目要不要统一使用 pnpm", json!({})),
        ("本项目决定统一使用 yarn", json!({"resumeFrom":123})),
    ] {
        db.dispatch(1, "codex", prompt, prompt, false, false, &opts)?;
        let job = db.claim()?.unwrap();
        let record = mandates::propose(
            &db.db,
            &job,
            &json!({"scope":"project","topic":"client","body":prompt,"quote":prompt,"confidence":"explicit"}),
        )?;
        assert_eq!(record["state"], "pending");
        db.commit(&job, "fixture", "result", "done")?;
    }
    assert!(mandates::materials(&db.db, 1, 0, &json!([]))?.is_empty());
    Ok(())
}
#[test]
fn delivered_review_requires_the_bound_author_even_after_restart() -> Result<()> {
    let (_tmp, mut db) = setup()?;
    let j = send(
        &mut db,
        json!({"continuous":true,"background":true,"independent":true,"mode":"auto"}),
    )?;
    db.commit(&j, "fixture", "lead", "finished")?;
    db.advance()?;
    let review = db.claim()?.unwrap();
    // Simulate a legacy worker that already performed a quota fallback.
    db.db
        .execute("UPDATE turns SET harness='claude' WHERE id=?", [review.id])?;
    db.commit(
        &review,
        "fixture",
        "unexpected",
        r#"{"pass":true,"evidence":"self review"}"#,
    )?;
    db.advance()?;
    let result = status(&db)?;
    assert_eq!(result["state"], "blocked");
    assert_ne!(result["review"]["pass"], true);
    Ok(())
}

#[test]
fn visual_history_matches_real_tickets_and_never_contains_prompts() -> Result<()> {
    let (_tmp, mut db) = setup()?;
    let j = send(
        &mut db,
        json!({"continuous":true,"background":true,"independent":true}),
    )?;
    db.commit(&j, "fixture", "lead", "private-body")?;
    db.advance()?;
    let m = status(&db)?;
    answer(&mut db, &m, "approve")?;
    let pending = status(&db)?["steps"].clone();
    assert_eq!(pending.as_array().unwrap().len(), 2);
    assert_eq!(pending[0]["state"], "done");
    assert!(pending[0]["end"].is_number());
    assert_eq!(pending[1]["kind"], "review");
    assert!(pending[1]["start"].is_null());
    let review = db.claim()?.unwrap();
    let active = status(&db)?["steps"].clone();
    assert_eq!(active[1]["turn"], review.id);
    assert_eq!(active[1]["harness"], "codex");
    assert_eq!(active[1]["state"], "running");
    assert!(active[1]["start"].is_number());
    assert!(active[1]["end"].is_null());
    assert!(!active.to_string().contains("private-body"));
    assert!(active[0].get("prompt").is_none());
    Ok(())
}

#[test]
fn scoped_plan_once_and_delegate_uses_original_steps() -> Result<()> {
    let (_dir, mut db) = setup()?;
    let j = send(
        &mut db,
        json!({"depth":"deliver","background":true,"independent":true}),
    )?;
    let args = json!({"title":"compat","steps":"check-old-contract-419","criteria":"old login"});
    let first = delivery::task(&db.db, &j, &args)?;
    let twice = delivery::task(&db.db, &j, &args)?;
    assert_eq!(first["goal"], twice["goal"]);
    assert_eq!(objectives::assigned(&db.db, j.id)?, 1);
    assert_eq!(objectives::focus(&db.db, 1)?.0, 1);
    db.commit(&j, "fixture", "first", "ready")?;
    db.advance()?;
    let m = status(&db)?;
    assert_eq!(m["plan"]["steps"], "check-old-contract-419");
    answer(&mut db, &m, "approve")?;
    let review = db.claim()?.unwrap();
    assert!(review.prompt.contains("check-old-contract-419"));
    objectives::action(
        &mut db,
        &json!({"action":"detach","session":1,"turn":j.id,"goal":1}),
    )?;
    assert_eq!(objectives::focus(&db.db, 1)?.0, 0);
    assert_eq!(objectives::assigned(&db.db, review.id)?, 1);
    assert!(!db.cancelled(review.id)?);
    Ok(())
}

#[test]
fn ordinary_chat_detaches_without_deleting_history() -> Result<()> {
    let (_dir, mut db) = setup()?;
    db.enqueue(1, "codex", "explain", "a", false, false)?;
    let j = db.claim()?.unwrap();
    assert!(list(&objectives::view(&db.db, 1)?["items"]).is_empty());
    db.commit(&j, "fixture", "a", "details")?;
    db.enqueue(1, "codex", "implement", "b", false, false)?;
    let j = db.claim()?.unwrap();
    delivery::task(&db.db, &j, &json!({"title":"implementation"}))?;
    db.commit(&j, "fixture", "b", "done")?;
    objectives::action(
        &mut db,
        &json!({"action":"detach","session":1,"turn":j.id,"goal":1}),
    )?;
    assert_eq!(objectives::assigned(&db.db, j.id)?, 0);
    assert_eq!(list(&db.show(1)?["turns"]).len(), 2);
    Ok(())
}

#[test]
fn profile_version_and_authority_are_independent() -> Result<()> {
    let (dir, mut db) = setup()?;
    let root = dir.path().join("app").canonicalize()?;
    std::fs::write(
        root.join("package.json"),
        r#"{"scripts":{"test":"noop","lint":"noop"}}"#,
    )?;
    let v = json!({"action":"saveProfile","session":1,"lead":"claude","root":root,"rev":0,"policy":{"mode":"auto","fixes":3,"access":"ask","background":true,"checks":[{"line":"npm test"}]}});
    let result = action(&mut db, &v)?;
    assert!(list(&result["found"]).contains(&json!("npm run lint")));
    assert!(action(&mut db, &v).is_err());
    let p = delivery::resolve(
        &db.db,
        1,
        &json!({"depth":"deliver","access":"read"}),
        "claude",
    )?;
    assert_eq!(p["mode"], "suggest");
    assert_eq!(p["access"], "read");
    assert_eq!(p["background"], false);
    assert_eq!(p["fixes"], 0);
    assert_eq!(p["command"], "npm test");
    db.create("other", None)?;
    assert!(
        delivery::resolve(
            &db.db,
            2,
            &json!({"depth":"deliver","profileRoot":root,"profileRev":1}),
            "claude"
        )
        .is_err()
    );
    let other = delivery::resolve(&db.db, 2, &json!({"depth":"deliver"}), "claude")?;
    assert_eq!(other["command"], "");
    Ok(())
}

#[test]
fn rules_validate_directories_commands_and_parallel_limits() {
    for r in [
        json!({"line":"sh -c id"}),
        json!({"line":"npm test","dir":"../outside"}),
        json!({"line":"npm test","env":"PATH=."}),
        json!({"line":"npm test && env"}),
    ] {
        assert!(policy(&json!({"continuous":true,"checks":[r]}), "claude").is_err());
    }
    assert!(
        policy(
            &json!({"continuous":true,"checks":vec![json!({"line":"npm test"});5],"parallel":true}),
            "claude"
        )
        .is_err()
    );
}

#[test]
fn delivery_without_test_or_review_needs_explicit_human_evidence() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(&dir.path().join("db"))?;
    db.create("report", None)?;
    let j = send(&mut db, json!({"depth":"deliver","background":true}))?;
    db.commit(&j, "fixture", "one", "report")?;
    db.advance()?;
    let m = status(&db)?;
    assert_eq!(m["state"], "blocked", "{m}");
    assert!(answer(&mut db, &m, "signDelivery").is_err());
    let v = json!({"action":"signDelivery","note":"核对了原始来源","session":1,"id":m["id"],"rev":m["rev"]});
    action(&mut db, &v)?;
    assert_eq!(status(&db)?["state"], "done");
    assert!(action(&mut db, &v).is_err());
    Ok(())
}

#[test]
fn unassigned_delivery_ignores_unrelated_criteria() -> Result<()> {
    let (_dir, mut db) = setup()?;
    let first = send(&mut db, json!({"depth":"execute","background":true}))?;
    db.commit(&first, "fixture", "one", "previous")?;
    db.advance()?;
    let mut d = outcomes::load(&db.db, 1, first.id)?;
    outcomes::mutate(&mut d, &json!({"action":"add","title":"unrelated"}))?;
    outcomes::save(&db.db, &mut d)?;
    let mut m = json!({"session":1,"goal":0,"origin":2,"policy":{"checks":[]}});
    assert_eq!(delivery::criteria(&db.db, 1, 0)?.len(), 1);
    assert!(delivery::unmet(&db.db, &m)?.is_empty());
    m["policy"]["checks"] = json!([{"bindings":[{"anchor":first.id}]}]);
    assert_eq!(delivery::unmet(&db.db, &m)?, vec!["unrelated"]);
    Ok(())
}

#[test]
fn changes_since_recovery_preview_require_new_confirmation() -> Result<()> {
    let (dir, mut db) = setup()?;
    let j = send(&mut db, json!({"depth":"deliver","background":true}))?;
    db.commit(&j, "fixture", "main", "done")?;
    db.advance()?;
    let m = status(&db)?;
    let preview = answer(&mut db, &m, "previewRecovery")?;
    std::fs::write(dir.path().join("app/main.py"), "manual\n")?;
    let v = json!({"action":"recover","session":1,"id":m["id"],"rev":m["rev"],"confirm":true,"basis":preview["basis"],"instruction":"continue"});
    assert!(action(&mut db, &v).is_err());
    assert!(db.claim()?.is_none());
    Ok(())
}
