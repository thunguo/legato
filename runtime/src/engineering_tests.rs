use crate::{
    changes,
    db::{Job, Store},
    timeline,
};
use anyhow::Result;
use serde_json::{Value, json};
use std::{fs, process::Command};
use tempfile::TempDir;

fn start() -> Result<(TempDir, Store, Job)> {
    let project = tempfile::tempdir()?;
    let mut store = Store::open(&project.path().join(".data"))?;
    let root = project.path().join("app");
    fs::create_dir(&root)?;
    store.create("engineering", Some(&root))?;
    store.dispatch(
        1,
        "claude",
        "original",
        "one",
        false,
        false,
        &json!({"access":"ask"}),
    )?;
    let j = store.claim()?.unwrap();
    Ok((project, store, j))
}
fn edit(store: &Store, j: &Job, name: &str, body: &str) -> Result<()> {
    let root = std::path::Path::new(&j.cwd);
    let prev = crate::workspace::files::read(root, name)?;
    let p = timeline::before(&store.db, j.sid, Some(j.id))?;
    crate::workspace::files::save(root, name, prev.as_deref(), body)?;
    timeline::journal(&store.db, p, root, name, prev.as_deref(), Some(body))
}
fn preview(store: &mut Store, j: &Job) -> Result<Value> {
    changes::action(store, &json!({"turn":j.id,"session":j.sid}))
}
fn undo(store: &mut Store, j: &Job, v: &Value, keys: Value) -> Result<Value> {
    changes::action(
        store,
        &json!({"turn":j.id,"session":j.sid,"action":"restore","token":v["token"],"keys":keys}),
    )
}
#[test]
fn preserves_manual_staged_and_overlapping_lines_and_invalidates_preview() -> Result<()> {
    let (_dir, mut store, j) = start()?;
    let root = std::path::Path::new(&j.cwd);
    let git = |args: &[&str]| {
        Command::new("git")
            .current_dir(root)
            .args(args)
            .output()
            .unwrap()
            .stdout
    };
    git(&["init", "-q"]);
    let file = root.join("a.txt");
    fs::write(&file, "staged\n")?;
    git(&["add", "a.txt"]);
    fs::write(&file, "manual\nold1\nkeep\nold2\nend\n")?;
    edit(&store, &j, "a.txt", "manual\nnew1\nkeep\nnew2\nend\n")?;
    store.commit(&j, "cli", "x", "reply")?;
    let original = preview(&mut store, &j)?;
    fs::write(&file, "start\nmanual\nnew1\nkeep\nmanual2\nend\n")?;
    assert!(undo(&mut store, &j, &original, json!(["a.txt:0"])).is_err());
    let v = preview(&mut store, &j)?;
    assert_eq!(v["files"][0]["parts"][1]["conflict"], true);
    assert!(undo(&mut store, &j, &v, json!(["a.txt:0", "a.txt:1"])).is_err());
    undo(&mut store, &j, &v, json!(["a.txt:0"]))?;
    assert_eq!(
        fs::read_to_string(file)?,
        "start\nmanual\nold1\nkeep\nmanual2\nend\n"
    );
    assert_eq!(git(&["show", ":a.txt"]), b"staged\n");
    assert!(undo(&mut store, &j, &v, json!(["a.txt:0"])).is_err());
    Ok(())
}
#[test]
fn no_git_restore_handles_mixed_new_and_removed_lines_and_immutable_branch() -> Result<()> {
    let (_dir, mut store, j) = start()?;
    let root = std::path::Path::new(&j.cwd);
    fs::write(root.join("x"), "a\nb\nc\nd")?;
    edit(&store, &j, "x", "a\nc\nd\nextra")?;
    edit(&store, &j, "created.txt", "new")?;
    store.commit(&j, "cli", "x", "reply")?;
    let v = preview(&mut store, &j)?;
    let branch = timeline::action(
        &mut store,
        &json!({"session":1,"action":"branch","kind":"history","point":v["point"]}),
    )?;
    let dir = std::path::Path::new(branch["projects"][0].as_str().unwrap());
    assert_eq!(fs::read_to_string(dir.join("x"))?, "a\nb\nc\nd");
    assert!(!dir.join("created.txt").exists());
    undo(&mut store, &j, &v, json!(["x:0", "created.txt:0"]))?;
    assert_eq!(fs::read_to_string(root.join("x"))?, "a\nb\nc\nd\nextra");
    assert!(!root.join("created.txt").exists());
    let v = preview(&mut store, &j)?;
    undo(&mut store, &j, &v, json!(["x:1"]))?;
    assert_eq!(fs::read_to_string(root.join("x"))?, "a\nb\nc\nd");
    assert_eq!(preview(&mut store, &j)?["files"], json!([]));
    Ok(())
}
#[test]
fn script_output_is_not_owned_and_check_evidence_expires() -> Result<()> {
    let (_dir, mut store, j) = start()?;
    let root = std::path::Path::new(&j.cwd);
    fs::write(root.join("x"), "base")?;
    let point = timeline::before(&store.db, 1, Some(j.id))?;
    fs::write(root.join("report"), "result")?;
    let sessions = crate::codex::Sessions::default();
    let ctx = crate::adapter::ContextRun {
        job: &j,
        db: &mut store,
        sessions: &sessions,
        sent: false,
        cancelled: false,
        terminal_error: false,
    };
    changes::observed(&ctx, point, "test", true)?;
    store.commit(&j, "cli", "x", "reply")?;
    let first = preview(&mut store, &j)?;
    assert_eq!(first["checks"][0]["stale"], false);
    assert_eq!(first["files"], json!([]));
    let current = changes::handoff(&store.db, &j, &json!([]), true)?;
    assert!(
        current[0]["body"]
            .as_str()
            .unwrap()
            .contains("受管文件与检查时一致")
    );
    fs::write(root.join("x"), "changed")?;
    let stale = changes::handoff(&store.db, &j, &json!([]), true)?;
    assert!(stale[0]["body"].as_str().unwrap().contains("已过期"));
    assert!(changes::handoff(&store.db, &j, &json!([format!("t:{}", j.id)]), true)?.is_empty());
    assert_eq!(preview(&mut store, &j)?["checks"][0]["stale"], true);
    assert_eq!(
        store
            .db
            .query_row("SELECT count(*) FROM points", [], |r| r.get::<_, i64>(0))?,
        2
    );
    Ok(())
}
#[test]
fn mismatched_files_cannot_be_restored_or_attributed_to_another_turn() -> Result<()> {
    let (_dir, mut store, j) = start()?;
    let file = std::path::Path::new(&j.cwd).join("x");
    edit(&store, &j, "x", "a")?;
    fs::write(&file, "manual")?;
    edit(&store, &j, "x", "b")?;
    store.commit(&j, "cli", "x", "reply")?;
    let v = preview(&mut store, &j)?;
    assert_eq!(v["files"][0]["parts"][0]["conflict"], true);
    assert!(undo(&mut store, &j, &v, json!(["x:0"])).is_err());
    assert_eq!(fs::read_to_string(file)?, "b");
    assert!(changes::action(&mut store, &json!({"turn":j.id,"session":2})).is_err());
    Ok(())
}
#[test]
fn migrating_v11_retains_transcript_and_creates_upgrade_backup() -> Result<()> {
    let (_dir, mut store, j) = start()?;
    store.commit(&j, "cli", "x", "reply")?;
    let home = store.home.clone();
    store.db.execute_batch("DROP TABLE command_grants;DROP TABLE checks;DROP TABLE undone;DROP INDEX points_by_turn;DROP INDEX writes_by_point;PRAGMA user_version=11;")?;
    drop(store);
    let store = Store::open(&home)?;
    assert_eq!(store.show(1)?["messages"][1]["body"], "reply");
    assert_eq!(
        store
            .db
            .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
        15
    );
    assert!(
        fs::read_dir(home)?
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with("before-v013-"))
    );
    Ok(())
}

