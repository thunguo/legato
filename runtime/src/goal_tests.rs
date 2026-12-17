use crate::{
    context,
    db::Store,
    objectives::{action, assigned},
    recall::lookup,
};
use anyhow::Result;
use serde_json::json;

#[test]
fn rename_keeps_task_identity_and_rejects_stale_edits() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut db = Store::open(tmp.path())?;
    db.create("tasks", None)?;
    let v = action(
        &mut db,
        &json!({"session":1,"action":"create","title":"login"}),
    )?;
    let request = json!({"session":1,"action":"rename","goal":v["current"],"target":v["current"],"title":"compat","epoch":v["epoch"]});
    let renamed = action(&mut db, &request)?;
    assert_eq!(renamed["items"][0]["title"], "compat");
    assert_eq!(renamed["current"], v["current"]);
    assert!(action(&mut db, &request).is_err());
    Ok(())
}

#[test]
fn queued_turn_and_approval_stay_with_source_task_after_switch() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path())?;
    store.create("tasks", None)?;
    store.enqueue(1, "codex", "ordinary-private", "s", false, false)?;
    let first = store.claim()?.unwrap();
    store.commit(&first, "fixture", "first", "not-for-A")?;
    let a = action(
        &mut store,
        &json!({"session":1,"action":"create","title":"login"}),
    )?["current"]
        .clone();
    store.enqueue(1, "codex", "task-A-request", "a", false, false)?;
    let ja = store.claim()?.unwrap();
    let sent = context::select(&store.db, &ja, 2)?;
    assert!(sent.1 && !json!(sent.0).to_string().contains("not-for-A"));
    store.enqueue(1, "claude", "queued", "q", true, false)?;
    let b = action(
        &mut store,
        &json!({"session":1,"action":"create","title":"docs"}),
    )?["current"]
        .clone();
    let id = store.ask(
        ja.id,
        "approval",
        &[json!({"id":"choice","question":"Use A?"})],
    )?;
    assert_eq!(store.inbox()?[0]["goalTitle"], "login");
    store.answer(id, "yes")?;
    store.forwarded(ja.id, id)?;
    store.commit(&ja, "fixture", "a", "task-A-answer")?;
    let queued = store.claim()?.unwrap();
    assert_eq!(json!(assigned(&store.db, queued.id)?), a);
    let record = json!(context::select(&store.db, &queued, 0)?.0).to_string();
    assert!(
        record.contains("task-A-answer")
            && !record.contains("ordinary-private")
            && !record.contains("docs")
    );
    store.commit(&queued, "fixture", "q", "task-A-answer-2")?;
    let receipt = store.receipt(queued.id)?;
    store.enqueue(1, "codex", "docs only", "b", false, false)?;
    let j = store.claim()?.unwrap();
    assert_eq!(json!(assigned(&store.db, j.id)?), b);
    let sent = json!(context::select(&store.db, &j, 0)?.0).to_string();
    assert!(!sent.contains("task-A-answer"));
    assert_eq!(
        lookup(&store.db, &j, &json!({"kind":"search","query":"task-A"}))?["results"],
        json!([])
    );
    store.commit(&j, "fixture", "b", "doc result")?;
    let split = action(
        &mut store,
        &json!({"session":1,"action":"split","title":"more","turns":[j.id]}),
    )?;
    assert_ne!(split["current"], b);
    action(
        &mut store,
        &json!({"session":1,"action":"merge","target":a}),
    )?;
    drop(store);
    let store = Store::open(dir.path())?;
    assert_eq!(store.receipt(queued.id)?, receipt);
    assert_eq!(json!(assigned(&store.db, j.id)?), a);
    assert_eq!(
        store.show(1)?["goals"]["items"].as_array().unwrap().len(),
        2
    );
    Ok(())
}

