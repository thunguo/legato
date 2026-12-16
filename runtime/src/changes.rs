//! A turn owns journaled edits only. Files seen changing while a process was
//! running are evidence, not permission to erase those changes.
use crate::{
    adapter::ContextRun,
    db::{Store, rows},
    hub::{list, s},
    timeline,
    transport::Process,
    workspace::{self, files},
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, fs, path::Path, process::Command};

pub fn organize(
    ctx: &mut ContextRun<'_>,
    p: &mut Process,
    key: &str,
    rel: &str,
    to: Option<&str>,
) -> Result<(bool, String)> {
    let (op, approval) = prepare_organize(ctx, rel, to)?;
    if let Some(field) = approval {
        workspace::approved(&workspace::decide(ctx, p, key, field)?)?;
    }
    op.finish(ctx)
}

pub(crate) struct Organize {
    rel: String,
    to: Option<String>,
    prior: Option<String>,
    target: std::path::PathBuf,
    label: String,
}

pub(crate) fn prepare_organize(
    ctx: &ContextRun<'_>,
    rel: &str,
    to: Option<&str>,
) -> Result<(Organize, Option<Value>)> {
    let root = Path::new(&ctx.job.cwd);
    let target = workspace::validate(root, to.unwrap_or(rel))?;
    ensure!(
        !target.try_exists()? && target.parent().is_some_and(Path::is_dir),
        "目标已存在或上级目录不存在"
    );
    let prior = to.map(|_| workspace::read(root, rel)).transpose()?;
    let label = if let Some(dest) = to {
        format!("移动 {rel} → {dest}")
    } else {
        format!("新建目录 {rel}")
    };
    let field = workspace::approval(ctx, "write", &format!("允许{label}吗？"), &label)?;
    Ok((
        Organize {
            rel: rel.to_owned(),
            to: to.map(str::to_owned),
            prior,
            target,
            label,
        },
        field,
    ))
}

impl Organize {
    pub(crate) fn finish(self, ctx: &mut ContextRun<'_>) -> Result<(bool, String)> {
        ctx.check()?;
        let root = Path::new(&ctx.job.cwd);
        let Self {
            rel,
            to,
            prior,
            target,
            label,
        } = self;
        let (rel, to) = (rel.as_str(), to.as_deref());
        crate::workflow::exclusive(ctx, "*", |ctx| {
            let point = timeline::before(&ctx.db.db, ctx.job.sid, Some(ctx.job.id))?;
            let parent = target.parent().unwrap();
            ensure!(
                parent.canonicalize()? == parent && !target.try_exists()?,
                "目标已变化"
            );
            if let (Some(dest), Some(text)) = (to, prior) {
                let mode = fs::metadata(root.join(rel))?.permissions();
                files::save(root, dest, None, &text)?;
                if let Err(e) = fs::set_permissions(&target, mode)
                    .map_err(anyhow::Error::from)
                    .and_then(|_| files::remove(root, rel, &text))
                {
                    files::remove(root, dest, &text)?;
                    return Err(e);
                }
                timeline::journal(&ctx.db.db, point, root, rel, Some(&text), None)?;
                timeline::journal(&ctx.db.db, point, root, dest, None, Some(&text))?;
                for (path, old, new) in
                    [(rel, Some(text.as_str()), ""), (dest, None, text.as_str())]
                {
                    emit(ctx, path, old, new)?;
                }
            } else {
                fs::create_dir(&target)?;
            }
            Ok((true, label))
        })
    }
}
fn emit(ctx: &ContextRun<'_>, path: &str, old: Option<&str>, new: &str) -> Result<()> {
    let body =
        workspace::patch(path, old, new).unwrap_or_else(|_| format!("{path} · 文件状态变化"));
    ctx.event("diff",&json!({"label":format!("修改 {path}"),"body":format!("修改 {path}\n{body}"),"path":path,"root":ctx.job.cwd,"ok":true}))
}