#[test]
fn rejected_retry_leaves_files_and_conversation_untouched() -> Result<()> {
    let (_dir, mut store, j) = start()?;
    let root = std::path::Path::new(&j.cwd);
    let file = root.join("demo.txt");
    fs::write(&file, "original")?;
    edit(&store, &j, "demo.txt", "edited")?;
    edit(&store, &j, "test.txt", "test")?;
    store.commit(&j, "cli", "x", "reply")?;
    let v = preview(&mut store, &j)?;
    let mut retry = json!({"text":"original","harness":"codex","edit":{"turn":j.id,"kind":"dialog","restore":{"token":v["token"],"keys":["demo.txt:0"]}}});
    let prefs = json!({"access":"ask"});
    assert!(timeline::edit(&mut store, &retry, 1, &prefs).is_err());
    retry["edit"]["restore"]["keys"] = json!(["demo.txt:0", "test.txt:0"]);
    let invalid = json!({"access":"ask","model":"-invalid"});
    assert!(timeline::edit(&mut store, &retry, 1, &invalid).is_err());
    assert_eq!(fs::read_to_string(&file)?, "edited");
    assert_eq!(fs::read_to_string(root.join("test.txt"))?, "test");
    fs::write(&file, "manual")?;
    assert!(timeline::edit(&mut store, &retry, 1, &prefs).is_err());
    assert_eq!(fs::read_to_string(&file)?, "manual");
    assert_eq!(
        store
            .db
            .query_row("SELECT count(*) FROM sessions", [], |r| r.get::<_, i64>(0))?,
        1
    );
    assert_eq!(
        store
            .db
            .query_row("SELECT count(*) FROM undone", [], |r| r.get::<_, i64>(0))?,
        0
    );
    assert!(store.claim()?.is_none());
    fs::write(&file, "edited")?;
    let result = timeline::edit(&mut store, &retry, 1, &prefs)?;
    assert_eq!(fs::read_to_string(&file)?, "original");
    assert!(!root.join("test.txt").exists());
    let new = store.claim()?.unwrap();
    assert_eq!(json!(new.id), result["turn"]);
    assert_eq!(new.harness, "codex");
    assert_eq!(new.prompt, j.prompt);
    assert!(store.claim()?.is_none());
    Ok(())
}

