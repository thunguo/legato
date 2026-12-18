use super::db::Store;
use serde_json::json;
use tempfile::{TempDir, tempdir};

fn setup() -> (TempDir, Store) {
    let dir = tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    store.create("local", None).unwrap();
    (dir, store)
}

fn enqueue(db: &mut Store, sid: i64, h: &str, text: &str, key: &str) -> i64 {
    db.enqueue(sid, h, text, key, false, false).unwrap()["turn"]
        .as_i64()
        .unwrap()
}

#[test]
fn original_messages_and_two_cursors_survive_reopening() {
    let (dir, mut db) = setup();
    let trace = [
        ("claude", "one\n保留旧协议", "A", "c", vec![]),
        ("codex", "Review", "B", "x", vec!["one\n保留旧协议", "A"]),
        ("claude", "第二条", "C", "c", vec!["Review", "B"]),
        ("claude", "继续", "D", "c", vec![]),
        ("codex", "再审", "E", "x", vec!["第二条", "C", "继续", "D"]),
    ];
    for (i, (h, prompt, reply, native, expected)) in trace.iter().enumerate() {
        db = Store::open(dir.path()).unwrap();
        enqueue(&mut db, 1, h, prompt, &i.to_string());
        let j = db.claim().unwrap().unwrap();
        let plan = db.plan(&j, "local").unwrap();
        if i > 1 {
            assert_eq!(plan.native.as_deref(), Some(*native));
        }
        assert_eq!(
            plan.history
                .iter()
                .map(|m| m["body"].as_str().unwrap())
                .collect::<Vec<_>>(),
            *expected
        );
        db.commit(&j, "local", native, reply).unwrap();
    }
    let s = db.show(1).unwrap();
    assert_eq!(s["messages"].as_array().unwrap().len(), 10);
    assert_eq!(s["bindings"].as_array().unwrap().len(), 2);
    assert_eq!(s["turns"][3]["handoff"]["mode"], "resume");
    assert_eq!(s["turns"][4]["handoff"]["transferred"], json!([5, 6, 7, 8]));
}

#[test]
fn client_retry_is_idempotent_and_busy_requires_consent() {
    let (_dir, mut db) = setup();
    let id = enqueue(&mut db, 1, "claude", "t", "x");
    assert_eq!(id, enqueue(&mut db, 1, "claude", "t", "x"));
    assert!(db.enqueue(1, "codex", "t", "x", true, false).is_err());
    assert!(
        db.enqueue(1, "claude", "t", "different", false, false)
            .is_err()
    );
    db.enqueue(1, "codex", "review", "2", true, true).unwrap();
    let a = db.claim().unwrap().unwrap();
    assert!(db.claim().unwrap().is_none());
    db.commit(&a, "cli", "native", "a").unwrap();
    let b = db.claim().unwrap().unwrap();
    assert!(b.plan_mode);
    assert_eq!(db.plan(&b, "other").unwrap().history.len(), 2);
}

#[test]
fn restart_quarantines_unacknowledged_native_turn_and_expires_its_question() {
    let (dir, mut db) = setup();
    enqueue(&mut db, 1, "codex", "first", "1");
    let a = db.claim().unwrap().unwrap();
    db.commit(&a, "bin", "thread", "answer").unwrap();
    let id = enqueue(&mut db, 1, "codex", "lost", "2");
    db.claim().unwrap();
    let q = db
        .ask(id, "n", &[json!({"id":"1","question":"Q"})])
        .unwrap();
    db.enqueue(1, "claude", "later", "3", true, false).unwrap();
    drop(db);
    let mut db = Store::open(dir.path()).unwrap();
    db.recover().unwrap();
    assert!(db.inbox().unwrap().as_array().unwrap().is_empty());
    assert!(db.answer(q, "late").is_err());
    let snap = db.show(1).unwrap();
    assert_eq!(snap["turns"][1]["state"], "unknown");
    assert_eq!(snap["turns"][2]["state"], "blocked");
    assert_eq!(snap["bindings"], json!([]));
    assert!(db.claim().unwrap().is_none());
    db.release(1).unwrap();
    let j = db.claim().unwrap().unwrap();
    assert_eq!(j.prompt, "later");
    let history = db.plan(&j, "sdk").unwrap().history;
    assert_eq!(history.iter().filter(|m| m["seq"] != 0).count(), 2);
    assert!(history.iter().any(|m| m["key"] == "queue-release"));
}

