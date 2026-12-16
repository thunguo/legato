//! One live App Server per recently used Legato session. A checked-out server
//! is never shared, and only a clean, completed turn can put it back.
use crate::{
    adapter::ContextRun,
    db::{Job, Plan},
    transport::Process,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
    sync::Mutex,
    time::{Duration, Instant, SystemTime},
};

const IDLE: Duration = Duration::from_secs(300);
const MAX_IDLE: usize = 3;
const HTTP_ID: &str = "legato_openai_http";

#[derive(PartialEq)]
pub(super) struct Key {
    sid: i64,
    cwd: String,
    cli: PathBuf,
    plan: bool,
    external: bool,
    full: bool,
    options: Value,
    config_versions: Vec<Option<SystemTime>>,
}
impl Key {
    pub(super) fn new(job: &Job, cli: &Path, external: bool, full: bool) -> Self {
        let local = env::var_os("CODEX_HOME")
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".codex")));
        let configs = local
            .iter()
            .flat_map(|p| [p.join("config.toml"), p.join("auth.json")])
            .chain(
                Path::new(&job.cwd)
                    .ancestors()
                    .map(|p| p.join(".codex/config.toml")),
            );
        Self {
            sid: job.sid,
            cwd: job.cwd.clone(),
            cli: cli.to_path_buf(),
            plan: job.plan_mode,
            external,
            full,
            options: job.options.clone(),
            config_versions: configs
                .map(|p| p.metadata().and_then(|m| m.modified()).ok())
                .collect(),
        }
    }
}

pub(super) struct Live {
    pub process: Process,
    pub native: String,
    pub model: Value,
    pub transport: &'static str,
    key: Key,
    pub external: bool,
    pub reusable: bool,
    since: Instant,
}
#[derive(Default)]
pub(crate) struct Sessions(Mutex<Vec<Live>>);
impl Sessions {
    fn take(&self, key: &Key, id: Option<&str>) -> Option<Live> {
        let mut cache = self.0.lock().ok()?;
        let index = cache.iter().position(|s| s.key.sid == key.sid)?;
        let mut item = cache.remove(index);
        drop(cache);
        if &item.key != key || id != Some(item.native.as_str()) || item.since.elapsed() >= IDLE {
            return None;
        }
        // Safe to reopen only here, before injecting or submitting any user material.
        if item.healthy().unwrap_or(false) {
            Some(item)
        } else {
            None
        }
    }
    pub(super) fn put(&self, mut live: Live) {
        live.since = Instant::now();
        if let Ok(mut items) = self.0.lock() {
            items.push(live);
            let old = (items.len() > MAX_IDLE).then(|| items.remove(0));
            drop(items);
            drop(old);
        }
    }
    pub(crate) fn expire(&self) {
        let Ok(mut items) = self.0.lock() else { return };
        let expired = items
            .extract_if(.., |v| {
                v.since.elapsed() >= IDLE || !v.process.alive().unwrap_or(false)
            })
            .collect::<Vec<_>>();
        drop(items);
        drop(expired);
    }
}

impl Live {
    pub(super) fn full(&self) -> bool {
        self.key.full
    }

    fn healthy(&mut self) -> Result<bool> {
        if !self.process.alive()? {
            return Ok(false);
        }
        self.process
            .send(json!({"jsonrpc":"2.0","id":7,"method":"thread/loaded/list","params":{}}))?;
        let until = Instant::now() + Duration::from_secs(1);
        while Instant::now() < until {
            let Some(msg) = self
                .process
                .poll(until.saturating_duration_since(Instant::now()))?
            else {
                return Ok(false);
            };
            if msg.get("method").is_some() {
                if msg.get("id").is_some() {
                    return Ok(false);
                }
                continue;
            }
            if msg["id"] == 7 {
                return Ok(msg["result"]["data"]
                    .as_array()
                    .is_some_and(|ids| ids.iter().any(|id| id == &self.native)));
            }
        }
        Ok(false)
    }
}

