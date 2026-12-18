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
    let scratch = graph(vec![step("w", "write", &[])]);
    graph::validate(&scratch, false).unwrap();
    let mut check = graph(vec![step("c", "check", &[])]);
    check["nodes"][0]["command"] = json!("npm test");
    assert!(graph::validate(&check, false).is_err());
    graph::validate(&check, true).unwrap();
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

#[test]
fn spaces_scoped_preferences_and_revocation() {
    let (tmp, mut db) = setup();
    let desk = |db: &mut Store, cmd: Value| db.desk(&cmd).unwrap();
    assert_eq!(
        desk(&mut db, json!({"action":"info"}))["places"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let new = desk(&mut db, json!({"action":"createSpace","name":"公司"}))["id"].clone();
    for (scope, body) in [
        ("user", "report-cn"),
        ("user", "private-template"),
        ("workspace", "private-workspace"),
        ("session", "decision"),
        ("project", "project-private"),
    ] {
        db.memory(&json!({"action":"add","session":1,"scope":scope,"body":body}))
            .unwrap();
    }
    desk(
        &mut db,
        json!({"action":"share","memory":1,"rev":1,"spaces":[new]}),
    );
    assert!(
        db.desk(&json!({"action":"share","memory":2,"rev":0,"spaces":[new]}))
            .is_err()
    );
    desk(
        &mut db,
        json!({"action":"saveUI","value":{"draft":"private"}}),
    );
    db.enqueue(1, "codex", "original", "private-1", false, false)
        .unwrap();
    desk(&mut db, json!({"action":"switch","id":new}));
    assert!(desk(&mut db, json!({"action":"loadUI"})).is_null());
    assert_eq!(db.list().unwrap(), json!([]));
    assert!(db.claim().unwrap().is_none());
    assert_eq!(
        crate::spaces::current(&crate::spaces::selected(&tmp.path().join("home")).unwrap()),
        new.as_str().unwrap()
    );
    db.create("blank", None).unwrap();
    db.create("linked", Some(&tmp.path().join("repo"))).unwrap();
    for id in [1, 2] {
        let data = crate::context::seed(&db.db, id, &Value::Null).unwrap();
        assert_eq!(data.len(), 1);
        assert_eq!(data[0]["body"], "report-cn");
    }
    db.enqueue(1, "codex", "go", "r1", false, false).unwrap();
    let j = task(&mut db);
    assert_eq!(db.plan(&j, "test").unwrap().history[0]["body"], "report-cn");
    done(&mut db, &j, "ok");
    desk(&mut db, json!({"action":"switch","id":"default"}));
    assert_eq!(
        desk(&mut db, json!({"action":"loadUI"}))["draft"],
        "private"
    );
    let j = task(&mut db);
    assert_eq!(j.prompt, "original");
    let plan = db.plan(&j, "test").unwrap();
    assert!(plan.history.iter().any(|x| x["role"] == "workspace"));
    let q = db
        .ask(
            j.id,
            "original",
            &[json!({"id":"a","question":"wait?","free":true})],
        )
        .unwrap();
    desk(
        &mut db,
        json!({"action":"share","memory":1,"rev":2,"spaces":[]}),
    );
    desk(&mut db, json!({"action":"switch","id":new}));
    assert_eq!(
        desk(&mut db, json!({"action":"info"}))["places"][0]["waiting"],
        1
    );
    assert!(db.answer(q, "x").is_err());
    let remote = desk(&mut db, json!({"action":"info"}))["places"][0]["questions"][0].clone();
    assert_eq!(remote["id"], q);
    let mut reply = json!({"action":"answerSpace","source":"default","id":q,"turn":0,"answer":"x"});
    assert!(db.desk(&reply).is_err());
    reply["turn"] = remote["turn"].clone();
    db.desk(&reply).unwrap();
    assert!(db.desk(&reply).is_err());
    db.enqueue(1, "codex", "next", "r2", false, false).unwrap();
    let j = task(&mut db);
    let plan = db.plan(&j, "test").unwrap();
    assert!(plan.native.is_none());
    assert!(!plan.quoted_prompt("next").contains("report-cn"));
}

#[test]
fn project_graph_scopes_artifacts_and_directory() {
    let (tmp, mut db) = setup();
    let root = tmp.path().canonicalize().unwrap();
    let dirs = [root.join("repo"), root.join("front"), root.join("sdk")];
    for (i, p) in dirs.iter().enumerate() {
        std::fs::create_dir_all(p.join("src")).unwrap();
        std::fs::write(p.join("AGENTS.md"), format!("private-{i}")).unwrap();
        std::fs::write(p.join("src/config.ts"), format!("base-{i}")).unwrap();
        if i > 0 {
            db.desk(&json!({"action":"link","session":1,"path":p}))
                .unwrap();
        }
    }
    let seed = json!(crate::context::seed(&db.db, 1, &Value::Null).unwrap()).to_string();
    for i in 0..3 {
        assert!(seed.contains(&format!("private-{i}")))
    }
    let mut a = step("back", "write", &[]);
    a["project"] = json!(dirs[0]);
    let mut b = step("client", "write", &["back"]);
    b["project"] = json!(dirs[1]);
    b["outputs"] = json!(["back"]);
    let mut c = step("sdk", "read", &["back"]);
    c["project"] = json!(dirs[2]);
    c["outputs"] = json!(["back"]);
    let mut d = step("extra", "read", &["back"]);
    d["project"] = json!(dirs[1]);
    d["references"] = json!([dirs[2]]);
    let fid = start(&mut db, graph(vec![a, b, c, d.clone()]));
    let j = task(&mut db);
    assert_eq!(Path::new(&j.cwd), dirs[0]);
    assert!(!j.prompt.contains("private-1"));
    db.event(
        j.id,
        "diff",
        &json!({"label":"update","body":"debug-private"}),
    )
    .unwrap();
    done(&mut db, &j, "public contract");
    db.advance().unwrap();
    assert_eq!(
        db.desk(&json!({"action":"info","session":1})).unwrap()["points"][0]["kind"],
        "node"
    );
    let front = task(&mut db);
    let sdk = task(&mut db);
    let extra = task(&mut db);
    assert_eq!(Path::new(&front.cwd), dirs[1]);
    assert_eq!(Path::new(&sdk.cwd), dirs[2]);
    assert_eq!(
        crate::spaces::references(&db.db, extra.sid).unwrap(),
        vec![dirs[2].to_str().unwrap().to_owned()]
    );
    assert!(
        crate::spaces::references(&db.db, sdk.sid)
            .unwrap()
            .is_empty()
    );
    assert_eq!(front.options["access"], "ask");
    assert_eq!(sdk.options["access"], "read");
    for j in [&front, &sdk] {
        assert!(j.prompt.contains("public contract"), "{}", j.prompt);
        assert!(!j.prompt.contains("debug-private") && !j.prompt.contains("private-0"));
    }
    assert!(front.prompt.contains("private-1") && !front.prompt.contains("private-2"));
    assert!(sdk.prompt.contains("private-2") && !sdk.prompt.contains("private-1"));
    assert!(
        extra.prompt.contains("private-1")
            && extra.prompt.contains("private-2")
            && !extra.prompt.contains("public contract")
    );
    assert!(
        db.desk(&json!({"action":"unlink","session":1,"path":dirs[1]}))
            .is_err()
    );
    assert!(
        current(&db.db, fid).unwrap()["runs"][0]["steps"]["client"]["project"] == json!(dirs[1])
    );
    assert!(
        !graph::template(&graph(vec![step("back", "write", &[]), d]), "t")
            .to_string()
            .contains("front")
    );
}

#[test]
fn historical_and_work_branches_do_not_replay_later_messages() {
    let (tmp, mut db) = setup();
    let p = tmp.path().canonicalize().unwrap().join("repo");
    let f = p.join("field.txt");
    std::fs::write(&f, "name").unwrap();
    db.memory(&json!({"action":"add","session":1,"scope":"session","body":"before-cut"}))
        .unwrap();
    db.enqueue(1, "codex", "constraint", "first", false, false)
        .unwrap();
    let j = task(&mut db);
    done(&mut db, &j, "keep api");
    let point = db
        .desk(&json!({"action":"checkpoint","session":1,"name":"接口定稿"}))
        .unwrap()["point"]
        .clone();
    std::fs::write(&f, "displayName manual").unwrap();
    db.enqueue(1, "codex", "later-only", "second", false, false)
        .unwrap();
    let j = task(&mut db);
    done(&mut db, &j, "later-only");
    db.memory(&json!({"action":"add","session":1,"scope":"session","body":"after-cut"}))
        .unwrap();
    for kind in ["dialog", "work", "history"] {
        let r = db
            .desk(&json!({"action":"branch","session":1,"kind":kind,"seq":2,"point":point}))
            .unwrap();
        let sid = id(&r["session"]);
        let view = db.show(sid).unwrap();
        assert!(!view.to_string().contains("later-only"));
        assert_eq!(view["turns"][0]["harness"], "codex");
        let sent = json!(crate::context::seed(&db.db, sid, &Value::Null).unwrap()).to_string();
        assert!(sent.contains("before-cut") && !sent.contains("after-cut"));
        assert_eq!(view["messages"][1]["body"], "keep api");
        assert_eq!(view["messages"][1]["role"], "assistant");
        assert!(view.to_string().contains("keep api"));
        assert_eq!(view["bindings"], json!([]));
        assert_eq!(view["activity"], json!([]));
        let dir = Path::new(s(&view["cwd"]));
        assert_eq!(dir == p, kind == "dialog");
        let file = dir.join("field.txt");
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            if kind == "history" {
                "name"
            } else {
                "displayName manual"
            }
        );
        if kind != "dialog" {
            std::fs::write(file, "fork").unwrap();
        }
    }
    assert!(db.claim().unwrap().is_none());
    assert_eq!(std::fs::read_to_string(f).unwrap(), "displayName manual");
    let another = tmp.path().canonicalize().unwrap().join("other");
    std::fs::create_dir(&another).unwrap();
    db.desk(&json!({"action":"link","session":1,"path":another}))
        .unwrap();
    assert!(
        db.desk(&json!({"action":"branch","session":1,"kind":"history","seq":2,"point":point}))
            .is_err()
    );
}

#[test]
fn restore_checks_live_versions_and_unknown_manual_edits() {
    for git in [true, false] {
        let (tmp, mut db) = setup();
        let p = tmp.path().canonicalize().unwrap().join("repo");
        if git {
            std::fs::create_dir(p.join(".git")).unwrap();
        }
        let read = |name: &str| std::fs::read_to_string(p.join(name)).unwrap();
        for f in ["test", "field", "fixed"] {
            std::fs::write(p.join(f), "initial manual").unwrap();
        }
        let point = crate::timeline::capture(&db.db, 1, "manual", "init", None).unwrap();
        assert_eq!(
            db.db
                .query_row("SELECT count(*) FROM versions", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
        for f in ["test", "field", "new"] {
            let before = crate::workspace::files::read(&p, f).unwrap();
            let id = crate::timeline::before(&db.db, 1, None).unwrap();
            crate::workspace::files::save(&p, f, before.as_deref(), "agent").unwrap();
            crate::timeline::journal(&db.db, id, &p, f, before.as_deref(), Some("agent")).unwrap();
        }
        let preview = json!({"action":"preview","session":1,"point":point});
        let changes = db.desk(&preview).unwrap();
        assert_eq!(arr(&changes).len(), 3);
        let restore = |changes: &Value| json!({"action":"restore","point":point,"changes":changes,"session":1});
        std::fs::write(p.join("test"), "agent\nmanual assertion").unwrap();
        assert!(db.desk(&restore(&changes)).is_err());
        assert_eq!(read("field"), "agent");
        let changes = db.desk(&preview).unwrap();
        let one = |path: &str| json!([arr(&changes).iter().find(|x| x["path"] == path).unwrap()]);
        assert_eq!(one("test")[0]["conflict"], true);
        assert!(db.desk(&restore(&one("test"))).is_err());
        db.desk(&restore(&one("field"))).unwrap();
        assert_eq!(read("field"), "initial manual");
        assert_eq!(read("test"), "agent\nmanual assertion");
        db.desk(&restore(&one("new"))).unwrap();
        assert!(!p.join("new").exists());
        assert_eq!(read("fixed"), "initial manual");
    }
}

#[test]
fn two_late_graphs_return_to_their_own_task_and_honor_exclusion() -> anyhow::Result<()> {
    use crate::{objectives, recall};
    let (_tmp, mut db) = setup();
    let a = objectives::action(
        &mut db,
        &json!({"action":"create","session":1,"title":"login"}),
    )?["current"]
        .clone();
    let left = start(&mut db, graph(vec![step("first", "read", &[])]));
    let right = start(&mut db, graph(vec![step("second", "read", &[])]));
    let j1 = task(&mut db);
    let j2 = task(&mut db);
    assert_ne!(j1.sid, j2.sid);
    let b = objectives::action(
        &mut db,
        &json!({"action":"create","session":1,"title":"docs"}),
    )?["current"]
        .clone();
    assert!(recall::lookup(&db.db, &j1, &json!({"kind":"message"})).is_err());
    done(&mut db, &j2, "private-workflow-two");
    done(&mut db, &j1, "private-workflow-one");
    db.advance()?;
    assert_eq!(db.show(1)?["goals"]["current"], b);
    assert_eq!(
        db.show(1)?["goals"]["items"][0]["flows"],
        json!([left, right])
    );
    db.enqueue(1, "claude", "doc task", "docs", false, false)?;
    let j = task(&mut db);
    let ctx = crate::context::select(&db.db, &j, 0)?;
    assert!(!json!(ctx.0).to_string().contains("private-workflow"));
    assert_eq!(
        recall::lookup(&db.db, &j, &json!({"kind":"workflow"}))?["results"],
        json!([])
    );
    done(&mut db, &j, "docs done");
    objectives::action(&mut db, &json!({"action":"switch","session":1,"target":a}))?;
    let blocked: i64 =
        db.db
            .query_row("SELECT id FROM flow_context WHERE flow=?", [right], |r| {
                r.get(0)
            })?;
    db.dispatch(
        1,
        "codex",
        "which",
        "check",
        false,
        false,
        &json!({"exclude":[format!("w:{blocked}")]}),
    )?;
    let j = task(&mut db);
    crate::context::select(&db.db, &j, 0)?;
    let hits = recall::lookup(&db.db, &j, &json!({"kind":"workflow"}))?;
    assert_eq!(hits["results"].as_array().unwrap().len(), 1);
    assert_eq!(hits["results"][0]["source"]["flow"], left);
    Ok(())
}
