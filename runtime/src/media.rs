//! Workspace-local immutable attachments. The client keeps opaque ids in drafts;
//! binary data never becomes a user prompt, a tool result or a protocol log.
use crate::hub::{list, s};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use std::{io::Read, path::Path};
const MAX: usize = 4 * 1024 * 1024;

// Imports are private to the connection that owns the composer (or CLI call).
// A worker can only see images committed alongside a draft, turn or round.
pub(crate) fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "PRAGMA temp_store=MEMORY;
        PRAGMA secure_delete=ON;
        CREATE TEMP TABLE staged_media(id TEXT PRIMARY KEY,name TEXT,mime TEXT,bytes BLOB);
        CREATE TEMP VIEW readable_media AS
            SELECT id,name,mime,bytes FROM main.media UNION ALL
            SELECT id,name,mime,bytes FROM staged_media;",
    )?;
    Ok(())
}

// Invoke inside the transaction that creates the owning record. A rollback
// restores the staged data as well, so the user can correct an invalid send.
pub(crate) fn persist(db: &Connection, id: &str) -> Result<()> {
    ensure!(!db.is_autocommit(), "图片需要和引用一同保存");
    let moved = db.execute(
        "INSERT INTO media(id,name,mime,bytes)
        SELECT id,name,mime,bytes FROM staged_media WHERE id=?",
        [id],
    )?;
    if moved > 0 {
        db.execute("DELETE FROM staged_media WHERE id=?", [id])?;
    } else {
        ensure!(
            db.query_row("SELECT EXISTS(SELECT 1 FROM media WHERE id=?)", [id], |r| r
                .get::<_, bool>(0))?,
            "图片已不可用，请重新添加"
        );
    }
    Ok(())
}
pub(crate) fn persist_all(db: &Connection, ids: &Value) -> Result<()> {
    for id in list(ids) {
        persist(db, s(id))?;
    }
    Ok(())
}

type Ids = std::collections::BTreeSet<String>;

// Includes unopened sessions, independent project drafts, the draft held
// during a line review and legacy attachments. Never interpret message text.
fn draft_ids(v: &Value) -> Ids {
    fn visit(v: &Value, ids: &mut Ids) {
        match v {
            Value::Object(map) => {
                if let Some(id) = v["image"].as_str().filter(|s| !s.is_empty()) {
                    ids.insert(id.to_owned());
                }
                for child in map.values() {
                    visit(child, ids);
                }
            }
            Value::Array(items) => {
                for item in items {
                    visit(item, ids);
                }
            }
            _ => {}
        }
    }
    let mut ids = Ids::new();
    visit(v, &mut ids);
    ids
}

// Only run on removal or legacy recovery, never per keystroke. Take the
// writer lock before reading references. No state filter: a failed or
// archived turn and a queued round still own their original attachments.
fn reclaim(db: &Connection, mut candidates: Ids) -> Result<bool> {
    if candidates.is_empty() {
        return Ok(false);
    }
    let mut stmt = db.prepare(include_str!("media_refs.sql"))?;
    for id in stmt.query_map([], |r| r.get::<_, String>(0))? {
        candidates.remove(&id?);
        if candidates.is_empty() {
            return Ok(false);
        }
    }
    let mut delete = db.prepare("DELETE FROM media WHERE id=?")?;
    for id in candidates {
        delete.execute([id])?;
    }
    Ok(true)
}

// A logical deletion is already committed. Trim the write-ahead log when
// possible without waiting for a reader, disturbing a worker or vacuuming
// the user's database. SQLite can reuse the freed pages.
fn trim_log(db: &Connection) {
    let Ok(ms) = db.query_row("PRAGMA busy_timeout", [], |r| r.get::<_, u64>(0)) else {
        return;
    };
    if db.busy_timeout(std::time::Duration::ZERO).is_ok() {
        let _ = db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)");
        let _ = db.busy_timeout(std::time::Duration::from_millis(ms));
    }
}

pub(crate) fn save_drafts(db: &mut Connection, data: &Value) -> Result<()> {
    let next = draft_ids(data);
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let previous = tx
        .query_row(
            "SELECT value FROM desk WHERE key='saveUI' AND instr(value,'\"image\"')>0",
            [],
            |r| r.get::<_, Value>(0),
        )
        .optional()?
        .map(|v| draft_ids(&v))
        .unwrap_or_default();
    for id in next.difference(&previous) {
        persist(&tx, id)?;
    }
    tx.execute("INSERT OR REPLACE INTO desk VALUES('saveUI',?)", [data])?;
    let deleted = reclaim(&tx, previous.difference(&next).cloned().collect())?;
    tx.commit()?;
    if deleted {
        trim_log(db);
    }
    Ok(())
}

// Before staging existed an import could be interrupted between the insert
// and the first save. Give older clients a grace period, only on workspace open.
pub(crate) fn collect_legacy(db: &mut Connection) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut candidates = tx
        .prepare("SELECT id FROM media WHERE created<=unixepoch()-3600")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Ids>>()?;
    let mut deleted = false;
    if !candidates.is_empty() {
        if let Some(saved) = tx
            .query_row("SELECT value FROM desk WHERE key='saveUI'", [], |r| {
                r.get::<_, Value>(0)
            })
            .optional()?
        {
            for id in draft_ids(&saved) {
                candidates.remove(&id);
            }
        }
        deleted = reclaim(&tx, candidates)?;
    }
    tx.commit()?;
    if deleted {
        trim_log(db);
    }
    Ok(())
}

