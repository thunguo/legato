use crate::{
    context,
    db::{Job, Store},
    guidance, media, timeline,
};
use serde_json::{Value, json};
use tempfile::TempDir;

fn setup() -> (TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let db = Store::open(dir.path()).unwrap();
    db.create("合成", None).unwrap();
    (dir, db)
}
fn begin(db: &mut Store, sid: i64, prompt: &str) -> Job {
    db.enqueue(
        sid,
        "codex",
        prompt,
        &uuid::Uuid::new_v4().to_string(),
        false,
        false,
    )
    .unwrap();
    db.claim().unwrap().unwrap()
}
fn finish(db: &mut Store, j: &Job, reply: &str) {
    db.commit(j, "unit", "local", reply).unwrap();
}
#[test]
fn guidance_only_commits_a_matching_receipt() {
    let (_d, mut db) = setup();
    let j = begin(&mut db, 1, "写代码");
    assert!(db.steer(1, j.id, "过早").is_err());
    db.event(j.id, "steer_ready", &json!(true)).unwrap();
    assert!(db.steer(2, j.id, "其他会话").is_err());
    db.steer(1, j.id, "补充约束").unwrap();
    assert!(db.steer(1, j.id, "重复").is_err());
    let message = guidance::take(&db.db, j.id, "abc", "active")
        .unwrap()
        .unwrap();
    assert_eq!(message["params"]["expectedTurnId"], "active");
    assert_eq!(message["params"]["input"][0]["text"], "补充约束");
    assert!(
        guidance::take(&db.db, j.id, "abc", "active")
            .unwrap()
            .is_none()
    );
    guidance::acknowledge(
        &db.db,
        j.id,
        "active",
        &json!({"id":message["id"],"result":{"turnId":"active"}}),
    )
    .unwrap();
    db.steer(1, j.id, "过期").unwrap();
    finish(&mut db, &j, "完成");
    let data = db.show(1).unwrap();
    assert_eq!(data["guidance"][0]["state"], "accepted");
    assert_eq!(data["guidance"][1]["state"], "expired");
    assert_eq!(data["messages"][1]["body"], "补充约束");
    assert!(!data["messages"].to_string().contains("过期"));
    assert!(db.steer(1, j.id, "晚到").is_err());
    assert_eq!(
        context::history(&db.db, 1, 0).unwrap()[1]["role"],
        "guidance"
    );
}
#[test]
fn lost_or_refused_guidance_never_replays() {
    let (_d, mut db) = setup();
    let j = begin(&mut db, 1, "检查");
    db.event(j.id, "steer_ready", &json!(true)).unwrap();
    for (msg, expected) in [
        (json!({"error":{"code":-1}}), "rejected"),
        (json!({"result":{"turnId":"wrong"}}), "unknown"),
        (Value::Null, "unknown"),
    ] {
        db.steer(1, j.id, "不应重发").unwrap();
        let rpc = guidance::take(&db.db, j.id, "abc", "ok").unwrap().unwrap();
        if msg.is_null() {
            db.recover().unwrap();
        } else {
            let mut reply = msg;
            reply["id"] = rpc["id"].clone();
            guidance::acknowledge(&db.db, j.id, "ok", &reply).unwrap();
        }
        assert_eq!(
            db.show(1).unwrap()["guidance"]
                .as_array()
                .unwrap()
                .last()
                .unwrap()["state"],
            expected
        );
    }
    assert!(db.claim().unwrap().is_none());
    assert!(guidance::take(&db.db, j.id, "abc", "ok").unwrap().is_none());
}
#[test]
fn revise_revise_again_and_roll_back_invalid_dispatch() {
    let (_d, mut db) = setup();
    for q in ["开始", "旧提问", "后续"] {
        let j = begin(&mut db, 1, q);
        finish(&mut db, &j, "确认");
    }
    let edit = |id| json!({"edit":{"turn":id,"kind":"dialog"},"harness":"codex","text":"修订"});
    assert!(timeline::edit(&mut db, &edit(2), 1, &json!({"effort":"bad"})).is_err());
    assert_eq!(db.list().unwrap().as_array().unwrap().len(), 1);
    let v = timeline::edit(&mut db, &edit(2), 1, &json!({})).unwrap();
    let j = db.claim().unwrap().unwrap();
    assert_eq!(v["turn"], j.id);
    let prompt = db.plan(&j, "unit").unwrap().quoted_prompt("修订");
    assert!(prompt.contains("开始") && !prompt.contains("旧提问") && !prompt.contains("后续"));
    finish(&mut db, &j, "新回答");
    timeline::edit(&mut db, &edit(j.id), j.sid, &json!({})).unwrap();
    let view = db.show(1).unwrap();
    assert_eq!(view["versions"].as_array().unwrap().len(), 3);
    assert_eq!(view["messages"].as_array().unwrap().len(), 6);
    assert_eq!(db.show(j.sid).unwrap()["versions"], view["versions"]);
    let search = db
        .desk(&json!({"action":"search","query":"旧提问"}))
        .unwrap();
    assert_eq!(search[0]["turn"], 2);
    assert_eq!(search[0]["matches"], json!([2]));
}
#[test]
fn historical_edit_uses_exact_snapshot_and_never_overwrites_original() {
    let (_d, mut db) = setup();
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("a.txt");
    std::fs::write(&file, "初版").unwrap();
    db.create("项目", Some(root.path())).unwrap();
    let point = db
        .desk(&json!({"action":"checkpoint","session":2,"name":"开始"}))
        .unwrap();
    let j = begin(&mut db, 2, "第一版");
    finish(&mut db, &j, "ok");
    std::fs::write(&file, "人工修改").unwrap();
    let edit = json!({"edit":{"turn":j.id,"kind":"history","point":point["point"]},"harness":"codex","text":"第二版"});
    let v = timeline::edit(&mut db, &edit, 2, &json!({})).unwrap();
    assert_eq!(
        std::fs::read_to_string(
            std::path::Path::new(v["projects"][0].as_str().unwrap()).join("a.txt")
        )
        .unwrap(),
        "初版"
    );
    assert_eq!(std::fs::read_to_string(file).unwrap(), "人工修改");
}
#[test]
fn indirect_decision_pin_exclude_and_preview_agree() {
    let (_d, mut db) = setup();
    for (q, r) in [
        ("发布", "通道 MUSE-39\n必须用 FIX-813"),
        ("就按刚才的通道走", "隐含细节 PIN-887"),
        ("开始记录", "无关的大块数据"),
    ] {
        let j = begin(&mut db, 1, q);
        finish(&mut db, &j, &format!("{r}\n{}", "x".repeat(25000)));
    }
    for i in 0..12 {
        let j = begin(&mut db, 1, &format!("输入 {i}"));
        finish(&mut db, &j, &"r".repeat(23000));
    }
    db.db.execute("INSERT INTO kept VALUES(2)", []).unwrap();
    let args = json!({"session":1,"targets":[{"harness":"claude"}]});
    let meter = context::meter(&db, &args).unwrap();
    assert_eq!(meter[0]["compressed"], true);
    assert!(!meter[0]["earlier"].as_array().unwrap().contains(&json!(2)));
    db.enqueue(1, "claude", "复查", "review", false, false)
        .unwrap();
    let j = db.claim().unwrap().unwrap();
    let quote = db.plan(&j, "unit").unwrap().quoted_prompt("复查");
    for s in ["MUSE-39", "FIX-813", "PIN-887", "输入 11"] {
        assert!(quote.contains(s), "{s}");
    }
    assert!(!quote.contains("无关的大块数据"));
    assert_eq!(db.receipt(j.id).unwrap()["compressed"], 1);
    finish(&mut db, &j, "ok");
    db.dispatch(
        1,
        "claude",
        "排除",
        "next",
        false,
        false,
        &json!({"exclude":["t:2"]}),
    )
    .unwrap();
    let j = db.claim().unwrap().unwrap();
    assert!(
        !db.plan(&j, "unit")
            .unwrap()
            .quoted_prompt("排除")
            .contains("PIN-887")
    );
}
#[test]
fn images_are_scoped_referenced_and_encoded_per_adapter() {
    let (_d, mut db) = setup();
    let photo=media::load(&db.db,&json!({"name":"shot.png","base64":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQI12P4z8DwHwAFgAI/il5eFgAAAABJRU5ErkJggg=="})).unwrap();
    let ids = json!([photo["image"]]);
    assert!(media::validate(&db.db, "pi", &ids).is_err());
    assert!(media::validate(&setup().1.db, "codex", &ids).is_err());
    assert!(
        media::inputs(&db.db, "codex", &ids).unwrap()[0]["url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,")
    );
    assert_eq!(
        media::inputs(&db.db, "claude", &ids).unwrap()[0]["source"]["media_type"],
        "image/png"
    );
    db.dispatch(
        1,
        "codex",
        "看截图",
        "shot",
        false,
        false,
        &json!({"images":ids}),
    )
    .unwrap();
    let j = db.claim().unwrap().unwrap();
    finish(&mut db, &j, "收到");
    assert_eq!(
        media::all(&context::history(&db.db, 1, 0).unwrap(), &Value::Null),
        ids
    );
    assert!(!db.show(1).unwrap().to_string().contains("iVBOR"));
}

#[test]
fn migrate_v10_once_and_reopen_with_legacy_draft() {
    let (dir, db) = setup();
    db.db.execute_batch("DROP TABLE command_grants;DROP INDEX points_by_turn;DROP INDEX writes_by_point;DROP TABLE checks;DROP TABLE undone;DROP TABLE revisions;DROP TABLE guidance;DROP TABLE media;DROP TABLE kept;
       INSERT INTO desk VALUES('saveUI','{\"texts\":{\"1\":\"legacy draft\"}}'); PRAGMA user_version=10;").unwrap();
    drop(db);
    let count = || {
        std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|f| f.file_name().to_string_lossy().starts_with("before-v012-"))
            .count()
    };
    let mut reopened = Store::open(dir.path()).unwrap();
    assert_eq!(count(), 1);
    assert_eq!(
        reopened.desk(&json!({"action":"loadUI"})).unwrap()["texts"]["1"],
        "legacy draft"
    );
    drop(reopened);
    Store::open(dir.path()).unwrap();
    assert_eq!(count(), 1);
}

#[test]
fn pictures_transfer_only_to_the_intended_destination() {
    let (_d, mut db) = setup();
    let image = media::store(&db.db, "fixture.png", b"\x89PNG\r\n\x1a\nfixture".to_vec()).unwrap();
    assert_eq!(
        media::load(&db.db, &json!({"metadata":image["image"]})).unwrap(),
        image
    );
    let options = json!({"images":[image["image"]]});
    db.dispatch(1, "codex", "图片", "picture", false, false, &options)
        .unwrap();
    let first = db.claim().unwrap().unwrap();
    db.plan(&first, "unit").unwrap();
    finish(&mut db, &first, "synthetic");
    let j = begin(&mut db, 1, "resume");
    assert!(db.plan(&j, "unit").unwrap().history.is_empty());
    let mut other = j.clone();
    other.harness = "claude".into();
    let transferred = db.plan(&other, "unit").unwrap();
    assert_eq!(
        media::all(&transferred.history, &Value::Null),
        options["images"]
    );
    other.harness = "unknown".into();
    assert!(db.plan(&other, "unit").is_err());
    other.options = json!({"exclude":[format!("t:{}",first.id)]});
    assert!(db.plan(&other, "unit").unwrap().history.is_empty());
}

#[test]
fn parallel_snapshot_includes_images_and_only_acknowledged_guidance() {
    let (_d, mut db) = setup();
    let file = media::store(&db.db, "test.png", b"\x89PNG\r\n\x1a\nfixture".to_vec()).unwrap();
    let images = json!([file["image"]]);
    db.dispatch(
        1,
        "codex",
        "active",
        "once",
        false,
        false,
        &json!({"images":images}),
    )
    .unwrap();
    let j = db.claim().unwrap().unwrap();
    db.event(j.id, "steer_ready", &json!(true)).unwrap();
    db.steer(1, j.id, "accepted instruction").unwrap();
    let m = guidance::take(&db.db, j.id, "abc", "t").unwrap().unwrap();
    guidance::acknowledge(
        &db.db,
        j.id,
        "t",
        &json!({"id":m["id"],"result":{"turnId":"t"}}),
    )
    .unwrap();
    db.steer(1, j.id, "still pending").unwrap();
    db.event(j.id, "delta", &json!("progress text")).unwrap();
    let seed = crate::rounds::context(&db.db, 1, true, &json!([])).unwrap();
    let in_progress = seed.as_array().unwrap().last().unwrap();
    assert_eq!(in_progress["images"], images);
    let body = in_progress["body"].as_str().unwrap();
    assert!(
        body.contains("accepted instruction")
            && body.contains("progress text")
            && !body.contains("still pending")
    );
    let skipped = crate::rounds::context(&db.db, 1, true, &json!(["t:1"])).unwrap();
    assert!(!skipped.to_string().contains("progress text"));
}

#[test]
fn meter_tracks_the_bound_turn_even_after_switching_model() {
    let (_tmp, mut db) = setup();
    let meter = |db: &Store| {
        context::meter(
            db,
            &json!({"session":1,"targets":[{"harness":"codex","model":"another"}]}),
        )
        .unwrap()[0]
            .clone()
    };
    let j = begin(&mut db, 1, "longer history");
    db.plan(&j, "unit").unwrap();
    db.event(j.id, "usage", &json!({"used":12345,"window":99999}))
        .unwrap();
    finish(&mut db, &j, "confirmed");
    assert_eq!(meter(&db)["used"], 12345);
    let next = begin(&mut db, 1, "next");
    db.plan(&next, "unit").unwrap();
    finish(&mut db, &next, "no usage returned");
    let m = meter(&db);
    assert!(m["used"].is_null());
    assert!(m["counts"][0].as_u64().unwrap() > 0);
    let m = context::meter(
        &db,
        &json!({"session":1,"targets":[{"harness":"codex"}],"exclude":["t:1"]}),
    )
    .unwrap();
    assert_eq!(m[0]["resume"], false);
    assert_eq!(m[0]["records"], 2);
}

#[test]
fn revisions_remap_excluded_messages_and_memories_without_changing_the_source() {
    let (_tmp, mut db) = setup();
    let root = tempfile::tempdir().unwrap();
    db.create("project", Some(root.path())).unwrap();
    let note = |db: &mut Store, scope: &str, body: &str| {
        db.memory(&json!({"action":"add","session":2,"scope":scope,"body":body}))
            .unwrap()["id"]
            .clone()
    };
    let personal = note(&mut db, "session", "EXCLUDE-SESSION");
    let project = note(&mut db, "project", "EXCLUDE-PROJECT");
    let first = begin(&mut db, 2, "EXCLUDE-TURN");
    finish(&mut db, &first, "first");
    let current = begin(&mut db, 2, "retained");
    finish(&mut db, &current, "ok");
    db.dispatch(
        2,
        "codex",
        "old",
        "old",
        false,
        true,
        &json!({"exclude":[format!("t:{}",first.id),format!("m:{personal}")],"access":"read"}),
    )
    .unwrap();
    let old = db.claim().unwrap().unwrap();
    finish(&mut db, &old, "done");
    for kind in ["dialog", "work"] {
        let v =
            json!({"edit":{"turn":old.id,"kind":kind},"harness":"codex","text":"new","plan":true});
        timeline::edit(
            &mut db,
            &v,
            2,
            &json!({"exclude":[format!("m:{project}")],"access":"read"}),
        )
        .unwrap();
        let j = db.claim().unwrap().unwrap();
        assert!(j.plan_mode);
        let prompt = db.plan(&j, "unit").unwrap().quoted_prompt("new");
        assert!(prompt.contains("retained") && !prompt.contains("EXCLUDE-"));
        finish(&mut db, &j, "ok");
    }
    assert_eq!(db.show(2).unwrap()["messages"][0]["body"], "EXCLUDE-TURN");
}
