use super::*;
use std::{fs, process::Command};
use tempfile::{TempDir, tempdir};
fn setup() -> (TempDir, Store, Value) {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("workspace");
    fs::create_dir_all(path.join("docs")).unwrap();
    fs::create_dir_all(path.join("docs2")).unwrap();
    let db = Store::open(&tmp.path().join("service")).unwrap();
    (
        tmp,
        db,
        json!({"name":"每天复核","trigger":"manual","harness":"codex","prompt":"review","cwd":path,"access":"read","memory":"rule-key"}),
    )
}
fn save(db: &mut Store, d: &Value) -> i64 {
    n(&db
        .automation(&json!({"action":"save","enabled":true,"spec":d}))
        .unwrap()["id"])
}
fn act(db: &mut Store, id: i64, op: &str) {
    let rev = if id == 0 {
        json!(0)
    } else {
        rule(&db.db, id).unwrap()["rev"].clone()
    };
    db.automation(&json!({"action":op,"id":id,"rev":rev}))
        .unwrap();
}
fn hist(db: &Store, id: i64) -> Vec<Value> {
    arr(&history(&db.db, id).unwrap()).to_vec()
}
fn done(db: &mut Store, answer: &str) {
    let j = db.claim().unwrap().unwrap();
    db.plan(&j, "test").unwrap();
    db.commit(&j, "test", &format!("x{}", j.id), answer)
        .unwrap();
}
#[test]
fn independent_history_and_follow_up() {
    let (_tmp, mut db, d) = setup();
    let a = save(&mut db, &d);
    let mut b = d;
    b["memory"] = json!("other");
    let b = save(&mut db, &b);
    for i in 1..=30 {
        act(&mut db, a, "run");
        db.tick_now().unwrap();
        let j = db.claim().unwrap().unwrap();
        let q = db.plan(&j, "test").unwrap().quoted_prompt("next");
        assert!(q.contains("rule-key"));
        if i > 1 {
            assert!(q.contains(&format!("issue-{}", i - 1)))
        }
        if i > 2 {
            assert!(!q.contains(&format!("issue-{}!", i - 2)))
        }
        db.commit(&j, "test", "thread", &format!("issue-{i}!"))
            .unwrap();
        db.tick_now().unwrap();
    }
    let h = hist(&db, a);
    assert_eq!(h.len(), 30);
    assert_eq!(h[0]["calls"], 1);
    let mut db = Store::open(&db.home).unwrap();
    assert_eq!(db.list().unwrap(), json!([]));
    act(&mut db, b, "run");
    db.tick_now().unwrap();
    let j = db.claim().unwrap().unwrap();
    let q = db.plan(&j, "test").unwrap().quoted_prompt("next");
    assert!(!q.contains("issue-") && !q.contains("rule-key"));
    let sid = n(&h[22]["session"]);
    db.show(sid).unwrap();
    assert_eq!(db.list().unwrap(), json!([]));
    db.enqueue(sid, "claude", "continue", "manual", false, false)
        .unwrap();
    assert_eq!(db.list().unwrap()[0]["session"], sid);
    assert_eq!(hist(&db, a).len(), 30);
    assert_eq!(arr(&snapshot(&db.db).unwrap()["notes"]).len(), 30);
}
#[test]
fn missed_clock_wait_pause_and_recovery() {
    let (_tmp, mut db, mut d) = setup();
    d["trigger"] = json!("daily");
    d["time"] = json!("09:00");
    let id = save(&mut db, &d);
    let t = n(&rule(&db.db, id).unwrap()["next"]);
    let after = t + 2 * 86400 + 4000;
    db.tick(after).unwrap();
    assert_eq!(hist(&db, id)[0]["cause"][0]["count"], 3);
    let j = db.claim().unwrap().unwrap();
    db.ask(j.id, "local", &[json!({"question":"allow?","id":"ask"})])
        .unwrap();
    db.tick(after + 86400).unwrap();
    db.tick(after + 172800).unwrap();
    assert_eq!(hist(&db, id).len(), 1);
    assert_eq!(hist(&db, id)[0]["state"], "waiting");
    let mut db = Store::open(&db.home).unwrap();
    db.recover().unwrap();
    db.tick(after + 172800).unwrap();
    let h = hist(&db, id);
    assert_eq!(h.len(), 2);
    assert_eq!(h[1]["state"], "unknown");
    assert_eq!(arr(&h[0]["cause"]).len(), 2);
    done(&mut db, "recovered");
    db.tick(after + 172800).unwrap();
    act(&mut db, id, "pause");
    db.tick(after + 86400 * 8).unwrap();
    assert_eq!(hist(&db, id).len(), 2);
    act(&mut db, id, "resume");
    db.tick_now().unwrap();
    assert_eq!(hist(&db, id).len(), 2);
}
#[test]
fn scoped_grants_revocation_and_isolation() {
    let (_tmp, mut db, mut d) = setup();
    d["access"] = json!("scope");
    d["dirs"] = json!(["docs"]);
    d["commands"] = json!(["cargo test"]);
    let id = save(&mut db, &d);
    act(&mut db, id, "run");
    db.tick_now().unwrap();
    let j = db.claim().unwrap().unwrap();
    let can = |name: &str| grants::granted(&db.db, j.id, "write", name).unwrap_or(false);
    assert!(can("docs/api.md") && !can("docs2/a") && !can("docs/../x"));
    #[cfg(unix)]
    {
        let p = Path::new(&j.cwd);
        std::os::unix::fs::symlink(p.join("docs2"), p.join("docs/link")).unwrap();
        assert!(!can("docs/link/out"));
    }
    assert_eq!(
        grants::granted(&db.db, j.id, "command", "cargo test").unwrap(),
        cfg!(target_os = "macos")
    );
    assert!(!grants::granted(&db.db, j.id, "command", "cargo test --all").unwrap());
    act(&mut db, id, "revoke");
    assert!(!grants::granted(&db.db, j.id, "write", "docs/api.md").unwrap());
    assert!(
        db.automation(&json!({"action":"save","spec":d,"id":id,"rev":1}))
            .is_err()
    );
    db.commit(&j, "test", "x", "ok").unwrap();
    db.tick_now().unwrap();
    assert_eq!(hist(&db, id)[0]["state"], "done");
}
#[test]
fn file_batches_and_own_writes() {
    let (_tmp, mut db, mut d) = setup();
    d["trigger"] = json!("files");
    d["watch"] = json!("docs");
    let id = save(&mut db, &d);
    let dir = Path::new(s(&d["cwd"])).join("docs");
    let t = now();
    fs::write(dir.join("a"), "a").unwrap();
    db.tick(t).unwrap();
    fs::write(dir.join("b"), "b").unwrap();
    db.tick(t + 1).unwrap();
    db.tick(t + 3).unwrap();
    assert!(hist(&db, id).is_empty());
    db.tick(t + 5).unwrap();
    assert_eq!(arr(&hist(&db, id)[0]["cause"]).len(), 2);
    done(&mut db, "files");
    db.tick(t + 5).unwrap();
    let file = dir.join("own");
    fs::write(&file, "self").unwrap();
    db.db
        .execute(
            "INSERT INTO auto_changes VALUES(?,'docs/own',?)",
            params![
                Path::new(s(&d["cwd"])).canonicalize().unwrap().to_str(),
                triggers::stamp(&file)
            ],
        )
        .unwrap();
    db.tick(t + 6).unwrap();
    db.tick(t + 11).unwrap();
    assert_eq!(hist(&db, id).len(), 1);
    act(&mut db, 0, "pauseAll");
    fs::write(dir.join("paused"), "x").unwrap();
    act(&mut db, 0, "resumeAll");
    db.tick(t + 20).unwrap();
    db.tick(t + 25).unwrap();
    assert_eq!(hist(&db, id).len(), 1);
}
#[test]
fn real_git_event_replay() {
    let (_tmp, mut db, mut d) = setup();
    d["trigger"] = json!("git");
    d["includePatch"] = json!(true);
    let p = Path::new(s(&d["cwd"]));
    let git = |a: &[&str]| {
        let r = Command::new("/usr/bin/git")
            .current_dir(p)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(a)
            .output()
            .unwrap();
        assert!(r.status.success());
        String::from_utf8_lossy(&r.stdout).trim().to_owned()
    };
    git(&["init"]);
    let id = save(&mut db, &d);
    let mut ids = vec![];
    for m in ["A", "B", "C"] {
        fs::write(p.join("docs/change.txt"), format!("version-{m}\n")).unwrap();
        fs::write(p.join("private.key"), "never-in-automated-patch").unwrap();
        fs::write(p.join(".env"), "also-confidential").unwrap();
        git(&["add", "-f", "docs/change.txt", "private.key", ".env"]);
        git(&["commit", "--allow-empty", "-m", m]);
        ids.push(git(&["rev-parse", "HEAD"]))
    }
    db.tick_now().unwrap();
    for (hash, marker) in ids.iter().zip(["A", "B", "C"]) {
        let j = db.claim().unwrap().unwrap();
        assert!(j.prompt.contains(hash));
        assert!(
            j.prompt.contains(&format!("+version-{marker}")),
            "{}",
            j.prompt
        );
        assert!(
            !j.prompt.contains("never-in-automated-patch")
                && !j.prompt.contains("also-confidential")
        );
        assert!(hist(&db, id)[0]["cause"][0]["patch"].is_null());
        if marker != "C" {
            assert!(!j.prompt.contains("+version-C"));
        }
        let detail = db
            .automation(&json!({"action":"detail","session":j.sid}))
            .unwrap();
        assert!(s(&detail["cause"][0]["patch"]).contains(&format!("+version-{marker}")));
        db.commit(&j, "test", "x", "ok").unwrap();
        db.tick_now().unwrap();
    }
    db.db
        .execute("UPDATE auto_rules SET baseline=?", [json!({"head":ids[0]})])
        .unwrap();
    db.tick_now().unwrap();
    assert_eq!(hist(&db, id).len(), 3);
    act(&mut db, id, "pause");
    let mut plain = d.clone();
    plain.as_object_mut().unwrap().remove("includePatch");
    let plain_id = save(&mut db, &plain);
    fs::write(p.join("docs/change.txt"), "ordinary-content\n").unwrap();
    git(&["commit", "-am", "default"]);
    db.tick_now().unwrap();
    let j = db.claim().unwrap().unwrap();
    assert_eq!(hist(&db, plain_id).len(), 1);
    assert!(!j.prompt.contains("ordinary-content"));
}
#[test]
fn graph_and_project_memory() {
    let (_tmp, mut db, mut d) = setup();
    d["syncMemory"] = json!(true);
    d["graph"] = json!({"title":"自动检查","nodes":[{"id":"a","kind":"read","harness":"claude","deps":[],"title":"核对","prompt":"inspect"}]});
    let id = save(&mut db, &d);
    for (path, replace) in [("tests/old", 0), ("tests/new", 1)] {
        act(&mut db, id, "run");
        db.tick_now().unwrap();
        db.advance().unwrap();
        let j = db.claim().unwrap().unwrap();
        assert!(j.prompt.contains("rule-key"));
        db.commit(&j, "test", "native", path).unwrap();
        db.advance().unwrap();
        db.tick_now().unwrap();
        assert_eq!(hist(&db, id)[0]["state"], "done");
        let answer = json!({"items":[{"scope":"project","body":path,"quote":path,"conflict":false,"replace":replace,"rev":1}]});
        done(&mut db, &answer.to_string());
        db.advance().unwrap();
        let view = db.memory(&json!({"action":"list","cwd":d["cwd"]})).unwrap();
        assert_eq!(view["entries"][0]["body"], path);
        assert_eq!(view["entries"][0]["source"]["automation"], id);
    }
    db.memory(&json!({"action":"undo","id":1,"rev":2,"cwd":d["cwd"]}))
        .unwrap();
    assert_eq!(
        db.memory(&json!({"action":"list","cwd":d["cwd"]})).unwrap()["entries"][0]["body"],
        "tests/old"
    );
}
#[test]
fn concurrency_and_plan_no_side_effect() {
    let (_tmp, mut db, mut d) = setup();
    d["parallel"] = json!(true);
    let id = save(&mut db, &d);
    for _ in 0..2 {
        act(&mut db, id, "run")
    }
    db.tick_now().unwrap();
    assert_eq!(hist(&db, id).len(), 2);
    assert!(db.claim().unwrap().is_some());
    assert!(db.claim().unwrap().is_some());
    let r = db
        .automation(&json!({"action":"plan","text":"every day","harness":"codex"}))
        .unwrap();
    d["access"] = json!("scope");
    d["enabled"] = json!(true);
    d["cwd"] = json!("/tmp");
    done(&mut db, &d.to_string());
    let spec = db
        .automation(&json!({"action":"proposal","turn":r["turn"]}))
        .unwrap()["spec"]
        .clone();
    assert_eq!(spec["access"], "read");
    assert_eq!(spec["cwd"], "");
    assert!(spec["enabled"].is_null());
    assert_eq!(arr(&snapshot(&db.db).unwrap()["rules"]).len(), 1);
}