#[test]
fn archived_original_after_compaction_respects_live_revocation_and_session() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    db.create("many", None)?;
    db.create("private", None)?;
    let original = format!("{}early-phrase", "界".repeat(280));
    let tx = db.db.transaction()?;
    for i in 1..=1001 {
        let body = match i {
            1 => original.clone(),
            2 => "excluded-secret".to_string(),
            1001 => "other-session-secret".to_string(),
            _ => format!("filler {i} {}", "z".repeat(125)),
        };
        tx.execute("INSERT INTO turns(session,client_key,harness,prompt,state) VALUES(?,?,'claude',?,'done')",rusqlite::params![if i==1001{2}else{1},i,body])?;
        tx.execute(
            "INSERT INTO messages(turn,role,body) VALUES(?,'user',?)",
            rusqlite::params![i, if i == 1 { "retain version 614" } else { "next" }],
        )?;
        tx.execute(
            "INSERT INTO messages(turn,role,body) VALUES(?,'assistant',?)",
            rusqlite::params![i, body],
        )?;
    }
    tx.commit()?;
    db.dispatch(
        1,
        "codex",
        "find prior constraint",
        "latest",
        false,
        false,
        &json!({"exclude":["t:2"],"window":32000}),
    )?;
    let j = db.claim()?.unwrap();
    let (sent, _, compressed) = context::select(&db.db, &j, 0)?;
    assert!(
        compressed
            && !json!(sent).to_string().contains("excluded-secret")
            && !json!(sent).to_string().contains("early-phrase")
    );
    let args = json!({"kind":"search","query":"early-phrase"});
    let hit = lookup(&db.db, &j, &args)?;
    assert_eq!(hit["results"][0]["id"], "msg:2");
    assert_eq!(hit["results"][0]["excerpt"], true);
    let read = json!({"kind":"message","id":"msg:2"});
    let full = lookup(&db.db, &j, &read)?;
    assert_eq!(full["results"][0]["body"], original);
    for item in [
        json!({"kind":"message","id":"msg:4"}),
        json!({"kind":"message","id":"msg:2002","session":2}),
        json!({"kind":"search","query":"secret"}),
    ] {
        let result = lookup(&db.db, &j, &item);
        if item["id"].is_string() {
            assert!(result.is_err())
        } else {
            assert_eq!(result?["results"], json!([]));
        }
    }
    lookup(&db.db, &j, &json!({"kind":"suggest","query":"proposal"}))?;
    let state = action(&mut db, &json!({"session":1,"action":"list"}))?;
    assert_eq!(state["current"], 0);
    assert_eq!(state["suggestion"]["title"], "proposal");
    action(&mut db, &json!({"session":1,"action":"revoke","key":"t:1"}))?;
    assert!(lookup(&db.db, &j, &read).is_err());
    Ok(())
}

#[test]
fn task_boundary_steering_and_native_plan() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    db.create("tasks", None)?;
    action(&mut db, &json!({"session":1,"action":"create","title":"A"}))?;
    db.enqueue(1, "codex", "task A", "a", false, false)?;
    let j = db.claim()?.unwrap();
    db.db.execute(
        "INSERT INTO events(turn,kind,data) VALUES(?,'steer_ready','{}')",
        [j.id],
    )?;
    crate::tasks::native(
        &db.db,
        j.id,
        &json!([{"step":"secret-A","status":"pending"}]),
    )?;
    assert!(
        json!(context::seed(&db.db, 1, &json!([]))?)
            .to_string()
            .contains("secret-A")
    );
    let excluded = json!(context::seed(&db.db, 1, &json!(["t:1"]))?);
    action(&mut db, &json!({"session":1,"action":"create","title":"B"}))?;
    assert!(db.steer(1, j.id, "B only").is_err());
    db.commit(&j, "fixture", "f", "done")?;
    assert!(
        !json!(context::seed(&db.db, 1, &json!([]))?)
            .to_string()
            .contains("secret-A")
    );
    assert!(!excluded.to_string().contains("secret-A"));
    Ok(())
}

#[test]
fn edit_inside_task_copies_only_that_tasks_messages_and_plan() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    db.create("tasks", None)?;
    let mut goal = json!(0);
    for title in ["unrelated", "active"] {
        goal = action(
            &mut db,
            &json!({"session":1,"action":"create","title":title}),
        )?["current"]
            .clone();
        db.enqueue(1, "codex", title, title, false, false)?;
        let j = db.claim()?.unwrap();
        crate::tasks::native(
            &db.db,
            j.id,
            &json!([{"step":"same","status":"pending"},{"step":title,"status":"pending"}]),
        )?;
        db.commit(&j, "fixture", title, "done")?;
        assert_eq!(db.show(1)?["tasks"]["items"].as_array().unwrap().len(), 2);
    }
    db.enqueue(1, "codex", "old", "edit", false, false)?;
    let old = db.claim()?.unwrap();
    db.commit(&old, "fixture", "old", "done")?;
    let req = json!({"edit":{"turn":old.id,"kind":"dialog"},"harness":"codex","text":"edited"});
    crate::timeline::edit(&mut db, &req, 1, &json!({"goal":goal}))?;
    let j = db.claim()?.unwrap();
    let sent = json!(context::select(&db.db, &j, 0)?.0).to_string();
    assert!(sent.contains("active") && sent.contains("same") && !sent.contains("unrelated"));
    assert_eq!(assigned(&db.db, j.id)?, 0);
    Ok(())
}
