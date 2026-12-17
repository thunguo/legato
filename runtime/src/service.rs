use crate::{
    adapter::{self, ContextRun},
    codex::Sessions,
    db::{Job, Store},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{fs::File, path::Path, sync::Arc, thread, time::Duration};

pub(crate) fn lock(home: &Path) -> Result<File> {
    Ok(File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(home.join("worker.lock"))?)
}
fn worker(db: &mut Store, job: &Job, sessions: &Sessions) -> Result<()> {
    let mut job = job.clone();
    let auto = job.harness == "auto" || job.options["route"].is_object();
    if auto && crate::mission::bound(&db.db, job.id)? {
        return db.end(
            job.id,
            "failed",
            "本次运行已绑定执行者，不能自动改派",
            false,
        );
    }
    if auto {
        let route = crate::hub::recommend(
            &db.db,
            &job.cwd,
            &job.prompt,
            job.options["access"].as_str().unwrap_or("read"),
        );
        let rec = match route {
            Ok(v) => v,
            Err(err) => return db.end(job.id, "failed", &err.to_string(), false),
        };
        let target = job.options["route"]["id"]
            .as_str()
            .unwrap_or(crate::hub::s(&rec["id"]))
            .to_owned();
        if !crate::hub::list(&rec["eligible"])
            .iter()
            .any(|x| x == &target)
            || (!job.options["route"]["rev"].is_null() && job.options["route"]["rev"] != rec["rev"])
        {
            return db.end(job.id, "failed", "推荐已过期，请核对后重发", false);
        }
        job.harness = target;
        let route = if job.options["route"].is_object() {
            job.options["route"].clone()
        } else {
            rec
        };
        job.options["route"] = route.clone();
        save_route(db, &job, &route)?;
    }
    if !crate::hub::s(&job.options["profile"]).is_empty() {
        let config = crate::hub::effective(&db.db, &job.cwd)?;
        let Some(p) = crate::hub::list(&config["doc"]["profiles"])
            .iter()
            .find(|p| p["name"] == job.options["profile"] && p["target"] == job.harness)
        else {
            return db.end(job.id, "failed", "执行者配置已变更，请重新选择", false);
        };
        for k in ["model", "effort"] {
            // The composer resolves a profile when it is selected. An explicit
            // empty value means the user switched back to the tool default.
            if job.options["modelSelected"] != true && crate::hub::s(&job.options[k]).is_empty() {
                job.options[k] = p[k].clone();
            }
        }
        db.db.execute(
            "UPDATE run_options SET settings=? WHERE turn=?",
            rusqlite::params![job.options, job.id],
        )?;
    }
    attempt(db, &job, sessions, auto)
}
fn save_route(db: &mut Store, job: &Job, route: &Value) -> Result<()> {
    let tx = db.db.transaction()?;
    tx.execute(
        "UPDATE turns SET harness=? WHERE id=?",
        rusqlite::params![job.harness, job.id],
    )?;
    tx.execute(
        "UPDATE run_options SET settings=? WHERE turn=?",
        rusqlite::params![job.options, job.id],
    )?;
    tx.execute(
        "INSERT INTO events(turn,kind,data) VALUES(?,'routing',?)",
        rusqlite::params![job.id, route],
    )?;
    tx.commit()?;
    Ok(())
}
fn attempt(db: &mut Store, job: &Job, sessions: &Sessions, auto: bool) -> Result<()> {
    let mut ctx = ContextRun {
        sessions,
        job,
        db,
        sent: false,
        cancelled: false,
        terminal_error: false,
    };
    let result = (|| -> Result<()> {
        ctx.check()?;
        crate::mission::guard(&ctx.db.db, job.id)?;
        crate::review::guard(&ctx.db.db, job.id)?;
        crate::outcomes::guard(&ctx.db.db, job.id)?;
        ensure!(Path::new(&job.cwd).is_dir(), "原工作目录不可用");
        if job.options["check"].is_string() {
            let output = crate::workflow::post_check(&mut ctx)?.context("缺少命令结果")?;
            ctx.check()?;
            return ctx.db.commit(job, "local", "local-check", &output);
        }
        let adapter: Box<dyn adapter::Adapter> = if crate::hub::native(&job.harness) {
            adapter::load(&job.harness)?
        } else {
            let a = crate::hub::ready(&ctx.db.db, &job.harness)?;
            ensure!(
                job.options["access"]
                    .as_str()
                    .is_none_or(|p| p == "read" || p == "ask" && a["protocol"] == "acp"),
                "该执行者不支持所选权限，请改用只读或逐次审批"
            );
            Box::new(crate::connectors::External(a))
        };
        let source = adapter.source()?;
        let plan = ctx.db.plan(job, &source)?;
        let reply = if crate::changes::full(&ctx) {
            crate::workflow::exclusive(&mut ctx, "*", |ctx| adapter.run(ctx, &plan))?
        } else {
            adapter.run(&mut ctx, &plan)?
        };
        ctx.check()?;
        crate::workflow::post_check(&mut ctx)?;
        ctx.check()?;
        ctx.db.db.execute(
            "INSERT OR REPLACE INTO final_replies VALUES(?,?,?,?)",
            rusqlite::params![job.id, source, reply.native, reply.text],
        )?;
        ctx.db.commit(job, &source, &reply.native, &reply.text)
    })();
    if let Err(err) = result {
        let quota = ctx.terminal_error && err.to_string().contains("额度受限");
        if quota {
            ctx.db.db.execute(
                "INSERT OR REPLACE INTO quota_limits VALUES (?,unixepoch()+900)",
                [&job.harness],
            )?;
        }
        // Only a definite refusal with no observable effects is retryable.
        // An interrupted prompt, any tool interaction, or a write-capable
        // invocation never becomes a speculative second dispatch.
        let explicit = crate::continuity::fallback(&ctx.db.db, job)?;
        let policy = crate::continuity::policy(&ctx.db.db, job.sid)?;
        let legacy = auto && policy["rev"] == 0 && !crate::mission::bound(&ctx.db.db, job.id)?;
        if (legacy || explicit.is_some()) && job.options["route"]["from"].is_null() && !ctx.cancelled && !job.plan_mode && job.options["access"].as_str().unwrap_or("read")=="read"
            && (quota || !ctx.sent && crate::hub::ready(&ctx.db.db,&job.harness).is_err())
            && !ctx.db.cancelled(job.id)?
            && !ctx.db.db.query_row("SELECT EXISTS(SELECT 1 FROM events WHERE turn=?1 AND kind IN ('action','tool','diff','delta','plan','process','interaction') UNION ALL SELECT 1 FROM questions WHERE turn=?1 UNION ALL SELECT 1 FROM guidance WHERE turn=?1)",[job.id],|r|r.get::<_,bool>(0))?{
            let cfg=crate::hub::effective(&ctx.db.db,&job.cwd)?;
            let backup=explicit.as_deref().unwrap_or_else(||crate::hub::s(&cfg["doc"]["fallback"]));
            if backup!=job.harness && !backup.is_empty() && (explicit.is_some()||job.options["route"]["fallback"]==backup && job.options["route"]["rev"]==cfg["rev"]) && crate::hub::ready(&ctx.db.db,backup).is_ok_and(|a|a["limited"]!=true){
                let mut alt=job.clone();
                alt.harness=backup.into();
                for k in ["model","effort","profile","window"]{alt.options[k]=Value::Null;}
                alt.options["route"]=json!({"id":backup,"reason":format!("{} 不可用，按独立授权切换",job.harness),"from":job.harness});
                save_route(ctx.db,&alt,&alt.options["route"])?;
                return attempt(ctx.db,&alt,sessions,false);
            }
        }
        // A local stop suppresses failover, but it does not prove that a
        // dispatched Codex turn stopped. Only its interrupt receipt does.
        let state = if ctx.sent && !ctx.terminal_error && (!ctx.cancelled || job.harness == "codex")
        {
            "unknown"
        } else if ctx.cancelled {
            "cancelled"
        } else {
            "failed"
        };
        ctx.db.end(job.id, state, &err.to_string(), ctx.sent)?;
    }
    Ok(())
}
pub fn once(store: &mut Store) -> Result<Value> {
    let lease = lock(&store.home)?;
    lease.try_lock().context("已有 Runtime 在运行")?;
    store.recover()?;
    store.tick_now()?;
    store.advance()?;
    if let Some(job) = store.claim()? {
        worker(store, &job, &Sessions::default())?;
        store.advance()?;
        store.tick_now()?;
        return store.show(job.sid);
    }
    Ok(json!({"idle":true}))
}

pub fn serve(store: &mut Store) -> Result<()> {
    let lease = lock(&store.home)?;
    lease.try_lock().context("已有 Runtime 在运行")?;
    store.recover()?;
    store.db.execute("UPDATE service SET stopping=0", [])?;
    println!("{}", json!({"state":"ready","home":store.home}));
    let sessions = Arc::new(Sessions::default());
    let mut pool: Vec<(i64, thread::JoinHandle<Result<()>>)> = Vec::new();
    let mut next_scan = std::time::Instant::now();
    loop {
        sessions.expire();
        if std::time::Instant::now() >= next_scan
            && !store
                .db
                .query_row("SELECT stopping FROM service", [], |r| r.get::<_, bool>(0))?
        {
            if let Err(e) = store.tick_now() {
                eprintln!("自动化更新失败 · {e}");
            }
            next_scan = std::time::Instant::now() + Duration::from_secs(2);
        }
        store.advance()?;
        let mut i = 0;
        while i < pool.len() {
            if pool[i].1.is_finished() {
                let (turn, h) = pool.swap_remove(i);
                if !matches!(h.join(), Ok(Ok(()))) {
                    store.end(turn, "unknown", "执行线程异常退出，请核对原生记录", true)?;
                }
            } else {
                i += 1
            }
        }
        if store
            .db
            .query_row("SELECT stopping FROM service", [], |r| r.get::<_, bool>(0))?
        {
            if pool.is_empty() {
                return Ok(());
            }
        } else if pool.len() < 4
            && let Some(job) = store.claim()?
        {
            let home = store.home.clone();
            let sessions = sessions.clone();
            pool.push((
                job.id,
                thread::spawn(move || worker(&mut Store::open(&home)?, &job, &sessions)),
            ));
            continue;
        }
        thread::sleep(Duration::from_millis(180))
    }
}
pub fn status(store: &Store, stop: bool) -> Result<Value> {
    let lease = lock(&store.home)?;
    let online = match lease.try_lock() {
        Ok(()) => {
            lease.unlock()?;
            false
        }
        Err(std::fs::TryLockError::WouldBlock) => true,
        Err(e) => return Err(e.into()),
    };
    if stop && online {
        store.db.execute("UPDATE service SET stopping=1", [])?;
    }
    let stopping = online
        && store
            .db
            .query_row("SELECT stopping FROM service", [], |r| r.get::<_, bool>(0))?;
    Ok(json!({"home":store.home,"worker":online,"draining":stopping}))
}
