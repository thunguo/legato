//! Read capabilities without starting a turn or submitting a prompt.
use crate::{
    adapter::{bridge, executable},
    hub::{list, s},
    probe::{Report, model},
    transport::Process,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

pub fn models(h: &str, home: &Path) -> Result<Value> {
    ensure!(matches!(h, "codex" | "claude"), "未知工具");
    let mut report = Report::new(Default::default());
    let cap = read(h, &executable(h)?, home, &mut report, false)?;
    Ok(cap["models"].clone())
}

pub(crate) fn probe(h: &str, cli: &Path, home: &Path, report: &mut Report) -> Result<Value> {
    read(h, cli, home, report, true)
}

fn receive(child: &mut Process, deadline: Instant) -> Result<Value> {
    ensure!(Instant::now() < deadline, "等待本机工具响应超时");
    child
        .poll(deadline.saturating_duration_since(Instant::now()))?
        .context("等待本机工具响应超时")
}

fn rpc(
    child: &mut Process,
    deadline: Instant,
    id: i32,
    method: &str,
    params: Value,
) -> Result<Value> {
    child.send(json!({"id":id,"method":method,"params":params}))?;
    loop {
        let msg = receive(child, deadline)?;
        if msg["id"] != id || msg.get("method").is_some() {
            continue;
        }
        if !msg["error"].is_null() {
            if matches!(msg["error"]["code"].as_i64(), Some(401 | -32000)) {
                bail!("Codex 需要登录")
            }
            bail!("Codex 拒绝了 {method} 请求")
        }
        return msg
            .get("result")
            .filter(|r| r.is_object())
            .cloned()
            .context("Codex 响应格式无效");
    }
}

fn mask_email(email: &Value) -> String {
    let Some((local, domain)) = s(email).split_once('@') else {
        return String::new();
    };
    if local.is_empty()
        || domain.is_empty()
        || domain.len() > 100
        || !domain
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
    {
        return String::new();
    }
    format!("{}•••@{}", local.chars().next().unwrap(), domain)
}

fn read(h: &str, cli: &Path, home: &Path, report: &mut Report, check: bool) -> Result<Value> {
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut cap = json!({"state":"ready","protocol":"native"});
    let mut models = vec![];
    if h == "claude" {
        report.begin("environment", "node / @anthropic-ai/claude-agent-sdk");
        let node = executable("node").context("未找到 Node.js")?;
        let script = bridge()?;
        ensure!(
            script
                .parent()
                .unwrap()
                .join("node_modules/@anthropic-ai/claude-agent-sdk/package.json")
                .is_file(),
            "缺少 Claude Agent SDK"
        );
        report.pass(
            "",
            json!({"node":node,"bridge":script}),
            "已定位 Node.js 和 Claude Agent SDK",
        );
        report.begin("bridge", "node claude.mjs");
        let mut child = Process::start(
            Command::new(node)
                .arg(script)
                .current_dir(home)
                .env_remove("NODE_OPTIONS")
                .env_remove("NODE_PATH"),
        )?;
        let hello = receive(&mut child, deadline)?;
        ensure!(
            hello["type"] == "ready" && hello["v"] == 1,
            "Claude SDK 未就绪"
        );
        let version = s(&hello["node"]);
        report.pass(
            version,
            json!({"type":"ready","v":1,"node":version}),
            "已加载 SDK，桥接进程已就绪",
        );
        if check {
            report.begin("account", "claude auth status --json");
            let auth = claude_account(cli, home)?;
            let signed_in = auth["loggedIn"]
                .as_bool()
                .context("无法识别 Claude 账号状态")?;
            report.evidence(json!({"loggedIn":signed_in}));
            ensure!(signed_in, "Claude Code 需要登录");
            let email = mask_email(&auth["email"]);
            report.pass(
                &email,
                json!({"loggedIn":true,"email":email}),
                "已确认 Claude Code 登录状态",
            );
        }
        report.begin("models", "stream.supportedModels()");
        child.send(
            json!({"type":"start","catalog":true,"id":"catalog","cli":cli,"v":1,"quota":check}),
        )?;
        let reply = receive(&mut child, Instant::now() + Duration::from_secs(15))?;
        ensure!(reply["type"] == "catalog", "Claude 未提供模型列表");
        models = list(&reply["models"])
            .iter()
            .map(|m| model(m, m["id"].clone(), &m["title"], m["levels"].clone()))
            .collect();
        report.catalog(&mut models, !check)?;
        if check
            && let Ok(usage) = receive(&mut child, Instant::now() + Duration::from_secs(4))
            && usage["type"] == "quota"
        {
            crate::quota::claude(&mut cap, &usage);
        }
    } else {
        report.begin("service", "codex app-server");
        let mut child = Process::start(Command::new(cli).arg("app-server").current_dir(home))?;
        report.pass(
            "",
            json!({"stdin":"open","stdout":"open"}),
            "已启动 App Server，输入输出管道已打开",
        );
        report.begin("initialize", "initialize → initialized");
        let init = rpc(
            &mut child,
            deadline,
            1,
            "initialize",
            json!({"clientInfo":{"name":"legato","version":env!("CARGO_PKG_VERSION")}}),
        )?;
        child.send(json!({"method":"initialized","params":{}}))?;
        let version = s(&init["userAgent"])
            .split_whitespace()
            .next()
            .and_then(|x| x.split_once('/'))
            .map(|(_, v)| v)
            .filter(|v| v.len() < 50 && v.starts_with(|c: char| c.is_ascii_digit()))
            .unwrap_or_default();
        cap["version"] = json!(version);
        report.pass(
            version,
            json!({"id":1,"version":version}),
            "已匹配初始化响应，已发送就绪通知",
        );
        if check {
            report.begin("account", "account/read  { refreshToken: false }");
            let auth = rpc(
                &mut child,
                deadline,
                2,
                "account/read",
                json!({"refreshToken":false}),
            )?;
            let account = &auth["account"];
            let kind = match s(&account["type"]) {
                "chatgpt" => "ChatGPT",
                "apiKey" => "API Key",
                _ if !s(&account["type"]).is_empty() => "Codex",
                _ if auth["requiresOpenaiAuth"] == false => "本地配置",
                _ if auth.get("account").is_some_and(Value::is_null) => {
                    report.evidence(json!({"account":null,"requiresOpenaiAuth":auth["requiresOpenaiAuth"].as_bool()}));
                    bail!("Codex 需要登录")
                }
                _ => bail!("无法识别 Codex 账号状态"),
            };
            cap["accountType"] = json!(kind);
            let email = mask_email(&account["email"]);
            report.pass(
                &email,
                json!({"type":kind,"email":email}),
                &format!("已识别 {kind} 认证方式"),
            );
        }
        report.begin("models", "model/list  { limit: 100 }");
        let mut cursor = Value::Null;
        for id in 3..=12 {
            let reply = rpc(
                &mut child,
                deadline,
                id,
                "model/list",
                json!({"cursor":cursor,"limit":100}),
            )?;
            for m in reply["data"].as_array().context("模型格式无效")? {
                models.push(model(
                    m,
                    m["model"].clone(),
                    &m["displayName"],
                    m["supportedReasoningEfforts"].clone(),
                ));
            }
            cursor = reply["nextCursor"].clone();
            if cursor.is_null() {
                break;
            }
        }
        ensure!(cursor.is_null(), "模型目录未读取完整");
        // model/list describes the provider default. A local override takes
        // precedence, but older CLIs may not answer config/read.
        if let Ok(reply) = rpc(
            &mut child,
            deadline.min(Instant::now() + Duration::from_millis(600)),
            14,
            "config/read",
            json!({"includeLayers":false}),
        ) {
            apply_defaults(&mut models, &reply["config"]);
        }
        report.catalog(&mut models, !check)?;
        // Quota is optional and has its own deadline. Never block a working connection on it.
        if check
            && cap["accountType"] == "ChatGPT"
            && let Ok(reply) = rpc(
                &mut child,
                Instant::now() + Duration::from_secs(2),
                13,
                "account/rateLimits/read",
                json!({}),
            )
        {
            crate::quota::codex(&mut cap, &reply);
        }
    }
    cap["models"] = json!(models);
    Ok(cap)
}

fn apply_defaults(models: &mut [Value], config: &Value) {
    let configured = s(&config["model"]);
    let effort = &config["model_reasoning_effort"];
    for m in models {
        if !configured.is_empty() {
            m["isDefault"] = json!(m["id"] == configured);
        }
        if m["isDefault"] == true && list(&m["levels"]).contains(effort) {
            m["defaultEffort"] = effort.clone();
        }
    }
}

fn claude_account(cli: &Path, home: &Path) -> Result<Value> {
    crate::quota::command_json(
        Command::new(cli)
            .args(["auth", "status", "--json"])
            .current_dir(home),
        Duration::from_secs(8),
    )
    .context("无法查询 Claude 账号状态，请检查 CLI 版本")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_label_never_falls_back_to_raw_input() {
        assert_eq!(mask_email(&json!("tester@example.org")), "t•••@example.org");
        assert_eq!(mask_email(&json!("internal-key")), "");
        assert_eq!(mask_email(&json!("name@domain\nprivate")), "");
    }

    #[test]
    fn local_model_overrides_provider_default_without_inventing_levels() {
        let mut rows = [
            json!({"id":"a","isDefault":true}),
            json!({"id":"b","levels":["high"]}),
        ];
        apply_defaults(
            &mut rows,
            &json!({"model":"b","model_reasoning_effort":"xhigh"}),
        );
        assert_eq!(rows[0]["isDefault"], false);
        assert_eq!(rows[1]["isDefault"], true);
        assert!(rows[1]["defaultEffort"].is_null());
        apply_defaults(
            &mut rows,
            &json!({"model":"b","model_reasoning_effort":"high"}),
        );
        assert_eq!(rows[1]["defaultEffort"], "high");
    }
}