fn delta(db: &Connection, a: i64, b: i64) -> Result<Vec<Value>> {
    rows(db,"WITH files AS (SELECT root,path FROM recorded WHERE point=?1 UNION SELECT root,path FROM recorded WHERE point=?2)
    SELECT json_object('root',f.root,'path',f.path,'before',x.version,'after',y.version) FROM files f
    LEFT JOIN recorded x ON x.point=?1 AND x.root=f.root AND x.path=f.path
    LEFT JOIN recorded y ON y.point=?2 AND y.root=f.root AND y.path=f.path
    WHERE x.version IS NOT y.version OR x.mode IS NOT y.mode ORDER BY f.root,f.path",params![a,b])
}
pub fn observed(ctx: &ContextRun<'_>, before: i64, label: &str, ok: bool) -> Result<()> {
    let db = &ctx.db.db;
    let after = timeline::capture(db, ctx.job.sid, "check", "命令结束", Some(ctx.job.id))?;
    let files = delta(db, before, after)?;
    db.execute(
        "INSERT INTO checks VALUES(?,?,?,?)",
        params![ctx.job.id, after, label, ok],
    )?;
    if !files.is_empty() {
        let names = files
            .iter()
            .take(40)
            .map(|v| s(&v["path"]))
            .collect::<Vec<_>>()
            .join("、");
        ctx.event("tool",&json!({"label":"命令期间的文件变化","ok":true,"body":format!("命令期间检测到 {} 个受管文件变化，归属待核对，未纳入自动撤销。{names}",files.len())}))?;
    }
    Ok(())
}

// Obtain the exact changed ranges, without context lines which would make
// adjacent manual edits look like conflicts. Ranges are half-open, zero based.
#[derive(Debug, Clone)]
struct Range {
    start: usize,
    end: usize,
}
fn range(raw: &str) -> Result<Range> {
    let (line, n) = raw[1..].split_once(',').unwrap_or((&raw[1..], "1"));
    let count = n.parse::<usize>()?;
    let start = line
        .parse::<usize>()?
        .checked_sub(usize::from(count > 0))
        .context("差异位置无效")?;
    Ok(Range {
        start,
        end: start + count,
    })
}
fn segments(old: &str, new: &str) -> Result<Vec<(Range, Range)>> {
    if old == new {
        return Ok(vec![]);
    }
    let dir = tempfile::tempdir()?;
    fs::write(dir.path().join("a"), old)?;
    fs::write(dir.path().join("b"), new)?;
    let out = Command::new("/usr/bin/diff")
        .current_dir(dir.path())
        .args(["-U0", "a", "b"])
        .env("LC_ALL", "C")
        .output()?;
    ensure!(out.status.code() == Some(1), "无法比较文本");
    let mut result = vec![];
    let mut shift = 0isize;
    for line in String::from_utf8(out.stdout)?
        .lines()
        .filter(|l| l.starts_with("@@ "))
    {
        let mut words = line.split_whitespace().skip(1);
        let mut left = range(words.next().context("差异格式")?)?;
        let mut right = range(words.next().context("差异格式")?)?;
        // BSD diff can report line 1 instead of 0 for an empty range
        // at the start. Derive the anchor from the non-empty side.
        if left.start == left.end {
            let at = right
                .start
                .checked_add_signed(-shift)
                .context("新增位置无效")?;
            left = Range { start: at, end: at };
        } else if right.start == right.end {
            let at = left
                .start
                .checked_add_signed(shift)
                .context("删除位置无效")?;
            right = Range { start: at, end: at };
        }
        shift = right.end as isize - left.end as isize;
        result.push((left, right));
    }
    ensure!(
        !result.is_empty() && result.len() <= 2048,
        "差异过大，请手动核对"
    );
    Ok(result)
}
fn translate(h: &Range, edits: &[(Range, Range)]) -> Option<Range> {
    let mut shift = 0isize;
    for (old, new) in edits {
        if old.start == h.start && (old.start == old.end || h.start == h.end) {
            return None;
        }
        if old.end <= h.start {
            shift = new.end as isize - old.end as isize;
        } else if old.start < h.end {
            return None;
        } else {
            break;
        }
    }
    Some(Range {
        start: h.start.checked_add_signed(shift)?,
        end: h.end.checked_add_signed(shift)?,
    })
}
fn lines(body: &str) -> Vec<&str> {
    body.split_inclusive('\n').collect()
}
fn hunks(prior: &Value, after: &Value, live: &Value) -> Result<Vec<Value>> {
    if prior == after {
        return Ok(vec![]);
    }
    if prior.is_null() || after.is_null() || live.is_null() {
        return Ok(vec![
            json!({"part":0,"conflict":live!=after,"from":0,"to":lines(s(live)).len(),"replace":prior,"diff":workspace::patch("file",prior.as_str(),s(after)).unwrap_or_else(|_|"空文件变化".into())}),
        ]);
    }
    let (a, b, c) = (s(prior), s(after), s(live));
    let external = segments(b, c)?;
    let (old, new, current) = (lines(a), lines(b), lines(c));
    let mut parts = vec![];
    for (i, (x, y)) in segments(a, b)?.iter().enumerate() {
        let dest = translate(y, &external)
            .filter(|d| current.get(d.start..d.end) == new.get(y.start..y.end));
        let removed = old[x.start..x.end].concat();
        let diff = format!(
            "@@ -{},{} +{},{} @@\n{}{}",
            x.start + 1,
            x.end - x.start,
            y.start + 1,
            y.end - y.start,
            old[x.start..x.end]
                .iter()
                .map(|l| format!("-{}\n", l.trim_end_matches('\n')))
                .collect::<String>(),
            new[y.start..y.end]
                .iter()
                .map(|l| format!("+{}\n", l.trim_end_matches('\n')))
                .collect::<String>()
        );
        parts.push(json!({"part":i,"conflict":dest.is_none(),"from":dest.as_ref().map(|r|r.start),"to":dest.as_ref().map(|r|r.end),"replace":removed,"diff":diff}));
    }
    Ok(parts)
}
pub(crate) fn revision(db: &Connection, id: &Value) -> Result<Value> {
    Ok(if id.is_null() {
        Value::Null
    } else {
        json!(
            db.query_row("SELECT body FROM versions WHERE id=?", [id], |r| r
                .get::<_, String>(0))?
        )
    })
}
// A managed move journals its removal and creation together under one
// checkpoint. Follow chains (a -> b -> c) even if b has no net change.
fn link_moves(writes: &[Value], items: &mut [Value]) {
    let mut groups: Vec<BTreeSet<&str>> = Vec::new();
    for pair in writes.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        if a["point"] != b["point"]
            || !a["after"].is_null()
            || !b["prior"].is_null()
            || a["prior"].is_null()
            || a["prior"] != b["after"]
        {
            continue;
        }
        let mut paths = BTreeSet::from([s(&a["path"]), s(&b["path"])]);
        groups.retain(|group| {
            if group.is_disjoint(&paths) {
                return true;
            }
            paths.extend(group);
            false
        });
        groups.push(paths);
    }
    for paths in groups {
        let matched = |item: &Value| paths.contains(s(&item["path"]));
        let mut keys = vec![];
        let mut conflict = false;
        for file in items.iter().filter(|v| matched(v)) {
            for h in list(&file["parts"]) {
                keys.push(h["key"].clone());
                conflict |= h["conflict"] == true;
            }
        }
        if keys.len() < 2 {
            continue;
        }
        for file in items.iter_mut().filter(|v| matched(v)) {
            file["linked"] = json!(keys);
            if conflict {
                for h in file["parts"].as_array_mut().unwrap() {
                    h["conflict"] = json!(true);
                }
            }
        }
    }
}
pub(crate) fn snapshot(db: &Connection, sid: i64, turn: i64) -> Result<Value> {
    snapshot_inner(db, sid, turn, None)
}
fn snapshot_inner(db: &Connection, sid: i64, turn: i64, only: Option<&str>) -> Result<Value> {
    let root:String=db.query_row("SELECT s.cwd FROM turns t JOIN sessions s ON t.session=s.id WHERE t.id=?1 AND (t.session=?2 OR EXISTS(SELECT 1 FROM review_jobs WHERE turn=?1 AND owner=?2 AND stage='fix')) AND t.state NOT IN ('queued','running','waiting','blocked')",params![turn,sid],|r|r.get(0)).context("请等待本轮结束")?;
    ensure!(crate::context::public(db, sid)?, "请选择项目主会话");
    let point: Option<i64> = db.query_row(
        "SELECT min(id) FROM points WHERE turn=? AND session=? AND kind='before'",
        params![turn, sid],
        |r| r.get(0),
    )?;
    let writes = rows(
        db,
        "SELECT json_object('written',w.id,'path',w.path,'prior',prior,'after',after,'point',w.point) FROM writes w JOIN points p ON p.id=w.point WHERE p.session=? AND p.turn=? AND w.root=? ORDER BY w.id",
        params![sid, turn, root],
    )?;
    // A move must be considered as a unit, even for a single-file preview.
    let mut paths = BTreeSet::new();
    if let Some(name) = only {
        paths.insert(name);
        loop {
            let size = paths.len();
            for p in writes.windows(2) {
                if p[0]["point"] == p[1]["point"]
                    && p[0]["after"].is_null()
                    && p[1]["prior"].is_null()
                    && (paths.contains(s(&p[0]["path"])) || paths.contains(s(&p[1]["path"])))
                {
                    paths.insert(s(&p[0]["path"]));
                    paths.insert(s(&p[1]["path"]));
                }
            }
            if paths.len() == size {
                break;
            }
        }
    }
    let mut items = vec![];
    let mut hash = Sha256::new();
    for path in writes
        .iter()
        .map(|w| s(&w["path"]))
        .collect::<BTreeSet<_>>()
    {
        if only.is_some() && !paths.contains(path) {
            continue;
        }
        let chain = writes
            .iter()
            .filter(|w| w["path"] == path)
            .collect::<Vec<_>>();
        let gap = chain.windows(2).any(|v| v[0]["after"] != v[1]["prior"]);
        let prior = revision(db, &chain[0]["prior"])?;
        let after = revision(db, &chain.last().unwrap()["after"])?;
        let disk = files::read(Path::new(&root), path);
        let unreadable = disk.is_err();
        let live = json!(disk.unwrap_or(None));
        hash.update(json!([path, live, unreadable]).to_string());
        // Unrepresentable differences must not remove the non-destructive
        // "retry with current files" option.
        let parts = hunks(&prior, &after, &live).unwrap_or_else(|_| {
            vec![json!({"part":0,"conflict":true,"diff":"无法安全拆分差异，请手动核对。"})]
        });
        let last = chain.last().unwrap();
        let written = last["written"].as_i64().unwrap();
        let mut available = vec![];
        let had_changes = !parts.is_empty();
        for mut h in parts {
            if db.query_row(
                "SELECT EXISTS(SELECT 1 FROM undone WHERE turn=? AND root=? AND path=? AND part=?)",
                params![turn, root, path, h["part"].as_i64()],
                |r| r.get::<_, bool>(0),
            )? {
                continue;
            }
            if gap || unreadable {
                h["conflict"] = json!(true);
            }
            h["key"] = json!(format!("{path}:{}", h["part"]));
            h["kept"]=json!(db.query_row("SELECT EXISTS(SELECT 1 FROM diff_marks WHERE turn=? AND root=? AND path=? AND written=? AND part=? AND kept=1)",params![turn,root,path,written,h["part"].as_i64()],|r|r.get::<_,bool>(0))?);
            available.push(h);
        }
        if !available.is_empty() || only == Some(path) {
            let manual = if unreadable {
                "文件已移动或不在可恢复范围".to_owned()
            } else if after != live {
                workspace::patch(path, after.as_str(), s(&live))
                    .unwrap_or_else(|_| "文件状态已改变".into())
            } else {
                String::new()
            };
            items.push(json!({"path":path,"written":written,"live":live,"manual":manual,"undone":had_changes && available.is_empty(),"parts":available}));
        }
    }
    link_moves(&writes, &mut items);
    let mut checks = if only.is_some() {
        vec![]
    } else {
        rows(
            db,
            "SELECT json_object('label',label,'ok',ok,'point',point) FROM checks WHERE turn=? ORDER BY point",
            [turn],
        )?
    };
    verify_checks(db, sid, &mut checks)?;
    hash.update(json!([sid, turn, root, items]).to_string());
    Ok(
        json!({"point":point,"root":root,"token":format!("{:x}",hash.finalize()),"files":items,"checks":checks}),
    )
}
// A worker can disappear after a process wrote a file, before observed()
// recorded its exit. Compare without assigning authorship or undo rights.
// A rolled-back version rowid can be reused, so hash the live contents.
pub(crate) fn interrupted_files(db: &Connection, sid: i64, before: i64) -> Result<Value> {
    db.execute_batch("SAVEPOINT inspect_gap")?;
    let result = (|| -> Result<Value> {
        let now = timeline::capture(db, sid, "inspect", "中断核对", None)?;
        let same_roots: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM points a JOIN points b ON a.roots=b.roots WHERE a.id=? AND b.id=?)",
            params![before, now], |r|r.get(0))?;
        ensure!(same_roots, "关联项目已变化，请先核对原工作目录");
        let changes = delta(db, before, now)?;
        let mut hash = Sha256::new();
        let mut paths = Vec::new();
        let mut query = db.prepare("SELECT body,mode FROM versions JOIN recorded ON recorded.version=versions.id WHERE point=? AND root=? AND path=?")?;
        for change in &changes {
            let path = s(&change["path"]);
            hash.update(change.to_string());
            if !change["after"].is_null() {
                query.query_row(params![now, s(&change["root"]), path], |row| {
                    hash.update(Sha256::digest(row.get_ref(0)?.as_str()?.as_bytes()));
                    hash.update(row.get::<_, u32>(1)?.to_le_bytes());
                    Ok(())
                })?;
            }
            if paths.len() < 40 {
                let root = Path::new(s(&change["root"]))
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy();
                paths.push(format!("{root}/{path}"));
            }
        }
        Ok(json!({"paths":paths,"count":changes.len(),"digest":format!("{:x}",hash.finalize())}))
    })();
    db.execute_batch("ROLLBACK TO inspect_gap;RELEASE inspect_gap")?;
    result
}