#[test]
fn questions_are_per_attempt_and_first_valid_answer_wins() {
    let (dir, mut db) = setup();
    db.create("second", None).unwrap();
    let fields = [
        json!({"id":"v","question":"Which?","options":[{"label":"v1"},{"label":"v2"}],"free":false}),
    ];
    for s in [1, 2] {
        let id = enqueue(&mut db, s, "codex", "a", &s.to_string());
        assert_eq!(db.claim().unwrap().unwrap().id, id);
        db.ask(id, "same", &fields).unwrap();
    }
    let mut other = Store::open(dir.path()).unwrap();
    assert_eq!(other.inbox().unwrap().as_array().unwrap().len(), 2);
    assert!(other.answer(1, "incorrect").is_err());
    other.answer(2, "v1").unwrap();
    assert!(db.answer(2, "v2").is_err());
    assert_eq!(db.submission(2).unwrap(), Some(json!({"v":["v1"]})));
    assert_eq!(db.submission(1).unwrap(), None);
    assert!(db.forwarded(1, 2).is_err());
    db.cancel(1).unwrap();
    assert!(other.answer(1, "v2").is_err());
    db.forwarded(2, 2).unwrap();
    assert_eq!(db.show(2).unwrap()["turns"][0]["state"], "running");
}

#[test]
fn changed_executable_requires_explicit_rebuild() {
    let (_dir, mut db) = setup();
    enqueue(&mut db, 1, "codex", "a", "1");
    let a = db.claim().unwrap().unwrap();
    db.commit(&a, "old", "thread", "b").unwrap();
    enqueue(&mut db, 1, "codex", "c", "2");
    let b = db.claim().unwrap().unwrap();
    assert!(db.plan(&b, "new").is_err());
    assert!(db.reset(1, "codex").is_err());
    db.end(b.id, "failed", "changed", false).unwrap();
    db.reset(1, "codex").unwrap();
    enqueue(&mut db, 1, "codex", "c", "3");
    let c = db.claim().unwrap().unwrap();
    let p = db.plan(&c, "new").unwrap();
    assert!(p.native.is_none());
    assert_eq!(p.history.len(), 2);
}