impl crate::db::Store {
    pub fn attach_image(&self, file: &Path) -> Result<Value> {
        let path = std::path::absolute(file)?;
        let result = load(
            &self.db,
            &json!({"name":path.file_name().and_then(|s|s.to_str()),"path":path}),
        )?;
        ensure!(
            result["image"].is_string(),
            "需要 PNG、JPEG、WebP 或 GIF 图片"
        );
        Ok(result["image"].clone())
    }
}

pub(crate) fn load(db: &Connection, v: &Value) -> Result<Value> {
    if let Some(ids) = v["discard"].as_array() {
        // This endpoint cannot delete a saved draft or an already submitted image.
        for id in ids {
            db.execute("DELETE FROM staged_media WHERE id=?", [s(id)])?;
        }
        return Ok(Value::Null);
    }
    if let Some(id) = v["metadata"].as_str() {
        return db.query_row("SELECT json_object('name',name,'mime',mime,'size',length(bytes),'image',id,'text','') FROM readable_media WHERE id=?",[id],|r|r.get(0)).context("原始图片不在此工作空间");
    }
    if let Some(id) = v["preview"].as_str() {
        return Ok(json!(url(db, id)?));
    }
    let name = s(&v["name"]);
    ensure!(
        !name.is_empty() && name.len() < 500 && !name.contains(char::is_control),
        "文件名无效"
    );
    let data = if let Some(path) = v["path"].as_str() {
        let p = Path::new(path);
        ensure!(
            p.is_absolute()
                && p.file_name().and_then(|v| v.to_str()) == Some(name)
                && p.symlink_metadata()?.is_file(),
            "请选择普通文件"
        );
        let mut bytes = Vec::new();
        std::fs::File::open(p)?
            .take(MAX as u64 + 1)
            .read_to_end(&mut bytes)?;
        bytes
    } else {
        let b = s(&v["base64"]);
        ensure!(b.len() <= MAX * 4 / 3 + 8, "单张图片上限 4 MiB");
        STANDARD.decode(b).context("附件读取失败")?
    };
    store(db, name, data)
}
pub(crate) fn store(db: &Connection, name: &str, data: Vec<u8>) -> Result<Value> {
    ensure!(data.len() <= MAX, "单张图片上限 4 MiB");
    let mime = if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if data.starts_with(&[0xff, 0xd8, 0xff]) {
        "image/jpeg"
    } else if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP") {
        "image/webp"
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        "image/gif"
    } else {
        ensure!(
            data.len() <= 192 * 1024,
            "文本文件上限 192 KiB，请截取相关片段"
        );
        ensure!(
            !data.contains(&0),
            "支持 PNG、JPEG、WebP、GIF 或 UTF-8 文本"
        );
        return Ok(
            json!({"name":name,"text":String::from_utf8(data).context("仅支持图片或 UTF-8 文本")?}),
        );
    };
    let id = uuid::Uuid::new_v4().to_string();
    db.execute(
        "INSERT INTO staged_media(id,name,mime,bytes) VALUES(?,?,?,?)",
        params![id, name, mime, &data],
    )?;
    Ok(json!({"name":name,"image":id,"size":data.len(),"text":"","mime":mime}))
}
fn url(db: &Connection, id: &str) -> Result<String> {
    let (mime, raw): (String, Vec<u8>) = db
        .query_row(
            "SELECT mime,bytes FROM readable_media WHERE id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .context("原始图片不在此工作空间，请重新添加")?;
    Ok(format!("data:{mime};base64,{}", STANDARD.encode(raw)))
}
pub(crate) fn validate(db: &Connection, h: &str, ids: &Value) -> Result<()> {
    ensure!(ids.is_null() || ids.is_array(), "图片引用无效");
    if list(ids).is_empty() {
        return Ok(());
    }
    ensure!(
        matches!(h, "codex" | "claude"),
        "目标未启用图片输入，请切换执行者或排除含图片的轮次"
    );
    let mut bytes = 0;
    for id in list(ids) {
        bytes += db
            .query_row(
                "SELECT length(bytes) FROM readable_media WHERE id=?",
                [s(id)],
                |r| r.get::<_, usize>(0),
            )
            .context("缺少原始图片，请重新添加")?;
    }
    ensure!(
        list(ids).len() <= 8 && bytes <= 8 * 1024 * 1024,
        "一次最多 8 张、共 8 MiB 图片，请排除早期图片或移除部分附件"
    );
    Ok(())
}
pub(crate) fn inputs(db: &Connection, h: &str, ids: &Value) -> Result<Vec<Value>> {
    validate(db, h, ids)?;
    list(ids).iter().map(|id|{
        let uri=url(db,s(id))?;
        match h{
            "codex"=>Ok(json!({"type":"image","url":uri})),
            "claude"=>{
                let (kind,bytes)=uri[5..].split_once(";base64,").context("图片格式错误")?;
                Ok(json!({"type":"image","source":{"type":"base64","media_type":kind,"data":bytes}}))
            }
            _=>bail!("执行者不支持图片")
        }
    }).collect()
}
pub(crate) fn all(history: &[Value], current: &Value) -> Value {
    Value::Array(
        history
            .iter()
            .flat_map(|m| list(&m["images"]))
            .chain(list(current))
            .cloned()
            .collect(),
    )
}
