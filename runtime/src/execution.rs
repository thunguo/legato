//! Project command policy. A display string never goes through a shell.
use crate::{
    adapter::ContextRun,
    db::{Store, rows},
    hub::s,
    transport::Process,
    workspace,
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Instant,
};

pub(crate) fn argv(line: &str) -> Result<Vec<String>> {
    ensure!(
        line.len() <= 4096
            && !line.contains(char::is_control)
            && !line.contains([';', '|', '&', '<', '>', '`', '$']),
        "只支持单条命令和明确参数，不支持 Shell 组合或展开"
    );
    let args = shlex::split(line).context("命令引号未闭合")?;
    let exe = args.first().context("缺少命令")?;
    ensure!(
        !exe.starts_with(['-', '.'])
            && exe
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-+".contains(c)),
        "请使用 PATH 中的程序名"
    );
    ensure!(
        !matches!(
            exe.to_ascii_lowercase().as_str(),
            "git"
                | "git.exe"
                | "gh"
                | "glab"
                | "sudo"
                | "su"
                | "env"
                | "bash"
                | "zsh"
                | "sh"
                | "fish"
                | "osascript"
                | "open"
                | "ssh"
                | "rm"
                | "rmdir"
                | "xargs"
                | "exec"
        ) || matches!(line, "git diff" | "git status --short"),
        "请使用独立的 Git 权限或手动终端"
    );
    Ok(args)
}

pub(crate) fn program(line: &str, args: &[String]) -> Result<Command> {
    if let Ok(c) = workspace::program(line) {
        return Ok(c);
    }
    let mut c = Command::new(crate::adapter::executable(&args[0])?);
    c.args(&args[1..]);
    workspace::environment(&mut c);
    Ok(c)
}
fn feed(h: &mut Sha256, b: &[u8]) {
    h.update(b.len().to_le_bytes());
    h.update(b)
}
// Bind common project runners to their actual scripts and manifests, including
// subpackages. Fail closed on an unreadable or unbounded input set.
pub(crate) fn digest(root: &Path, dir: &Path, cmd: &Command) -> Result<String> {
    let mut h = Sha256::new();
    for p in [root, dir, Path::new(cmd.get_program())] {
        let real = p.canonicalize()?;
        feed(&mut h, real.as_os_str().as_encoded_bytes());
        let m = real.metadata()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            h.update(m.dev().to_le_bytes());
            h.update(m.ino().to_le_bytes());
        }
        if m.is_file() {
            h.update(m.len().to_le_bytes());
            feed(&mut h, format!("{:?}", m.modified()?).as_bytes())
        }
    }
    let mut stack = vec![root.to_owned()];
    let (mut count, mut size) = (0, 0);
    // A script passed to an interpreter need not have a conventional suffix
    // or live in a scripts directory. Also cover --config=relative/path.
    for raw in cmd.get_args() {
        let arg = raw.to_str().context("参数编码不支持")?;
        let arg = if arg.starts_with('-') {
            let Some((_, value)) = arg.split_once('=') else {
                continue;
            };
            value
        } else {
            arg
        };
        let rel = Path::new(arg);
        ensure!(
            !rel.is_absolute()
                && !rel
                    .components()
                    .any(|c| c == std::path::Component::ParentDir),
            "仅可记住项目内的命令参数"
        );
        let path = dir.join(rel);
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        ensure!(path.canonicalize()? == path, "命令参数路径不支持链接");
        if meta.is_dir() {
            continue;
        }
        ensure!(meta.is_file(), "命令参数不是普通文件");
        size += meta.len();
        ensure!(size <= 48 * 1024 * 1024, "参数文件超出复核范围");
        feed(&mut h, path.as_os_str().as_encoded_bytes());
        feed(&mut h, &fs::read(&path)?);
    }
    while let Some(d) = stack.pop() {
        ensure!(d.canonicalize()? == d, "脚本目录变化");
        let mut entries = fs::read_dir(&d)?.collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            count += 1;
            ensure!(count <= 20000, "项目较大，仅可单次授权");
            let path = e.path();
            let name = path
                .file_name()
                .unwrap()
                .to_str()
                .context("路径编码不支持")?;
            if matches!(
                name,
                ".git"
                    | "node_modules"
                    | "target"
                    | "build"
                    | "dist"
                    | ".nsh"
                    | ".venv"
                    | "__pycache__"
                    | "Pods"
                    | "DerivedData"
            ) {
                continue;
            }
            let ty = e.file_type()?;
            if ty.is_dir() {
                stack.push(path);
                continue;
            }
            if !(matches!(
                name,
                "Makefile"
                    | "Justfile"
                    | "nsh.lock"
                    | "Cargo.lock"
                    | "pnpm-lock.yaml"
                    | ".npmrc"
                    | "yarn.lock"
                    | "Dockerfile"
                    | "GNUmakefile"
                    | "makefile"
                    | "go.mod"
                    | "go.sum"
                    | "uv.lock"
                    | "pom.xml"
            ) || matches!(
                path.extension().and_then(|s| s.to_str()),
                Some(
                    "sh" | "bash"
                        | "mk"
                        | "zsh"
                        | "ts"
                        | "tsx"
                        | "mts"
                        | "cts"
                        | "jsx"
                        | "kts"
                        | "js"
                        | "cjs"
                        | "mjs"
                        | "py"
                        | "rb"
                        | "toml"
                        | "json"
                        | "yaml"
                        | "yml"
                        | "gradle"
                        | "swift"
                )
            ) || name == "build.rs"
                || path
                    .strip_prefix(root)?
                    .components()
                    .any(|c| c.as_os_str() == "scripts"))
            {
                continue;
            }
            ensure!(ty.is_file(), "关联脚本不支持链接");
            size += e.metadata()?.len();
            ensure!(size <= 48 * 1024 * 1024, "脚本超过复核范围");
            feed(&mut h, path.as_os_str().as_encoded_bytes());
            feed(&mut h, &fs::read(path)?);
        }
    }
    Ok(format!("{:x}", h.finalize()))
}
pub(crate) fn grant(
    db: &Connection,
    root: &str,
    dir: &str,
    sid: i64,
    args: &str,
    digest: &str,
) -> Result<Option<i64>> {
    Ok(db.query_row("SELECT id FROM command_grants WHERE root=? AND cwd=? AND scope IN (0,?) AND argv=? AND digest=? ORDER BY scope DESC LIMIT 1",params![root,dir,sid,args,digest],|r|r.get(0)).optional()?)
}
pub fn manage(store: &Store, v: &Value) -> Result<Value> {
    let sid = v["session"].as_i64().context("请选择会话")?;
    let db = &store.db;
    let root: String = db.query_row("SELECT cwd FROM sessions WHERE id=?", [sid], |r| r.get(0))?;
    if let Some(id) = v["revoke"].as_i64() {
        ensure!(
            db.execute(
                "DELETE FROM command_grants WHERE root=? AND scope IN (0,?) AND id=?",
                params![root, sid, id]
            )? == 1,
            "授权已经变化"
        );
    }
    Ok(Value::Array(rows(
        db,
        "SELECT json_object('id',id,'dir',cwd,'session',scope,'command',label) FROM command_grants WHERE root=? AND scope IN (0,?) ORDER BY id DESC",
        params![root, sid],
    )?))
}
pub fn run(
    ctx: &mut ContextRun<'_>,
    p: &mut Process,
    key: &str,
    line: &str,
    rel: &str,
) -> Result<(bool, String)> {
    let (command, field) = prepare(ctx, line, rel)?;
    let answer = field
        .map(|f| workspace::decide(ctx, p, key, f))
        .transpose()?;
    command.finish(ctx, p, key, answer.as_ref())
}