// A command can pass without producing any managed edit. Compare its whole
// recorded input, even when the only later change was made outside Legato.
pub(crate) fn verify_checks(db: &Connection, sid: i64, checks: &mut [Value]) -> Result<()> {
    if checks.is_empty() {
        return Ok(());
    }
    db.execute_batch("SAVEPOINT compare_checks")?;
    let result = (|| -> Result<()> {
        let current = timeline::capture(db, sid, "inspect", "核对", None).ok();
        let mut examined = std::collections::BTreeMap::new();
        for c in checks {
            let old = c["point"].as_i64().context("缺少检查点")?;
            let stale = if let Some(stale) = examined.get(&old) {
                *stale
            } else if let Some(id) = current.filter(|p| *p != 0) {
                let same_roots:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM points a JOIN points b ON a.roots=b.roots WHERE a.id=? AND b.id=?)",params![old,id],|r|r.get(0))?;
                !same_roots || !delta(db, old, id)?.is_empty()
            } else {
                true
            };
            examined.insert(old, stale);
            c["stale"] = json!(stale);
        }
        Ok(())
    })();
    db.execute_batch("ROLLBACK TO compare_checks;RELEASE compare_checks")?;
    result
}

fn prepare_restore(
    db: &Connection,
    sid: i64,
    turn: i64,
    preview: &Value,
    keys: &Value,
) -> Result<(usize, Vec<Value>)> {
    let root = Path::new(s(&preview["root"]));
    let wanted = list(keys);
    ensure!(!wanted.is_empty(), "请先选择修改");
    ensure!(!db.query_row("SELECT EXISTS(SELECT 1 FROM writers WHERE root=?1 UNION ALL SELECT 1 FROM turns t JOIN sessions s ON s.id=t.session WHERE cwd=?1 AND t.state IN ('running','waiting'))",[root.to_str()],|r|r.get::<_,bool>(0))?,"项目仍在执行，请稍后重试");
    let mut patch = vec![];
    let mut count = 0;
    let backup = timeline::capture(db, sid, "restore", "撤销前", None)?;
    for file in list(&preview["files"]) {
        let mut content = lines(s(&file["live"]));
        let mut changed = false;
        let mut deleted = false;
        for part in list(&file["parts"])
            .iter()
            .rev()
            .filter(|h| wanted.contains(&h["key"]))
        {
            ensure!(part["conflict"] == false, "与后续修改重叠，请手动核对");
            let lo = part["from"].as_u64().context("失效的差异")? as usize;
            let hi = part["to"].as_u64().context("失效的差异")? as usize;
            deleted = part["replace"].is_null();
            content.splice(lo..hi, lines(s(&part["replace"])));
            db.execute(
                "INSERT INTO undone VALUES(?,?,?,?)",
                params![turn, root.to_str(), s(&file["path"]), part["part"].as_i64()],
            )?;
            changed = true;
            count += 1;
        }
        if changed {
            ensure!(
                list(&file["linked"]).iter().all(|k| wanted.contains(k)),
                "移动前后的文件须一起撤销"
            );
            let next = (!deleted).then(|| content.concat());
            timeline::journal(
                db,
                backup,
                root,
                s(&file["path"]),
                file["live"].as_str(),
                next.as_deref(),
            )?;
            let mut change =
                json!({"root":root,"path":file["path"],"before":file["live"],"after":next});
            if change["before"].is_null() || change["after"].is_null() {
                let mode=db.query_row("SELECT (SELECT r.mode FROM recorded r JOIN points p ON p.id=r.point WHERE r.root=?1 AND r.path=?2 AND p.turn=?3 AND p.session=?4 AND p.kind='before' ORDER BY p.id LIMIT 1), (SELECT mode FROM recorded WHERE point=?5 AND root=?1 AND path=?2)",params![root.to_str(),s(&file["path"]),turn,sid,backup],|r|Ok((r.get::<_,Option<u32>>(0)?,r.get::<_,Option<u32>>(1)?)))?;
                change["mode"] = json!(mode.0);
                change["reverseMode"] = json!(mode.1);
            }
            patch.push(change);
        }
    }
    ensure!(count == wanted.len(), "所选修改已经变化");
    // Materialize the original before removing the moved copy.
    patch.sort_by_key(|p| p["after"].is_null());
    Ok((count, patch))
}

