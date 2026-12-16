//! A shared starting tree, private copies and a journal of approved edits.
//! Never use a Git reset or treat an arbitrary file found in a copy as an edit.
use crate::{
    db::{Store, private_dir},
    workspace::{files, patch, validate},
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

pub(crate) fn folder(home: &Path, project: &Path, token: &str) -> PathBuf {
    home.join(if project.starts_with(home.join("scratch")) {
        "scratch"
    } else {
        "candidates"
    })
    .join(token)
}

// Only a runtime-owned group directory can be retired. A closed round retains
// its transcript, test results and patch journal in SQLite, never the live tree.
pub(crate) fn retire(home: &Path, project: &Path, token: &str) -> Result<()> {
    ensure!(
        uuid::Uuid::parse_str(token)?.to_string() == token,
        "副本标识无效"
    );
    let root = folder(home, project, token);
    if !root.try_exists()? {
        return Ok(());
    }
    ensure!(
        root.canonicalize()? == root && !project.starts_with(&root),
        "副本路径已改变"
    );
    fs::remove_dir_all(root)?;
    Ok(())
}

pub(crate) fn snapshot(from: &Path, to: &Path, home: &Path) -> Result<()> {
    ensure!(
        from.is_dir() && from.canonicalize()? == from,
        "项目目录已改变"
    );
    ensure!(
        !home.starts_with(from),
        "请选具体项目，所选目录包含 Legato 数据库"
    );
    private_dir(to)?;
    let mut dirs = vec![PathBuf::new()];
    let mut total = 0;
    let mut n = 0;
    while let Some(rel) = dirs.pop() {
        let input = from.join(&rel);
        ensure!(input.canonicalize()? == input, "项目结构改变，请重试");
        for ent in fs::read_dir(input)? {
            let ent = ent?;
            let key = rel.join(ent.file_name());
            let Some(name) = key.to_str() else { continue };
            let Ok(src) = validate(from, name) else {
                continue;
            };
            if matches!(
                ent.file_name().to_str(),
                Some("dist" | "build" | "__pycache__" | "Pods" | "DerivedData")
            ) {
                continue;
            }
            n += 1;
            ensure!(n <= 16000, "工作区超过 16000 项，请选择更小的目录");
            let ty = ent.file_type()?;
            if ty.is_dir() {
                private_dir(&to.join(&key))?;
                dirs.push(key);
                continue;
            }
            if !ty.is_file() {
                continue;
            }
            let mut opts = fs::File::options();
            opts.read(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
            }
            let f = opts.open(&src)?;
            let m = f.metadata()?;
            ensure!(
                m.is_file() && src.canonicalize()? == src,
                "项目在复制期间改变，请重试"
            );
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if m.nlink() != 1 {
                    continue;
                }
            }
            total += m.len();
            ensure!(
                total <= 256 * 1024 * 1024,
                "工作区超过 256 MiB，请选择更小的目录"
            );
            let mut dest = fs::File::create_new(to.join(key))?;
            ensure!(
                std::io::copy(&mut f.take(m.len() + 1), &mut dest)? == m.len(),
                "文件在复制期间改变，请重试"
            );
            dest.flush()?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                dest.set_permissions(fs::Permissions::from_mode(
                    0o600 | (m.permissions().mode() & 0o100),
                ))?;
            }
        }
    }
    Ok(())
}

pub(crate) fn is_member(db: &Store, sid: i64) -> Result<bool> {
    Ok(db.db.query_row(
        "SELECT EXISTS(SELECT 1 FROM members WHERE session=?)",
        [sid],
        |r| r.get(0),
    )?)
}

pub(crate) fn save(
    db: &mut Store,
    sid: i64,
    root: &Path,
    path: &str,
    before: Option<&str>,
    after: &str,
) -> Result<()> {
    let base = root.parent().context("副本目录无效")?.join("base");
    let original = files::read(&base, path)?;
    let last = db
        .db
        .query_row(
            "SELECT updated FROM candidate_edits WHERE session=? AND path=?",
            params![sid, path],
            |r| r.get::<_, String>(0),
        )
        .optional()?;
    ensure!(
        last.as_deref().or(original.as_deref()) == before,
        "副本已被其他程序改动，请从原始快照另建候选"
    );
    let diff = if original.as_deref() == Some(after) {
        None
    } else {
        Some(patch(path, original.as_deref(), after)?)
    };
    let tx = db
        .db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if let Some(diff) = diff {
        tx.execute(
            "INSERT OR REPLACE INTO candidate_edits VALUES(?,?,?,?,?)",
            params![sid, path, original, after, diff],
        )?;
    } else {
        tx.execute(
            "DELETE FROM candidate_edits WHERE session=? AND path=?",
            params![sid, path],
        )?;
    }
    files::save(root, path, before, after)?;
    tx.commit()?;
    Ok(())
}

struct Change {
    path: String,
    old: Option<String>,
    new: String,
}
fn rollback(root: &Path, c: &Change) -> Result<()> {
    if let Some(old) = &c.old {
        return files::save(root, &c.path, Some(&c.new), old);
    }
    ensure!(
        files::read(root, &c.path)?.as_ref() == Some(&c.new),
        "新文件已改变"
    );
    fs::remove_file(validate(root, &c.path)?)?;
    Ok(())
}

pub(crate) fn merge(db: &Connection, sid: i64, root: &Path) -> Result<()> {
    let mut stmt = db.prepare(
        "SELECT path,original,updated FROM candidate_edits WHERE session=? ORDER BY path",
    )?;
    let edits = stmt
        .query_map([sid], |r| {
            Ok(Change {
                path: r.get(0)?,
                old: r.get(1)?,
                new: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    apply(db, sid, root, edits)
}
pub(crate) fn mixed(
    db: &Connection,
    sid: i64,
    root: &Path,
    files: &[serde_json::Value],
) -> Result<()> {
    let edits = files
        .iter()
        .map(|v| Change {
            path: crate::hub::s(&v["path"]).into(),
            old: v["old"].as_str().map(String::from),
            new: crate::hub::s(&v["new"]).into(),
        })
        .collect();
    apply(db, sid, root, edits)
}
fn apply(db: &Connection, sid: i64, root: &Path, edits: Vec<Change>) -> Result<()> {
    for c in &edits {
        ensure!(
            files::read(root, &c.path)? == c.old,
            "合入冲突 · {} 已改变，未覆盖当前项目。请核对文件或另选方案",
            c.path
        );
    }
    // Only a public conversation owns a result panel. A workflow candidate
    // has a private anchor and publishes through its workflow's return path.
    let point = crate::timeline::before(db, sid, None)?;
    db.execute(
        "UPDATE points SET turn=g.anchor FROM members m JOIN rounds g ON m.anchor=g.anchor
         WHERE m.session=? AND points.id=? AND points.session=g.parent",
        rusqlite::params![sid, point],
    )?;
    for (i, c) in edits.iter().enumerate() {
        if let Err(e) = files::save(root, &c.path, c.old.as_deref(), &c.new) {
            let mut conflicts = vec![];
            for applied in edits[..i].iter().rev() {
                if rollback(root, applied).is_err() {
                    conflicts.push(applied.path.clone());
                }
            }
            if !conflicts.is_empty() {
                bail!("合入中断，请核对未回退文件 {}", conflicts.join("、"));
            }
            bail!("合入已中止，{}", e);
        }
        crate::timeline::journal(db, point, root, &c.path, c.old.as_deref(), Some(&c.new))?;
    }
    Ok(())
}
