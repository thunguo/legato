use crate::{
    db::{Job, Plan, Store},
    transport::Process,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    env,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use uuid::Uuid;

pub struct Reply {
    pub native: String,
    pub text: String,
}
pub trait Adapter {
    fn source(&self) -> Result<String>;
    fn run(&self, ctx: &mut ContextRun<'_>, plan: &Plan) -> Result<Reply>;
}
pub struct ContextRun<'a> {
    pub(crate) sessions: &'a crate::codex::Sessions,
    pub job: &'a Job,
    pub db: &'a mut Store,
    pub sent: bool,
    pub cancelled: bool,
    pub terminal_error: bool,
}
impl ContextRun<'_> {
    pub fn check(&mut self) -> Result<()> {
        if self.db.cancelled(self.job.id)? || !crate::mission::permitted(&self.db.db, self.job.id)?
        {
            self.cancelled = true;
            bail!("已撤销本次本地派发，原生进程状态需核实")
        }
        Ok(())
    }
    pub fn receive(&mut self, proc: &mut Process) -> Result<Value> {
        self.receive_turn(proc, None)
    }
    pub(crate) fn receive_turn(
        &mut self,
        proc: &mut Process,
        active: Option<(&str, &str)>,
    ) -> Result<Value> {
        let start = Instant::now();
        loop {
            self.check()?;
            ensure!(
                start.elapsed() < Duration::from_secs(300),
                "原生接口 300 秒无响应"
            );
            if let Some((native, turn)) = active
                && let Some(cmd) = crate::guidance::take(&self.db.db, self.job.id, native, turn)?
            {
                proc.send(cmd)?;
            }
            if let Some(value) = proc.poll(Duration::from_millis(150))? {
                return Ok(value);
            }
        }
    }
    pub fn event(&self, kind: &str, data: &Value) -> Result<()> {
        self.db.event(self.job.id, kind, data)
    }
    pub fn respond(
        &mut self,
        proc: &mut Process,
        key: &str,
        fields: &[Value],
        format: impl FnOnce(&Value) -> Value,
    ) -> Result<()> {
        let id = self.db.ask(self.job.id, key, fields)?;
        loop {
            self.check()?;
            ensure!(proc.alive()?, "等待答复期间原生进程退出");
            if let Some(answer) = self.db.submission(id)? {
                self.check()?;
                proc.send(format(&answer))?;
                return self.db.forwarded(self.job.id, id);
            }
            proc.while_waiting(key)?;
        }
    }
}

pub fn executable(name: &str) -> Result<PathBuf> {
    let key = format!("LEGATO_{}", name.to_uppercase());
    if let Some(path) = env::var_os(&key) {
        let p = PathBuf::from(path);
        ensure!(p.is_absolute() && p.is_file(), "{key} 必须是有效绝对路径");
        return Ok(p);
    }
    let exe = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    };
    let paths = env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<_> = env::split_paths(&paths)
        .filter(|p| p.is_absolute())
        .collect();
    if let Some(home) = env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join(".local/bin"))
    }
    #[cfg(target_os = "macos")]
    {
        dirs.push(PathBuf::from("/opt/homebrew/bin"));
        dirs.push(PathBuf::from("/usr/local/bin"));
    }
    for dir in dirs {
        let p = dir.join(&exe);
        if p.is_file() {
            return Ok(p);
        }
    }
    if cfg!(target_os = "macos") {
        let paired = match name {
            "agy" => Some("Antigravity"),
            "opencode" => Some("OpenCode"),
            "kimi" => Some("Kimi Code"),
            "codex" => Some("Codex"),
            "claude" => Some("Claude"),
            _ => None,
        };
        if let Some(app) = paired {
            for sub in ["Resources", "Resources/bin", "Resources/app/bin"] {
                let file = PathBuf::from(format!("/Applications/{app}.app/Contents/{sub}/{name}"));
                if file.is_file() {
                    return Ok(file);
                }
            }
        }
    }
    if name == "codex" && cfg!(target_os = "macos") {
        let p = PathBuf::from(
            "/Applications/ChatGPT.app/Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex",
        );
        if p.is_file() {
            return Ok(p);
        }
    }
    bail!("未发现 {name}，请在执行设备安装或设置 {key}")
}
pub fn source(cli: &Path, config: &str, kind: &str) -> Result<String> {
    let dir = env::var(config)
        .ok()
        .or_else(|| env::var("HOME").ok())
        .or_else(|| env::var("USERPROFILE").ok());
    Ok(json!([kind, cli.canonicalize()?, dir]).to_string())
}
pub fn bridge() -> Result<PathBuf> {
    let script = if let Some(file) = env::var_os("LEGATO_BRIDGE") {
        let path = PathBuf::from(file);
        ensure!(path.is_absolute(), "LEGATO_BRIDGE 需要绝对路径");
        path
    } else {
        let exe = env::current_exe()?;
        let dir = exe.parent().context("可执行目录不可用")?;
        if dir.ends_with("Contents/MacOS") && dir.join("legato-runtime").is_file() {
            dir.parent().unwrap().join("Resources/bridge/claude.mjs")
        } else if dir.join("bridge/claude.mjs").is_file() {
            dir.join("bridge/claude.mjs")
        } else {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("bridge/claude.mjs")
        }
    };
    ensure!(script.is_file(), "缺少 Claude SDK 桥接脚本");
    Ok(script)
}

