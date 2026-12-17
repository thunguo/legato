//! Checkpoints are immutable manifests of deduplicated, managed text. Unknown
//! disk edits are conflicts. A preview never authorizes a different live file.
use crate::{
    db::{Store, private_dir, rows},
    hub::{list, s},
    spaces::{roots, valid},
    workspace::{self, files},
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{fs, path::Path};
use uuid::Uuid;

fn seq(db: &Connection, sid: i64) -> Result<i64> {
    Ok(db.query_row("SELECT coalesce(max(m.seq),0) FROM messages m JOIN turns t ON t.id=m.turn WHERE t.session=? AND t.state='done'",[sid],|r|r.get(0))?)
}
pub(crate) fn version(db: &Connection, body: &str) -> Result<i64> {
    db.execute("INSERT OR IGNORE INTO versions(body) VALUES(?)", [body])?;
    Ok(db.query_row("SELECT id FROM versions WHERE body=?", [body], |r| r.get(0))?)
}
pub fn journal(
    db: &Connection,
    point: i64,
    root: &Path,
    path: &str,
    before: Option<&str>,
    after: Option<&str>,
) -> Result<()> {
    if point == 0 {
        return Ok(());
    }
    let prior = before.map(|x| version(db, x)).transpose()?;
    let next = after.map(|x| version(db, x)).transpose()?;
    db.execute(
        "INSERT INTO writes(root,path,prior,after,point) VALUES(?,?,?,?,?)",
        params![root.to_str(), path, prior, next, point],
    )?;
    Ok(())
}
pub fn before(db: &Connection, child: i64, turn: Option<i64>) -> Result<i64> {
    let sid=db.query_row("WITH parent(id) AS (SELECT coalesce((SELECT owner FROM review_jobs WHERE session=?1),(SELECT g.parent FROM members m JOIN rounds g ON m.anchor=g.anchor WHERE m.session=?1),?1)) SELECT coalesce((SELECT w.owner FROM flow_jobs j JOIN workflows w ON w.id=j.flow WHERE j.session=parent.id),parent.id) FROM parent",[child],|r|r.get(0))?;
    capture(
        db,
        sid,
        "before",
        if turn.is_some() {
            "写入前"
        } else {
            "合入前"
        },
        turn,
    )
}
pub fn capture(
    db: &Connection,
    sid: i64,
    kind: &str,
    title: &str,
    turn: Option<i64>,
) -> Result<i64> {
    let paths = roots(db, sid)?;
    if paths.is_empty() {
        return Ok(0);
    }
    db.execute_batch("SAVEPOINT capture")?;
    let result = (|| -> Result<i64> {
        db.execute(
            "INSERT INTO points(session,seq,title,kind,turn,roots,skipped) VALUES(?,?,?,?,?,?,0)",
            params![sid, seq(db, sid)?, title, kind, turn, json!(paths)],
        )?;
        let point = db.last_insert_rowid();
        let (mut count, mut size, mut skipped) = (0, 0, 0);
        let data = Path::new(db.path().context("缺少数据库")?)
            .parent()
            .unwrap();
        let mut record = db.prepare("INSERT INTO recorded VALUES(?,?,?,?,?)")?;
        for path in paths {
            let root = valid(&path)?;
            ensure!(
                !crate::spaces::base(data).0.starts_with(root),
                "请缩小项目范围，目录包含 Legato 数据库"
            );
            let mut stack = vec![root.to_path_buf()];
            while let Some(dir) = stack.pop() {
                ensure!(dir.canonicalize()? == dir, "扫描时目录已改变");
                for entry in fs::read_dir(dir)? {
                    let entry = entry?;
                    let p = entry.path();
                    let Some(rel) = p.strip_prefix(root)?.to_str() else {
                        skipped += 1;
                        continue;
                    };
                    if p == data
                        || matches!(
                            entry.file_name().to_str(),
                            Some(
                                "dist"
                                    | "build"
                                    | "__pycache__"
                                    | "Pods"
                                    | "DerivedData"
                                    | "legato.sqlite3"
                                    | "legato.sqlite3-wal"
                                    | "legato.sqlite3-shm"
                            )
                        )
                        || workspace::validate(root, rel).is_err()
                    {
                        skipped += 1;
                        continue;
                    }
                    count += 1;
                    ensure!(count <= 16000, "检查点超过 16000 项，请缩小项目范围");
                    if entry.file_type()?.is_dir() {
                        stack.push(p);
                        continue;
                    }
                    let Ok(Some(body)) = files::read(root, rel) else {
                        skipped += 1;
                        continue;
                    };
                    size += body.len();
                    ensure!(size <= 256 * 1024 * 1024, "检查点超过 256 MiB");
                    #[cfg(unix)]
                    let mode = {
                        use std::os::unix::fs::PermissionsExt;
                        entry.metadata()?.permissions().mode() & 0o777
                    };
                    #[cfg(not(unix))]
                    let mode = 0;
                    record.execute(params![point, path, rel, version(db, &body)?, mode])?;
                }
            }
        }
        db.execute(
            "UPDATE points SET skipped=? WHERE id=?",
            params![skipped, point],
        )?;
        Ok(point)
    })();
    if result.is_err() {
        db.execute_batch("ROLLBACK TO capture")?;
    }
    db.execute_batch("RELEASE capture")?;
    result
}
fn manifest(db: &Connection, sid: i64, point: i64) -> Result<(i64, Vec<String>)> {
    let (end, raw): (i64, String) = db
        .query_row(
            "SELECT seq,roots FROM points WHERE session=? AND id=?",
            params![sid, point],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .context("找不到对应检查点")?;
    let paths: Vec<String> = serde_json::from_str(&raw)?;
    let current = roots(db, sid)?;
    ensure!(
        paths.len() == current.len() && current.iter().all(|p| paths.contains(p)),
        "检查点与当前关联项目不一致。已记录 {}，当前 {}，未混用文件。",
        paths.join("、"),
        current.join("、")
    );
    Ok((end, paths))
}
fn materialize(db: &Connection, point: i64, root: &str, to: &Path) -> Result<()> {
    private_dir(to)?;
    let mut stmt=db.prepare("SELECT path,body,mode FROM recorded JOIN versions ON versions.id=version WHERE point=? AND root=?")?;
    let mut rows = stmt.query(params![point, root])?;
    while let Some(row) = rows.next()? {
        let path: String = row.get(0)?;
        let p = workspace::validate(to, &path)?;
        fs::create_dir_all(p.parent().unwrap())?;
        files::save(to, &path, None, &row.get::<_, String>(1)?)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(p, fs::Permissions::from_mode(row.get(2)?))?;
        }
    }
    Ok(())
}
pub(crate) fn edit(store: &mut Store, v: &Value, sid: i64, settings: &Value) -> Result<Value> {
    let edit = &v["edit"];
    let turn = edit["turn"].as_i64().context("请选择要修改的消息")?;
    ensure!(
        crate::context::public(&store.db, sid)?,
        "请选择主会话中的消息"
    );
    let cutoff=store.db.query_row("SELECT coalesce((SELECT max(m.seq) FROM messages m JOIN turns t ON t.id=m.turn WHERE t.session=?1 AND t.state='done' AND m.seq < (SELECT min(seq) FROM messages WHERE turn=?2)),0) FROM turns WHERE id=?2 AND session=?1 AND state='done' AND EXISTS(SELECT 1 FROM messages WHERE turn=?2 AND role='user')", params![sid,turn],|r|r.get::<_,i64>(0)).context("只能从已完成的历史消息创建版本")?;
    let kind = s(&edit["kind"]);
    ensure!(kind != "history" || edit["point"].is_number(), "缺少检查点");
    let options = json!({"kind":kind,"seq":cutoff,"name":format!("{} · 新版本",s(&v["text"]).chars().take(32).collect::<String>())});
    branch(
        store,
        &options,
        sid,
        edit["point"].as_i64().unwrap_or_default(),
        Some((turn, v, settings)),
    )
}
fn branch(
    store: &mut Store,
    v: &Value,
    sid: i64,
    point: i64,
    edit: Option<(i64, &Value, &Value)>,
) -> Result<Value> {
    let db = store
        .db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let kind = s(&v["kind"]);
    ensure!(
        matches!(kind, "dialog" | "work" | "history"),
        "分支方式无效"
    );
    let source = edit.map(|(turn, _, _)| turn).unwrap_or_default();
    let (goal, _, skip) = crate::objectives::scope(&db, sid, source, &Value::Null)?;
    if let Some((_, _, settings)) = edit {
        ensure!(
            crate::objectives::check_focus(&db, sid, settings)? == goal,
            "请切换回原任务再编辑消息"
        );
    }
    let mut cutoff = v["seq"].as_i64().unwrap_or(seq(&db, sid)?);
    let paths = if kind == "history" {
        let (at, paths) = manifest(&db, sid, point)?;
        ensure!(
            v["seq"].is_null() || at == cutoff,
            "请使用分支点对应的检查点"
        );
        cutoff = at;
        paths
    } else {
        roots(&db, sid)?
    };
    ensure!(kind == "dialog" || !paths.is_empty(), "独立分支需要项目");
    ensure!(cutoff==0||db.query_row("SELECT EXISTS(SELECT 1 FROM messages m JOIN turns t ON t.id=m.turn WHERE t.session=? AND t.state='done' AND m.seq=?)",params![sid,cutoff],|r|r.get::<_,bool>(0))?,"请选已完成的消息");
    let base = store.home.join("branches").join(Uuid::new_v4().to_string());
    let result = (|| -> Result<Value> {
        let mut dirs = vec![];
        for (i, path) in paths.iter().enumerate() {
            let dir = base.join(i.to_string()).join(
                Path::new(path)
                    .file_name()
                    .context("请先选择具体项目目录")?,
            );
            match kind {
                "work" => crate::copies::snapshot(valid(path)?, &dir, &store.home)?,
                "history" => materialize(&db, point, path, &dir)?,
                _ => {
                    dirs.push(path.clone());
                    continue;
                }
            }
            dirs.push(dir.to_str().context("路径无效")?.to_owned());
        }
        if dirs.is_empty() {
            let p = store.home.join("scratch").join(Uuid::new_v4().to_string());
            private_dir(&p)?;
            dirs.push(p.to_str().unwrap().to_owned());
        }
        let name = s(&v["name"]).trim();
        ensure!(name.chars().count() <= 120, "分支名称过长");
        db.execute("INSERT INTO sessions(title,cwd) SELECT coalesce(nullif(?,''),title||' · 分支'),? FROM sessions WHERE id=?",params![name,dirs[0],sid]).and_then(|n|if n==1{Ok(())}else{Err(rusqlite::Error::QueryReturnedNoRows)})?;
        let new = db.last_insert_rowid();
        for path in &dirs[1..] {
            db.execute("INSERT INTO projects VALUES(?,?)", params![new, path])?;
        }
        db.execute(
            "INSERT INTO branches VALUES(?,?,?,?,?)",
            params![new, sid, cutoff, kind, (kind == "history").then_some(point)],
        )?;
        // Copied turns and memories get new IDs. A one-shot exclusion must
        // follow the copy, while workspace/user entries keep their IDs.
        let mut keys = std::collections::HashMap::new();
        let mut inherited = Vec::new();
        let mut copied = Vec::new();
        let messages = rows(
            &db,
            "SELECT json_object('role',m.role,'body',m.body,'turn',t.id,'harness',t.harness,'prompt',t.prompt,'seq',m.seq) FROM messages m JOIN turns t ON t.id=m.turn WHERE t.session=? AND m.seq<=? AND t.state='done' ORDER BY m.seq",
            params![sid, cutoff],
        )?;
        let mut old = 0;
        let mut turn = 0;
        for m in messages {
            if list(&skip).contains(&json!(format!("t:{}", m["turn"]))) {
                continue;
            }
            if old != m["turn"] {
                old = m["turn"].as_i64().unwrap();
                db.execute("INSERT INTO turns(session,client_key,harness,prompt,state,ended,plan_mode) SELECT ?,?,harness,prompt,'done',unixepoch(),plan_mode FROM turns WHERE id=?",params![new,Uuid::new_v4().to_string(),old])?;
                turn = db.last_insert_rowid();
                db.execute(
                    "INSERT INTO kept SELECT ? FROM kept WHERE turn=?",
                    params![turn, old],
                )?;
                keys.insert(format!("t:{old}"), format!("t:{turn}"));
                copied.push((turn, old));
                db.execute("INSERT INTO guidance(turn,body,state) SELECT ?1,body,state FROM guidance WHERE turn=?2 AND state='accepted'",params![turn,old])?;
            }
            db.execute(
                "INSERT INTO messages(turn,role,body) VALUES(?,?,?)",
                params![turn, s(&m["role"]), s(&m["body"])],
            )?;
        }
        crate::tasks::fork(&db, sid, new, cutoff, &skip, &keys)?;
        inherited.extend(rows(&db,"INSERT INTO memories(scope,root,owner,body,state,source)
            SELECT 'session','',?,body,'active',json_object('session',?,'manual',1,'inherited','m:'||id)
            FROM memories WHERE scope='session' AND owner=? AND state='active' AND id IN (SELECT memory FROM memory_start WHERE after_seq<=?)
            RETURNING json_array(json_extract(source,'$.inherited'),'m:'||id)",params![new,sid,sid,cutoff])?);
        inherited.extend(rows(&db,"INSERT INTO memories(scope,root,owner,body,state,source)
            SELECT 'session','',?,body,'active',json_object('session',?,'manual',1,'inherited','w:'||id)
            FROM flow_context WHERE owner=? AND after_seq<? AND coalesce((SELECT goal FROM goal_flow WHERE flow=flow_context.flow),0)=?
            RETURNING json_array(json_extract(source,'$.inherited'),'m:'||id)",params![new,sid,sid,cutoff,goal])?);
        if kind != "dialog" {
            for (path, dir) in paths.iter().zip(&dirs) {
                keys.insert(format!("m:project-{path}"), format!("m:project-{dir}"));
                for file in ["AGENTS.md", "CLAUDE.md"] {
                    keys.insert(
                        format!("m:ref-{path}/{file}"),
                        format!("m:ref-{dir}/{file}"),
                    );
                }
                inherited.extend(rows(&db,"INSERT INTO memories(scope,root,owner,body,state,source)
                    SELECT scope,?,0,body,'active',json_object('session',?,'manual',1,'inherited','m:'||id)
                    FROM memories WHERE root=? AND state='active' AND scope IN ('project','instruction')
                    RETURNING json_array(json_extract(source,'$.inherited'),'m:'||id)",params![dir,sid,path])?);
            }
        }
        for pair in inherited {
            keys.insert(s(&pair[0]).to_owned(), s(&pair[1]).to_owned());
        }
        let remap = |entry: &Value| {
            keys.get(s(entry))
                .cloned()
                .unwrap_or_else(|| s(entry).to_owned())
        };
        for (turn, old) in copied {
            // Copy message metadata only, never a terminal or a routing grant.
            let mut prefs = db.query_row(
                "SELECT coalesce((SELECT settings FROM run_options WHERE turn=?),'{}')",
                [old],
                |r| r.get::<_, Value>(0),
            )?;
            if let Some(o) = prefs.as_object_mut() {
                o.retain(|k, _| {
                    matches!(
                        k.as_str(),
                        "images"
                            | "submitted"
                            | "refs"
                            | "exclude"
                            | "profile"
                            | "model"
                            | "effort"
                            | "access"
                    )
                });
                if o.is_empty() {
                    continue;
                }
                if let Some(exclude) = o.get_mut("exclude") {
                    *exclude = json!(list(exclude).iter().map(remap).collect::<Vec<_>>());
                }
                db.execute("INSERT INTO run_options VALUES(?,?)", params![turn, prefs])?;
            }
        }
        let mut reply = json!({"session":new,"seq":cutoff,"projects":dirs});
        if let Some((origin, request, settings)) = edit {
            let mut options = settings.clone();
            options["goal"] = json!(0);
            let previous=db.query_row("SELECT coalesce((SELECT json_extract(settings,'$.exclude') FROM run_options WHERE turn=?),'[]')",[origin],|r|r.get::<_,Value>(0))?;
            let exclude = list(&previous)
                .iter()
                .chain(list(&settings["exclude"]))
                .map(remap)
                .collect::<std::collections::BTreeSet<_>>();
            options["exclude"] = json!(exclude);
            ensure!(
                matches!(options["access"].as_str(), None | Some("read" | "ask")),
                "编辑历史消息需要重新确认写入权限"
            );
            let sent = Store::dispatch_tx(
                &db,
                &store.home,
                new,
                s(&request["harness"]),
                s(&request["text"]),
                &Uuid::new_v4().to_string(),
                false,
                request["plan"] == true,
                &options,
            )?;
            db.execute("INSERT INTO revisions VALUES(?1,coalesce((SELECT original FROM revisions WHERE turn=?2),?2))",params![sent["turn"],origin])?;
            reply["turn"] = sent["turn"].clone();
            let restore = &request["edit"]["restore"];
            if !restore.is_null() {
                ensure!(
                    kind == "dialog" && restore.is_object(),
                    "撤销仅适用于当前项目中的新版本"
                );
                // The target may accept the question but reject an image in
                // the inherited conversation. Validate before touching disk.
                let previous = crate::context::history(&db, new, 0)?;
                let input = crate::context::combine(previous, vec![], &options["exclude"]);
                let (history, _) = crate::db::compact(input);
                crate::media::validate(
                    &db,
                    s(&request["harness"]),
                    &crate::media::all(&history, &options["images"]),
                )?;
                crate::changes::restore_and_commit(db, sid, origin, restore, true)?;
                return Ok(reply);
            }
        }
        db.commit()?;
        Ok(reply)
    })();
    if result.is_err() && base.is_dir() {
        let _ = fs::remove_dir_all(base);
    }
    result
}

fn changes(db: &Connection, sid: i64, point: i64) -> Result<Vec<Value>> {
    let (_, paths) = manifest(db, sid, point)?;
    let mut result = vec![];
    for root in paths {
        let p = valid(&root)?;
        let entries = rows(
            db,
            "WITH names(path) AS (SELECT path FROM recorded WHERE root=?1 AND point=?2 UNION SELECT path FROM writes WHERE root=?1 AND point>=?2 AND prior IS NULL) SELECT json_object('path',n.path,'id',version,'body',v.body) FROM names n LEFT JOIN recorded r ON n.path=r.path AND root=?1 AND point=?2 LEFT JOIN versions v ON v.id=r.version ORDER BY n.path",
            params![root, point],
        )?;
        for item in entries {
            let path = s(&item["path"]);
            let live = files::read(p, path)?;
            let target = item["body"].as_str();
            if live.as_deref() == target {
                continue;
            }
            let chain = rows(
                db,
                "SELECT json_object('prior',prior,'after',after,'body',body) FROM writes LEFT JOIN versions v ON v.id=after WHERE root=? AND path=? AND point>=? ORDER BY writes.id",
                params![root, path, point],
            )?;
            let mut expected = &item["id"];
            let mut conflict = chain.is_empty();
            for record in &chain {
                conflict |= expected != &record["prior"];
                expected = &record["after"];
            }
            conflict |= live.as_deref() != chain.last().and_then(|x| x["body"].as_str());
            let diff = if live.as_deref().unwrap_or_default() == target.unwrap_or_default() {
                format!("空文件 · {path}")
            } else {
                workspace::patch(path, live.as_deref(), target.unwrap_or_default())?
            };
            result.push(json!({"root":root,"path":path,"before":live,"after":target,"diff":diff,"conflict":conflict,"kind":if target.is_none(){"删除"}else if live.is_none(){"新增"}else{"修改"}}));
        }
    }
    Ok(result)
}
pub(crate) fn apply(change: &Value, reverse: bool) -> Result<()> {
    let root = valid(s(&change["root"]))?;
    let path = s(&change["path"]);
    let (from, to) = if reverse {
        ("after", "before")
    } else {
        ("before", "after")
    };
    match change[to].as_str() {
        #[cfg(unix)]
        Some(text) if change[from].is_null() => {
            let mode = change[if reverse { "reverseMode" } else { "mode" }]
                .as_u64()
                .map(|v| v as u32);
            files::save_with_mode(root, path, None, text, mode)
        }
        Some(text) => files::save(root, path, change[from].as_str(), text),
        None => files::remove(
            root,
            path,
            change[from].as_str().context("删除前文件已改变")?,
        ),
    }
}
pub fn action(store: &mut Store, v: &Value) -> Result<Value> {
    let sid = v["session"].as_i64().context("请选择会话")?;
    let point = v["point"].as_i64().unwrap_or_default();
    let db = &store.db;
    match s(&v["action"]) {
        "branch" => branch(store, v, sid, point, None),
        "checkpoint" => {
            let title = s(&v["name"]).trim();
            ensure!(
                !title.is_empty() && title.chars().count() <= 100,
                "请命名检查点"
            );
            let id = capture(db, sid, "manual", title, None)?;
            ensure!(id != 0, "请先关联项目");
            Ok(json!({"point":id}))
        }
        "preview" => Ok(json!(changes(db, sid, point)?)),
        "restore" => {
            let db = store
                .db
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let preview = list(&v["changes"]);
            ensure!(!preview.is_empty(), "请先预览并选择文件");
            let live = changes(&db, sid, point)?;
            for (i, c) in preview.iter().enumerate() {
                ensure!(
                    live.contains(c) && !preview[..i].contains(c),
                    "文件已改变，请重新预览"
                );
                ensure!(c["conflict"] == false, "保留人工改动，请在历史分支中对照");
            }
            let backup = capture(&db, sid, "restore", "恢复前", None)?;
            for c in preview {
                journal(
                    &db,
                    backup,
                    valid(s(&c["root"]))?,
                    s(&c["path"]),
                    c["before"].as_str(),
                    c["after"].as_str(),
                )?;
            }
            for (i, c) in preview.iter().enumerate() {
                if let Err(e) = apply(c, false) {
                    for prev in preview[..i].iter().rev() {
                        apply(prev, true).context("回退时文件再次变化，请核对目录")?;
                    }
                    bail!("恢复中断 · {e}")
                }
            }
            db.commit()?;
            Ok(json!({"restored":preview.len()}))
        }
        _ => bail!("未知检查点操作"),
    }
}