// Preserve the command and digest that were shown to the user. The owning
// connection supplies the answer without a nested wait on the Codex stream.
pub(crate) struct CommandTask {
    line: String,
    dir: PathBuf,
    args: Vec<String>,
    encoded: String,
    cmd: Command,
    stamp: Option<String>,
    saved: Option<i64>,
    remember: bool,
}

pub(crate) fn prepare(
    ctx: &ContextRun<'_>,
    line: &str,
    rel: &str,
) -> Result<(CommandTask, Option<Value>)> {
    let access = s(&ctx.job.options["access"]);
    ensure!(
        matches!(access, "ask" | "full" | "auto") && !ctx.job.plan_mode,
        "只读权限，未启动命令"
    );
    let root = &ctx.job.cwd;
    let sid = ctx.job.sid;
    let dir = if rel == "." || rel.is_empty() {
        PathBuf::from(root)
    } else {
        workspace::validate(Path::new(root), rel)?
    };
    ensure!(dir.is_dir() && dir.canonicalize()? == dir, "工作目录已变化");
    let cwd = dir.to_str().context("目录编码无效")?;
    let args = argv(line)?;
    let encoded = json!(args).to_string();
    let cmd = program(line, &args)?;
    let stamp = digest(Path::new(root), &dir, &cmd).ok();
    let remember = stamp.is_some()
        && matches!(
            args[0].as_str(),
            "cargo"
                | "npm"
                | "pnpm"
                | "yarn"
                | "nsh"
                | "swift"
                | "go"
                | "make"
                | "pytest"
                | "ruff"
                | "rustfmt"
                | "vitest"
                | "gradle"
                | "mvn"
                | "bun"
                | "deno"
                | "python3"
                | "node"
        )
        && !args.iter().any(|s| {
            matches!(
                s.as_str(),
                "-e" | "-c" | "--eval" | "exec" | "dlx" | "publish" | "deploy"
            ) || s.contains("../")
                || s.starts_with('/')
        });
    if let Some(current) = &stamp {
        ctx.db.db.execute("DELETE FROM command_grants WHERE root=? AND cwd=? AND scope IN (0,?) AND argv=? AND digest<>?",params![root,cwd,sid,encoded,current])?;
    }
    let saved = if remember {
        grant(
            &ctx.db.db,
            root,
            cwd,
            sid,
            &encoded,
            stamp.as_ref().unwrap(),
        )?
    } else {
        None
    };
    let field = if access != "full" && saved.is_none() {
        let options = if remember {
            vec!["仅允许本次", "本次会话允许", "此项目始终允许", "拒绝"]
        } else {
            vec!["仅允许本次", "拒绝"]
        };
        let scope = if remember {
            "仅匹配当前目录、程序和参数。脚本变化后会重新询问。"
        } else {
            "此命令仅可单次批准。"
        };
        let f = json!({
            "kind":"command", "id":"decision", "question":format!("允许运行 {line} 吗？"),
            "project":root, "cwd":cwd, "argv":args,
            "patch":format!("项目脚本可能写入文件或访问网络。{scope}"),
            "options":options.iter().map(|label|json!({"label":label})).collect::<Vec<_>>(),
            "free":false, "multi":false
        });
        Some(f)
    } else {
        None
    };
    Ok((
        CommandTask {
            line: line.to_owned(),
            dir,
            args,
            encoded,
            cmd,
            stamp,
            saved,
            remember,
        },
        field,
    ))
}

