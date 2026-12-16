//! Read model capabilities from the selected installation only on user request.
use crate::{
    adapter::{bridge, executable},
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
    let deadline = Instant::now() + Duration::from_secs(15);
    let receive = |child: &mut Process| -> Result<Value> {
        child
            .poll(deadline.saturating_duration_since(Instant::now()))?
            .context("读取模型超时，请使用本机默认模型")
    };
    if h == "claude" {
        let mut child = Process::start(
            Command::new(executable("node")?)
                .arg(bridge()?)
                .current_dir(home)
                .env_remove("NODE_OPTIONS")
                .env_remove("NODE_PATH"),
        )?;
        ensure!(receive(&mut child)?["type"] == "ready", "SDK 未就绪");
        child.send(
            json!({"type":"start","catalog":true,"id":"catalog","cli":executable("claude")?,"v":1}),
        )?;
        let reply = receive(&mut child)?;
        ensure!(reply["type"] == "catalog", "Claude 未提供模型列表");
        return Ok(reply["models"].clone());
    }
    ensure!(h == "codex", "未知工具");
    let mut child = Process::start(
        Command::new(executable("codex")?)
            .arg("app-server")
            .current_dir(home),
    )?;
    let mut rpc = |id: i32, method: &str, params: Value| -> Result<Value> {
        if id == 2 {
            child.send(json!({"method":"initialized","params":{}}))?;
        }
        child.send(json!({"id":id,"method":method,"params":params}))?;
        loop {
            let msg = receive(&mut child)?;
            if msg["id"] == id && msg.get("method").is_none() {
                if !msg["error"].is_null() {
                    bail!("Codex 未提供模型列表");
                }
                return Ok(msg["result"].clone());
            }
        }
    };
    rpc(
        1,
        "initialize",
        json!({"clientInfo":{"name":"legato","version":env!("CARGO_PKG_VERSION")}}),
    )?;
    let mut cursor = Value::Null;
    let mut models = vec![];
    for id in 2..12 {
        let reply = rpc(id, "model/list", json!({"cursor":cursor,"limit":100}))?;
        for model in reply["data"].as_array().context("模型格式无效")? {
            let levels: Vec<_> = model["supportedReasoningEfforts"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|s| s["reasoningEffort"].clone())
                .collect();
            models.push(json!({"window":model["contextWindow"],"modalities":model["inputModalities"],"id":model["model"],"title":model["displayName"],"levels":levels,"isDefault":model["isDefault"].as_bool().unwrap_or(false)}));
        }
        cursor = reply["nextCursor"].clone();
        if cursor.is_null() {
            break;
        }
    }
    Ok(json!(models))
}