#[test]
fn read_step_cannot_inherit_rule_write_access() {
    let (_tmp, mut db, mut d) = setup();
    d["access"] = json!("scope");
    d["dirs"] = json!(["docs"]);
    d["graph"] = json!({"title":"核对","nodes":[{"id":"view","kind":"read","harness":"codex","deps":[],"title":"只读检查","prompt":"read"}]});
    let id = save(&mut db, &d);
    act(&mut db, id, "run");
    db.tick_now().unwrap();
    db.advance().unwrap();
    let j = db.claim().unwrap().unwrap();
    assert!(!grants::granted(&db.db, j.id, "write", "docs/example.md").unwrap());
}
#[test]
fn reject_bad_permission_fields_and_default_missing_lists() {
    let (tmp, _, mut d) = setup();
    let ready = normalize(tmp.path(), d.clone()).unwrap();
    assert_eq!(ready["team"], json!([]));
    d["parallel"] = json!("false");
    assert!(normalize(tmp.path(), d.clone()).is_err());
    d["parallel"] = json!(false);
    d["team"] = json!("codex");
    assert!(normalize(tmp.path(), d).is_err());
}

#[test]
fn undo_memory_leaves_grants_revoked_and_earlier_input_frozen() {
    let (_tmp, mut db, mut d) = setup();
    d["access"] = json!("scope");
    d["dirs"] = json!(["docs"]);
    let id = save(&mut db, &d);
    act(&mut db, id, "run");
    db.tick_now().unwrap();
    d["memory"] = json!("other");
    db.automation(&json!({"action":"save","id":id,"rev":1,"enabled":true,"spec":d}))
        .unwrap();
    assert_eq!(snapshot(&db.db).unwrap()["rules"][0]["undoMemory"], 1);
    act(&mut db, id, "revoke");
    act(&mut db, id, "undoMemory");
    let r = rule(&db.db, id).unwrap();
    assert_eq!(r["spec"]["memory"], "rule-key");
    assert_eq!(r["spec"]["access"], "ask");
    let sid = n(&hist(&db, id)[0]["session"]);
    let detail = db
        .automation(&json!({"action":"detail","session":sid}))
        .unwrap();
    assert!(s(&detail["context"]).contains("rule-key"));
    assert_eq!(detail["spec"]["access"], "scope");
    assert_eq!(snapshot(&db.db).unwrap()["rules"][0]["undoMemory"], 0);
}

#[test]
fn saturated_rule_cannot_block_others_and_paused_events_are_not_replayed() {
    let (_tmp, mut db, mut d) = setup();
    d["parallel"] = json!(true);
    let id = save(&mut db, &d);
    for _ in 0..25 {
        act(&mut db, id, "run");
    }
    db.tick_now().unwrap();
    assert_eq!(hist(&db, id).len(), 4);
    d["trigger"] = json!("interval");
    d["minutes"] = json!(1);
    let other = save(&mut db, &d);
    let t = n(&rule(&db.db, other).unwrap()["next"]);
    act(&mut db, 0, "pauseAll");
    db.tick(t + 600).unwrap();
    assert!(hist(&db, other).is_empty());
    act(&mut db, 0, "resumeAll");
    db.tick_now().unwrap();
    assert!(hist(&db, other).is_empty());
    let next = n(&rule(&db.db, other).unwrap()["next"]);
    db.tick(next).unwrap();
    assert_eq!(hist(&db, other).len(), 1);
    assert_eq!(hist(&db, other)[0]["cause"][0]["count"], 1);
}
