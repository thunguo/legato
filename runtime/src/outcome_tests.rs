use crate::{
    db::Store,
    outcomes::{action, guard},
    timeline,
};
use anyhow::Result;
use serde_json::{Value, json};
use std::{fs, path::Path};
use tempfile::TempDir;
fn setup() -> Result<(TempDir, Store)> {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(&dir.path().join("home"))?;
    let root = dir.path().join("code");
    fs::create_dir(&root)?;
    fs::write(root.join("a.txt"), "old\n")?;
    store.create("login", Some(&root))?;
    store.enqueue(1, "codex", "keep old clients", "start", false, false)?;
    let j = store.claim()?.unwrap();
    let p = timeline::before(&store.db, 1, Some(j.id))?;
    fs::write(root.join("a.txt"), "after\n")?;
    timeline::journal(
        &store.db,
        p,
        Path::new(&j.cwd),
        "a.txt",
        Some("old\n"),
        Some("after\n"),
    )?;
    store.commit(&j, "fake", "session", "implemented")?;
    Ok((dir, store))
}
fn send(db: &mut Store, act: &str, rev: i64, extra: Value) -> Result<Value> {
    let mut v = json!({"session":1,"turn":1,"revision":rev,"action":act});
    for (k, x) in extra.as_object().unwrap() {
        v[k] = x.clone()
    }
    action(db, &v)
}
fn view(db: &mut Store) -> Result<Value> {
    send(db, "view", 0, json!({}))
}
fn review(db: &mut Store, rev: i64) -> Result<Value> {
    let p = view(db)?["profile"].clone();
    send(db, "review", rev, json!({"profile":p}))
}
const A: &str = r#"{"pass":false,"summary":"A","issues":[{"message":"retry","path":"a.txt","line":1},{"message":"second","path":"a.txt","line":1}]}"#;
const B: &str =
    r#"{"pass":false,"summary":"B","issues":[{"message":"do not retry","path":"a.txt","line":1}]}"#;
