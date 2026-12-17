use crate::{
    db::{Job, Store},
    review, workspace,
};
use anyhow::Result;
use serde_json::{Value, json};
use std::{fs, path::Path};
use tempfile::tempdir;
fn start() -> Result<(tempfile::TempDir, Store, String)> {
    let tmp = tempdir()?;
    let path = tmp.path().join("A");
    fs::create_dir(&path)?;
    let root = path.canonicalize()?.to_str().unwrap().to_owned();
    fs::write(path.join("compat.ts"), "first\nv1\n")?;
    let store = Store::open(&tmp.path().join("home"))?;
    store.create("源", Some(&path))?;
    store.create("目标", None)?;
    Ok((tmp, store, root))
}
fn rule(db: &mut Store, root: &str, n: i64, command: &str) -> Result<Value> {
    db.review(&json!({"action":"save","root":root,"policy":{"enabled":true,"rev":0,"developer":"claude","reviewer":"codex","limit":n,"command":command,"approveCheck":true}}))
}
fn edit(db: &mut Store, job: &Job, new: &str) -> Result<()> {
    let dir = Path::new(&job.cwd);
    let old = workspace::read(dir, "compat.ts")?;
    let point = crate::timeline::before(&db.db, job.sid, Some(job.id))?;
    let patch = workspace::manual(dir, "compat.ts", &old, new)?;
    crate::timeline::journal(&db.db, point, dir, "compat.ts", Some(&old), Some(new))?;
    db.event(job.id, "diff", &json!({"path":"compat.ts","body":patch}))?;
    db.commit(job, "fixture", "id", "已修改")
}
fn change(db: &mut Store) -> Result<()> {
    db.enqueue(1, "claude", "修复", "init", false, false)?;
    let j = db.claim()?.unwrap();
    edit(db, &j, "first\nv2\n")
}
fn next(db: &mut Store) -> Result<Job> {
    db.advance()?;
    db.advance()?;
    let j = db.claim()?.unwrap();
    review::guard(&db.db, j.id)?;
    Ok(j)
}
const FAIL: &str = r#"{"pass":false,"summary":"旧客户端不兼容","issues":[{"path":"compat.ts","line":2,"message":"需要保留兼容分支"}]}"#;
const PASS: &str = r#"{"pass":true,"summary":"保留了旧字段","issues":[]}"#;
#[test]
fn frozen_and_live_at_claim_and_during_execution() -> Result<()> {
    let (_tmp, mut db, root) = start()?;
    db.enqueue(1, "claude", "v3", "a", false, false)?;
    let j = db.claim()?.unwrap();
    db.commit(&j, "fixture", "c", "R3")?;
    let mut pin = db.cite(&json!({"action":"pin","source":{"kind":"session","session":1}}))?;
    let mut dynamic = pin.clone();
    dynamic["live"] = json!(true);
    db.enqueue(1, "claude", "v4", "b", false, false)?;
    db.dispatch(
        2,
        "codex",
        "看这两份",
        "c",
        true,
        false,
        &json!({"refs":[pin,dynamic]}),
    )?;
    let j = db.claim()?.unwrap();
    db.commit(&j, "fixture", "c", "R4")?;
    pin["action"] = json!("preview");
    assert!(db.cite(&pin)?["patch"].as_str().unwrap().contains("R4"));
    let j = db.claim()?.unwrap();
    assert_eq!(j.prompt.matches("R3").count(), 2);
    assert_eq!(j.prompt.matches("R4").count(), 1);
    db.plan(&j, "fixture")?;
    db.enqueue(1, "claude", "v5", "d", false, false)?;
    let other = db.claim()?.unwrap();
    db.commit(&other, "fixture", "c", "R5")?;
    db.commit(&j, "fixture", "id", "完成")?;
    assert_eq!(db.receipt(j.id)?["prompt"], j.prompt);
    assert!(!j.prompt.contains("R5"));
    let file=db.cite(&json!({"action":"pin","source":{"kind":"file","session":1,"root":root,"path":"compat.ts"}}))?;
    db.dispatch(
        2,
        "codex",
        "原文",
        "e",
        false,
        false,
        &json!({"refs":[file]}),
    )?;
    db.db.execute("INSERT INTO archived VALUES(1)", [])?;
    assert!(db.claim()?.is_none());
    assert_eq!(db.show(2)?["turns"][1]["state"], "failed");
    Ok(())
}
#[test]
fn project_isolation_fix_recheck_and_parent_evidence() -> Result<()> {
    let (_tmp, mut db, root) = start()?;
    rule(&mut db, &root, 3, "python3 -m unittest")?;
    change(&mut db)?;
    let cmd = next(&mut db)?;
    assert!(review::granted(
        &db.db,
        cmd.id,
        "command",
        "python3 -m unittest"
    )?);
    assert!(!review::granted(&db.db, cmd.id, "command", "npm test")?);
    db.event(cmd.id, "check", &json!({"ok":false,"body":"失败"}))?;
    db.commit(&cmd, "local", "check", "失败")?;
    let reviewer = next(&mut db)?;
    assert_eq!(reviewer.options["access"], "read");
    assert!(reviewer.prompt.contains("失败"));
    db.commit(&reviewer, "fixture", "id", FAIL)?;
    let repair = next(&mut db)?;
    assert_eq!(repair.harness, "claude");
    assert_eq!(repair.options["access"], "ask");
    assert!(!review::granted(&db.db, repair.id, "write", "compat.ts")?);
    edit(&mut db, &repair, "first\nv3\n")?;
    let check = next(&mut db)?;
    db.event(check.id, "check", &json!({"ok":true,"body":"通过"}))?;
    db.commit(&check, "local", "check", "通过")?;
    let again = next(&mut db)?;
    assert!(again.prompt.contains("v3"));
    db.commit(&again, "fixture", "id", PASS)?;
    db.advance()?;
    assert_eq!(db.list()?.as_array().unwrap().len(), 2);
    let records = review::snapshot(&db.db, 1)?;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["state"], "passed");
    assert_eq!(records[0]["log"].as_array().unwrap().len(), 5);
    assert!(review::snapshot(&db.db, 2)?.is_empty());
    assert!(db.show(1)?["messages"].to_string().contains("保留了旧字段"));
    assert!(db.inbox()?.as_array().unwrap().is_empty());
    assert_eq!(
        db.db.query_row(
            "SELECT count(*) FROM notifications WHERE tag LIKE 'review-%'",
            [],
            |q| q.get::<_, i64>(0)
        )?,
        1
    );
    Ok(())
}
#[test]
fn bounded_retries_user_decision_and_stop() -> Result<()> {
    let (_tmp, mut db, root) = start()?;
    rule(&mut db, &root, 3, "")?;
    change(&mut db)?;
    for i in 1..=3 {
        let j = next(&mut db)?;
        db.commit(&j, "a", "id", FAIL)?;
        let fix = next(&mut db)?;
        edit(&mut db, &fix, &format!("new\n{i}\n"))?;
    }
    let j = next(&mut db)?;
    db.commit(&j, "a", "id", FAIL)?;
    for _ in 0..5 {
        db.advance()?;
    }
    assert!(db.claim()?.is_none());
    let r = &review::snapshot(&db.db, 0)?[0];
    assert_eq!(r["state"], "decision");
    assert_eq!(r["round"], 3);
    assert_eq!(r["issues"][0]["line"], 2);
    let decision =
        json!({"action":"continue","id":r["id"],"revision":r["revision"],"note":"保留字段"});
    db.review(&decision)?;
    assert!(db.review(&decision).is_err());
    let j = next(&mut db)?;
    assert!(j.prompt.contains("保留字段"));
    db.commit(&j, "a", "id", "invalid")?;
    db.advance()?;
    let r = &review::snapshot(&db.db, 0)?[0];
    assert_eq!(r["state"], "decision");
    db.review(&json!({"action":"stop","id":1,"revision":r["revision"]}))?;
    assert!(review::snapshot(&db.db, 0)?.is_empty());
    Ok(())
}
#[test]
fn saving_future_defaults_preserves_the_active_review_and_manual_stop() -> Result<()> {
    let (_tmp, mut db, root) = start()?;
    let mut policy = rule(&mut db, &root, 1, "")?;
    change(&mut db)?;
    let j = next(&mut db)?;
    fs::write(
        Path::new(&root).join("compat.ts"),
        "new human edit\nmanual\n",
    )?;
    db.commit(&j, "a", "id", PASS)?;
    db.advance()?;
    let r = &review::snapshot(&db.db, 1)?[0];
    assert_eq!(r["state"], "decision");
    assert!(r["reason"].as_str().unwrap().contains("变化"));
    db.review(&json!({"action":"continue","id":1,"revision":r["revision"]}))?;
    db.advance()?;
    policy["enabled"] = json!(false);
    db.review(&json!({"action":"save","root":root,"policy":policy}))?;
    let pending = db
        .claim()?
        .expect("saving defaults must not cancel the previous review");
    let active = &review::snapshot(&db.db, 1)?[0];
    assert_eq!(active["policy"]["enabled"], true);
    assert_eq!(active["state"], "active");
    assert!(!review::granted(
        &db.db,
        pending.id,
        "command",
        "python3 -m unittest"
    )?);
    db.review(&json!({"action":"stop","id":1,"revision":active["revision"]}))?;
    assert!(db.commit(&pending, "a", "id", "过期结果").is_err());
    db.advance()?;
    assert_eq!(review::snapshot(&db.db, 1)?[0]["state"], "stopped");
    db.enqueue(1, "claude", "新修改", "new", false, false)?;
    let other = db.claim()?.unwrap();
    edit(&mut db, &other, "again\n")?;
    assert_eq!(review::snapshot(&db.db, 1)?.len(), 1);
    Ok(())
}

