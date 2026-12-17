use super::{
    copies,
    db::{Job, Store},
};
use serde_json::{Value, json};
use std::{fs, path::Path};
use tempfile::{TempDir, tempdir};

fn setup() -> (TempDir, Store) {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("project");
    fs::create_dir(&path).unwrap();
    fs::write(path.join("note.txt"), "dirty\n").unwrap();
    fs::write(path.join(".env"), "private").unwrap();
    let db = Store::open(&tmp.path().join("store")).unwrap();
    db.create("test", Some(&path)).unwrap();
    (tmp, db)
}
fn group(mode: &str) -> Value {
    json!({"text":"inspect","mode":mode,"team":[{"harness":"codex","model":"one","access":"ask"},{"harness":"codex","model":"two","access":"ask"}]})
}
#[test]
fn only_composer_members_override_profile_defaults_with_empty_strings() {
    let (_tmp, mut db) = setup();
    let prefs = json!({"harness":"codex","profile":"review","model":"","effort":""});
    super::rounds::enqueue(&db.db, 1, &prefs, "workflow").unwrap();
    let job = db.claim().unwrap().unwrap();
    assert_ne!(job.options["modelSelected"], true);
    complete(&mut db, &job, "ok");

    let mut request = group("compare");
    request["team"][0] = prefs;
    db.launch_round(1, &request).unwrap();
    db.advance().unwrap();
    let job = db.claim().unwrap().unwrap();
    assert_eq!(job.options["profile"], "review");
    assert_eq!(job.options["modelSelected"], true);
}
fn complete(db: &mut Store, job: &Job, answer: &str) {
    db.commit(job, "source", &format!("thread-{}", job.sid), answer)
        .unwrap();
}
fn two(db: &mut Store) -> (Job, Job) {
    db.launch_round(1, &group("compare")).unwrap();
    db.advance().unwrap();
    let a = db.claim().unwrap().unwrap();
    let b = db.claim().unwrap().unwrap();
    assert_ne!(a.sid, b.sid);
    assert_ne!(a.cwd, b.cwd);
    assert!(!Path::new(&a.cwd).join(".env").exists());
    assert_ne!(a.options["model"], b.options["model"]);
    assert_eq!(db.list().unwrap().as_array().unwrap().len(), 1);
    (a, b)
}
fn edit(db: &mut Store, j: &Job, new: &str) {
    copies::save(
        db,
        j.sid,
        Path::new(&j.cwd),
        "note.txt",
        Some("dirty\n"),
        new,
    )
    .unwrap();
}
#[test]
fn parallel_jobs_keep_each_instances_context_window() {
    let (_tmp, mut db) = setup();
    let mut request = group("compare");
    request["team"][0]["window"] = json!(8192);
    request["team"][1]["window"] = json!(131072);
    db.launch_round(1, &request).unwrap();
    db.advance().unwrap();
    for _ in 0..2 {
        let job = db.claim().unwrap().unwrap();
        let expected = if job.options["model"] == "one" {
            8192
        } else {
            131072
        };
        assert_eq!(job.options["window"], expected);
    }
}

