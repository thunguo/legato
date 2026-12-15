use crate::db::{Job, Store};
use serde_json::{Value, json};
use std::{fs, path::Path};
use tempfile::{TempDir, tempdir};

fn setup() -> (TempDir, Store) {
    let d = tempdir().unwrap();
    let db = Store::open(&d.path().join("store")).unwrap();
    for name in ["a", "b"] {
        let path = d.path().join(name);
        fs::create_dir_all(&path).unwrap();
        db.create(name, Some(&path)).unwrap();
    }
    db.create("standalone", None).unwrap();
    db.create("another", Some(&d.path().join("a"))).unwrap();
    (d, db)
}
fn mem(db: &mut Store, sid: i64) -> Value {
    db.memory(&json!({"action":"list","session":sid})).unwrap()
}
fn add(db: &mut Store, scope: &str, body: &str) -> i64 {
    db.memory(&json!({"action":"add","session":1,"scope":scope,"body":body}))
        .unwrap()["id"]
        .as_i64()
        .unwrap()
}
fn next(db: &mut Store, sid: i64, h: &str, prompt: &str, omit: &[&str]) -> Job {
    db.dispatch(
        sid,
        h,
        prompt,
        &uuid::Uuid::new_v4().to_string(),
        false,
        false,
        &json!({"exclude":omit}),
    )
    .unwrap();
    db.claim().unwrap().unwrap()
}
fn complete(db: &mut Store, j: &Job, a: &str) {
    db.commit(j, "test", &format!("native-{}", j.id), a)
        .unwrap();
}
#[test]
fn four_scopes_confirmation_isolation_and_undo() {
    let (d, mut db) = setup();
    add(&mut db, "instruction", "compat-v1");
    add(&mut db, "session", "only-this-thread");
    db.memory(&json!({"action":"policy","session":1,"harness":"claude"}))
        .unwrap();
    let j = next(
        &mut db,
        1,
        "codex",
        "请用中文，保留旧接口。私有标记 AX-32",
        &[],
    );
    complete(&mut db, &j, "ok");
    let e = db.claim().unwrap().unwrap();
    assert_eq!(e.harness, "claude");
    assert!(e.prompt.contains("LEGATO_MEMORY_V1"));
    assert!(db.plan(&e, "test").unwrap().history.is_empty());
    complete(
        &mut db,
        &e,
        &json!({"items":[
         {"scope":"user","body":"review in Chinese","quote":"请用中文","conflict":false},
         {"scope":"project","body":"compat-client","quote":"保留旧接口","conflict":false},
         {"scope":"project","body":"fabricated","quote":"not present","conflict":false},
         {"scope":"project","body":"remove-old","quote":"旧接口","conflict":true}
        ]})
        .to_string(),
    );
    db.advance().unwrap();
    db.advance().unwrap();
    assert_eq!(db.list().unwrap().as_array().unwrap().len(), 4);
    assert!(db.claim().unwrap().is_none());
    let mut db = Store::open(&db.home).unwrap();
    assert!(db.launch_round(e.sid,&json!({"mode":"compare","team":[{"harness":"codex"},{"harness":"claude"}],"text":"hidden"})).is_err());
    let own = mem(&mut db, 1);
    let ours = own["materials"].to_string();
    assert!(
        ours.contains("compat-client")
            && ours.contains("compat-v1")
            && ours.contains("only-this-thread")
            && !ours.contains("remove-old")
            && !ours.contains("review in Chinese")
    );
    let other = mem(&mut db, 4)["materials"].to_string();
    assert!(other.contains("compat-client") && !other.contains("only-this-thread"));
    assert_eq!(mem(&mut db, 3)["materials"], json!([]));
    let note = own["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["scope"] == "user")
        .unwrap();
    let mut db = Store::open(&d.path().join("store")).unwrap();
    let before = next(&mut db, 2, "claude", "go", &[]);
    assert!(db.plan(&before, "test").unwrap().history.is_empty());
    complete(&mut db, &before, "ok");
    let approval = json!({"action":"approve","id":note["id"],"rev":1});
    db.memory(&approval).unwrap();
    assert!(db.memory(&approval).is_err());
    let j = next(&mut db, 2, "claude", "again", &[]);
    let q = db.plan(&j, "test").unwrap().quoted_prompt("again");
    assert!(
        q.contains("review in Chinese")
            && !q.contains("AX-32")
            && !q.contains("compat-")
            && !q.contains("请用中文")
    );
    complete(&mut db, &j, "ok");
    db.memory(&json!({"action":"undo","id":note["id"],"rev":2}))
        .unwrap();
    let j = next(&mut db, 2, "claude", "after undo", &[]);
    let p = db.plan(&j, "test").unwrap();
    assert!(p.native.is_none() && !p.quoted_prompt("next").contains("review in Chinese"));
}
#[test]
fn exclusions_rebuild_instead_of_reusing_old_thread() {
    let (_d, mut db) = setup();
    let a = add(&mut db, "user", "hint-A");
    add(&mut db, "project", "hint-B");
    assert_eq!(a, 1);
    let first = next(&mut db, 1, "codex", "word-X", &[]);
    let p = db.plan(&first, "test").unwrap();
    assert!(p.quoted_prompt("x").contains("hint-A"));
    complete(&mut db, &first, "reply-X");
    let j = next(&mut db, 1, "codex", "once", &["m:1", "t:1"]);
    let p = db.plan(&j, "test").unwrap();
    assert!(p.native.is_none());
    let receipt = db.receipt(j.id).unwrap();
    let m = receipt["sent"].to_string();
    assert!(!m.contains("hint-A") && !m.contains("word-X") && m.contains("hint-B"));
    complete(&mut db, &j, "ok");
    let again = next(&mut db, 1, "codex", "again", &[]);
    let p = db.plan(&again, "test").unwrap();
    assert!(
        p.native.is_none()
            && p.quoted_prompt("x").contains("hint-A")
            && p.quoted_prompt("x").contains("word-X")
    );
    complete(&mut db, &again, "ok");
    let edit = json!({"action":"edit","id":a,"rev":1,"body":"hint-A2"});
    db.memory(&edit).unwrap();
    assert!(db.memory(&edit).is_err());
    let j = next(&mut db, 1, "codex", "after edit", &[]);
    let p = db.plan(&j, "test").unwrap();
    assert!(p.native.is_none() && p.quoted_prompt("x").contains("hint-A2"));
    assert_eq!(db.receipt(first.id).unwrap()["sent"][0]["body"], "hint-A");
    assert!(
        db.memory(&json!({"action":"remove","id":2,"rev":1,"session":2}))
            .is_err()
    );
    db.memory(&json!({"action":"remove","id":2,"rev":1,"session":1}))
        .unwrap();
    assert!(!mem(&mut db, 1)["materials"].to_string().contains("hint-B"));
    db.memory(&json!({"action":"undo","id":2,"rev":2,"session":1}))
        .unwrap();
    assert!(mem(&mut db, 1)["materials"].to_string().contains("hint-B"));
}
#[test]
fn workflow_returns_only_the_selection_and_review_once_per_harness() {
    let (d, mut db) = setup();
    let first = next(&mut db, 1, "claude", "inspect", &[]);
    db.plan(&first, "test").unwrap();
    complete(&mut db, &first, "ready");
    let file = d.path().join("a/notes");
    fs::write(&file, "old").unwrap();
    let g = json!({"title":"release","nodes":[
  {"id":"a","kind":"compare","title":"implement","prompt":"choose","deps":[],"team":[{"harness":"codex","access":"ask"},{"harness":"claude","access":"ask"}]},
  {"id":"b","title":"review","prompt":"review","kind":"read","harness":"codex","deps":["a"]}]});
    let f = db
        .flow(&json!({"session":1,"action":"save","graph":g}))
        .unwrap();
    db.flow(&json!({"action":"run","session":1,"flow":f["flow"],"rev":f["rev"]}))
        .unwrap();
    db.advance().unwrap();
    let mut jobs = vec![];
    for label in ["discard-AX", "chosen-BY"] {
        let j = db.claim().unwrap().unwrap();
        crate::copies::save(
            &mut db,
            j.sid,
            Path::new(&j.cwd),
            "notes",
            Some("old"),
            label,
        )
        .unwrap();
        db.event(
            j.id,
            "tool",
            &json!({"ok":true,"label":"运行 cargo test","body":format!("check-{label}")}),
        )
        .unwrap();
        complete(&mut db, &j, &format!("answer-{label}"));
        jobs.push(j);
    }
    db.advance().unwrap();
    assert_eq!(mem(&mut db, 1)["materials"], json!([]));
    let a = db.decisions().unwrap()[0]["anchor"].as_i64().unwrap();
    let b = &jobs[1];
    fs::write(&file, "external edit").unwrap();
    assert!(
        db.round_action(
            a,
            &json!({"action":"adopt","member":jobs[0].sid,"turn":jobs[0].id,"merge":true})
        )
        .is_err()
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), "external edit");
    let conflict = mem(&mut db, 1)["materials"].to_string();
    assert!(
        conflict.contains("合入冲突")
            && !conflict.contains("discard-AX")
            && !conflict.contains("chosen-BY")
    );
    fs::write(&file, "old").unwrap();
    db.round_action(
        a,
        &json!({"action":"adopt","member":b.sid,"turn":b.id,"merge":true}),
    )
    .unwrap();
    db.advance().unwrap();
    let review = db.claim().unwrap().unwrap();
    assert!(!review.prompt.contains("discard-AX"));
    complete(&mut db, &review, "1. spelling\n2. missing guard");
    db.advance().unwrap();
    let mut db = Store::open(&db.home).unwrap();
    db.advance().unwrap();
    let j = next(&mut db, 1, "claude", "只修第二个问题", &[]);
    let p = db.plan(&j, "test").unwrap();
    let text = p.quoted_prompt("x");
    for key in [
        "用户采纳候选 B",
        "answer-chosen-BY",
        "check-chosen-BY",
        "合入 notes",
        "2. missing guard",
    ] {
        assert!(text.contains(key), "{text}");
    }
    assert!(!text.contains("discard-AX") && p.native.is_some());
    assert!(db.flows(1).unwrap().to_string().contains("discard-AX"));
    complete(&mut db, &j, "done");
    let j = next(&mut db, 1, "claude", "again", &[]);
    assert!(db.plan(&j, "test").unwrap().history.is_empty());
    complete(&mut db, &j, "done");
    let j = next(&mut db, 1, "codex", "return", &[]);
    let text = db.plan(&j, "test").unwrap().quoted_prompt("x");
    assert_eq!(text.matches("2. missing guard").count(), 1);
    assert!(!text.contains("discard-AX"));
    assert_eq!(mem(&mut db, 4)["materials"], json!([]));
}
#[test]
fn memory_is_shared_by_new_rounds_and_frozen_graph_inputs() {
    let (d, mut db) = setup();
    fs::write(d.path().join("a/AGENTS.md"), "native-only").unwrap();
    assert_eq!(mem(&mut db, 1)["native"][0]["body"], "native-only");
    add(&mut db, "instruction", "rule-A");
    add(&mut db, "user", "skip-X");
    db.launch_round(1,&json!({"mode":"compare","team":[{"harness":"codex"},{"harness":"claude"}],"text":"compare","exclude":["m:2"]})).unwrap();
    db.advance().unwrap();
    for _ in 0..2 {
        let j = db.claim().unwrap().unwrap();
        let q = db.plan(&j, "test").unwrap().quoted_prompt("x");
        assert!(q.contains("rule-A") && !q.contains("skip-X") && !q.contains("native-only"));
        complete(&mut db, &j, "ok");
    }
    let plan = next(&mut db, 4, "codex", "independent", &[]);
    complete(&mut db, &plan, "ok");
    db.flow(
        &json!({"session":4,"action":"plan","harness":"claude","text":"plan","exclude":["m:2"]}),
    )
    .unwrap();
    let planner = db.claim().unwrap().unwrap();
    assert!(planner.prompt.contains("rule-A") && !planner.prompt.contains("skip-X"));
    complete(&mut db,&planner,&json!({"title":"one","nodes":[{"id":"one","title":"test","prompt":"verify","kind":"read","harness":"codex","deps":[]}]}).to_string());
    db.advance().unwrap();
    let node = db.claim().unwrap().unwrap();
    assert!(node.prompt.contains("rule-A") && !node.prompt.contains("skip-X"));
}

