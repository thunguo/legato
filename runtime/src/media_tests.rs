//! Exercise the actual desktop draft format and the same SQLite file from a
//! second connection. No provider, app credentials or user data are involved.
use crate::{db::Store, media};
use rusqlite::{Connection, params};
use serde_json::{Value, json};

fn setup() -> (tempfile::TempDir, Store) {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(tmp.path()).unwrap();
    store.create("test", None).unwrap();
    (tmp, store)
}
fn image(store: &Store) -> Value {
    media::store(
        &store.db,
        "test.png",
        b"\x89PNG\r\n\x1a\nsynthetic".to_vec(),
    )
    .unwrap()
}
fn save(db: &mut Store, value: Value) {
    db.desk(&json!({"action":"saveUI","value":value})).unwrap();
}
fn exists(db: &Connection, id: &Value) -> bool {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM media WHERE id=?)",
        [id.as_str().unwrap()],
        |r| r.get(0),
    )
    .unwrap()
}
fn legacy(db: &Store, age: i64) -> Value {
    let id = uuid::Uuid::new_v4().to_string();
    db.db
        .execute(
            "INSERT INTO media VALUES(?1,'old.png','image/png',x'0102',unixepoch()-?2)",
            params![id, age],
        )
        .unwrap();
    json!(id)
}

#[test]
fn last_draft_link_releases_bytes_across_sessions_line_draft_and_legacy_attachments() {
    let (tmp, mut ui) = setup();
    let f = image(&ui);
    let id = &f["image"];
    let reader = Store::open(tmp.path()).unwrap();
    save(
        &mut ui,
        json!({"draftBook":{"1":{"files":[f]},"[\"new\",null]":{"files":[f]}}}),
    );
    assert!(exists(&reader.db, id));
    save(
        &mut ui,
        json!({"draftBook":{"1":{"files":[]}},"attachments":{"7":[f]},"line":{"files":[f]}}),
    );
    assert!(exists(&reader.db, id));
    save(&mut ui, json!({"line":{"files":[f]}}));
    assert!(exists(&reader.db, id));
    save(&mut ui, json!({"line":null,"attachments":{"7":[f]}}));
    assert!(exists(&reader.db, id));
    save(&mut ui, json!({"draftBook":{},"attachments":{}}));
    assert!(!exists(&reader.db, id), "the last link left an orphan");
    assert!(media::load(&ui.db, &json!({"preview":id})).is_err());
    drop(ui);
    assert!(!exists(&Store::open(tmp.path()).unwrap().db, id));
}

#[test]
fn imports_are_private_until_saved_or_dispatched_and_discard_only_drops_staging() {
    let (tmp, mut a) = setup();
    let mut b = Store::open(tmp.path()).unwrap();
    let f = image(&a);
    let id = &f["image"];
    assert!(!exists(&b.db, id));
    assert!(media::load(&a.db, &json!({"preview":id})).is_ok());
    assert!(media::load(&b.db, &json!({"preview":id})).is_err());
    b.desk(&json!({"action":"loadUI"})).unwrap();
    save(&mut b, json!({}));
    assert!(
        a.dispatch(
            1,
            "codex",
            "bad",
            "bad",
            false,
            false,
            &json!({"images":[id,id],"effort":"invalid"})
        )
        .is_err()
    );
    assert!(!exists(&b.db, id));
    a.dispatch(
        1,
        "codex",
        "now",
        "direct",
        false,
        false,
        &json!({"images":[id]}),
    )
    .unwrap();
    assert!(exists(&b.db, id));
    let abandoned = image(&a);
    media::load(&a.db, &json!({"discard":[id,abandoned["image"]]})).unwrap();
    assert!(media::load(&a.db, &json!({"preview":abandoned["image"]})).is_err());
    assert!(exists(&b.db, id));
    let crashed = image(&a);
    drop(a);
    assert!(!exists(&b.db, &crashed["image"]));
    let job = b.claim().unwrap().unwrap();
    assert!(media::inputs(&b.db, "codex", &job.options["images"]).is_ok());
}

#[test]
fn removal_preserves_queued_archived_and_failed_turns_and_legacy_rounds() {
    let (_tmp, mut ui) = setup();
    let a = image(&ui);
    let b = image(&ui);
    let c = image(&ui);
    save(&mut ui, json!({"draftBook":{"1":{"files":[a,b,c]}}}));
    ui.dispatch(
        1,
        "codex",
        "inspect",
        "key",
        false,
        false,
        &json!({"images":[a["image"]]}),
    )
    .unwrap();
    ui.launch_round(1,&json!({"mode":"compare","queue":true,"text":"check","team":[{"harness":"codex"},{"harness":"claude"}],"images":[b["image"]]})).unwrap();
    let legacy_id = c["image"].as_str().unwrap();
    ui.db
        .execute(
            "UPDATE rounds SET meta=json_set(meta,'$.team[0].images',json_array(?1))",
            [legacy_id],
        )
        .unwrap();
    save(&mut ui, json!({"draftBook":{}}));
    for f in [&a, &b, &c] {
        assert!(exists(&ui.db, &f["image"]));
    }
    ui.db.execute_batch("UPDATE turns SET state='failed' WHERE id=1; INSERT INTO archived(session) VALUES(1); UPDATE media SET created=1;").unwrap();
    ui.desk(&json!({"action":"loadUI"})).unwrap();
    for f in [&a, &b, &c] {
        assert!(exists(&ui.db, &f["image"]));
    }
}