#[test]
fn isolated_edits_fuse_into_new_copy_then_merge_once() {
    let (tmp, mut db) = setup();
    let file = tmp.path().join("project/note.txt");
    let (a, b) = two(&mut db);
    edit(&mut db, &a, "A\n");
    edit(&mut db, &b, "B\n");
    complete(&mut db, &a, "a-data");
    complete(&mut db, &b, "b-data");
    db.advance().unwrap();
    let d = db.decisions().unwrap();
    assert_eq!(d[0]["state"], "choice");
    assert_eq!(db.pending_rounds().unwrap(), d);
    assert_eq!(db.show(1).unwrap()["messages"], json!([]));
    assert_eq!(fs::read_to_string(&file).unwrap(), "dirty\n");
    db.round_action(1,&json!({"action":"fuse","prefs":{"harness":"claude","access":"ask"},"sources":[a.sid,b.sid],"text":"combine"})).unwrap();
    let f = db.claim().unwrap().unwrap();
    assert!(
        f.prompt.contains("a-data")
            && f.prompt.contains("b-data")
            && f.prompt.contains("+A")
            && f.prompt.contains("+B")
    );
    assert_ne!(a.cwd, f.cwd);
    edit(&mut db, &f, "AB\n");
    complete(&mut db, &f, "combined");
    db.advance().unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "dirty\n");
    assert_eq!(
        fs::read_to_string(Path::new(&a.cwd).join("note.txt")).unwrap(),
        "A\n"
    );
    let mut pick = json!({"action":"adopt","member":f.sid,"turn":f.id});
    assert!(db.round_action(1, &pick).is_err());
    pick["merge"] = json!(true);
    db.round_action(1, &pick).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "AB\n");
    assert!(db.round_action(1, &pick).is_err());
    assert_eq!(db.decisions().unwrap(), json!([]));
    db.advance().unwrap();
    assert!(!Path::new(&f.cwd).exists());
    let view = db.show(1).unwrap();
    assert_eq!(view["turns"][0]["round"]["picked"], f.sid);
    assert_eq!(view["turns"][0]["written"], 1);
    let diff = crate::changes::action(
        &mut db,
        &json!({"action":"index","session":1,"turn":1,"scope":"task"}),
    )
    .unwrap();
    assert_eq!(diff["entries"][0]["path"], "note.txt");
    assert!(!view["messages"].to_string().contains("a-data"));
    assert!(view["messages"].to_string().contains("combine"));
    assert_eq!(
        view["turns"][0]["round"]["members"][2]["patches"][0]["path"],
        "note.txt"
    );
}
#[test]
fn conflict_preflight_prevents_partial_write_and_keeps_choice() {
    let (tmp, mut db) = setup();
    let (a, b) = two(&mut db);
    copies::save(&mut db, a.sid, Path::new(&a.cwd), "a.txt", None, "new").unwrap();
    edit(&mut db, &a, "A");
    complete(&mut db, &a, "first");
    db.end(b.id, "failed", "offline", true).unwrap();
    db.advance().unwrap();
    fs::write(tmp.path().join("project/note.txt"), "manual").unwrap();
    assert!(
        db.round_action(
            1,
            &json!({"action":"adopt","member":a.sid,"turn":a.id,"merge":true})
        )
        .is_err()
    );
    assert!(!tmp.path().join("project/a.txt").exists());
    assert_eq!(
        fs::read_to_string(tmp.path().join("project/note.txt")).unwrap(),
        "manual"
    );
    assert_eq!(db.decisions().unwrap()[0]["state"], "choice");
}
#[test]
fn a_fresh_turn_can_leave_candidates_open_and_adopt_later() {
    let (_tmp, mut db) = setup();
    let (a, b) = two(&mut db);
    complete(&mut db, &a, "private-a");
    complete(&mut db, &b, "private-b");
    db.advance().unwrap();
    assert_eq!(db.pending_rounds().unwrap(), json!([]));
    db.enqueue(1, "claude", "unrelated", "free", false, false)
        .unwrap();
    let j = db.claim().unwrap().unwrap();
    let text = db.plan(&j, "source").unwrap().quoted_prompt("unrelated");
    assert!(!text.contains("private-a") && !text.contains("private-b"));
    complete(&mut db, &j, "third answer");
    db.round_action(1,&json!({"action":"invite","text":"second opinion","prefs":{"harness":"claude","access":"ask"},"sources":[a.sid]})).unwrap();
    let guest = db.claim().unwrap().unwrap();
    assert_eq!(guest.options["access"], "read");
    assert!(guest.prompt.contains("private-a") && !guest.prompt.contains("private-b"));
    complete(&mut db, &guest, "another view");
    db.advance().unwrap();
    db.round_action(1, &json!({"action":"adopt","member":b.sid,"turn":b.id}))
        .unwrap();
    db.enqueue(1, "codex", "continue", "next", false, false)
        .unwrap();
    let j = db.claim().unwrap().unwrap();
    let text = db.plan(&j, "source").unwrap().quoted_prompt("continue");
    assert!(
        text.contains("private-b") && text.contains("third answer") && !text.contains("private-a")
    );
}

