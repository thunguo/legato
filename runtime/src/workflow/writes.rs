use super::*;
use crate::{adapter::ContextRun, workspace};
use std::{thread, time::Duration};

// Keep the lock out of the approval UI. Every overlapping action observes the
// same FIFO ticket order, and still has to pass its optimistic content check.
pub(super) fn acquire(store: &Store, turn: i64, root: &str, path: &str) -> Result<i64> {
    let db = &store.db;
    db.execute(
        "INSERT INTO writers(turn,root,path) VALUES(?,?,?)",
        params![turn, root, path.to_lowercase()],
    )?;
    let ticket = db.last_insert_rowid();
    let result = (|| -> Result<()> {
        loop {
            ensure!(!store.cancelled(turn)?, "写入已取消");
            let busy:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM writers a JOIN writers b ON a.root=b.root AND (a.path=b.path OR a.path='*' OR b.path='*') WHERE b.ticket=? AND a.ticket<b.ticket)",[ticket],|r|r.get(0))?;
            if !busy {
                // Atomically cross the dispatch boundary with respect to an
                // apply/stop transaction. A cancelled waiter can never enter.
                ensure!(db.execute("UPDATE writers SET acquired=1 WHERE ticket=? AND EXISTS(SELECT 1 FROM turns WHERE id=writers.turn AND cancel=0)",[ticket])?==1,"写入已撤销");
                return Ok(());
            }
            thread::sleep(Duration::from_millis(80));
        }
    })();
    if let Err(e) = result {
        db.execute("DELETE FROM writers WHERE ticket=?", [ticket])?;
        return Err(e);
    }
    Ok(ticket)
}
pub(crate) fn exclusive<T>(
    ctx: &mut ContextRun<'_>,
    path: &str,
    f: impl FnOnce(&mut ContextRun<'_>) -> Result<T>,
) -> Result<T> {
    // Native full-access turns can touch more than one file between events.
    // They hold the project ticket until the native adapter has returned.
    if ctx.db.db.query_row(
        "SELECT EXISTS(SELECT 1 FROM writers WHERE turn=? AND acquired=1 AND path='*' AND root=?)",
        params![ctx.job.id, ctx.job.cwd],
        |r| r.get::<_, bool>(0),
    )? {
        ctx.check()?;
        crate::review::guard(&ctx.db.db, ctx.job.id)?;
        return f(ctx);
    }
    let ticket = acquire(ctx.db, ctx.job.id, &ctx.job.cwd, path)?;
    let result = ctx
        .check()
        .and_then(|_| crate::review::guard(&ctx.db.db, ctx.job.id))
        .and_then(|_| f(ctx));
    ctx.db
        .db
        .execute("DELETE FROM writers WHERE ticket=?", [ticket])?;
    result
}
pub(crate) fn merge_ticket(store: &Store, anchor: i64) -> Result<i64> {
    let root:String=store.db.query_row("SELECT s.cwd FROM sessions s JOIN rounds g ON g.parent=s.id WHERE g.anchor=? AND g.state='choice'",[anchor],|r|r.get(0)).context("候选已改变或暂不可用")?;
    acquire(store, anchor, &root, "*")
}

pub(crate) fn check_selection(
    db: &Connection,
    _anchor: i64,
    m: &Value,
    g: &Value,
    files: &[Value],
) -> Result<()> {
    if !g["meta"]["flow"].is_number() {
        return Ok(());
    }
    if m["kind"] == "review" {
        bail!("审查结果仅供参考，请选择实现方案")
    }
    let writable = arr(&g["meta"]["team"]).iter().any(|p| p["access"] == "ask");
    ensure!(
        !writable || !files.is_empty(),
        "本节点要求实际修改，请追问或选择有补丁的方案"
    );
    if g["meta"]["strict"] == true {
        let passed=db.query_row("SELECT json_extract(data,'$.ok') FROM events WHERE turn=? AND kind='tool' AND json_extract(data,'$.workflowCheck')=1 ORDER BY id DESC LIMIT 1",[id(&m["turn"])],|r|r.get::<_,bool>(0)).optional()?;
        ensure!(passed == Some(true), "必须取得本次检查的通过回执才能合入");
    }
    Ok(())
}
pub(crate) fn post_check(ctx: &mut ContextRun<'_>) -> Result<Option<String>> {
    let direct = ctx.job.options["check"].as_str();
    let candidate:Option<String>=ctx.db.db.query_row("SELECT json_extract(g.meta,'$.command') FROM members m JOIN rounds g ON g.anchor=m.anchor WHERE m.session=? AND m.kind!='review' AND json_extract(g.meta,'$.command') IS NOT NULL",[ctx.job.sid],|r|r.get(0)).optional()?;
    let Some(line) = direct
        .or(candidate.as_deref())
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
    else {
        return Ok(None);
    };
    if ctx.job.options["deliveryBatch"] == true {
        return crate::mission::delivery::batch(ctx).map(Some);
    }
    ensure!(graph::valid_command(&line), "检查命令不在允许列表内");
    let field = json!({"kind":"command","id":"decision","question":format!("是否运行 {line}？"),"cwd":ctx.job.cwd,"patch":if candidate.is_some(){"在候选副本检查，可能执行项目脚本。"}else{"在当前目录执行可信项目脚本，可能修改文件或使用网络。"},"options":[{"label":"批准"},{"label":"拒绝"}],"free":false,"multi":false});
    let t = ctx.job.id;
    let pre = crate::automation::grants::granted(&ctx.db.db, t, "command", &line)?;
    let managed: bool = ctx.db.db.query_row(
        "SELECT EXISTS(SELECT 1 FROM mission_steps WHERE turn=?)",
        [t],
        |r| r.get(0),
    )?;
    let stamp = || -> Result<String> {
        let root = Path::new(&ctx.job.cwd);
        crate::execution::digest(root, root, &workspace::program(&line)?)
    };
    let before = if managed { Some(stamp()?) } else { None };
    let approved = if pre {
        true
    } else {
        let q = ctx.db.ask(t, &format!("flow-check-{t}"), &[field])?;
        loop {
            ctx.check()?;
            if let Some(a) = ctx.db.submission(q)? {
                ctx.db.forwarded(t, q)?;
                break a["decision"][0] == "批准";
            }
            thread::sleep(Duration::from_millis(100));
        }
    };
    let (ok, output) = if approved {
        if let Some(previous) = before {
            ensure!(stamp()? == previous, "检查脚本或命令已变化，请重新授权");
            crate::mission::guard(&ctx.db.db, t)?;
        }
        let run = exclusive(ctx, "*", |ctx| {
            let root = Path::new(&ctx.job.cwd);
            crate::outcomes::guard(&ctx.db.db, t)?;
            let program = workspace::program(&line)?;
            if candidate.is_none() && !pre {
                crate::timeline::before(&ctx.db.db, ctx.job.sid, Some(t))?;
            }
            if pre {
                return crate::automation::grants::command(ctx, &line, program);
            }
            let cmd = if candidate.is_some() {
                workspace::candidate_command(root, program)?
            } else {
                program
            };
            workspace::run(root, cmd, || ctx.check())
        });
        run.unwrap_or_else(|e| (false, e.to_string()))
    } else {
        (false, "用户拒绝检查，未执行".to_owned())
    };
    let empty = ok && crate::outcomes::empty_suite(&line, &output);
    let body = format!(
        "运行 {line} · {}\n{output}",
        if empty {
            "未发现用例"
        } else if ok {
            "通过"
        } else {
            "未通过"
        }
    );
    ctx.event(if direct.is_some(){"check"}else{"tool"},&json!({"key":format!("check-{t}"),"workflowCheck":true,"label":format!("运行 {line}"),"ok":ok,"empty":empty,"body":body}))?;
    if direct.is_some() {
        ensure!(approved, "检查被拒绝，未执行");
    }
    Ok(Some(body))
}
