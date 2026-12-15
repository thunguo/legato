use super::*;
use crate::db::Job;
use tempfile::{TempDir, tempdir};
fn setup() -> (TempDir, Store) {
    let dir = tempdir().unwrap();
    let path = dir.path().join("repo");
    std::fs::create_dir(&path).unwrap();
    let db = Store::open(&dir.path().join("home")).unwrap();
    db.create("main", Some(&path)).unwrap();
    (dir, db)
}
fn step(k: &str, kind: &str, deps: &[&str]) -> Value {
    json!({"id":k,"title":k,"kind":kind,"deps":deps,"harness":"codex","prompt":format!("private {k}")})
}
fn graph(nodes: Vec<Value>) -> Value {
    json!({"title":"compat","nodes":nodes})
}
fn perform(db: &mut Store, fid: i64, mut v: Value) -> Value {
    let f = current(&db.db, fid).unwrap();
    v["flow"] = json!(fid);
    v["session"] = json!(1);
    v["rev"] = f["rev"].clone();
    v["base"] = json!(arr(&f["versions"]).len());
    db.flow(&v).unwrap()
}
fn start(db: &mut Store, g: Value) -> i64 {
    let fid = id(&db
        .flow(&json!({"action":"save","session":1,"graph":g}))
        .unwrap()["flow"]);
    perform(db, fid, json!({"action":"run"}));
    db.advance().unwrap();
    fid
}
fn done(db: &mut Store, j: &Job, body: &str) {
    db.commit(j, "test", &format!("thread{}", j.sid), body)
        .unwrap();
}
fn task(db: &mut Store) -> Job {
    db.claim().unwrap().unwrap()
}
#[test]
fn validate_cycles_credentials_authority_and_template() {
    let mut g = graph(vec![step("a", "read", &[]), step("b", "write", &["a"])]);
    graph::validate(&g, true).unwrap();
    let mut edited = g.clone();
    edited["nodes"][0]["condition"] = json!("all");
    edited["nodes"][0]["model"] = json!("");
    edited["nodes"][0]["strict"] = json!(false);
    edited["nodes"][0]["x"] = json!(100);
    assert!(graph::impact(&g, &edited, "").is_empty());
    let t = graph::template(&g, "template").to_string();
    assert!(!t.contains("private") && !t.contains("codex"));
    for (k, v) in [
        ("deps", json!(["b"])),
        ("harness", json!("unbound")),
        ("access", json!("auto")),
        ("id", json!("__proto__")),
        ("condition", json!("yes")),
    ] {
        let mut bad = g.clone();
        bad["nodes"][0][k] = v;
        assert!(graph::validate(&bad, true).is_err());
    }
    g["nodes"][1]["deps"] = json!(["missing"]);
    assert!(graph::validate(&g, true).is_err());
}
#[test]
fn planner_auto_dispatches_without_blocking_chat_and_stale_edit_cannot_overwrite() {
    let (_tmp, mut db) = setup();
    let f = db
        .flow(&json!({"session":1,"action":"plan","harness":"claude","text":"review it"}))
        .unwrap();
    let planner = task(&mut db);
    assert_eq!(planner.harness, "claude");
    assert_eq!(planner.options["access"], "read");
    let mut g = graph(vec![step("r", "read", &[])]);
    done(&mut db, &planner, &g.to_string());
    db.advance().unwrap();
    let read = task(&mut db);
    db.enqueue(1, "codex", "hello", "chat", false, false)
        .unwrap();
    let chat = task(&mut db);
    assert_eq!(chat.sid, 1);
    assert_ne!(read.sid, chat.sid);
    done(&mut db, &read, "fine");
    done(&mut db, &chat, "reply");
    db.advance().unwrap();
    let fid = id(&f["flow"]);
    perform(
        &mut db,
        fid,
        json!({"action":"plan","harness":"codex","text":"change"}),
    );
    let edit = task(&mut db);
    g["title"] = json!("manual");
    perform(&mut db, fid, json!({"action":"save","graph":g}));
    done(&mut db, &edit, "{\"title\":\"old\",\"nodes\":[]}");
    db.advance().unwrap();
    let v = db.flows(1).unwrap();
    assert_eq!(v["items"][0]["title"], "manual");
    assert_eq!(v["items"][0]["runs"][0]["state"], "done");
    assert_eq!(arr(&db.list().unwrap()).len(), 1);
}
#[test]
fn conditional_human_reply_and_two_independent_graphs_survive_restart() {
    let (_tmp, mut db) = setup();
    let mut yes = step("b", "read", &["a"]);
    yes["condition"] = json!("yes");
    let mut no = step("c", "read", &["a"]);
    no["condition"] = json!("no");
    let f = start(&mut db, graph(vec![step("a", "human", &[]), yes, no]));
    let other = start(&mut db, graph(vec![step("d", "read", &[])]));
    let j = task(&mut db);
    done(&mut db, &j, "other");
    db.advance().unwrap();
    let mut db = Store::open(&db.home).unwrap();
    assert_eq!(arr(&db.flows(0).unwrap()["inbox"]).len(), 1);
    perform(
        &mut db,
        f,
        json!({"action":"consult","run":1,"node":"a","text":"explain","harness":"claude"}),
    );
    let consult = task(&mut db);
    done(&mut db, &consult, "evidence");
    db.advance().unwrap();
    let reply = json!({"action":"reply","flow":f,"session":1,"rev":current(&db.db,f).unwrap()["rev"],"run":1,"node":"a","pass":false});
    db.flow(&reply).unwrap();
    assert!(db.flow(&reply).is_err());
    db.advance().unwrap();
    let j = task(&mut db);
    assert!(j.prompt.contains("private c"));
    assert!(db.claim().unwrap().is_none());
    done(&mut db, &j, "ok");
    db.advance().unwrap();
    assert_eq!(current(&db.db, other).unwrap()["runs"][0]["state"], "done");
    assert_eq!(current(&db.db, f).unwrap()["runs"][0]["state"], "done");
}
#[test]
fn apply_preview_invalidates_stale_approval_without_repeating_write() {
    let (_tmp, mut db) = setup();
    let mut g = graph(vec![
        step("a", "write", &[]),
        step("b", "check", &["a"]),
        step("c", "read", &["b"]),
    ]);
    g["nodes"][1]["command"] = json!("cargo test");
    let f = start(&mut db, g.clone());
    let a = task(&mut db);
    db.event(a.id, "diff", &json!({"body":"actual patch","ok":true}))
        .unwrap();
    done(&mut db, &a, "done");
    db.advance().unwrap();
    let b = task(&mut db);
    let q = db
        .ask(
            b.id,
            "confirm",
            &[json!({"id":"decision","question":"run?"})],
        )
        .unwrap();
    db.advance().unwrap();
    g["nodes"][1]["command"] = json!("cargo check");
    perform(&mut db, f, json!({"action":"save","graph":g}));
    assert_eq!(current(&db.db, f).unwrap()["runs"][0]["version"], 1);
    let preview = perform(&mut db, f, json!({"action":"preview","run":1}))["preview"].clone();
    assert_eq!(preview["changed"], json!(["b", "c"]));
    assert_eq!(preview["writes"][0]["body"], "actual patch");
    perform(
        &mut db,
        f,
        json!({"action":"apply","run":1,"preview":preview}),
    );
    assert!(db.answer(q, "yes").is_err());
    db.end(b.id, "cancelled", "cancelled", false).unwrap();
    db.advance().unwrap();
    let replacement = task(&mut db);
    assert_eq!(replacement.options["check"], "cargo check");
    assert!(db.claim().unwrap().is_none());
    assert!(replacement.prompt.contains("actual patch"));
}
#[test]
fn denied_write_never_unlocks_downstream_and_retry_only_requeues_failed_step() {
    let (_tmp, mut db) = setup();
    let f = start(
        &mut db,
        graph(vec![
            step("a", "read", &[]),
            step("b", "write", &["a"]),
            step("c", "read", &["b"]),
        ]),
    );
    let a = task(&mut db);
    done(&mut db, &a, "observed");
    db.advance().unwrap();
    let b = task(&mut db);
    done(&mut db, &b, "I wrote it");
    db.advance().unwrap();
    assert!(db.claim().unwrap().is_none());
    perform(&mut db, f, json!({"action":"retry","run":1,"node":"b"}));
    db.advance().unwrap();
    let b2 = task(&mut db);
    assert_ne!(b2.sid, b.sid);
    assert!(b2.prompt.contains("observed"));
    db.event(b2.id, "diff", &json!({"body":"proof","ok":true}))
        .unwrap();
    done(&mut db, &b2, "done");
    db.advance().unwrap();
    let c = task(&mut db);
    assert!(c.prompt.contains("proof"));
    assert!(db.claim().unwrap().is_none());
}
#[test]
fn comparison_requires_explicit_choice_and_transfers_only_chosen_material() {
    let (_tmp, mut db) = setup();
    let mut n = step("a", "compare", &[]);
    n["team"] = json!([{"harness":"codex"},{"harness":"claude"}]);
    let f = start(&mut db, graph(vec![n, step("b", "read", &["a"])]));
    let a = task(&mut db);
    let b = task(&mut db);
    done(&mut db, &a, "private-A");
    done(&mut db, &b, "picked-B");
    db.advance().unwrap();
    let data = db.decisions().unwrap();
    assert_eq!(data[0]["session"], 1);
    assert_eq!(data[0]["flow"], f);
    assert!(db.claim().unwrap().is_none());
    db.round_action(
        id(&data[0]["anchor"]),
        &json!({"action":"adopt","member":b.sid,"turn":b.id}),
    )
    .unwrap();
    db.advance().unwrap();
    let j = task(&mut db);
    assert!(j.prompt.contains("picked-B") && !j.prompt.contains("private-A"));
}