#[test]
fn compare_follow_keeps_branches_separate_and_only_selected_enters_parent() {
    let (_tmp, mut db) = setup();
    let (a, b) = two(&mut db);
    complete(&mut db, &a, "secret-a");
    complete(&mut db, &b, "selected-b");
    db.advance().unwrap();
    db.round_action(1, &json!({"action":"follow","text":"more"}))
        .unwrap();
    let left = db.claim().unwrap().unwrap();
    let right = db.claim().unwrap().unwrap();
    assert_eq!(left.sid, a.sid);
    assert_eq!(right.sid, b.sid);
    assert_ne!(
        db.plan(&left, "source").unwrap().native,
        db.plan(&right, "source").unwrap().native
    );
    complete(&mut db, &left, "a-final");
    complete(&mut db, &right, "b-final");
    db.advance().unwrap();
    assert!(
        db.round_action(1, &json!({"action":"adopt","member":b.sid,"turn":b.id}))
            .is_err()
    );
    db.round_action(1, &json!({"action":"adopt","member":b.sid,"turn":right.id}))
        .unwrap();
    db.enqueue(1, "claude", "next", "next", false, false)
        .unwrap();
    let j = db.claim().unwrap().unwrap();
    let quote = db.plan(&j, "source").unwrap().quoted_prompt("next");
    assert!(
        !quote.contains("secret-a") && quote.contains("b-final") && quote.contains("selected-b")
    );
}
#[test]
fn host_and_users_control_discussion() {
    let (_tmp, mut db) = setup();
    db.launch_round(1, &group("talk")).unwrap();
    db.advance().unwrap();
    let a = db.claim().unwrap().unwrap();
    assert_eq!(a.options["access"], "read");
    db.round_action(1, &json!({"action":"pause"})).unwrap();
    complete(&mut db, &a, "opening");
    db.advance().unwrap();
    assert!(db.claim().unwrap().is_none());
    let b = db.decisions().unwrap()[0]["members"][1]["session"].clone();
    db.round_action(1, &json!({"action":"intervene","member":b,"text":"cost?"}))
        .unwrap();
    let guest = db.claim().unwrap().unwrap();
    assert!(guest.prompt.contains("cost?") && guest.prompt.contains("opening"));
    complete(&mut db, &guest, "feedback\n[LEGATO_END]");
    db.advance().unwrap();
    let host = db.claim().unwrap().unwrap();
    assert_eq!(host.sid, a.sid);
    assert!(host.prompt.contains("feedback"));
    complete(&mut db, &host, "summary\n[LEGATO_END]");
    db.advance().unwrap();
    let view = db.show(1).unwrap();
    assert_eq!(view["turns"][0]["round"]["state"], "done");
    assert!(
        view["messages"][1]["body"]
            .as_str()
            .unwrap()
            .contains("cost?")
    );
}
#[test]
fn side_branch_freezes_partial_before_main_finishes() {
    let (_tmp, mut db) = setup();
    db.enqueue(1, "claude", "work", "main", false, false)
        .unwrap();
    let main = db.claim().unwrap().unwrap();
    db.event(main.id, "delta", &json!("at-click")).unwrap();
    db.launch_round(
        1,
        &json!({"mode":"side","team":[{"harness":"codex"}],"text":"review","immediate":true}),
    )
    .unwrap();
    db.event(main.id, "delta", &json!("later")).unwrap();
    let b = db.claim().unwrap().unwrap();
    complete(&mut db, &main, "final");
    let p = db.plan(&b, "source").unwrap().quoted_prompt("review");
    assert!(p.contains("at-click") && !p.contains("later") && !p.contains("final"));
}

#[test]
fn queued_compare_waits_for_user_choice_and_receives_only_selected_result() {
    let (_tmp, mut db) = setup();
    let (a, b) = two(&mut db);
    let mut next = group("compare");
    next["queue"] = json!(true);
    db.launch_round(1, &next).unwrap();
    complete(&mut db, &a, "a-raw");
    complete(&mut db, &b, "b-raw");
    db.advance().unwrap();
    assert!(db.claim().unwrap().is_none());
    db.round_action(1, &json!({"action":"adopt","member":b.sid,"turn":b.id}))
        .unwrap();
    db.advance().unwrap();
    let j = db.claim().unwrap().unwrap();
    let prompt = db.plan(&j, "source").unwrap().quoted_prompt("next");
    assert!(prompt.contains("b-raw") && !prompt.contains("a-raw"));
}
#[test]
fn failed_turn_does_not_dispatch_dependent_group_or_queued_turn() {
    let (_tmp, mut db) = setup();
    db.enqueue(1, "codex", "main", "main", false, false)
        .unwrap();
    let main = db.claim().unwrap().unwrap();
    let mut next = group("compare");
    next["queue"] = json!(true);
    db.launch_round(1, &next).unwrap();
    db.enqueue(1, "claude", "after", "after", true, false)
        .unwrap();
    db.end(main.id, "failed", "offline", false).unwrap();
    db.advance().unwrap();
    assert!(db.claim().unwrap().is_none());
    let view = db.show(1).unwrap();
    assert_eq!(view["turns"][1]["round"]["state"], "failed");
    assert_eq!(view["turns"][2]["state"], "blocked");
    db.release(1).unwrap();
    assert_eq!(db.claim().unwrap().unwrap().prompt, "after");
}
#[test]
fn review_uses_only_checked_branch_and_cannot_write() {
    let (_tmp, mut db) = setup();
    let (a, b) = two(&mut db);
    complete(&mut db, &a, "private-a");
    complete(&mut db, &b, "checked-b");
    db.advance().unwrap();
    db.round_action(
        1,
        &json!({"action":"review","prefs":{"harness":"claude","access":"auto"},"sources":[b.sid]}),
    )
    .unwrap();
    let j = db.claim().unwrap().unwrap();
    assert_eq!(j.options["access"], "read");
    assert!(j.prompt.contains("checked-b") && !j.prompt.contains("private-a"));
    complete(&mut db, &j, "reviewed");
    db.advance().unwrap();
    assert_eq!(db.decisions().unwrap()[0]["members"][2]["kind"], "review");
}
#[cfg(target_os = "macos")]
#[test]
fn candidate_check_can_write_only_inside_copy() {
    let (_tmp, mut db) = setup();
    let (j, _) = two(&mut db);
    let root = Path::new(&j.cwd);
    let peer = root.parent().unwrap().join("base/note.txt");
    let mut cmd = std::process::Command::new("/usr/bin/touch");
    cmd.arg(root.join("check-result"));
    let r = crate::workspace::candidate_command(root, cmd)
        .unwrap()
        .output()
        .unwrap();
    assert!(r.status.success(), "{:?}", r);
    assert!(root.join("check-result").exists());
    let mut cmd = std::process::Command::new("/usr/bin/touch");
    cmd.arg(peer.with_file_name("outside"));
    let r = crate::workspace::candidate_command(root, cmd)
        .unwrap()
        .output()
        .unwrap();
    assert!(!r.status.success());
    assert!(!peer.with_file_name("outside").exists());
}