#[test]
fn retry_checks_inherited_images_before_undo() -> Result<()> {
    let (_dir, mut store, j) = start()?;
    store.commit(&j, "cli", "x", "reply")?;
    let image = crate::media::store(&store.db, "test.png", b"\x89PNG\r\n\x1a\nfixture".to_vec())?;
    store.dispatch(
        1,
        "claude",
        "previous picture",
        "pic",
        false,
        false,
        &json!({"images":[image["image"]]}),
    )?;
    let photo = store.claim()?.unwrap();
    store.commit(&photo, "cli", "x", "seen")?;
    store.dispatch(
        1,
        "claude",
        "change",
        "write",
        false,
        false,
        &json!({"access":"ask"}),
    )?;
    let changed = store.claim()?.unwrap();
    edit(&store, &changed, "demo", "edited")?;
    store.commit(&changed, "cli", "x", "done")?;
    let v = preview(&mut store, &changed)?;
    let retry = json!({"text":"change","harness":"pi","edit":{"turn":changed.id,"kind":"dialog","restore":{"token":v["token"],"keys":["demo:0"]}}});
    let err = timeline::edit(&mut store, &retry, 1, &json!({"access":"read"})).unwrap_err();
    assert!(err.to_string().contains("图片"), "{err}");
    assert_eq!(
        fs::read_to_string(std::path::Path::new(&j.cwd).join("demo"))?,
        "edited"
    );
    assert!(store.claim()?.is_none());
    Ok(())
}

#[test]
#[cfg(unix)]
fn undo_move_never_deletes_one_side_and_keeps_executable_mode() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, mut store, j) = start()?;
    let root = std::path::Path::new(&j.cwd);
    fs::write(root.join("start"), "source")?;
    fs::set_permissions(root.join("start"), fs::Permissions::from_mode(0o755))?;
    for (from, to) in [("start", "middle"), ("middle", "final")] {
        let p = timeline::before(&store.db, 1, Some(j.id))?;
        fs::rename(root.join(from), root.join(to))?;
        timeline::journal(&store.db, p, root, from, Some("source"), None)?;
        timeline::journal(&store.db, p, root, to, None, Some("source"))?;
    }
    store.commit(&j, "cli", "native", "ok")?;
    let v = preview(&mut store, &j)?;
    assert_eq!(v["files"][0]["linked"].as_array().unwrap().len(), 2);
    let file = json!({"session":1,"turn":j.id,"path":"final","written":v["files"][0]["written"],"action":"file"});
    let mut mark = file.clone();
    mark["action"] = json!("mark");
    mark["key"] = json!("final:0");
    for value in [true, false] {
        mark["token"] = changes::action(&mut store, &file)?["token"].clone();
        mark["value"] = json!(value);
        changes::action(&mut store, &mark)?;
        assert!(
            preview(&mut store, &j)?["files"]
                .as_array()
                .unwrap()
                .iter()
                .all(|f| f["parts"][0]["kept"] == value)
        );
    }
    assert!(undo(&mut store, &j, &v, json!(["final:0"])).is_err());
    assert_eq!(fs::read_to_string(root.join("final"))?, "source");
    fs::write(root.join("start"), "manual")?;
    let overlap = preview(&mut store, &j)?;
    assert!(
        overlap["files"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| f["parts"][0]["conflict"] == true)
    );
    fs::remove_file(root.join("start"))?;
    undo(&mut store, &j, &v, json!(["final:0", "start:0"]))?;
    assert!(!root.join("final").exists());
    assert_eq!(fs::read_to_string(root.join("start"))?, "source");
    assert_eq!(
        fs::metadata(root.join("start"))?.permissions().mode() & 0o777,
        0o755
    );
    Ok(())
}