#[test]
fn compact_keeps_rules_decisions_and_originals_and_exclusion_pauses_background_jobs() {
    let (_d, mut db) = setup();
    add(&mut db, "instruction", "STANDING-123");
    let j = next(&mut db, 1, "codex", "原始要求", &[]);
    let long = format!("决定保留旧接口\n{}", "earlier ".repeat(27000));
    complete(&mut db, &j, &long);
    for i in 0..3 {
        let j = next(&mut db, 1, "codex", &format!("message-{i}"), &[]);
        complete(&mut db, &j, &"recent ".repeat(7500));
    }
    db.memory(&json!({"action":"policy","session":1,"harness":"codex"}))
        .unwrap();
    let j = next(&mut db, 1, "claude", "next", &["t:2"]);
    let p = db.plan(&j, "test").unwrap();
    let q = p.quoted_prompt("next");
    assert!(
        q.contains("当前规则 · 项目指令")
            && q.contains("STANDING-123")
            && q.contains("决定保留旧接口")
            && q.contains("message-2")
            && !q.contains("message-0")
            && !q.contains("earlier ")
    );
    assert_eq!(db.receipt(j.id).unwrap()["compressed"], 1);
    assert!(
        db.show(1).unwrap()["messages"]
            .to_string()
            .contains("earlier ")
    );
    complete(&mut db, &j, "ok");
    assert!(db.claim().unwrap().is_none());
}
