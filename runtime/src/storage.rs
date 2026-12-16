//! Per-workspace accounting. Count logical payloads separately from physical
//! database bytes. Only the existing orphan sweep may retire user content.
use crate::{db::Store, media};
use anyhow::Result;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{fs, path::Path};

fn size(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.is_file() {
        return meta.len();
    }
    if !meta.is_dir() {
        return 0;
    }
    fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .map(|f| size(&f.path()))
        .sum()
}
fn scalar(db: &Connection, sql: &str) -> Result<u64> {
    Ok(db.query_row(sql, [], |r| r.get(0))?)
}
pub fn inspect(store: &mut Store, clean: bool) -> Result<Value> {
    let db = &mut store.db;
    let before = scalar(db, "SELECT coalesce(sum(length(bytes)),0) FROM media")?;
    if clean {
        media::collect_legacy(db)?;
    }
    let images = scalar(db, "SELECT coalesce(sum(length(bytes)),0) FROM media")?;
    let messages = scalar(
        db,
        "SELECT coalesce(sum(length(cast(body AS blob))),0) FROM messages",
    )?;
    let versions = scalar(
        db,
        "SELECT coalesce(sum(length(cast(body AS blob))),0) FROM versions",
    )?;
    let points = scalar(db, "SELECT count(*) FROM points")?;
    let candidates = size(&store.home.join("candidates"));
    let physical = ["legato.sqlite3", "legato.sqlite3-wal", "legato.sqlite3-shm"]
        .iter()
        .map(|f| size(&store.home.join(f)))
        .sum::<u64>();
    Ok(
        json!({"physical":physical,"images":images,"messages":messages,"versions":versions,"points":points,"candidates":candidates,"cleaned":before.saturating_sub(images)}),
    )
}
#[test]
fn usage_preserves_queued_media_and_new_imports() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut store = Store::open(tmp.path())?;
    store.create("test", None)?;
    store.db.execute_batch("INSERT INTO media VALUES('unused','a','image/png',x'01',1),('queued','b','image/png',x'01',1),('import','c','image/png',x'01',unixepoch());")?;
    store.dispatch(
        1,
        "codex",
        "with image",
        "img",
        true,
        false,
        &json!({"images":["queued"],"staged":true}),
    )?;
    assert_eq!(inspect(&mut store, false)?["images"], 3);
    let v = inspect(&mut store, true)?;
    assert_eq!(v["images"], 2);
    assert_eq!(v["cleaned"], 1);
    Ok(())
}
