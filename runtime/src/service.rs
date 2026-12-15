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
        ensure!(Path::new(&job.cwd).is_dir(), "原工作目录不可用");
        if job.options["check"].is_string() {
            let output = crate::workflow::post_check(&mut ctx)?.context("缺少命令结果")?;
            ctx.check()?;
            return ctx.db.commit(job, "local", "local-check", &output);
        }
        let adapter = adapter::load(&job.harness)?;
        let source = adapter.source()?;
        let plan = ctx.db.plan(job, &source)?;
        let reply = adapter.run(&mut ctx, &plan)?;
        ctx.check()?;
        crate::workflow::post_check(&mut ctx)?;
        ctx.check()?;
        ctx.db.commit(job, &source, &reply.native, &reply.text)
    })();
    if let Err(err) = result {
        let state = if ctx.sent && !ctx.terminal_error {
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
        Ok(()) => false,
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