// The caller holds the immediate transaction. Jobs queued by a retry are
// invisible to the worker until all files have passed compare-and-swap.
pub(crate) fn restore_and_commit(
    db: rusqlite::Transaction<'_>,
    sid: i64,
    turn: i64,
    request: &Value,
    all: bool,
) -> Result<usize> {
    let preview = if !all && request["only"].is_string() {
        snapshot_inner(&db, sid, turn, request["only"].as_str())?
    } else {
        snapshot(&db, sid, turn)?
    };
    ensure!(
        request["token"] == preview["token"],
        "预览后文件已变化，请重新查看差异"
    );
    if all {
        let total: usize = list(&preview["files"])
            .iter()
            .map(|f| list(&f["parts"]).len())
            .sum();
        ensure!(
            total == list(&request["keys"]).len(),
            "重新生成前需要核对全部改动"
        );
    }
    let (count, patch) = prepare_restore(&db, sid, turn, &preview, &request["keys"])?;
    let mut applied = 0;
    let result = (|| -> Result<()> {
        for change in &patch {
            timeline::apply(change, false).context("文件已变化，已停止撤销")?;
            applied += 1;
        }
        db.commit()?;
        Ok(())
    })();
    if let Err(err) = result {
        for change in patch[..applied].iter().rev() {
            timeline::apply(change, true).context("回滚中断，请核对项目")?;
        }
        return Err(err);
    }
    Ok(count)
}
pub fn action(store: &mut Store, v: &Value) -> Result<Value> {
    let sid = v["session"].as_i64().context("请选择会话")?;
    let turn = v["turn"].as_i64().context("请选择轮次")?;
    let db = store
        .db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if v["action"] == "restore" {
        let count = restore_and_commit(db, sid, turn, v, false)?;
        return Ok(json!({"count":count}));
    }
    if matches!(s(&v["action"]), "index" | "seen" | "note" | "file" | "mark") {
        let result = inspect(&db, sid, turn, v)?;
        db.commit()?;
        return Ok(result);
    }
    let mut data = snapshot(&db, sid, turn)?;
    for file in data["files"].as_array_mut().unwrap() {
        file.as_object_mut().unwrap().remove("live");
        for part in file["parts"].as_array_mut().unwrap() {
            part.as_object_mut().unwrap().remove("replace");
        }
    }
    Ok(data)
}