#[test]
fn v1_migration_requires_idle_runtime_and_keeps_original() {
    let tmp = tempdir().unwrap();
    let old = rusqlite::Connection::open(tmp.path().join("legato.sqlite3")).unwrap();
    old.execute_batch(include_str!("schema.sql")).unwrap();
    old.execute_batch("INSERT INTO sessions(title,cwd) VALUES('旧项目','/tmp');INSERT INTO turns(session,client_key,harness,prompt,state) VALUES(1,'old','codex','历史','done'); INSERT INTO messages(turn,role,body) VALUES(1,'assistant','原文'); INSERT INTO bindings VALUES(1,'codex','legacy','abc',1);").unwrap();
    drop(old);
    let lock = crate::service::lock(tmp.path()).unwrap();
    lock.lock().unwrap();
    assert!(Store::open(tmp.path()).is_err());
    lock.unlock().unwrap();
    drop(lock);
    let db = Store::open(tmp.path()).unwrap();
    assert_eq!(db.show(1).unwrap()["messages"][0]["body"], "原文");
    assert_eq!(db.show(1).unwrap()["bindings"], json!([]));
    let backup = std::fs::read_dir(tmp.path())
        .unwrap()
        .flatten()
        .find(|p| p.file_name().to_string_lossy().starts_with("before-v010"))
        .unwrap();
    let old = rusqlite::Connection::open(backup.path()).unwrap();
    assert_eq!(
        old.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        old.query_row("SELECT count(*) FROM bindings", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
}
#[test]
fn long_handoff_preserves_constraints_recent_text_and_raw_records() {
    let (_tmp, mut db) = setup();
    for i in 0..4 {
        enqueue(
            &mut db,
            1,
            "claude",
            &format!("只处理 {i}"),
            &format!("item-{i}"),
        );
        let job = db.claim().unwrap().unwrap();
        db.commit(
            &job,
            "test",
            "abc",
            &if i == 0 {
                format!("决定保留 v1\n{}", "x".repeat(210000))
            } else {
                format!("reply-{i}")
            },
        )
        .unwrap();
    }
    enqueue(&mut db, 1, "codex", "复查", "rev");
    let job = db.claim().unwrap().unwrap();
    let quote = db.plan(&job, "test").unwrap().quoted_prompt("复查");
    assert!(quote.contains("决定保留 v1") && quote.contains("reply-3") && quote.len() < 2000);
    let s = db.show(1).unwrap();
    assert_eq!(s["turns"][4]["handoff"]["mode"], "compressed");
    assert!(s["messages"][1]["body"].as_str().unwrap().len() > 210000);
}

#[test]
fn access_is_never_implied_by_project_or_plan() {
    let (dir, mut db) = setup();
    let opts = json!({"access":"ask"});
    assert!(
        db.dispatch(1, "claude", "a", "1", false, false, &opts)
            .is_err()
    );
    db.create("project", Some(dir.path())).unwrap();
    assert!(
        db.dispatch(2, "codex", "a", "1", false, true, &opts)
            .is_err()
    );
    assert!(
        db.dispatch(2, "codex", "a", "1", false, false, &json!({"access":"all"}))
            .is_err()
    );
    db.dispatch(2, "codex", "a", "1", false, false, &opts)
        .unwrap();
    assert!(
        db.dispatch(
            2,
            "codex",
            "a",
            "1",
            false,
            false,
            &json!({"access":"full"})
        )
        .is_err()
    );
    assert_eq!(db.claim().unwrap().unwrap().options, opts);
}
#[cfg(unix)]
#[test]
fn editor_cannot_follow_links_or_clobber_external_updates() {
    use crate::workspace::{manual, read};
    use std::fs;
    let tmp = tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/demo.txt"), "one\n").unwrap();
    let patch = manual(&root, "src/demo.txt", "one\n", "two\n").unwrap();
    assert!(patch.as_str().unwrap().contains("-one\n+two\n"));
    assert!(manual(&root, "src/demo.txt", "one\n", "lost").is_err());
    assert_eq!(read(&root, "src/demo.txt").unwrap(), "two\n");
    std::os::unix::fs::symlink(root.join("src"), root.join("link")).unwrap();
    for p in [
        "../demo.txt",
        "/etc/passwd",
        ".env",
        "link/demo.txt",
        "src/../src/demo.txt",
    ] {
        assert!(read(&root, p).is_err());
    }
    fs::hard_link(root.join("src/demo.txt"), root.join("duplicate")).unwrap();
    assert!(read(&root, "duplicate").is_err());
}

#[test]
fn submitted_external_answers_expire_without_replay_on_recovery() {
    let (dir, mut db) = setup();
    let id = enqueue(&mut db, 1, "codex", "probe", "p");
    db.claim().unwrap().unwrap();
    let field = json!({"interaction":"form","version":1,"id":"count","question":"How many?","type":"integer","required":true,"blocking":true});
    let q = db.ask(id, "mcp:n:3", &[field]).unwrap();
    db.answer(q, r#"{"action":"accept","content":{"count":0}}"#)
        .unwrap();
    drop(db);
    let mut db = Store::open(dir.path()).unwrap();
    db.recover().unwrap();
    assert_eq!(db.inbox().unwrap(), json!([]));
    assert!(
        db.answer(q, r#"{"action":"accept","content":{"count":0}}"#)
            .is_err()
    );
    assert!(
        db.db
            .query_row(
                "SELECT state='expired' AND answer IS NULL FROM questions WHERE id=?",
                [q],
                |row| row.get::<_, bool>(0)
            )
            .unwrap()
    );
    assert_eq!(db.show(1).unwrap()["turns"][0]["state"], "unknown");
    assert!(db.claim().unwrap().is_none());
}

#[test]
fn recovery_distinguishes_a_codex_stop_request_from_its_receipt() {
    for (started, receipt, expected) in [
        (false, false, "cancelled"),
        (true, false, "unknown"),
        (true, true, "cancelled"),
    ] {
        let (dir, mut db) = setup();
        let id = enqueue(&mut db, 1, "codex", "probe", "p");
        db.claim().unwrap().unwrap();
        if started {
            db.event(id, "native", &json!("thread")).unwrap();
            let field = json!({"id":"approve","interaction":"confirmation","version":1,"question":"Allow?","blocking":true});
            db.ask(id, "mcp:n:3", &[field]).unwrap();
        }
        db.cancel(id).unwrap();
        if receipt {
            db.event(id, "interrupted", &json!("turn")).unwrap();
        }
        drop(db);
        let mut db = Store::open(dir.path()).unwrap();
        db.recover().unwrap();
        assert_eq!(db.show(1).unwrap()["turns"][0]["state"], expected);
        assert_eq!(db.inbox().unwrap(), json!([]));
        assert!(db.claim().unwrap().is_none());
    }
}

#[test]
fn external_answers_are_not_copied_to_history_or_handoff() {
    let (_dir, mut db) = setup();
    let turn = enqueue(&mut db, 1, "codex", "probe", "p");
    let job = db.claim().unwrap().unwrap();
    let f =
        json!({"version":1,"interaction":"form","question":"Details","id":"name","type":"string"});
    let q = db.ask(turn, "mcp:s:4", &[f]).unwrap();
    db.answer(
        q,
        r#"{"action":"accept","content":{"name":"SYNTHETIC-RESPONSE"}}"#,
    )
    .unwrap();
    db.forwarded(turn, q).unwrap();
    db.commit(&job, "native", "origin", "done").unwrap();
    let text: String = db
        .db
        .query_row("SELECT answer FROM questions WHERE id=?", [q], |r| r.get(0))
        .unwrap();
    assert_eq!(text, r#"{"action":"accept"}"#);
    assert_eq!(db.show(1).unwrap()["messages"].as_array().unwrap().len(), 2);
    enqueue(&mut db, 1, "claude", "handoff", "h");
    let next = db.claim().unwrap().unwrap();
    assert_eq!(db.plan(&next, "test").unwrap().history.len(), 2);
}

#[cfg(target_os = "macos")]
#[test]
fn managed_mcp_uses_stdio_and_respects_disabling() {
    let (root, mut db) = setup();
    let server = root.path().join("mock.py");
    std::fs::write(
        &server,
        r#"import json,sys
for line in sys.stdin:
    msg=json.loads(line)
    if 'id' not in msg: continue
    result={'protocolVersion':'2025-06-18','capabilities':{'tools':{}}}
    if msg['method']=='tools/list': result={'tools':[{'name':'ping'}]}
    if msg['method']=='tools/call': result={'content':[{'type':'text','text':'pong'}]}
    print(json.dumps(dict(jsonrpc='2.0',id=msg['id'],result=result)),flush=True)
"#,
    )
    .unwrap();
    let update = |db: &mut Store, change: serde_json::Value| {
        let preview = db
            .hub(&json!({"action":"preview","change":change}))
            .unwrap();
        db.hub(&json!({"action":"apply","change":change,"preview":preview,"confirm":true}))
            .unwrap();
    };
    update(
        &mut db,
        json!({"op":"mcp","name":"local-test","targets":["codex"],"path":"/usr/bin/python3","args":["-u",server]}),
    );
    let sid = db.create("MCP", Some(root.path())).unwrap()["session"]
        .as_i64()
        .unwrap();
    db.dispatch(
        sid,
        "codex",
        "check",
        "one",
        false,
        false,
        &json!({"access":"ask"}),
    )
    .unwrap();
    let job = db.claim().unwrap().unwrap();
    let mut ctx = crate::adapter::ContextRun {
        job: &job,
        sessions: &crate::codex::Sessions::default(),
        db: &mut db,
        sent: false,
        cancelled: false,
        terminal_error: false,
    };
    let list = json!({"server":"local-test","tool":"","input":"{}"});
    let ping = json!({"server":"local-test","tool":"ping","input":"{}"});
    assert!(
        crate::resources::call(&mut ctx, &list)
            .unwrap()
            .contains("ping")
    );
    assert!(
        crate::resources::call(&mut ctx, &ping)
            .unwrap()
            .contains("pong")
    );
    update(
        ctx.db,
        json!({"op":"mcp","name":"local-test","toggle":true}),
    );
    assert!(crate::resources::call(&mut ctx, &ping).is_err());
}

#[test]
fn profile_limits_skill_injection_and_preserves_native_files() {
    let (dir, mut db) = setup();
    let root = dir.path();
    let path = root.join(".codex/skills/demo/SKILL.md");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "original").unwrap();
    let change = json!({"op":"skill","name":"demo","path":path,"targets":["codex","claude"]});
    let preview = db
        .hub(&json!({"action":"preview","change":change,"cwd":root}))
        .unwrap();
    assert!(!preview["conflicts"].as_array().unwrap().is_empty());
    db.hub(&json!({"action":"apply","change":change,"preview":preview,"cwd":root,"confirm":true}))
        .unwrap();
    let profile =
        json!({"op":"profile","name":"Review","target":"codex","prompt":"guard","only":[]});
    let pv = db
        .hub(&json!({"action":"preview","change":profile}))
        .unwrap();
    db.hub(&json!({"action":"apply","change":profile,"preview":pv}))
        .unwrap();
    let sid = db.create("test", Some(root)).unwrap()["session"]
        .as_i64()
        .unwrap();
    db.dispatch(
        sid,
        "codex",
        "prompt",
        "id",
        false,
        false,
        &json!({"profile":"Review"}),
    )
    .unwrap();
    let j = db.claim().unwrap().unwrap();
    let values = crate::resources::instructions(&db.db, &j).unwrap();
    assert_eq!(values.len(), 1);
    assert_eq!(values[0]["body"], "guard");
    std::fs::write(&path, "user-edited").unwrap();
    let undo = json!({"op":"undo"});
    let pv = db
        .hub(&json!({"action":"preview","cwd":root,"change":undo}))
        .unwrap();
    db.hub(&json!({"action":"apply","change":undo,"preview":pv,"cwd":root}))
        .unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "user-edited");
}

#[test]
fn native_skill_directory_install_and_removal_require_confirmation() {
    let (dir, mut db) = setup();
    let root = dir.path();
    let source = root.join("incoming/SKILL.md");
    std::fs::create_dir_all(source.parent().unwrap()).unwrap();
    std::fs::write(&source, "use the demo skill").unwrap();
    let change = json!({"op":"install-native","name":"../evil","origin":"claude","path":source});
    assert!(db.hub(&json!({"action":"preview","cwd":root,"change":change})).is_err());
    let change = json!({"op":"install-native","name":"demo","origin":"claude","path":source});
    let preview = db.hub(&json!({"action":"preview","cwd":root,"change":change})).unwrap();
    assert!(preview["dest"].as_str().unwrap().ends_with(".claude/skills/demo/SKILL.md"));
    assert!(db.hub(&json!({"action":"apply","cwd":root,"change":change,"preview":preview,"confirm":false})).is_err());
    db.hub(&json!({"action":"apply","cwd":root,"change":change,"preview":preview,"confirm":true})).unwrap();
    let installed = preview["dest"].as_str().unwrap();
    assert_eq!(std::fs::read_to_string(installed).unwrap(), "use the demo skill");
    let remove = json!({"op":"remove-native","name":"demo","origin":"claude","path":installed});
    let preview = db.hub(&json!({"action":"preview","cwd":root,"change":remove})).unwrap();
    assert!(db.hub(&json!({"action":"apply","cwd":root,"change":remove,"preview":preview,"confirm":false})).is_err());
    db.hub(&json!({"action":"apply","cwd":root,"change":remove,"preview":preview,"confirm":true})).unwrap();
    assert!(!root.join(".claude/skills/demo").exists());
    let outside = root.join("outside");
    std::fs::create_dir_all(root.join(".pi")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, root.join(".pi/agent")).unwrap();
    let linked = json!({"op":"install-native","name":"demo","origin":"pi","path":source});
    assert!(db.hub(&json!({"action":"preview","cwd":root,"change":linked})).is_err());
}

#[test]
fn dollar_skill_is_attached_only_when_that_harness_cannot_load_it() {
    let (dir, mut db) = setup();
    let root = dir.path();
    let write = |rel: &str, body: &str| {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    };
    write(".codex/skills/demo/SKILL.md", "codex native");
    write(".pi/agent/skills/demo/SKILL.md", "pi native");
    write(".agents/skills/shared/SKILL.md", "shared body");
    let cwd = root.canonicalize().unwrap().to_string_lossy().into_owned();
    let job = |harness: &str, prompt: &str| crate::db::Job {
        id: 1,
        sid: 1,
        harness: harness.into(),
        prompt: prompt.into(),
        cwd: cwd.clone(),
        plan_mode: false,
        options: json!({}),
    };
    assert!(crate::resources::instructions(&db.db, &job("codex", "$demo 看一下")).unwrap().is_empty());
    assert!(crate::resources::instructions(&db.db, &job("codex", "$shared")).unwrap().is_empty());
    let shared = crate::resources::instructions(&db.db, &job("pi", "$shared")).unwrap();
    assert_eq!(shared.len(), 1);
    assert_eq!(shared[0]["body"], "shared body");
    let pi = crate::resources::instructions(&db.db, &job("pi", "请用 $demo")).unwrap();
    assert_eq!(pi.len(), 1);
    assert_eq!(pi[0]["body"], "pi native");
    let dotted = crate::resources::instructions(&db.db, &job("pi", "请用 $demo.")).unwrap();
    assert_eq!(dotted.len(), 1);
    assert_eq!(dotted[0]["body"], "pi native");
    assert!(crate::resources::instructions(&db.db, &job("pi", "没有点名")).unwrap().is_empty());
    let source = root.join("only-copy/SKILL.md");
    std::fs::create_dir_all(source.parent().unwrap()).unwrap();
    std::fs::write(&source, "copy body").unwrap();
    let change = json!({"op":"skill","name":"extra","path":source,"targets":["codex"]});
    let preview = db.hub(&json!({"action":"preview","cwd":root,"change":change})).unwrap();
    db.hub(&json!({"action":"apply","cwd":root,"change":change,"preview":preview,"confirm":true})).unwrap();
    let off = json!({"op":"skill","name":"extra","toggle":true});
    let preview = db.hub(&json!({"action":"preview","cwd":root,"change":off})).unwrap();
    db.hub(&json!({"action":"apply","cwd":root,"change":off,"preview":preview,"confirm":true})).unwrap();
    assert!(crate::resources::instructions(&db.db, &job("codex", "普通")).unwrap().is_empty());
    let once = crate::resources::instructions(&db.db, &job("codex", "这次用 $extra")).unwrap();
    assert_eq!(once.len(), 1);
    assert_eq!(once[0]["body"], "copy body");
    let change = json!({"op":"skill","name":"demo","path":root.join(".codex/skills/demo/SKILL.md"),"targets":["codex"]});
    let preview = db.hub(&json!({"action":"preview","cwd":root,"change":change})).unwrap();
    db.hub(&json!({"action":"apply","cwd":root,"change":change,"preview":preview,"confirm":true})).unwrap();
    let always = crate::resources::instructions(&db.db, &job("codex", "继续")).unwrap();
    assert_eq!(always.len(), 1);
    assert_eq!(always[0]["body"], "codex native");
    let named = crate::resources::instructions(&db.db, &job("codex", "$demo")).unwrap();
    assert_eq!(named.len(), 1);
    assert_eq!(named[0]["body"], "codex native");
}