#[test]
#[cfg(target_os = "macos")]
fn restricted_check_on_disk_and_no_project_writes() -> Result<()> {
    let (_tmp, mut db, root) = start()?;
    rule(&mut db, &root, 1, "python3 -m unittest")?;
    let path = Path::new(&root);
    fs::write(
        path.join("test_sandbox.py"),
        r#"import unittest
from pathlib import Path
class Verify(unittest.TestCase):
    def test_scoped(self):
        self.assertIn('v2',Path('compat.ts').read_text())
        with self.assertRaises(PermissionError):
            Path('ungranted.txt').write_text('unexpected')
"#,
    )?;
    change(&mut db)?;
    crate::service::once(&mut db)?;
    let docs = review::snapshot(&db.db, 1)?;
    assert_eq!(docs[0]["ok"], true, "{}", docs[0]);
    assert!(docs[0]["test"].as_str().unwrap().contains("Ran 1 test"));
    assert!(!path.join("ungranted.txt").exists());
    assert!(db.inbox()?.as_array().unwrap().is_empty());
    Ok(())
}
#[test]
fn approved_paths_only_and_no_write_following_a_rejection() -> Result<()> {
    for access in ["ask", "auto"] {
        let (_tmp, mut db, root) = start()?;
        let mut p = rule(&mut db, &root, 1, "")?;
        p["autoFix"] = json!(true);
        db.review(&json!({"action":"save","root":root,"policy":p}))?;
        db.dispatch(
            1,
            "claude",
            "保留用户字段",
            "start",
            false,
            false,
            &json!({"access":access}),
        )?;
        let j = db.claim()?.unwrap();
        edit(&mut db, &j, "first\nv4\n")?;
        let j = next(&mut db)?;
        db.commit(&j, "a", "id", FAIL)?;
        let j = next(&mut db)?;
        assert_eq!(
            crate::automation::grants::granted(&db.db, j.id, "write", "compat.ts")?,
            access == "auto"
        );
        assert!(!crate::automation::grants::granted(
            &db.db, j.id, "write", "test.ts"
        )?);
        let request = db.ask(
            j.id,
            "approve",
            &[json!({"kind":"write","id":"decision","question":"write?"})],
        )?;
        assert_eq!(db.inbox()?[0]["session"], 1);
        db.answer(request, "拒绝")?;
        db.forwarded(j.id, request)?;
        db.commit(&j, "a", "id", "已取消")?;
        db.advance()?;
        db.advance()?;
        assert_eq!(review::snapshot(&db.db, 0)?[0]["state"], "decision");
        assert!(db.claim()?.is_none());
        assert_eq!(
            workspace::read(Path::new(&root), "compat.ts")?,
            "first\nv4\n"
        );
    }
    Ok(())
}
#[test]
fn file_citations_live_refresh_and_scope_loss() -> Result<()> {
    let (tmp, mut db, root) = start()?;
    let other = tmp.path().join("B");
    fs::create_dir(&other)?;
    fs::write(other.join("compat.ts"), "second")?;
    db.desk(&json!({"action":"link","session":1,"path":other.canonicalize()?}))?;
    let mut pin=db.cite(&json!({"action":"pin","source":{"kind":"file","session":1,"root":other.canonicalize()?,"path":"compat.ts"}}))?;
    pin["action"] = json!("preview");
    fs::write(other.join("compat.ts"), "updated")?;
    assert_eq!(db.cite(&pin)?["text"], "second");
    pin["live"] = json!(true);
    assert_eq!(db.cite(&pin)?["text"], "updated");
    db.desk(&json!({"action":"unlink","session":1,"path":other.canonicalize()?}))?;
    assert!(db.cite(&pin).is_err());
    assert_eq!(
        workspace::read(Path::new(&root), "compat.ts")?,
        "first\nv1\n"
    );
    Ok(())
}

#[test]
fn queued_pair_resolves_only_once_after_the_origin_changes() -> Result<()> {
    let (_tmp, mut db, root) = start()?;
    let mut file=db.cite(&json!({"action":"pin","source":{"kind":"file","session":1,"root":root,"path":"compat.ts"}}))?;
    file["live"] = json!(true);
    db.enqueue(2, "codex", "之前的消息", "before", false, false)?;
    db.launch_round(2,&json!({"team":[{"harness":"codex","access":"read"},{"harness":"claude","access":"read"}],"mode":"compare","text":"分别检查当前版本","refs":[file],"queue":true}))?;
    db.advance()?;
    let j = db.claim()?.unwrap();
    db.commit(&j, "a", "a", "完成")?;
    fs::write(Path::new(&root).join("compat.ts"), "point-2")?;
    db.advance()?;
    let a = db.claim()?.unwrap();
    fs::write(Path::new(&root).join("compat.ts"), "point-3")?;
    let b = db.claim()?.unwrap();
    assert_eq!(a.prompt, b.prompt);
    assert!(a.prompt.contains("point-2"));
    assert!(!b.prompt.contains("point-3"));
    Ok(())
}