impl CommandTask {
    pub(crate) fn finish(
        self,
        ctx: &mut ContextRun<'_>,
        p: &mut Process,
        key: &str,
        answer: Option<&Value>,
    ) -> Result<(bool, String)> {
        ctx.check()?;
        let Self {
            line,
            dir,
            args,
            encoded,
            cmd,
            stamp,
            saved,
            remember,
        } = self;
        let line = line.as_str();
        let root = &ctx.job.cwd;
        let sid = ctx.job.sid;
        let access = s(&ctx.job.options["access"]);
        let cwd = dir.to_str().context("目录编码无效")?;
        let mut keep = None;
        if access != "full" && saved.is_none() {
            let answer = answer.context("缺少命令授权")?;
            match s(&answer["decision"][0]) {
                "仅允许本次" => {}
                "本次会话允许" if remember => keep = Some(sid),
                "此项目始终允许" if remember => keep = Some(0),
                _ => bail!("用户拒绝了本次操作。{}", s(&answer["feedback"])),
            }
        }
        crate::workflow::exclusive(ctx, "*", |ctx| {
            let point = crate::timeline::before(&ctx.db.db, sid, Some(ctx.job.id))?;
            let now = program(line, &args)?;
            ensure!(
                now.get_program() == cmd.get_program()
                    && stamp == digest(Path::new(root), &dir, &now).ok(),
                "命令或脚本已经变化，请重新申请"
            );
            if let Some(id) = saved {
                ensure!(
                    grant(
                        &ctx.db.db,
                        root,
                        cwd,
                        sid,
                        &encoded,
                        stamp.as_ref().unwrap()
                    )? == Some(id),
                    "命令授权已撤销，请重新申请"
                );
            }
            if let Some(scope) = keep {
                ctx.db.db.execute("INSERT OR REPLACE INTO command_grants(root,cwd,scope,argv,label,digest) VALUES(?,?,?,?,?,?)",params![root,cwd,scope,encoded,line,stamp])?;
            }
            ctx.check()?;
            let source = if access == "full" {
                "仅本轮完全访问"
            } else if saved.is_some() {
                "复用命令授权"
            } else if keep == Some(0) {
                "项目授权"
            } else if keep.is_some() {
                "会话授权"
            } else {
                "单次批准"
            };
            let start = Instant::now();
            let mut previous = (0, 0);
            let mut tracked = false;
            let result = workspace::stream(&dir, now, |file, pid| {
                if !tracked {
                    ctx.event(
                        "process",
                        &json!({"pid":pid,"command":line,"key":key,"ended":false}),
                    )?;
                    tracked = true;
                }
                ctx.check()?;
                ensure!(p.alive()?, "执行者已断开，已停止命令");
                let len = file.metadata()?.len();
                let elapsed = start.elapsed().as_millis();
                if len != previous.0 && (previous.0 == 0 || elapsed - previous.1 >= 350) {
                    previous = (len, elapsed);
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::FileExt;
                        let mut buf = vec![0; len.min(4096) as usize];
                        file.read_exact_at(&mut buf, len.saturating_sub(4096))?;
                        ctx.db.db.execute("UPDATE events SET data=json_set(data,'$.tail',?1) WHERE id=(SELECT max(id) FROM events WHERE turn=?2 AND kind='action' AND json_extract(data,'$.key')=?3)",params![String::from_utf8_lossy(&buf),ctx.job.id,key])?;
                    }
                }
                Ok(())
            });
            if tracked {
                ctx.db.db.execute("UPDATE events SET data=json_set(data,'$.ended',json('true'),'$.ok',json(?)) WHERE turn=? AND kind='process' AND json_extract(data,'$.key')=?",params![json!(result.as_ref().ok().map(|r|r.0)),ctx.job.id,key])?;
            }
            crate::changes::observed(
                ctx,
                point,
                &format!("{line} · {cwd}"),
                result.as_ref().is_ok_and(|r| r.0),
            )?;
            result.map(|(ok, output)| (ok, format!("Legato 托管 · {source} · {cwd}\n{output}")))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_argv_no_shell_and_no_git_write() {
        assert_eq!(
            argv("nsh test --target macos App.test.tsx").unwrap(),
            ["nsh", "test", "--target", "macos", "App.test.tsx"]
        );
        assert_eq!(argv("pnpm test 'x y'").unwrap(), ["pnpm", "test", "x y"]);
        for c in [
            "git push",
            "git -C pkg commit",
            "npm test; echo unsafe",
            "env bash",
            "nsh check\nwhoami",
            "npm test $(pwd)",
            "python3 < script.py",
            "/bin/sh",
            "sh -c test",
        ] {
            assert!(argv(c).is_err(), "{c}")
        }
    }
    #[test]
    fn direct_arguments_track_extensionless_scripts_and_config_files() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().canonicalize()?;
        let script = dir.join("check");
        let conf = dir.join("config.rc");
        fs::write(&script, "first")?;
        fs::write(&conf, "a")?;
        let mut cmd = Command::new("/usr/bin/true");
        cmd.args(["./check", "--config=config.rc"]);
        let a = digest(&dir, &dir, &cmd)?;
        fs::write(&script, "second")?;
        let b = digest(&dir, &dir, &cmd)?;
        assert_ne!(a, b);
        fs::write(&conf, "b")?;
        assert_ne!(b, digest(&dir, &dir, &cmd)?);
        cmd.arg("--path=../elsewhere");
        assert!(digest(&dir, &dir, &cmd).is_err());
        Ok(())
    }

    #[test]
    fn grant_keys_cover_subdir_parameters_scripts_and_revocation() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let store = Store::open(&tmp.path().join("data"))?;
        let root = tmp.path().canonicalize()?.join("project");
        let sub = root.join("web");
        fs::create_dir_all(&sub)?;
        let path = root.to_str().unwrap();
        store.create("session", Some(&root))?;
        let cmd = Command::new("/usr/bin/true");
        fs::write(
            sub.join("package.json"),
            r#"{"scripts":{"test":"node check.js"}}"#,
        )?;
        fs::write(sub.join("check.js"), "first")?;
        let initial = digest(&root, &root, &cmd)?;
        let db = &store.db;
        let arg = "[\"pnpm\",\"run\",\"test\"]";
        db.execute("INSERT INTO command_grants(root,cwd,scope,argv,label,digest) VALUES(?1,?1,1,?2,'pnpm run test',?3)",params![path,arg,initial])?;
        let key = grant(db, path, path, 1, arg, &initial)?.unwrap();
        assert!(grant(db, path, path, 2, arg, &initial)?.is_none());
        db.execute("UPDATE command_grants SET scope=0", [])?;
        assert_eq!(grant(db, path, path, 2, arg, &initial)?, Some(key));
        assert!(grant(db, path, sub.to_str().unwrap(), 1, arg, &initial)?.is_none());
        assert!(grant(db, path, path, 1, "different", &initial)?.is_none());
        fs::write(sub.join("check.js"), "updated")?;
        assert!(grant(db, path, path, 1, arg, &digest(&root, &root, &cmd)?)?.is_none());
        manage(&store, &json!({"session":1,"revoke":key}))?;
        assert!(grant(db, path, path, 1, arg, &initial)?.is_none());
        Ok(())
    }
}
