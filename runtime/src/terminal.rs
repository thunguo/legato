//! PTYs live only in the UI process. No keystrokes or raw transcripts enter SQLite.
use crate::db::Store;
use anyhow::{Result, bail};
use serde_json::Value;
pub fn handle(db: &Store, v: &Value) -> Result<Value> {
    #[cfg(target_os = "macos")]
    {
        mac::handle(db, v)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (db, v);
        bail!("此平台暂未接入内嵌终端")
    }
}
#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use crate::hub::s;
    use anyhow::{Context, ensure};
    use serde_json::json;
    use std::{
        collections::HashMap,
        fs::File,
        io::{Read, Write},
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::process::CommandExt,
        },
        path::PathBuf,
        process::{Child, Command},
        sync::{Arc, Mutex, OnceLock},
        thread,
    };
    use uuid::Uuid;

    struct Output {
        raw: Vec<u8>,
        offset: usize,
        prompt: usize,
    }
    struct Term {
        home: PathBuf,
        root: String,
        child: Child,
        fd: File,
        screen: Arc<Mutex<Output>>,
        epoch: usize,
        lease: Option<(i64, i64, usize)>,
        last_offer: i64,
    }
    type Pool = HashMap<String, Term>;
    static POOL: OnceLock<Mutex<Pool>> = OnceLock::new();
    const MAX: usize = 384 * 1024;
    impl Drop for Term {
        fn drop(&mut self) {
            let pg = unsafe { libc::tcgetpgrp(self.fd.as_raw_fd()) };
            if pg > 1 && pg != unsafe { libc::getpgrp() } {
                unsafe {
                    libc::kill(-pg, libc::SIGHUP);
                }
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
    impl Term {
        fn open(db: &Store, root: &str) -> Result<Self> {
            let mut master = -1;
            let mut slave = -1;
            let mut ws = libc::winsize {
                ws_col: 90,
                ws_row: 14,
                ws_xpixel: 0,
                ws_ypixel: 0,
            };
            let ok = unsafe {
                libc::openpty(
                    &mut master,
                    &mut slave,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    &mut ws,
                )
            };
            ensure!(ok == 0, "无法分配 PTY");
            let fd = unsafe { File::from_raw_fd(master) };
            let out = unsafe { File::from_raw_fd(slave) };
            unsafe {
                libc::fcntl(master, libc::F_SETFD, libc::FD_CLOEXEC);
                libc::fcntl(slave, libc::F_SETFD, libc::FD_CLOEXEC);
            }
            let mark = format!("legato-{}", Uuid::new_v4());
            let mut cmd = Command::new("/bin/zsh");
            cmd.args(["-dfi", "+o", "promptsp"])
                .current_dir(root)
                .stdin(out.try_clone()?)
                .stdout(out.try_clone()?)
                .stderr(out)
                .env("TERM", "xterm-256color")
                .env(
                    "PS1",
                    format!("%{{\x1b]0;{mark}\x07%}}%F{{cyan}}%1~%f %(!.#.❯) "),
                )
                .env("HISTFILE", "/dev/null")
                .env_remove("LEGATO_HOME")
                .env_remove("LEGATO_RUNTIME");
            unsafe {
                cmd.pre_exec(|| {
                    if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY.into(), 0) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            let mut reader = fd.try_clone()?;
            let child = cmd.spawn()?;
            drop(cmd);
            let screen = Arc::new(Mutex::new(Output {
                raw: vec![],
                offset: 0,
                prompt: 0,
            }));
            let sink = screen.clone();
            let marker = format!("{mark}\x07");
            thread::spawn(move || {
                let mut buf = [0u8; 8192];
                while let Ok(n) = reader.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    let Ok(mut out) = sink.lock() else { break };
                    let from = out.raw.len().saturating_sub(marker.len() - 1);
                    out.raw.extend_from_slice(&buf[..n]);
                    if out.raw[from..]
                        .windows(marker.len())
                        .any(|w| w == marker.as_bytes())
                    {
                        out.prompt = out.offset + out.raw.len()
                    }
                    let len = out.raw.len();
                    if len > MAX {
                        out.raw.drain(..len - MAX);
                        out.offset += len - MAX;
                    }
                }
            });
            Ok(Term {
                home: db.home.clone(),
                root: root.into(),
                child,
                fd,
                screen,
                epoch: 0,
                lease: None,
                last_offer: 0,
            })
        }
        fn state(&self) -> (i32, bool, bool) {
            let fd = self.fd.as_raw_fd();
            let mut term: libc::termios = unsafe { std::mem::zeroed() };
            let pg = unsafe { libc::tcgetpgrp(fd) };
            let visible =
                unsafe { libc::tcgetattr(fd, &mut term) } == 0 && (term.c_lflag & libc::ECHO) != 0;
            // zsh's interactive line editor also turns off ECHO. Only a fresh shell
            // prompt can be delegated; never send an answer to a foreground program.
            let shell = pg == self.child.id() as i32;
            let ready = shell && self.screen.lock().is_ok_and(|o| o.prompt > self.epoch);
            (pg, ready, !visible && !shell)
        }
        fn info(&self) -> Value {
            let pid = self.child.id().to_string();
            let dir = Command::new("/usr/sbin/lsof")
                .args(["-a", "-p", &pid, "-d", "cwd", "-Fn"])
                .output()
                .ok()
                .and_then(|o| String::from_utf8(o.stdout).ok())
                .and_then(|o| {
                    o.lines()
                        .find_map(|l| l.strip_prefix('n').map(str::to_owned))
                })
                .unwrap_or_default();
            let (pg, ready, private) = self.state();
            json!({"dir":dir,"pid":pg,"ready":ready,"private":private})
        }
        fn input(&mut self, text: &str) -> Result<()> {
            ensure!(text.len() <= 32768, "单次粘贴最多 32 KiB");
            self.lease = None;
            let out = self.screen.lock().unwrap();
            self.epoch = out.offset + out.raw.len();
            drop(out);
            self.fd.write_all(text.as_bytes())?;
            Ok(())
        }
    }
    pub(super) fn handle(db: &Store, v: &Value) -> Result<Value> {
        let op = s(&v["action"]);
        let id = s(&v["id"]);
        let root = s(&v["root"]);
        let mut all = POOL
            .get_or_init(|| Mutex::new(Pool::new()))
            .lock()
            .map_err(|_| anyhow::anyhow!("终端不可用"))?;
        if op == "new" {
            let path = crate::spaces::valid(root)?;
            ensure!(
                (!path.starts_with(&db.home) || path.starts_with(db.home.join("worktrees")))
                    && all.len() < 16,
                "请检查项目目录或关闭部分终端"
            );
            let sid = v["session"].as_i64().unwrap_or(0);
            if sid > 0 {
                ensure!(
                    crate::spaces::roots(&db.db, sid)?.iter().any(|r| r == root),
                    "项目未关联"
                )
            }
            let key = Uuid::new_v4().to_string();
            all.insert(key.clone(), Term::open(db, root)?);
            return Ok(json!(key));
        }
        let t = all
            .get_mut(id)
            .filter(|t| t.home == db.home && t.root == root)
            .context("终端已关闭")?;
        let fd = t.fd.as_raw_fd();
        match op {
            "close" => {
                all.remove(id);
            }
            "size" => {
                let ws = libc::winsize {
                    ws_col: v["cols"].as_u64().unwrap_or(80).clamp(2, 500) as u16,
                    ws_row: v["rows"].as_u64().unwrap_or(16).clamp(2, 300) as u16,
                    ws_xpixel: 0,
                    ws_ypixel: 0,
                };
                unsafe {
                    libc::ioctl(fd, libc::TIOCSWINSZ, &ws);
                }
            }
            "poll" => {
                let (pg, ready, private) = t.state();
                let done = t.child.try_wait()?.is_some();
                if done || !ready {
                    t.lease = None;
                }
                let out = t.screen.lock().unwrap();
                let cursor = v["cursor"].as_u64().unwrap_or(0) as usize;
                let start = cursor.saturating_sub(out.offset).min(out.raw.len());
                let mut bytes = &out.raw[start..];
                if let Err(e) = std::str::from_utf8(bytes)
                    && e.error_len().is_none()
                    && !done
                {
                    bytes = &bytes[..e.valid_up_to()]
                }
                let text = String::from_utf8_lossy(bytes);
                return Ok(
                    json!({"text":text,"cursor":out.offset+start+bytes.len(),"done":done,"pid":pg,"ready":ready,"private":private,"held":t.lease.is_some()}),
                );
            }
            "info" => return Ok(t.info()),
            "input" => {
                ensure!(t.lease.is_none(), "先收回控制");
                t.input(s(&v["text"]))?;
            }
            "reclaim" => t.lease = None,
            "interrupt" => {
                t.lease = None;
                t.input("\x03")?;
            }
            "bind" => {
                let info = t.info();
                ensure!(
                    info["ready"] == true && info["dir"] == root,
                    "请在项目根目录的空闲提示符处交接"
                );
                let turn = v["turn"].as_i64().context("缺少请求")?;
                let sid = v["session"].as_i64().context("缺少会话")?;
                ensure!(db.db.query_row("SELECT EXISTS(SELECT 1 FROM turns t JOIN run_options o ON o.turn=t.id JOIN sessions s ON s.id=t.session WHERE t.id=? AND t.session=? AND s.cwd=? AND json_extract(o.settings,'$.terminal')=? AND json_extract(o.settings,'$.access')='read')",rusqlite::params![turn,sid,root,id],|r|r.get::<_,bool>(0))?,"执行者与终端请求不匹配");
                ensure!(
                    t.lease.is_none() && turn > t.last_offer,
                    "请求已使用或终端仍在交接"
                );
                t.last_offer = turn;
                t.lease = Some((turn, sid, t.screen.lock().unwrap().prompt));
            }
            "accept" => {
                let (turn, sid, prompt) = t.lease.take().context("控制权已收回")?;
                ensure!(
                    v["turn"] == turn
                        && v["session"] == sid
                        && t.state().1
                        && t.screen.lock().unwrap().prompt == prompt,
                    "命令已失效"
                );
                ensure!(t.info()["dir"] == root, "目录已变化");
                let reply:String=db.db.query_row("SELECT body FROM messages m JOIN turns t ON t.id=m.turn WHERE t.id=? AND t.state='done' AND m.role='assistant'",[turn],|r|r.get(0))?;
                let requested: Value = serde_json::from_str(reply.trim())?;
                let line = s(&requested["command"]);
                ensure!(v["command"] == line, "请求与命令不匹配");
                let args = crate::execution::argv(line)?;
                // Quote every token for the interactive zsh. Never paste a raw model line.
                let safe = shlex::try_join(args.iter().map(String::as_str))?;
                if args[0] == "git" {
                    crate::workspace::program(line)?;
                } else {
                    crate::adapter::executable(&args[0])?;
                }
                t.input(&format!("command {safe}\r"))?;
            }
            _ => bail!("未知终端操作"),
        }
        Ok(json!(true))
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn real_pty_reclaim_interrupt_and_isolation() -> Result<()> {
    use serde_json::json;
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let mut db = Store::open(&root.join("state"))?;
    db.create("terminal", Some(&root))?;
    let id = handle(&db, &json!({"action":"new","session":1,"root":root}))?;
    let req = |action: &str, text: &str| json!({"action":action,"session":1,"root":root,"id":id,"text":text});
    let wait = |db: &Store, needle: &str| -> Result<()> {
        for _ in 0..100 {
            let result = handle(db, &req("poll", ""))?;
            if result["ready"] == true && result["text"].as_str().unwrap().contains(needle) {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
        bail!(
            "PTY 未返回 {needle:?}，状态 {:?}",
            handle(db, &req("info", ""))?
        )
    };
    wait(&db, "")?;
    assert_eq!(handle(&db, &req("info", ""))?["dir"], json!(root));
    handle(&db, &req("input", "printf 'HELLO%s\\n' LEGATO\r"))?;
    wait(&db, "HELLOLEGATO")?;
    let opts = json!({"access":"read","terminal":id});
    db.dispatch(1, "codex", "test", "t", false, false, &opts)?;
    let j = db.claim()?.unwrap();
    db.commit(
        &j,
        "fixture",
        "reply",
        r#"{"command":"git status --short"}"#,
    )?;
    let mut bind = req("bind", "");
    bind["turn"] = json!(j.id);
    handle(&db, &bind)?;
    assert!(handle(&db, &req("input", "hello")).is_err());
    handle(&db, &req("reclaim", ""))?;
    let next = |db: &mut Store, key: &str| -> Result<Value> {
        db.dispatch(1, "codex", "test", key, false, false, &opts)?;
        let row = db.claim()?.unwrap();
        db.commit(
            &row,
            "fixture",
            "reply",
            r#"{"command":"git status --short"}"#,
        )?;
        Ok(json!(row.id))
    };
    assert!(handle(&db, &bind).is_err());
    bind["action"] = json!("accept");
    bind["command"] = json!("git status --short");
    assert!(handle(&db, &bind).is_err());
    bind["action"] = json!("bind");
    let mut wrong = bind.clone();
    wrong["turn"] = json!(j.id + 1);
    assert!(handle(&db, &wrong).is_err());
    bind["turn"] = next(&mut db, "second")?;
    handle(&db, &bind)?;
    bind["action"] = json!("accept");
    bind["command"] = json!("git push");
    assert!(handle(&db, &bind).is_err());
    std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&root)
        .status()?;
    std::fs::write(root.join("terminal-test.txt"), "synthetic")?;
    bind["turn"] = next(&mut db, "third")?;
    bind["action"] = json!("bind");
    handle(&db, &bind)?;
    bind["action"] = json!("accept");
    bind["command"] = json!("git status --short");
    handle(&db, &bind)?;
    wait(&db, "terminal-test.txt")?;
    assert!(handle(&db, &bind).is_err());
    handle(
        &db,
        &req("input", "/bin/sh -c 'stty -echo; read value; stty echo'\r"),
    )?;
    for _ in 0..60 {
        if handle(&db, &req("poll", ""))?["private"] == true {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(35))
    }
    assert_eq!(handle(&db, &req("poll", ""))?["private"], true);
    handle(&db, &req("input", "SYNTHETIC-HIDDEN-456\r"))?;
    wait(&db, "terminal-test.txt")?;
    assert!(
        !handle(&db, &req("poll", ""))?
            .to_string()
            .contains("SYNTHETIC-HIDDEN-456")
    );
    assert!(!db.show(1)?.to_string().contains("SYNTHETIC-HIDDEN-456"));
    handle(&db, &req("input", "sleep 12\r"))?;
    std::thread::sleep(std::time::Duration::from_millis(200));
    handle(&db, &req("interrupt", ""))?;
    wait(&db, "HELLOLEGATO")?;
    assert!(!db.show(1)?.to_string().contains("HELLOLEGATO"));
    handle(&db, &req("close", ""))?;
    Ok(())
}