#[test]
fn mixed_acceptance_keeps_private_candidates_and_latest_disk_changes() {
    let (tmp, mut db) = setup();
    let path = tmp.path().join("project/note.txt");
    let original = "one\ntwo\nthree\n";
    fs::write(&path, original).unwrap();
    let (a, b) = two(&mut db);
    for (j, modified) in [(&a, "A\ntwo\nthree\n"), (&b, "one\ntwo\nB\n")] {
        copies::save(
            &mut db,
            j.sid,
            Path::new(&j.cwd),
            "note.txt",
            Some(original),
            modified,
        )
        .unwrap();
        complete(&mut db, j, "candidate secrets");
    }
    db.advance().unwrap();
    let blocks = db.round_action(1, &json!({"action":"mixPreview"})).unwrap()["blocks"].clone();
    let picks = json!([blocks[0]["id"], blocks[1]["id"]]);
    let prev = db
        .round_action(1, &json!({"action":"mixPreview","mix":picks}))
        .unwrap();
    let mut req = json!({"action":"adopt","turn":a.id,"member":a.sid,"merge":true,"mix":picks,"preview":prev["files"]});
    fs::write(&path, "one\nmanual\nthree\n").unwrap();
    assert!(db.round_action(1, &req).is_err());
    req["preview"] = db
        .round_action(1, &json!({"action":"mixPreview","mix":picks}))
        .unwrap()["files"]
        .clone();
    db.round_action(1, &req).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "A\nmanual\nB\n");
    // Simulate a 0.15.0 merge. It recorded the before image and final message
    // sequence, but omitted the publishing turn on the checkpoint.
    db.db.execute_batch("UPDATE points SET turn=NULL,title='合入前' WHERE kind='before' AND turn=1; PRAGMA user_version=14;").unwrap();
    let home = db.home.clone();
    drop(db);
    let mut db = Store::open(&home).unwrap();
    let files = crate::changes::action(
        &mut db,
        &json!({"action":"index","session":1,"turn":1,"scope":"turn"}),
    )
    .unwrap();
    assert_eq!(files["entries"][0]["path"], "note.txt");
    let d=crate::changes::action(&mut db,&json!({"action":"file","session":1,"turn":1,"path":"note.txt","written":files["entries"][0]["written"]})).unwrap();
    assert_eq!(d["before"], "one\nmanual\nthree\n");
    assert_eq!(d["after"], "A\nmanual\nB\n");
    assert_eq!(d["parts"].as_array().unwrap().len(), 2);
    crate::changes::action(&mut db,&json!({"action":"restore","session":1,"turn":1,"only":"note.txt","token":d["token"],"keys":["note.txt:1"]})).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "A\nmanual\nthree\n");
    assert!(
        !db.show(1).unwrap()["messages"]
            .to_string()
            .contains("candidate secrets")
    );
}