// Codex 0.172 ignores supports_websockets on the reserved 'openai' entry.
// Supply a per-thread definition instead. Keep Codex in charge of login,
// endpoint selection (including ChatGPT vs API key), and authorization.
fn prefer_http(config: &Value, native_mode: bool) -> bool {
    if native_mode || !config.is_object() {
        return false;
    }
    let profile = config["profile"].as_str().unwrap_or("");
    if !profile.is_empty() {
        return false;
    }
    let providers = &config["model_providers"];
    let default = config["model_provider"].as_str().unwrap_or("openai") == "openai";
    default && providers[HTTP_ID].is_null() && providers["openai"]["model_catalog_url"].is_null()
}

fn http_config(config: &Value, agent: &str) -> Value {
    let mut info = json!({"name":"OpenAI","wire_api":"responses","requires_openai_auth":true,
        "supports_websockets":false,"supports_standalone_web_search":true,
        "env_http_headers":{"OpenAI-Organization":"OPENAI_ORGANIZATION","OpenAI-Project":"OPENAI_PROJECT"}});
    if let Some(base) = config["openai_base_url"].as_str().filter(|s| !s.is_empty()) {
        info["base_url"] = json!(base);
    }
    if let Some(version) = agent
        .split_whitespace()
        .next()
        .and_then(|s| s.split_once('/'))
        .map(|(_, v)| v)
    {
        info["http_headers"] = json!({"version":version});
    }
    info
}

// Project access and external approval are independent. A read-only workflow
// step (unlike a regular chat with a read-only project) may not operate apps.
fn interactive(ctx: &ContextRun<'_>) -> Result<bool> {
    let job = ctx.job;
    if job.plan_mode || job.options["extract"] == true || job.options["classify"] == true {
        return Ok(false);
    }
    Ok(!ctx.db.db.query_row("SELECT EXISTS(SELECT 1 FROM auto_turns WHERE turn=?1)
        OR EXISTS(SELECT 1 FROM memory_jobs WHERE session=?2)
        OR EXISTS(SELECT 1 FROM auto_drafts WHERE session=?2)
        OR EXISTS(SELECT 1 FROM review_jobs WHERE session=?2)
        OR EXISTS(SELECT 1 FROM classifiers WHERE session=?2)
        OR EXISTS(SELECT 1 FROM consultations WHERE session=?2)
        OR (?3 AND EXISTS(SELECT 1 FROM flow_jobs j WHERE j.session=coalesce(
             (SELECT g.parent FROM members m JOIN rounds g ON g.anchor=m.anchor WHERE m.session=?2),?2)))",
        rusqlite::params![job.id,job.sid,job.options["access"].as_str().unwrap_or("read")=="read"],|r|r.get::<_,bool>(0))?)
}
fn policy(external: bool) -> Value {
    if external {
        json!({"granular":{"mcp_elicitations":true,"sandbox_approval":false,"request_permissions":false,"skill_approval":false,"rules":false}})
    } else {
        json!("never")
    }
}