#[test]
fn parallel_readers_retain_conflicts_and_fix_only_the_selected_id() -> Result<()> {
    let (_tmp, mut db) = setup()?;
    send(&mut db, "add", 0, json!({"title":"compat"}))?;
    review(&mut db, 1)?;
    assert!(review(&mut db, 1).is_err());
    let a = db.claim()?.unwrap();
    let b = db.claim()?.unwrap();
    assert_ne!(a.sid, b.sid);
    assert_ne!(a.harness, b.harness);
    assert_eq!(a.options["access"], "read");
    assert!(a.prompt.contains("compat") && b.prompt.contains("+after"));
    assert_eq!(db.list()?.as_array().unwrap().len(), 1);
    let home = db.home.clone();
    let ids = [a.id, b.id];
    let gate = std::sync::Arc::new(std::sync::Barrier::new(2));
    let threads = ids.map(|id| {
        let home = home.clone();
        let gate = gate.clone();
        std::thread::spawn(move || -> Result<()> {
            let conn = Store::open(&home)?;
            gate.wait();
            for _ in 0..10 {
                guard(&conn.db, id)?;
            }
            Ok(())
        })
    });
    for h in threads {
        h.join().unwrap()?
    }
    db.commit(&b, "fixture", "b", B)?;
    let batch = view(&mut db)?["jobs"][0]["batch"].clone();
    assert!(send(&mut db, "merge", 2, json!({"batch":batch})).is_err());
    db.commit(&a, "fixture", "a", A)?;
    send(&mut db, "merge", 2, json!({"batch":batch}))?;
    let m = db.claim()?.unwrap();
    assert!(m.prompt.contains("do not retry") && m.prompt.contains("second"));
    assert_eq!(m.harness, "codex");
    db.commit(&m, "fixture", "m", "divergence")?;
    let jobs = view(&mut db)?["jobs"].clone();
    assert_eq!(jobs[0]["reply"], A);
    assert_eq!(jobs[1]["reply"], B);
    assert!(send(&mut db, "merge", 3, json!({"batch":batch})).is_err());
    let issue = &jobs[0]["issues"][1]["id"];
    send(&mut db, "flag", 3, json!({"issue":issue,"state":"ignore"}))?;
    assert!(
        send(
            &mut db,
            "fix",
            4,
            json!({"harness":"claude","issues":[issue]})
        )
        .unwrap_err()
        .to_string()
        .contains("重新打开")
    );
    send(&mut db, "flag", 4, json!({"issue":issue,"state":"open"}))?;
    let r = send(
        &mut db,
        "fix",
        5,
        json!({"harness":"claude","issues":[issue]}),
    )?;
    let j = db.claim()?.unwrap();
    guard(&db.db, j.id)?;
    assert_eq!(r["turns"][0], j.id);
    assert_eq!(j.sid, 1);
    assert_eq!(j.options["access"], "ask");
    assert!(j.prompt.contains("second") && !j.prompt.contains("retry"));
    Ok(())
}
#[test]
fn partial_retry_and_late_review_cannot_overwrite_live_task() -> Result<()> {
    let (tmp, mut db) = setup()?;
    review(&mut db, 0)?;
    let a = db.claim()?.unwrap();
    let b = db.claim()?.unwrap();
    db.commit(&a, "fixture", "a", A)?;
    db.end(b.id, "failed", "connection", false)?;
    assert!(send(&mut db, "retry", 1, json!({"job":a.id})).is_err());
    send(&mut db, "retry", 1, json!({"job":b.id}))?;
    let retry = db.claim()?.unwrap();
    assert_eq!(retry.harness, b.harness);
    assert_eq!(b.prompt, retry.prompt);
    assert!(db.claim()?.is_none());
    fs::write(tmp.path().join("code/a.txt"), "external")?;
    assert!(guard(&db.db, retry.id).is_err());
    db.commit(&retry, "fixture", "r", B)?;
    let info = view(&mut db)?;
    assert_eq!(info["jobs"][2]["stale"], true);
    assert!(
        send(
            &mut db,
            "merge",
            2,
            json!({"batch":info["jobs"][0]["batch"]})
        )
        .is_err()
    );
    assert!(
        send(
            &mut db,
            "fix",
            2,
            json!({"harness":"claude","issues":[info["jobs"][0]["issues"][0]["id"]]})
        )
        .is_err()
    );
    Ok(())
}
#[test]
fn check_requires_exit_evidence_and_matching_revision_and_disk() -> Result<()> {
    let (tmp, mut db) = setup()?;
    send(&mut db, "add", 0, json!({"title":"legacy"}))?;
    let item = view(&mut db)?["items"][0]["id"].clone();
    assert!(
        send(
            &mut db,
            "check",
            1,
            json!({"item":item,"command":"git status --short"})
        )
        .is_err()
    );
    for (i, expected) in ["unknown", "failed", "passed"].iter().enumerate() {
        send(
            &mut db,
            "check",
            1 + i as i64,
            json!({"item":item,"command":"cargo test"}),
        )?;
        let j = db.claim()?.unwrap();
        guard(&db.db, j.id)?;
        let summary = send(&mut db, "summary", 2 + i as i64, json!({}))?;
        assert_eq!(summary["verifying"], 1);
        assert_eq!(summary["reviewActive"], 0);
        if i > 0 {
            db.event(j.id, "check", &json!({"ok":i==2,"body":"fixture"}))?;
        }
        db.commit(&j, "local", "check", "I claim this passed")?;
        assert_eq!(view(&mut db)?["items"][0]["status"], *expected);
    }
    fs::write(tmp.path().join("code/a.txt"), "manual")?;
    assert_eq!(view(&mut db)?["items"][0]["status"], "stale");
    send(
        &mut db,
        "sign",
        4,
        json!({"item":item,"note":"tested manually"}),
    )?;
    assert_eq!(view(&mut db)?["items"][0]["status"], "manual");
    send(&mut db, "edit", 5, json!({"item":item,"title":"legacy v2"}))?;
    assert_eq!(view(&mut db)?["items"][0]["status"], "stale");
    assert!(send(&mut db, "remove", 5, json!({"item":item})).is_err());
    send(&mut db, "remove", 6, json!({"item":item}))?;
    assert_eq!(view(&mut db)?["items"], json!([]));
    assert_eq!(
        send(&mut db, "history", 7, json!({}))?
            .as_array()
            .unwrap()
            .len(),
        7
    );
    Ok(())
}
#[test]
fn suggestions_keep_user_changes_and_project_configuration_is_local() -> Result<()> {
    let (tmp, mut db) = setup()?;
    let mut profile = view(&mut db)?["profile"].clone();
    profile["lead"] = json!("claude");
    send(&mut db, "profile", 0, json!({"profile":profile}))?;
    assert!(send(&mut db, "profile", 0, json!({"profile":profile})).is_err());
    send(&mut db, "extract", 0, json!({"harness":"claude"}))?;
    let j = db.claim()?.unwrap();
    send(&mut db, "add", 1, json!({"title":"manual"}))?;
    db.commit(&j, "fixture", "c", r#"{"criteria":["proposal"]}"#)?;
    let report = view(&mut db)?;
    assert_eq!(report["jobs"][0]["oldSpec"], true);
    assert_eq!(report["jobs"][0]["suggestions"][0], "proposal");
    assert_eq!(report["items"][0]["title"], "manual");
    let other = tmp.path().join("other");
    fs::create_dir(&other)?;
    let sid = db.create("another", Some(&other))?["session"]
        .as_i64()
        .unwrap();
    db.enqueue(sid, "codex", "test", "another", false, false)?;
    let j = db.claim()?.unwrap();
    db.commit(&j, "fixture", "a", "ok")?;
    let report = action(&mut db, &json!({"action":"view","session":sid,"turn":j.id}))?;
    assert_eq!(report["profile"]["lead"], "codex");
    assert_eq!(report["items"], json!([]));
    assert!(send(&mut db, "member", 2, json!({"member":j.id})).is_err());
    Ok(())
}

#[test]
fn reopen_after_fix_rechecks_evidence_and_keeps_original_diff_and_opinions() -> Result<()> {
    let (_tmp, mut db) = setup()?;
    send(&mut db, "add", 0, json!({"title":"keep the old interface"}))?;
    let item = view(&mut db)?["items"][0]["id"].clone();
    send(
        &mut db,
        "sign",
        1,
        json!({"item":item,"note":"checked on the legacy client"}),
    )?;
    review(&mut db, 2)?;
    let a = db.claim()?.unwrap();
    let b = db.claim()?.unwrap();
    db.commit(&a, "fixture", "codex", A)?;
    db.commit(&b, "fixture", "claude", B)?;
    let issue = view(&mut db)?["jobs"][0]["issues"][1]["id"].clone();
    send(
        &mut db,
        "fix",
        3,
        json!({"harness":"claude","issues":[issue]}),
    )?;
    let fix = db.claim()?.unwrap();
    guard(&db.db, fix.id)?;
    let p = timeline::before(&db.db, 1, Some(fix.id))?;
    let root = Path::new(&fix.cwd);
    fs::write(root.join("a.txt"), "corrected\n")?;
    timeline::journal(
        &db.db,
        p,
        root,
        "a.txt",
        Some("after\n"),
        Some("corrected\n"),
    )?;
    db.commit(&fix, "fixture", "fix", "fixed the selected problem")?;
    let home = db.home.clone();
    drop(db);
    let mut db = Store::open(&home)?;
    assert!(db.claim()?.is_none());
    let doc = view(&mut db)?;
    assert_eq!(doc["items"][0]["status"], "stale");
    assert_eq!(doc["jobs"][0]["reply"], A);
    assert_eq!(doc["doc"]["members"], json!([1, fix.id]));
    assert_eq!(doc["doc"]["flags"][issue.as_str().unwrap()]["turn"], fix.id);
    let files = crate::changes::action(
        &mut db,
        &json!({"session":1,"turn":1,"action":"index","scope":"task"}),
    )?;
    let entries = files["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    let latest = crate::changes::action(
        &mut db,
        &json!({"session":1,"turn":fix.id,"action":"file","path":"a.txt","written":entries[0]["written"],"first":entries[1]["written"],"firstTurn":1}),
    )?;
    assert_eq!(latest["before"], "after\n");
    assert_eq!(latest["cumulative"]["before"], "old\n");
    assert_eq!(latest["after"], "corrected\n");
    send(
        &mut db,
        "check",
        4,
        json!({"item":item,"command":"cargo test"}),
    )?;
    let test = db.claim()?.unwrap();
    guard(&db.db, test.id)?;
    db.event(test.id, "check", &json!({"ok":true,"body":"test receipt"}))?;
    db.commit(&test, "fixture", "check", "done")?;
    review(&mut db, 5)?;
    let clean = r#"{"pass":true,"summary":"checked","issues":[]}"#;
    for _ in 0..2 {
        let job = db.claim()?.unwrap();
        guard(&db.db, job.id)?;
        assert!(job.prompt.contains("+corrected") && job.prompt.contains("test receipt"));
        db.commit(&job, "fixture", "review", clean)?;
    }
    let status = send(&mut db, "summary", 6, json!({}))?;
    assert_eq!(status["passed"], 1);
    assert_eq!(status["issues"], 0);
    assert_eq!(status["reviewers"], 2);
    assert_eq!(status["incomplete"], false);
    assert_eq!(view(&mut db)?["jobs"][1]["reply"], B);
    Ok(())
}

#[test]
fn empty_test_suites_are_not_evidence_of_acceptance() {
    use crate::outcomes::empty_suite;
    let none = "test result: ok. 0 passed; 0 failed; 1 ignored";
    let one = "test result: ok. 1 passed; 0 failed; 0 ignored";
    assert!(empty_suite("cargo test", none));
    assert!(!empty_suite(
        "cargo test",
        &format!("{none}\n{one}\n{none}")
    ));
    assert!(empty_suite(
        "npm test",
        "No tests found, exiting with code 0"
    ));
    assert!(empty_suite(
        "npm test",
        "No test files found, exiting with code 0"
    ));
    assert!(!empty_suite(
        "npm run build",
        "No tests found, exiting with code 0"
    ));
    assert!(empty_suite("python3 -m unittest", "Ran 0 tests in 0.000s"));
}

fn completed_batch(db: &mut Store) -> Result<()> {
    let rev = view(db)?["doc"]["rev"].as_i64().unwrap();
    review(db, rev)?;
    for answer in [A, B] {
        let j = db.claim()?.unwrap();
        db.commit(&j, "fixture", &format!("review-{}", j.id), answer)?;
    }
    Ok(())
}

#[test]
fn ordinary_fix_binds_frozen_review_and_rechecks_files() -> Result<()> {
    for h in ["codex", "claude"] {
        let (temp, mut db) = setup()?;
        send(&mut db, "add", 0, json!({"title":"legacy-X99"}))?;
        completed_batch(&mut db)?;
        db.dispatch(
            1,
            h,
            "只修第二条，保留旧接口",
            "apply",
            false,
            false,
            &json!({"access":"ask"}),
        )?;
        let j = db.claim()?.unwrap();
        let sent = crate::context::select(&db.db, &j, 0)?.0;
        let target = sent.iter().find(|x| x["key"] == "active-goal").unwrap()["body"]
            .as_str()
            .unwrap();
        assert!(
            target.contains("second") && target.contains("legacy-X99") && !target.contains("retry")
        );
        assert_eq!(view(&mut db)?["doc"]["members"], json!([1, j.id]));
        guard(&db.db, j.id)?;
        fs::write(temp.path().join("code/a.txt"), "manual\n")?;
        assert!(guard(&db.db, j.id).is_err());
    }
    Ok(())
}

#[test]
fn ambiguous_batches_require_explicit_current_identity() -> Result<()> {
    let (_temp, mut db) = setup()?;
    completed_batch(&mut db)?;
    completed_batch(&mut db)?;
    let query = json!({"session":1,"action":"resolve","text":"只修第二条"});
    let list = crate::objectives::action(&mut db, &query)?;
    assert_eq!(list.as_array().unwrap().len(), 2);
    assert_ne!(list[0]["batch"], list[1]["batch"]);
    assert!(
        db.enqueue(1, "codex", "只修第二条", "auto", false, false)
            .is_err()
    );
    assert!(
        db.dispatch(
            1,
            "codex",
            "只修第二条",
            "skip",
            false,
            false,
            &json!({"access":"ask","exclude":["t:1"],"issueRef":list[0]})
        )
        .is_err()
    );
    let rev = list[0]["rev"].as_i64().unwrap();
    send(
        &mut db,
        "flag",
        rev,
        json!({"issue":list[0]["id"],"state":"ignore"}),
    )?;
    assert!(
        db.dispatch(
            1,
            "claude",
            "只修第二条",
            "old",
            false,
            false,
            &json!({"access":"ask","issueRef":list[1]})
        )
        .is_err()
    );
    let now = crate::objectives::action(&mut db, &query)?;
    assert!(
        db.dispatch(
            1,
            "claude",
            "只修第二条",
            "closed",
            false,
            false,
            &json!({"access":"ask","issueRef":now[0]})
        )
        .is_err()
    );
    db.dispatch(
        1,
        "claude",
        "只修第二条",
        "correct",
        false,
        false,
        &json!({"access":"ask","issueRef":now[1]}),
    )?;
    let j = db.claim()?.unwrap();
    let bound: Value = db
        .db
        .query_row("select detail from relay where turn=?", [j.id], |r| {
            r.get(0)
        })?;
    assert_eq!(bound["id"], list[1]["id"]);
    Ok(())
}

#[test]
fn direct_issue_selection_without_an_ordinal_uses_the_pinned_review() -> Result<()> {
    let (_tmp, mut store) = setup()?;
    completed_batch(&mut store)?;
    let choices = crate::objectives::action(
        &mut store,
        &json!({"session":1,"action":"resolve","text":"只修第二条"}),
    )?;
    let mut selected = choices[0].clone();
    selected["snapshot"] = json!(true);
    let opts = json!({"access":"ask","issueRef":selected});
    assert!(
        store
            .dispatch(1, "claude", "只修第一条", "conflict", false, false, &opts)
            .is_err()
    );
    store.dispatch(1, "claude", "请修复这里", "explicit", false, false, &opts)?;
    let job = store.claim()?.unwrap();
    let input = crate::context::select(&store.db, &job, 0)?.0;
    let body = input.iter().find(|x| x["key"] == "active-goal").unwrap()["body"]
        .as_str()
        .unwrap();
    assert!(body.contains("second") && !body.contains("do not retry"));
    Ok(())
}

#[test]
fn task_boundary_discussing_reviews_does_not_register_a_fix() -> Result<()> {
    let (_temp, mut db) = setup()?;
    completed_batch(&mut db)?;
    for (i, text) in [
        "解释第二条",
        "第二条为什么需要修改",
        "第二条先别修，解释一下",
    ]
    .iter()
    .enumerate()
    {
        db.dispatch(
            1,
            "claude",
            text,
            &format!("discuss-{i}"),
            false,
            false,
            &json!({"access":"ask"}),
        )?;
        let j = db.claim()?.unwrap();
        assert!(
            json!(crate::context::select(&db.db, &j, 0)?.0)
                .to_string()
                .contains("second")
        );
        assert_eq!(view(&mut db)?["doc"]["members"], json!([1]));
        db.commit(&j, "fixture", &format!("explain-{i}"), "ok")?;
    }
    assert!(
        db.dispatch(
            1,
            "codex",
            "修复第九条",
            "bad",
            false,
            false,
            &json!({"access":"ask"})
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn task_boundary_decisions_prioritize_explicit_requirements() -> Result<()> {
    let (_temp, mut db) = setup()?;
    send(&mut db, "add", 0, json!({"title":"legacy-X99"}))?;
    for i in 0..23 {
        db.enqueue(
            1,
            "codex",
            "another request",
            &format!("chat-{i}"),
            false,
            false,
        )?;
        let j = db.claim()?.unwrap();
        db.commit(&j, "fixture", &format!("talk-{i}"), "ok")?;
    }
    db.enqueue(1, "claude", "what was decided", "read", false, false)?;
    let j = db.claim()?.unwrap();
    crate::context::select(&db.db, &j, 0)?;
    let hit = crate::recall::lookup(&db.db, &j, &json!({"kind":"decisions"}))?;
    assert!(hit.to_string().contains("legacy-X99"));
    Ok(())
}

#[test]
fn multiple_pinned_issues_validate_together_before_dispatch() -> Result<()> {
    let (_temp, mut db) = setup()?;
    completed_batch(&mut db)?;
    let unrelated = crate::objectives::action(
        &mut db,
        &json!({"session":1,"action":"resolve","text":"修改第二个函数"}),
    )?;
    assert_eq!(unrelated, json!([]));
    let mut refs = vec![];
    for text in ["修第一条", "修第二条"] {
        let result = crate::objectives::action(
            &mut db,
            &json!({"action":"resolve","session":1,"text":text}),
        )?;
        let mut r = result[0].clone();
        r["snapshot"] = json!(true);
        refs.push(r);
    }
    let opts = json!({"access":"ask","issueRef":refs});
    let mut stale = opts.clone();
    stale["issueRef"][1]["rev"] = json!(10000);
    assert!(
        db.dispatch(1, "codex", "修复已选问题", "stale", false, false, &stale)
            .is_err()
    );
    assert_eq!(view(&mut db)?["doc"]["members"], json!([1]));
    db.dispatch(
        1,
        "codex",
        "修复已选问题，不要改其他文件",
        "both",
        false,
        false,
        &opts,
    )?;
    let j = db.claim()?.unwrap();
    let input = crate::context::select(&db.db, &j, 0)?.0;
    let body = input.iter().find(|m| m["key"] == "active-goal").unwrap()["body"]
        .as_str()
        .unwrap();
    let d = view(&mut db)?;
    for r in refs {
        let id = r["id"].as_str().unwrap();
        assert!(body.contains(id));
        assert_eq!(d["doc"]["flags"][id]["turn"], j.id);
    }
    assert_eq!(d["doc"]["members"], json!([1, j.id]));
    Ok(())
}