#[test]
fn gate_requires_evidence_and_relay_preserves_transitive_diff() {
    let (_tmp, mut db) = setup();
    let mut review = step("review", "read", &["gate"]);
    review["condition"] = json!("yes");
    let g = graph(vec![
        step("fix", "write", &[]),
        step("gate", "gate", &["fix"]),
        review,
    ]);
    assert!(graph::bindings(&g, "先 #Codex 之后 #Kimi Code").is_err());
    assert!(graph::bindings(&g, "先 #Codex 之后 #Claude Code").is_err());
    let f = start(&mut db, g);
    let fix = task(&mut db);
    db.event(fix.id, "diff", &json!({"ok":true,"body":"+real_patch"}))
        .unwrap();
    done(&mut db, &fix, "applied");
    db.advance().unwrap();
    let gate = task(&mut db);
    done(&mut db, &gate, r#"{"pass":true}"#);
    db.advance().unwrap();
    assert!(db.claim().unwrap().is_none());
    perform(&mut db, f, json!({"action":"retry","run":1,"node":"gate"}));
    db.advance().unwrap();
    let gate = task(&mut db);
    perform(&mut db, f, json!({"action":"pause","run":1}));
    done(&mut db, &gate, r#"{"pass":true,"evidence":"compatible"}"#);
    db.advance().unwrap();
    assert!(db.claim().unwrap().is_none());
    perform(&mut db, f, json!({"action":"resume","run":1}));
    db.advance().unwrap();
    let j = task(&mut db);
    assert!(j.prompt.contains("+real_patch") && j.prompt.contains("compatible"));
    perform(&mut db, f, json!({"action":"stop","run":1}));
    assert!(db.cancelled(j.id).unwrap());
}

#[test]
fn command_checks_run_only_after_user_decision_and_route_by_exit_status() {
    for (approval, good) in [("批准", true), ("批准", false), ("拒绝", false)] {
        let (tmp, mut db) = setup();
        let root = tmp.path().join("repo");
        std::fs::write(root.join("test_check.py"),format!("import unittest, pathlib\nclass Checks(unittest.TestCase):\n def test_it(self):\n  pathlib.Path('ran').touch()\n  self.assertTrue({})\n",if good {"True"} else {"False"})).unwrap();
        let mut check = step("tests", "check", &[]);
        check["command"] = json!("python3 -m unittest");
        let mut reject = step("reject", "human", &["tests"]);
        reject["condition"] = json!("no");
        let f = start(
            &mut db,
            graph(vec![check, step("accept", "human", &["tests"]), reject]),
        );
        let home = db.home.clone();
        let w = std::thread::spawn(move || {
            crate::service::once(&mut Store::open(&home).unwrap()).unwrap()
        });
        let start = std::time::Instant::now();
        while db.inbox().unwrap()[0].is_null() {
            assert!(start.elapsed().as_secs() < 8);
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        assert!(!root.join("ran").exists());
        let q = id(&db.inbox().unwrap()[0]["id"]);
        db.answer(q, approval).unwrap();
        w.join().unwrap();
        db.advance().unwrap();
        let steps = &current(&db.db, f).unwrap()["runs"][0]["steps"];
        assert_eq!(root.join("ran").exists(), approval == "批准", "{steps}");
        if approval == "批准" {
            assert_eq!(steps["tests"]["pass"], good, "{steps}");
            assert_eq!(
                steps[if good { "accept" } else { "reject" }]["state"],
                "human"
            );
        } else {
            assert_eq!(steps["tests"]["state"], "failed");
            assert!(arr(&db.flows(1).unwrap()["inbox"]).is_empty());
        }
    }
}

#[cfg(unix)]
#[test]
fn overlapping_writers_recheck_baseline_or_cancel_on_new_revision() {
    use std::{
        fs, thread,
        time::{Duration, Instant},
    };
    for case in ["changed", "cancel-first", "replace-second"] {
        let (tmp, mut db) = setup();
        let root = tmp.path().join("repo");
        let file = root.join("login.ts");
        fs::write(&file, "old").unwrap();
        start(&mut db, graph(vec![step("first", "write", &[])]));
        let first = task(&mut db);
        let mut g = graph(vec![
            step("second", "write", &[]),
            step("other", "write", &[]),
        ]);
        let f = start(&mut db, g.clone());
        let second = task(&mut db);
        let other = task(&mut db);
        assert!(second.prompt.contains("second"));
        let lock = writes::acquire(&db, first.id, &first.cwd, "login.ts").unwrap();
        let home = db.home.clone();
        let waiter = thread::spawn(move || -> Result<()> {
            let db = Store::open(&home)?;
            let ticket = writes::acquire(&db, second.id, &second.cwd, "login.ts")?;
            let result = crate::workspace::files::save(
                Path::new(&second.cwd),
                "login.ts",
                Some("old"),
                "second",
            );
            db.db
                .execute("DELETE FROM writers WHERE ticket=?", [ticket])?;
            result
        });
        let birth = Instant::now();
        while db
            .db
            .query_row("SELECT count(*) FROM writers", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap()
            != 2
        {
            assert!(birth.elapsed().as_secs() < 5);
            thread::sleep(Duration::from_millis(10));
        }
        let separate = writes::acquire(&db, other.id, &other.cwd, "README.md").unwrap();
        db.db
            .execute("DELETE FROM writers WHERE ticket=?", [separate])
            .unwrap();
        assert!(db.inbox().unwrap().as_array().unwrap().is_empty());
        match case {
            "changed" => fs::write(&file, "first").unwrap(),
            "replace-second" => {
                g["nodes"][0]["prompt"] = json!("new task");
                perform(&mut db, f, json!({"action":"save","graph":g}));
                let preview =
                    perform(&mut db, f, json!({"action":"preview","run":1}))["preview"].clone();
                perform(
                    &mut db,
                    f,
                    json!({"action":"apply","run":1,"preview":preview}),
                );
            }
            _ => schedule::cancel_turn(&db.db, first.id).unwrap(),
        }
        db.db
            .execute("DELETE FROM writers WHERE ticket=?", [lock])
            .unwrap();
        assert_eq!(waiter.join().unwrap().is_ok(), case == "cancel-first");
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            match case {
                "changed" => "first",
                "cancel-first" => "second",
                _ => "old",
            }
        );
    }
}

#[test]
fn strict_competition_rejects_failed_checks_and_reviews_only_merged_patch() {
    let (tmp, mut db) = setup();
    let file = tmp.path().join("repo/login.ts");
    std::fs::write(&file, "base\n").unwrap();
    let mut compare = step("try", "compare", &[]);
    compare["team"] =
        json!([{"harness":"claude","access":"ask"},{"harness":"codex","access":"ask"}]);
    compare["command"] = json!("cargo test");
    compare["strict"] = json!(true);
    start(
        &mut db,
        graph(vec![compare, step("review", "read", &["try"])]),
    );
    let a = task(&mut db);
    let b = task(&mut db);
    assert_ne!(a.cwd, b.cwd);
    let deliver = |db: &mut Store, j: &Job, x: &str, passed: bool| {
        crate::copies::save(db, j.sid, Path::new(&j.cwd), "login.ts", Some("base\n"), x).unwrap();
        db.event(
            j.id,
            "tool",
            &json!({"workflowCheck":true,"ok":passed,"body":"receipt","label":"运行 cargo test"}),
        )
        .unwrap();
        done(db, j, x);
    };
    deliver(&mut db, &a, "A-rejected\n", false);
    deliver(&mut db, &b, "B-rejected\n", false);
    db.advance().unwrap();
    let anchor = id(&db.decisions().unwrap()[0]["anchor"]);
    let pick = |j: &Job| json!({"action":"adopt","member":j.sid,"turn":j.id,"merge":true});
    for j in [&a, &b] {
        assert!(db.round_action(anchor, &pick(j)).is_err());
    }
    assert!(db.claim().unwrap().is_none());
    db.round_action(anchor,&json!({"action":"fuse","prefs":{"harness":"codex","access":"ask"},"sources":[a.sid,b.sid],"text":"combine"})).unwrap();
    let c = task(&mut db);
    deliver(&mut db, &c, "C-passed\n", true);
    db.advance().unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "base\n");
    std::fs::write(&file, "manual\n").unwrap();
    assert!(db.round_action(anchor, &pick(&c)).is_err());
    assert!(db.claim().unwrap().is_none());
    std::fs::write(&file, "base\n").unwrap();
    db.round_action(anchor, &pick(&c)).unwrap();
    db.advance().unwrap();
    let j = task(&mut db);
    assert_eq!(std::fs::read_to_string(file).unwrap(), "C-passed\n");
    assert!(
        j.prompt.contains("+C-passed") && !j.prompt.contains("rejected"),
        "{}",
        j.prompt
    );
}

#[test]
fn impact_preview_expires_on_diff_and_unchanged_approvals_survive() {
    let (_tmp, mut db) = setup();
    let mut g = graph(vec![
        step("writer", "write", &[]),
        step("doc", "read", &[]),
        step("gate", "human", &["writer"]),
    ]);
    let fid = start(&mut db, g.clone());
    let a = task(&mut db);
    let doc = task(&mut db);
    g["nodes"][2]["prompt"] = json!("confirm edited file");
    perform(&mut db, fid, json!({"action":"save","graph":g}));
    let v = perform(&mut db, fid, json!({"action":"preview","run":1}));
    db.event(a.id, "diff", &json!({"body":"login.ts +patch","ok":true}))
        .unwrap();
    let mut request = json!({"session":1,"flow":fid,"action":"apply","run":1,"rev":v["rev"],"preview":v["preview"]});
    assert!(db.flow(&request).is_err());
    let next = perform(&mut db, fid, json!({"action":"preview","run":1}));
    assert_eq!(next["preview"]["writes"][0]["body"], "login.ts +patch");
    assert_eq!(next["preview"]["changed"], json!(["gate"]));
    request["preview"] = next["preview"].clone();
    db.flow(&request).unwrap();
    assert!(!db.cancelled(doc.id).unwrap());
    done(&mut db, &a, "applied");
    done(&mut db, &doc, "ok");
    db.advance().unwrap();
    assert!(db.claim().unwrap().is_none());
    assert_eq!(
        db.flows(0).unwrap()["inbox"][0]["step"]["question"],
        "confirm edited file"
    );
}

#[test]
fn crash_does_not_replay_unknown_write_and_restart_reuses_evidence() {
    let (_tmp, mut db) = setup();
    let f = start(
        &mut db,
        graph(vec![
            step("locate", "read", &[]),
            step("fix", "write", &["locate"]),
        ]),
    );
    let j = task(&mut db);
    done(&mut db, &j, "baseline");
    db.advance().unwrap();
    let edit = task(&mut db);
    db.event(edit.id, "diff", &json!({"body":"side effect","ok":true}))
        .unwrap();
    let mut db = Store::open(&db.home).unwrap();
    db.recover().unwrap();
    db.advance().unwrap();
    assert!(db.claim().unwrap().is_none());
    let view = db.flows(1).unwrap();
    assert_eq!(view["items"][0]["runs"][0]["state"], "failed");
    assert_eq!(
        view["items"][0]["runs"][0]["steps"]["fix"]["evidence"][0]["body"],
        "side effect"
    );
    perform(&mut db, f, json!({"action":"restart","node":"fix","run":1}));
    db.advance().unwrap();
    let j = task(&mut db);
    assert!(j.prompt.contains("baseline") && j.sid != edit.sid);
    assert!(db.claim().unwrap().is_none());
}