pub struct Claude {
    pub cli: PathBuf,
    pub node: PathBuf,
    pub script: PathBuf,
}
impl Adapter for Claude {
    fn source(&self) -> Result<String> {
        source(&self.cli, "CLAUDE_CONFIG_DIR", "agent-sdk")
    }
    fn run(&self, ctx: &mut ContextRun<'_>, plan: &Plan) -> Result<Reply> {
        let id = plan
            .native
            .clone()
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let mut child = Process::start(
            std::process::Command::new(&self.node)
                .arg(&self.script)
                .current_dir(&ctx.job.cwd)
                .env_remove("NODE_OPTIONS")
                .env_remove("NODE_PATH"),
        )?;
        let greeting = ctx
            .receive(&mut child)
            .context("Claude SDK 初始化失败，请检查 Node.js 和 bridge 依赖")?;
        ensure!(
            greeting["v"] == 1 && greeting["type"] == "ready",
            "不兼容的 Claude SDK 子进程"
        );
        ctx.check()?;
        ctx.sent = true;
        let (specs, instructions) = crate::workspace::specs(ctx);
        let image_ids = crate::media::all(&plan.history, &ctx.job.options["images"]);
        let images = crate::media::inputs(&ctx.db.db, "claude", &image_ids)?;
        let native_files = !specs.is_empty() && crate::delivery::eligible(ctx);
        let mut pending = std::collections::HashMap::<String, crate::changes::NativeEdit>::new();
        child.send(json!({"nativeRead":native_files,"nativeWrite":crate::changes::full(ctx),"images":images,"specs":specs,"instructions":instructions,"model":ctx.job.options["model"],"effort":ctx.job.options["effort"],"type":"start","v":1,"id":id,"resume":plan.native.is_some(),"cli":self.cli,"prompt":plan.quoted_prompt(&ctx.job.prompt)}))?;
        loop {
            let msg = ctx.receive(&mut child)?;
            ensure!(
                msg["id"] == id && msg["v"] == 1,
                "SDK 发送了不属于本次会话的消息"
            );
            match msg["type"].as_str() {
                Some("fileBegin") => {
                    ensure!(native_files, "当前会话不支持原生文件操作");
                    let key = msg["key"].as_str().context("缺少原生调用 ID")?;
                    let answer = match crate::changes::NativeEdit::begin(ctx, &msg) {
                        Ok(state) => {
                            pending.insert(key.into(), state);
                            json!({"ok":true})
                        }
                        Err(err) => json!({"ok":false,"message":err.to_string()}),
                    };
                    child.send(json!({"type":"answer","v":1,"id":id,"key":key,"answer":answer}))?;
                }
                Some("fileEnd") => {
                    if let Some(op) = pending.remove(crate::hub::s(&msg["key"])) {
                        op.finish(ctx, &msg)?;
                    }
                }
                Some("tool") => {
                    let key = msg["key"].as_str().context("缺少工具 ID")?;
                    let result = crate::workspace::execute(
                        ctx,
                        &mut child,
                        key,
                        msg["name"].as_str().unwrap_or(""),
                        &msg["args"],
                    )?;
                    child.send(json!({"type":"answer","v":1,"id":id,"key":key,"answer":result}))?;
                }
                Some("question") => {
                    let key = msg["key"].as_str().context("缺少交互 ID")?;
                    let fields = msg["fields"].as_array().context("缺少问题")?;
                    ctx.respond(
                        &mut child,
                        key,
                        fields,
                        |answer| json!({"type":"answer","v":1,"id":id,"key":key,"answer":answer}),
                    )?;
                }
                Some("plan") => ctx.event("plan", &msg["steps"])?,
                Some("delta") => ctx.event("delta", &msg["text"])?,
                Some("accepted") => ctx.event("native", &json!(id))?,
                Some("done") => {
                    let usage = &msg["usage"];
                    if let (Some(i), Some(o)) = (
                        usage["input_tokens"].as_i64(),
                        usage["output_tokens"].as_i64(),
                    ) {
                        ctx.event("usage",&json!({"model":msg["model"],"window":msg["window"],"used":msg["used"],"total":i+o+usage["cache_creation_input_tokens"].as_i64().unwrap_or_default()+usage["cache_read_input_tokens"].as_i64().unwrap_or_default()}))?;
                    }
                    return Ok(Reply {
                        native: id,
                        text: msg["text"].as_str().context("Claude 回复为空")?.into(),
                    });
                }
                Some("error") => {
                    ctx.terminal_error = true;
                    match msg["reason"].as_str() {
                        Some("auth") => {
                            bail!("Claude Code 登录不可用，请在执行设备检查 claude auth status")
                        }
                        Some("quota") => bail!("Claude Code 账户或额度受限，请在执行设备核对"),
                        Some("model") => bail!("Claude Code 所选模型不可用，请在执行设备核对"),
                        _ => bail!("Claude 执行失败，请检查本机登录、模型和可用额度"),
                    }
                }
                _ => bail!("未知 SDK 事件"),
            }
        }
    }
}

pub fn load(h: &str) -> Result<Box<dyn Adapter>> {
    Ok(match h {
        "claude" => Box::new(Claude {
            cli: executable("claude")?,
            node: executable("node")?,
            script: bridge()?,
        }),
        "codex" => Box::new(crate::codex::Codex {
            cli: executable("codex")?,
        }),
        _ => bail!("未注册的 Harness"),
    })
}