#[test]
fn diff_read_marks_and_restore_have_separate_effects() -> Result<()> {
    let (_tmp, mut db, j) = start()?;
    let path = std::path::Path::new(&j.cwd).join("two.txt");
    fs::write(&path, "old\nunchanged\nsecond\n")?;
    edit(&db, &j, "two.txt", "first edit\nunchanged\nsecond edit\n")?;
    db.commit(&j, "source", "native", "ok")?;
    let diff = |db: &mut Store, op: &str, more: Value| {
        let mut v =
            json!({"session":1,"turn":1,"action":op,"scope":"unread","path":"two.txt","written":1});
        for (key, x) in more.as_object().unwrap() {
            v[key] = x.clone();
        }
        changes::action(db, &v)
    };
    let doc = diff(&mut db, "file", json!({}))?;
    assert_eq!(doc["parts"].as_array().unwrap().len(), 2);
    assert_eq!(diff(&mut db, "index", json!({}))?["entries"][0]["seen"], 0);
    diff(&mut db, "seen", json!({"value":true}))?;
    assert_eq!(diff(&mut db, "index", json!({}))?["entries"], json!([]));
    let mark = json!({"token":doc["token"],"key":"two.txt:0","value":true});
    diff(&mut db, "mark", mark.clone())?;
    assert!(diff(&mut db, "mark", mark).is_err());
    diff(&mut db, "note", json!({"body":"why","line":3}))?;
    let home = db.home.clone();
    drop(db);
    let mut db = Store::open(&home)?;
    let doc = diff(&mut db, "file", json!({}))?;
    assert_eq!(doc["note"]["line"], 3);
    assert_eq!(doc["parts"][0]["kept"], true);
    assert_eq!(
        fs::read_to_string(&path)?,
        "first edit\nunchanged\nsecond edit\n"
    );
    let undo = json!({"token":doc["token"],"only":"two.txt","keys":["two.txt:1"]});
    fs::write(&path, "first edit\nunchanged\nhuman\n")?;
    assert!(diff(&mut db, "restore", undo).is_err());
    assert_eq!(fs::read_to_string(&path)?, "first edit\nunchanged\nhuman\n");
    assert_eq!(
        diff(&mut db, "file", json!({}))?["parts"][1]["conflict"],
        true
    );
    fs::write(&path, "first edit\nmanual\nsecond edit\n")?;
    let doc = diff(&mut db, "file", json!({}))?;
    diff(
        &mut db,
        "restore",
        json!({"token":doc["token"],"only":"two.txt","keys":["two.txt:1"]}),
    )?;
    assert_eq!(fs::read_to_string(&path)?, "first edit\nmanual\nsecond\n");
    let doc = diff(&mut db, "file", json!({}))?;
    assert_eq!(doc["parts"][0]["kept"], true);
    assert_eq!(doc["undone"], false);
    diff(
        &mut db,
        "restore",
        json!({"token":doc["token"],"only":"two.txt","keys":["two.txt:0"]}),
    )?;
    assert_eq!(fs::read_to_string(&path)?, "old\nmanual\nsecond\n");
    let restored = diff(&mut db, "file", json!({}))?;
    assert_eq!(restored["undone"], true);
    assert_eq!(restored["parts"], json!([]));
    assert!(restored["manual"].as_str().unwrap().contains("manual"));
    assert_eq!(preview(&mut db, &j)?["files"], json!([]));
    Ok(())
}