pub(super) fn acquire(
    cli: &Path,
    ctx: &mut ContextRun<'_>,
    plan: &Plan,
) -> Result<(Live, bool, bool)> {
    let external = interactive(ctx)?;
    let full = external && crate::changes::full(ctx);
    let key = Key::new(ctx.job, cli, external, full);
    if let Some(s) = ctx.sessions.take(&key, plan.native.as_deref()) {
        return Ok((s, true, false));
    }
    ctx.check()?;
    let mut process = Process::start(
        Command::new(cli)
            .arg("app-server")
            .current_dir(&ctx.job.cwd),
    )?;
    let init = super::request(
        ctx,
        &mut process,
        1,
        "initialize",
        json!({"clientInfo":{"name":"legato","title":"Legato","version":env!("CARGO_PKG_VERSION")},"capabilities":{"experimentalApi":true}}),
    )?;
    process.send(json!({"jsonrpc":"2.0","method":"initialized","params":{}}))?;
    let settings = super::request(
        ctx,
        &mut process,
        6,
        "config/read",
        json!({"cwd":ctx.job.cwd,"includeLayers":false}),
    )?;
    let config = &settings["config"];
    let native_mode = env::var("LEGATO_CODEX_TRANSPORT").as_deref() == Ok("native");
    let http = prefer_http(config, native_mode);
    let mut params = json!({"cwd":ctx.job.cwd,"sandbox":"read-only","approvalPolicy":policy(external),"config":{}});
    let (specs, instructions) = crate::workspace::specs(ctx);
    if !specs.is_empty() {
        params["developerInstructions"] = json!(instructions);
        params["config"] = json!({"features.shell_tool":full});
        if full {
            // Offer native workspace tools only for this turn. Leave approvals
            // that require sandbox escalation closed; Git uses its own policy.
            params["sandbox"] = json!("workspace-write");
            params["approvalPolicy"] = json!("untrusted");
        }
        if plan.native.is_none() {
            params["dynamicTools"] = json!(specs);
        }
    }
    if ctx.job.options["model"]
        .as_str()
        .is_some_and(|s| !s.is_empty())
    {
        params["model"] = ctx.job.options["model"].clone();
    }
    let previous = if let Some(id) = &plan.native {
        params["threadId"] = json!(id);
        let read = super::request(
            ctx,
            &mut process,
            8,
            "thread/read",
            json!({"threadId":id,"includeTurns":false}),
        )?;
        ensure!(read["thread"]["id"] == *id, "Codex 历史线程不一致");
        Some(
            read["thread"]["modelProvider"]
                .as_str()
                .context("缺少 Codex 原生配置标识")?
                .to_owned(),
        )
    } else {
        None
    };
    let previous = previous.as_deref();
    let direct = http && matches!(previous, None | Some("openai" | HTTP_ID));
    if direct {
        params["modelProvider"] = json!(HTTP_ID);
        params["config"][format!("model_providers.{HTTP_ID}")] =
            http_config(config, init["userAgent"].as_str().unwrap_or(""));
    }
    let fork = match previous {
        Some("openai") if direct => true,
        Some(HTTP_ID) if !direct => {
            if !prefer_http(config, false) {
                bail!("Codex 配置已改变，请先核对提供方并重新绑定会话");
            }
            params["modelProvider"] = json!("openai");
            true
        }
        _ => false,
    };
    // Native resume cannot switch provider IDs. Fork only once on transition,
    // preserving the original thread, dynamic tools and entire native history.
    let method = if fork {
        "thread/fork"
    } else if previous.is_some() {
        "thread/resume"
    } else {
        "thread/start"
    };
    let expected_policy = params["approvalPolicy"].clone();
    let opened = super::request(ctx, &mut process, 2, method, params).map_err(|e| {
        if external && ctx.terminal_error {
            e.context("请核对 Codex 版本、配置与外部授权支持")
        } else {
            e
        }
    })?;
    ensure!(
        opened["approvalPolicy"] == expected_policy,
        "当前 Codex 配置不支持此授权，未发送任务"
    );
    let native = opened["thread"]["id"]
        .as_str()
        .context("Codex 未返回线程 ID")?
        .to_owned();
    ensure!(
        plan.native
            .as_ref()
            .is_none_or(|id| (*id != native) == fork),
        "Codex 原生会话不匹配"
    );
    let transport = if direct && opened["modelProvider"] == HTTP_ID {
        "http"
    } else {
        "native"
    };
    Ok((
        Live {
            process,
            native,
            external,
            reusable: false,
            model: opened["model"].clone(),
            transport,
            key,
            since: Instant::now(),
        },
        false,
        fork,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn http_is_scoped_and_has_no_static_credentials() {
        assert!(prefer_http(&json!({}), false));
        assert!(!prefer_http(&json!({"model_provider":"fixture"}), false));
        assert!(!prefer_http(&json!({"profile":"company"}), false));
        assert!(!prefer_http(&json!({}), true));
        assert!(!prefer_http(
            &json!({"model_providers":{(HTTP_ID):{"name":"existing"}}}),
            false
        ));
        let cfg = http_config(&json!({}), "legato/0.172.0");
        assert!(cfg.get("base_url").is_none() && cfg.get("env_key").is_none());
        assert_eq!(cfg["supports_websockets"], false);
        assert_eq!(cfg["requires_openai_auth"], true);
        assert_eq!(cfg["http_headers"]["version"], "0.172.0");
    }
}