// A native file receipt must identify the exact transition we are recording.
// Do not infer ownership from a whole-directory diff.
pub(crate) fn full(ctx: &ContextRun<'_>) -> bool {
    ctx.job.options["access"] == "full"
        && crate::delivery::eligible(ctx)
        && !Path::new(&ctx.job.cwd).starts_with(ctx.db.home.join("scratch"))
}
fn relative<'a>(ctx: &ContextRun<'_>, path: &'a str) -> Result<&'a str> {
    let root = Path::new(&ctx.job.cwd);
    let p = Path::new(path);
    let rel = if p.is_absolute() {
        p.strip_prefix(root)?.to_str().context("文件名无效")?
    } else {
        path
    };
    workspace::validate(root, rel)?;
    Ok(rel)
}
pub struct NativeEdit {
    point: i64,
    path: String,
    prior: Option<String>,
    next: Option<String>,
}
impl NativeEdit {
    pub fn begin(ctx: &ContextRun<'_>, v: &Value) -> Result<Self> {
        ensure!(crate::delivery::eligible(ctx), "仅限主会话");
        let root = Path::new(&ctx.job.cwd);
        let args = &v["input"];
        let path = relative(ctx, s(&args["file_path"]))?;
        let prior = files::read(root, path)?;
        let read = v["name"] == "Read";
        ensure!(read || full(ctx), "写入需通过 Legato 审批");
        let next = match s(&v["name"]) {
            "Read" => None,
            "Write" => Some(args["content"].as_str().context("缺少内容")?.into()),
            "Edit" => {
                let old = args["old_string"].as_str().context("缺少原文")?;
                let new = args["new_string"].as_str().context("缺少新内容")?;
                let text = prior.as_deref().context("文件不存在")?;
                ensure!(
                    !old.is_empty()
                        && (args["replace_all"] == true || text.match_indices(old).count() == 1),
                    "请核对修改位置"
                );
                Some(text.replace(old, new))
            }
            _ => bail!("未开放的原生工具"),
        };
        ensure!(
            next.as_ref()
                .is_none_or(|s| s.len() <= workspace::LIMIT && !s.contains('\0')),
            "文件超出受管范围"
        );
        let point = if read {
            0
        } else {
            timeline::before(&ctx.db.db, ctx.job.sid, Some(ctx.job.id))?
        };
        ctx.event(
            "action",
            &json!({"label":format!("原生 {} · {path}",s(&v["name"])),"key":v["key"]}),
        )?;
        Ok(Self {
            point,
            path: path.into(),
            prior,
            next,
        })
    }
    pub fn finish(self, ctx: &ContextRun<'_>, v: &Value) -> Result<()> {
        let path = &self.path;
        let root = Path::new(&ctx.job.cwd);
        let ok = v["ok"] == true;
        if self.point != 0 && ok && self.prior != self.next && files::read(root, path)? == self.next
        {
            timeline::journal(
                &ctx.db.db,
                self.point,
                root,
                path,
                self.prior.as_deref(),
                self.next.as_deref(),
            )?;
            let body = workspace::patch(path, self.prior.as_deref(), self.next.as_deref().unwrap())
                .unwrap_or_else(|_| format!("{path} · 大型修改"));
            ctx.event("diff",&json!({"key":v["key"],"label":format!("原生写入 {path}"),"body":format!("原生写入 {path}\n{body}"),"path":path,"root":root,"ok":true}))
        } else {
            let label = if self.point == 0 {
                format!("原生读取 {path}")
            } else {
                format!("原生写入 {path} · 未确认差异")
            };
            ctx.event("tool",&json!({"key":v["key"],"label":label,"body":format!("{}\n{}",label,s(&v["body"])),"ok":ok&&self.point==0}))
        }
    }
}
pub fn codex_patch(ctx: &ContextRun<'_>, point: i64, item: &Value) -> Result<()> {
    let root = Path::new(&ctx.job.cwd);
    for edit in list(&item["changes"]) {
        let Ok(path) = relative(ctx, s(&edit["path"])) else {
            continue;
        };
        let live = files::read(root, path)?;
        let prior:Option<String>=ctx.db.db.query_row("SELECT (SELECT body FROM recorded r JOIN versions v ON v.id=r.version WHERE r.point=? AND r.root=? AND r.path=?)",params![point,ctx.job.cwd,path],|r|r.get(0))?;
        let diff = s(&edit["diff"]);
        let exact = match s(&edit["kind"]["type"]) {
            "add" => prior.is_none() && live.as_deref() == Some(diff),
            "delete" => prior.as_deref() == Some(diff) && live.is_none(),
            "update" => {
                if let (Some(a), Some(b)) = (&prior, &live) {
                    let edits = |d: &str| {
                        d.lines()
                            .filter(|l| {
                                l.starts_with(['+', '-'])
                                    && !l.starts_with("+++")
                                    && !l.starts_with("---")
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    };
                    workspace::patch(path, Some(a), b).is_ok_and(|generated| {
                        !edits(diff).is_empty() && edits(&generated) == edits(diff)
                    })
                } else {
                    false
                }
            }
            _ => false,
        };
        if exact && prior != live {
            timeline::journal(
                &ctx.db.db,
                point,
                root,
                path,
                prior.as_deref(),
                live.as_deref(),
            )?;
            emit(
                ctx,
                path,
                prior.as_deref(),
                live.as_deref().unwrap_or_default(),
            )?;
        } else {
            ctx.event(
                "tool",
                &json!({"label":format!("原生补丁 · {path} · 需核对"),"body":diff,"ok":false}),
            )?;
        }
    }
    Ok(())
}

// Transmit version facts only. Never silently attach later manual file contents.
// The original diff and process output remain in the canonical tool messages.
pub(crate) fn handoff(
    db: &Connection,
    j: &crate::db::Job,
    exclude: &Value,
    verify: bool,
) -> Result<Vec<Value>> {
    let changes=rows(db,"WITH recent AS (SELECT w.id,w.path,w.after,p.turn,row_number() OVER(PARTITION BY w.path ORDER BY w.id DESC) AS n FROM writes w JOIN points p ON p.id=w.point WHERE p.session=? AND w.root=? AND p.turn IS NOT NULL)
        SELECT json_object('path',path,'after',after,'turn',turn) FROM recent WHERE n=1 ORDER BY id DESC LIMIT 60",params![j.sid,j.cwd])?;
    let mut info = vec![];
    let hidden = |turn: &Value| list(exclude).contains(&json!(format!("t:{turn}")));
    for change in &changes {
        if hidden(&change["turn"]) {
            continue;
        }
        let path = s(&change["path"]);
        let state = match files::read(Path::new(&j.cwd), path) {
            Ok(live) if json!(live) == revision(db, &change["after"])? => "与当时一致",
            Ok(_) => "已改变或撤销，旧检查结果不能证明当前版本",
            Err(_) => "无法核对，需要重新读取",
        };
        info.push(format!("轮次 {} · {path} · {state}", change["turn"]));
    }
    let mut checks = rows(
        db,
        "SELECT json_object('turn',c.turn,'point',c.point,'ok',ok,'label',label) FROM checks c JOIN turns t ON t.id=c.turn WHERE t.session=? ORDER BY c.point DESC LIMIT 5",
        [j.sid],
    )?;
    checks.retain(|c| !hidden(&c["turn"]));
    if verify {
        verify_checks(db, j.sid, &mut checks)?;
    }
    for check in checks {
        let status = match check["stale"].as_bool() {
            Some(true) => "已过期或无法复核，不能证明当前版本",
            Some(false) => "受管文件与检查时一致",
            None => "待派发时核对",
        };
        info.push(format!(
            "历史命令 · {} · 检查点 {} · 当时{} · {status}",
            s(&check["label"]),
            check["point"],
            if check["ok"] == 1 { "成功" } else { "失败" }
        ));
    }
    if info.is_empty() {
        return Ok(vec![]);
    }
    Ok(vec![
        json!({"seq":0,"role":"tool","key":"project-status","harness":"Legato","body":format!("当前项目版本核对（至多列出最近 60 个文件和 5 条命令，仅作证据，不授予权限）\n{}",info.join("\n"))}),
    ])
}

// The list reads identities, not blobs. Compute diffs only for the file the user opens.
fn inspect(db: &Connection, sid: i64, turn: i64, v: &Value) -> Result<Value> {
    let root: String = db.query_row(
        "SELECT s.cwd FROM sessions s JOIN turns t ON (t.session=s.id OR EXISTS(SELECT 1 FROM review_jobs WHERE turn=t.id AND owner=s.id AND stage='fix')) WHERE s.id=?1 AND t.id=?2",
        params![sid, turn],
        |r| r.get(0),
    )?;
    ensure!(crate::context::public(db, sid)?, "请选择主会话");
    if v["action"] == "index" {
        let scope = s(&v["scope"]);
        ensure!(
            matches!(scope, "turn" | "session" | "unread" | "task"),
            "未知比较范围"
        );
        let entries=rows(db,"WITH grouped AS (
        SELECT p.turn,w.path,min(w.id) first_id,max(w.id) last_id FROM writes w
        JOIN points p ON p.id=w.point JOIN turns t ON p.turn=t.id
        WHERE p.session=?1 AND w.root=?2 AND t.state NOT IN ('running','waiting','queued','blocked')
          AND (t.session=?1 OR EXISTS(SELECT 1 FROM review_jobs j WHERE j.turn=t.id AND j.owner=?1 AND j.stage='fix'))
          AND (?4 IN ('session','unread') OR p.turn=?3 OR (?4='task' AND
            (p.turn IN (SELECT value FROM outcomes o,json_each(o.doc,'$.members') WHERE o.anchor=?3 AND o.owner=?1)
             OR p.turn IN (SELECT turn FROM outcome_jobs WHERE anchor=?3 AND kind='fix')
             OR p.turn IN (SELECT j.turn FROM review_jobs j JOIN reviews r ON j.review=r.id WHERE r.origin=?3 AND j.stage='fix'))))
        GROUP BY p.turn,w.path)
        SELECT json_object('path',g.path,'turn',g.turn,'written',g.last_id,'prior',x.prior,'after',y.after,
          'seen',coalesce(m.kept,0),'harness',t.harness,'child',t.session!=?1)
        FROM grouped g JOIN writes x ON x.id=g.first_id JOIN writes y ON y.id=g.last_id JOIN turns t ON t.id=g.turn
        LEFT JOIN diff_marks m ON m.turn=g.turn AND m.root=?2 AND m.path=g.path AND m.written=g.last_id AND m.part=-1
        WHERE x.prior IS NOT y.after AND (?4!='unread' OR coalesce(m.kept,0)=0) ORDER BY g.last_id DESC",params![sid,root,turn,scope])?;
        return Ok(json!({"entries":entries,"root":root}));
    }
    let name = s(&v["path"]);
    let written = v["written"].as_i64().context("缺少版本")?;
    let (prior,after):(Option<i64>,Option<i64>)=db.query_row("SELECT (SELECT w1.prior FROM writes w1 JOIN points p1 ON p1.id=w1.point WHERE p1.session=?1 AND p1.turn=?2 AND w1.root=?3 AND w1.path=?4 ORDER BY w1.id LIMIT 1),w.after FROM writes w JOIN points p ON p.id=w.point WHERE p.session=?1 AND p.turn=?2 AND w.root=?3 AND w.path=?4 AND w.id=?5 AND w.id=(SELECT max(x.id) FROM writes x JOIN points y ON x.point=y.id WHERE y.session=?1 AND y.turn=?2 AND x.root=?3 AND x.path=?4)",params![sid,turn,root,name,written],|r|Ok((r.get(0)?,r.get(1)?))).context("文件版本已变化，请刷新")?;
    if v["action"] == "note" {
        let body = s(&v["body"]);
        let line = v["line"].as_i64().unwrap_or(1);
        let side = v["side"].as_str().unwrap_or("new");
        ensure!(
            matches!(side, "old" | "new") && (1..=200000).contains(&line) && body.len() <= 16000,
            "请核对行号和评论长度"
        );
        db.execute(
            "INSERT OR REPLACE INTO diff_notes VALUES(?,?,?,?,?,?,?)",
            params![turn, root, name, written, line, body, side],
        )?;
        return Ok(json!({"saved":true}));
    }
    let mut preview = snapshot_inner(db, sid, turn, Some(name))?;
    let mut file = list(&preview["files"])
        .iter()
        .find(|f| f["path"] == name)
        .cloned()
        .unwrap_or(Value::Null);
    let mark = |name: &str, written: i64, part: i64| -> Result<()> {
        ensure!(v["value"].is_boolean(), "缺少决定");
        db.execute("INSERT INTO diff_marks(turn,root,path,written,part,kept) VALUES(?,?,?,?,?,?) ON CONFLICT(turn,root,path,written,part) DO UPDATE SET kept=excluded.kept,at=unixepoch()",params![turn,root,name,written,part,v["value"].as_bool()])?;
        Ok(())
    };
    match s(&v["action"]) {
        "seen" => mark(name, written, -1)?,
        "mark" => {
            ensure!(v["token"] == preview["token"], "文件或选择已变化，请刷新");
            let part = list(&file["parts"])
                .iter()
                .find(|p| p["key"] == v["key"])
                .context("该修改已撤销")?;
            ensure!(
                v["value"] == false || part["conflict"] == false,
                "存在后续重叠修改，请先核对"
            );
            // Moving a file is one decision, including when reviewed from the destination.
            let linked = list(&file["linked"]);
            for target in list(&preview["files"]) {
                for h in list(&target["parts"]) {
                    if h["key"] == part["key"] || linked.contains(&h["key"]) {
                        mark(
                            s(&target["path"]),
                            target["written"].as_i64().context("无效版本")?,
                            h["part"].as_i64().context("无效修改")?,
                        )?;
                    }
                }
            }
        }
        _ => {}
    }
    let a = revision(db, &json!(prior))?;
    let b = revision(db, &json!(after))?;
    // A cumulative view compares endpoints only. Never grant undo rights to
    // intermediate edits, which may include changes made by another user.
    let cumulative = if let Some(first) = v["first"].as_i64().filter(|i| *i < written) {
        let earliest:Option<i64>=db.query_row("SELECT prior FROM writes w JOIN points p ON p.id=w.point WHERE p.session=?1 AND w.root=?2 AND w.path=?3 AND p.turn=?4 ORDER BY w.id LIMIT 1", params![sid,root,name,v["firstTurn"].as_i64()],|r|r.get(0))?;
        ensure!(db.query_row("SELECT EXISTS(SELECT 1 FROM writes w JOIN points p ON p.id=w.point WHERE p.session=? AND w.root=? AND w.path=? AND w.id=? AND p.turn=?)",params![sid,root,name,first,v["firstTurn"].as_i64()],|r|r.get::<_,bool>(0))?,"比较起点已变化");
        json!({"before":s(&revision(db,&json!(earliest))?),"turn":v["firstTurn"]})
    } else {
        Value::Null
    };
    let patch = workspace::patch(name, a.as_str(), s(&b))
        .unwrap_or_else(|_| "文件为空或差异超出预览范围".to_string());
    let notes = rows(
        db,
        "SELECT json_object('line',line,'side',side,'body',body) FROM diff_notes WHERE turn=? AND root=? AND path=? AND written=?",
        params![turn, root, name, written],
    )?;
    let mut parts = file["parts"].take();
    if parts.is_null() {
        parts = json!([]);
    }
    for part in parts.as_array_mut().unwrap() {
        part.as_object_mut().unwrap().remove("replace");
    }
    Ok(
        json!({"path":name,"cumulative":cumulative,"token":preview["token"].take(),"patch":patch,"before":s(&a),"after":s(&b),"linked":file["linked"],"undone":file["undone"],"manual":file["manual"],"note":notes.first(),"parts":parts,"version":after.or(prior),"removed":after.is_none()}),
    )
}