#[test]
fn startup_removes_only_expired_orphans_in_the_open_workspace() {
    let (tmp, mut ui) = setup();
    let other = Store::open(&tmp.path().join("isolated")).unwrap();
    let untouched = legacy(&other, 100000);
    let orphan = legacy(&ui, 100000);
    let fresh = legacy(&ui, 0);
    let valid = legacy(&ui, 100000);
    ui.db
        .execute(
            "INSERT INTO desk VALUES('saveUI',?)",
            [json!({"attachments":{"2":[{"image":valid}]}})],
        )
        .unwrap();
    for _ in 0..2 {
        ui.desk(&json!({"action":"loadUI"})).unwrap();
    }
    assert!(!exists(&ui.db, &orphan));
    assert!(exists(&ui.db, &fresh) && exists(&ui.db, &valid) && exists(&other.db, &untouched));
}

#[test]
fn failed_draft_save_keeps_previous_image_and_can_retry() {
    let (_tmp, mut ui) = setup();
    let a = image(&ui);
    let before = json!({"draftBook":{"1":{"files":[a]}}});
    save(&mut ui, before.clone());
    let b = image(&ui);
    let next = json!({"draftBook":{"1":{"files":[b]}}});
    ui.db.execute_batch("CREATE TEMP TRIGGER deny_delete BEFORE DELETE ON main.media BEGIN SELECT raise(ABORT,'synthetic failure'); END;").unwrap();
    assert!(ui.desk(&json!({"action":"saveUI","value":next})).is_err());
    assert_eq!(ui.desk(&json!({"action":"loadUI"})).unwrap(), before);
    assert!(exists(&ui.db, &a["image"]) && !exists(&ui.db, &b["image"]));
    ui.db.execute_batch("DROP TRIGGER deny_delete").unwrap();
    save(&mut ui, next);
    assert!(!exists(&ui.db, &a["image"]) && exists(&ui.db, &b["image"]));
}

#[test]
fn recovery_checks_receipts_workflow_snapshots_and_old_parallel_progress() {
    let (_tmp, mut ui) = setup();
    let receipt = legacy(&ui, 100000);
    let seed = legacy(&ui, 100000);
    let workflow = legacy(&ui, 100000);
    let orphan = legacy(&ui, 100000);
    ui.launch_round(
        1,
        &json!({"mode":"compare","text":"check","team":[{"harness":"codex"},{"harness":"claude"}]}),
    )
    .unwrap();
    ui.db
        .execute(
            "UPDATE rounds SET seed=?",
            [json!([{"role":"progress","images":[seed]}])],
        )
        .unwrap();
    ui.db
        .execute(
            "INSERT INTO input_receipts VALUES(1,'[]',?,'[]',0,0)",
            [json!([{"images":[receipt]}])],
        )
        .unwrap();
    ui.db
        .execute(
            "INSERT INTO workflows VALUES(1,1,?,0)",
            [json!({"runs":[{"seed":[{"images":[workflow]}]}]})],
        )
        .unwrap();
    ui.desk(&json!({"action":"loadUI"})).unwrap();
    for id in [seed, receipt, workflow] {
        assert!(exists(&ui.db, &id));
    }
    assert!(!exists(&ui.db, &orphan));
}

#[test]
fn project_picture_pin_can_be_removed_without_touching_its_source() {
    let (_tmp, mut ui) = setup();
    let project = tempfile::tempdir().unwrap();
    ui.create("images", Some(project.path())).unwrap();
    let file = project.path().join("art.png");
    let bytes = b"\x89PNG\r\n\x1a\nart";
    std::fs::write(&file, bytes).unwrap();
    let root = project.path().canonicalize().unwrap();
    let f=ui.cite(&json!({"op":"cite","action":"pin","source":{"session":2,"root":root,"kind":"file","path":"art.png"}})).unwrap();
    assert!(!exists(&ui.db, &f["image"]));
    save(&mut ui, json!({"draftBook":{"2":{"files":[f]}}}));
    assert!(exists(&ui.db, &f["image"]));
    save(&mut ui, json!({"draftBook":{}}));
    assert!(!exists(&ui.db, &f["image"]));
    assert_eq!(std::fs::read(file).unwrap(), bytes);
}

#[test]
fn stale_cleanup_failure_does_not_prevent_draft_restore() {
    let (_tmp, mut ui) = setup();
    let orphan = legacy(&ui, 100000);
    let snapshot = json!({"draftBook":{"1":{"text":"keep this note"}}});
    save(&mut ui, snapshot.clone());
    ui.db.execute_batch("CREATE TEMP TRIGGER block BEFORE DELETE ON main.media BEGIN SELECT raise(ABORT,'blocked'); END;").unwrap();
    assert_eq!(ui.desk(&json!({"action":"loadUI"})).unwrap(), snapshot);
    assert!(exists(&ui.db, &orphan));
    ui.db.execute_batch("DROP TRIGGER block").unwrap();
    assert_eq!(ui.desk(&json!({"action":"loadUI"})).unwrap(), snapshot);
    assert!(!exists(&ui.db, &orphan));
}

#[test]
fn concurrent_reader_has_a_consistent_snapshot_and_does_not_block_unlink() {
    let (tmp, mut ui) = setup();
    let mut reader = Store::open(tmp.path()).unwrap();
    let f = image(&ui);
    save(&mut ui, json!({"line":{"files":[f]}}));
    let read = reader.db.transaction().unwrap();
    assert!(exists(&read, &f["image"]));
    save(&mut ui, json!({"line":null}));
    assert!(exists(&read, &f["image"]));
    read.commit().unwrap();
    assert!(!exists(&reader.db, &f["image"]));
    assert_eq!(
        ui.db
            .query_row("PRAGMA busy_timeout", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        5000
    );
}