fn pictured(db: &Store, mode: &str) -> Value {
    let image =
        crate::media::store(&db.db, "round.png", b"\x89PNG\r\n\x1a\nfixture".to_vec()).unwrap();
    let mut v = group(mode);
    v["images"] = json!([image["image"]]);
    v
}

#[test]
fn comparison_image_is_not_a_preference_or_a_follow_up_attachment() {
    let (_tmp, mut db) = setup();
    let v = pictured(&db, "compare");
    db.launch_round(1, &v).unwrap();
    assert_eq!(
        db.show(1).unwrap()["turns"][0]["options"]["images"],
        v["images"]
    );
    db.advance().unwrap();
    for _ in 0..2 {
        let first = db.claim().unwrap().unwrap();
        assert_eq!(first.options["images"], v["images"]);
        db.plan(&first, "source").unwrap();
        complete(&mut db, &first, "first");
    }
    db.advance().unwrap();
    db.round_action(1, &json!({"action":"follow","text":"more"}))
        .unwrap();
    let mut selected = None;
    for _ in 0..2 {
        let next = db.claim().unwrap().unwrap();
        let plan = db.plan(&next, "source").unwrap();
        assert!(
            crate::hub::list(&crate::media::all(&plan.history, &next.options["images"])).is_empty(),
            "resuming with the old picture duplicated"
        );
        complete(&mut db, &next, "next");
        selected = Some(next);
    }
    let chosen = selected.unwrap();
    db.advance().unwrap();
    db.round_action(
        1,
        &json!({"action":"adopt","member":chosen.sid,"turn":chosen.id}),
    )
    .unwrap();
    let history = crate::context::history(&db.db, 1, 0).unwrap();
    assert_eq!(crate::media::all(&history, &Value::Null), v["images"]);
    assert_eq!(history[0]["images"], v["images"]);
    let mut next = group("compare");
    next["team"] = db.show(1).unwrap()["turns"][0]["round"]["meta"]["team"].clone();
    assert!(next["team"][0]["images"].is_null());
    // A restored draft from 0.12.0 may still have round-local fields.
    next["team"][1]["images"] = v["images"].clone();
    next["exclude"] = json!(["t:1"]);
    db.launch_round(1, &next).unwrap();
    db.advance().unwrap();
    for _ in 0..2 {
        let j = db.claim().unwrap().unwrap();
        let plan = db.plan(&j, "source").unwrap();
        assert!(
            crate::hub::list(&crate::media::all(&plan.history, &j.options["images"])).is_empty()
        );
    }
}

#[test]
fn discussion_keeps_picture_once_on_main_timeline_and_once_per_speaker() {
    let (_tmp, mut db) = setup();
    let v = pictured(&db, "talk");
    db.launch_round(1, &v).unwrap();
    assert_eq!(
        db.show(1).unwrap()["turns"][0]["options"]["images"],
        v["images"]
    );
    db.advance().unwrap();
    for (i, answer) in ["opening", "feedback", "summary\n[LEGATO_END]"]
        .iter()
        .enumerate()
    {
        let job = db.claim().unwrap().unwrap();
        assert_eq!(
            crate::hub::list(&job.options["images"]).len(),
            usize::from(i < 2)
        );
        db.plan(&job, "source").unwrap();
        complete(&mut db, &job, answer);
        db.advance().unwrap();
    }
    assert_eq!(
        crate::media::all(
            &crate::context::history(&db.db, 1, 0).unwrap(),
            &Value::Null
        ),
        v["images"]
    );
}

#[test]
fn pending_choice_does_not_capture_the_other_task_or_its_composer() {
    let (_tmp, mut db) = setup();
    let (a, b) = two(&mut db);
    complete(&mut db, &a, "candidate-a");
    complete(&mut db, &b, "candidate-b");
    db.advance().unwrap();
    let goal = crate::objectives::action(
        &mut db,
        &json!({"action":"create","session":1,"title":"new"}),
    )
    .unwrap()["current"]
        .clone();
    assert!(
        db.round_action(
            1,
            &json!({"action":"follow","goal":goal,"text":"other task"})
        )
        .is_err()
    );
    db.enqueue(1, "codex", "new prompt", "fresh", false, false)
        .unwrap();
    let j = db.claim().unwrap().unwrap();
    assert_eq!(j.sid, 1);
    assert_eq!(crate::objectives::assigned(&db.db, j.id).unwrap(), goal);
    complete(&mut db, &j, "done");
    let r = db
        .round_action(1, &json!({"action":"adopt","member":b.sid,"turn":b.id}))
        .unwrap();
    assert_eq!(r["goal"], 0);
    assert_eq!(crate::objectives::focus(&db.db, 1).unwrap().0, goal);
}
