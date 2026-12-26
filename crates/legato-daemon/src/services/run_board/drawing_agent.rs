//! One isolated Codex process and ephemeral thread per board. The worker owns
//! deadlines and cancellation. No tools, messages or approvals enter the main run.
use std::{path::Path, process::Stdio};

use legato_gateway::GatewayRuntime;
use legato_protocol::{AgentBinding, DrawingOptions};
use process_wrap::tokio::ChildWrapper;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    process::{ChildStdin, ChildStdout, Command},
};

use super::{Sender, config::DRAW_RPC_BYTES};
use crate::execution::{
    harness::injection::build_scoped_gateway_injection,
    protocol::{PreparedBridgeEnv, apply_bridge_env, initialize_codex, send_rpc, spawn_codex},
    types::CliDialect,
};

mod stream;
const DETAIL: &str = "get_tool_detail";
const UNAVAILABLE: &str = "model_unavailable";
const FAILED: &str = "drawing_failed";

fn tools() -> Value {
    json!([
        {
            "type":"function","name":DETAIL,
            "description":"Read more evidence for a specific call_id received from this task. No commands are executed.",
            "inputSchema":{"type":"object","properties":{"call_id":{"type":"string"}},"required":["call_id"],"additionalProperties":false}
        }
    ])
}

pub(super) struct DrawingAgent {
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    // Kill-on-drop terminates the process group on timeout, task abort or shutdown.
    _child: Box<dyn ChildWrapper>,
    _work: tempfile::TempDir,
    thread: String,
    effort: String,
    seq: u64,
}

impl DrawingAgent {
    pub(super) async fn launch(
        binary: &Path,
        options: &DrawingOptions,
        gateway: Option<&GatewayRuntime>,
    ) -> Result<Self, String> {
        let work = tempfile::tempdir().map_err(|_| UNAVAILABLE)?;
        let mut cmd = Command::new(binary);
        cmd.current_dir(work.path()).stderr(Stdio::null()).args([
            "app-server",
            "--stdio",
            "-c",
            "notify=[]",
            "-c",
            "project_doc_max_bytes=0",
            "-c",
            "plugins={}",
            "-c",
            "web_search=\"disabled\"",
        ]);
        for feature in [
            "shell_tool",
            "shell_snapshot",
            "hooks",
            "plugins",
            "enable_mcp_apps",
            "multi_agent",
            "multi_agent_v2",
            "memories",
            "sleep_tool",
            "goals",
            "view_image",
            "image_generation",
            "code_mode",
            "default_mode_request_user_input",
        ] {
            cmd.args(["--disable", feature]);
        }
        let mut model = options
            .model
            .as_deref()
            .filter(|m| !m.is_empty() && *m != "default");
        let provider = if let Some(AgentBinding::LegatoGateway {
            target_id,
            default_model,
        }) = &options.binding
        {
            let gw = gateway.ok_or(UNAVAILABLE)?;
            model = model.or(default_model
                .as_deref()
                .filter(|m| !m.is_empty() && *m != "default"));
            let injection = build_scoped_gateway_injection(
                CliDialect::Codex,
                "codex",
                &gw.target_base_url(target_id),
                &gw.token,
                model,
            );
            cmd.args(injection.prefix_args)
                .env("CODEX_HOME", work.path());
            apply_bridge_env(
                &mut cmd,
                &PreparedBridgeEnv {
                    env: injection.env,
                    using_gateway: true,
                    ..Default::default()
                },
            );
            "legato"
        } else {
            "openai"
        };

        let (child, stdin, stdout) = spawn_codex(cmd).map_err(|_| UNAVAILABLE)?;
        let mut agent = Self {
            stdin,
            stdout: BufReader::new(stdout),
            _child: child,
            _work: work,
            thread: String::new(),
            effort: options
                .reasoning_effort
                .clone()
                .unwrap_or_else(|| "low".into()),
            seq: 1,
        };
        initialize_codex(&mut agent.stdin)
            .await
            .map_err(|_| UNAVAILABLE)?;
        agent.response().await.map_err(|_| UNAVAILABLE)?;
        send_rpc(
            &mut agent.stdin,
            &json!({"jsonrpc":"2.0","method":"initialized","params":{}}),
        )
        .await
        .map_err(|_| UNAVAILABLE)?;
        // Codex merges an empty mcp_servers table with the user's configuration.
        // Disable individual servers before the thread starts, without copying
        // credentials, changing the user's profile or breaking keychain login.
        let config = isolated_config(
            agent
                .request("config/read", json!({"includeLayers":false}))
                .await
                .map_err(|_| UNAVAILABLE)?,
        )?;
        let reply = agent
            .request(
                "thread/start",
                json!({
                    "model":model, "modelProvider":provider, "allowProviderModelFallback":false,
                    "baseInstructions":include_str!("drawing_prompt.md"), "developerInstructions":"",
                    "dynamicTools":tools(),
                    "ephemeral":true, "sandbox":"read-only", "approvalPolicy":"never",
                    "environments":[], "selectedCapabilityRoots":[], "config":config,
                }),
            )
            .await
            .map_err(|_| UNAVAILABLE)?;
        if reply["modelProvider"] != provider
            || reply["thread"]["ephemeral"] != true
            || reply["sandbox"]["type"] != "readOnly"
            || reply["sandbox"]["networkAccess"] != false
            || reply["approvalPolicy"] != "never"
            || model.is_some_and(|m| reply["model"] != m)
        {
            return Err(UNAVAILABLE.into());
        }
        agent.thread = reply["thread"]["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or(UNAVAILABLE)?
            .to_owned();
        Ok(agent)
    }

    // Limit each JSON-RPC frame, not total stdout across all turns.
    async fn read(&mut self) -> Result<Value, String> {
        let mut buf = Vec::new();
        (&mut self.stdout)
            .take(DRAW_RPC_BYTES)
            .read_until(b'\n', &mut buf)
            .await
            .map_err(|_| FAILED)?;
        if buf.last() != Some(&b'\n') {
            return Err(FAILED.into());
        }
        serde_json::from_slice(&buf).map_err(|_| FAILED.into())
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.seq += 1;
        send_rpc(
            &mut self.stdin,
            &json!({"jsonrpc":"2.0","method":method,"params":params,"id":self.seq}),
        )
        .await
        .map_err(|_| FAILED)?;
        self.response().await
    }

    async fn response(&mut self) -> Result<Value, String> {
        loop {
            let mut frame = self.read().await?;
            if frame.get("method").is_some() {
                if frame.get("id").is_some() {
                    self.deny(&frame["id"]).await?;
                }
                continue;
            }
            if frame["id"] == self.seq {
                if frame.get("error").is_some() {
                    return Err(UNAVAILABLE.into());
                }
                return Ok(frame["result"].take());
            }
        }
    }

    async fn deny(&mut self, id: &Value) -> Result<(), String> {
        let error = json!({"code":-32601,"message":"not available to the drawing agent"});
        send_rpc(
            &mut self.stdin,
            &json!({"jsonrpc":"2.0","id":id,"error":error}),
        )
        .await
        .map_err(|_| FAILED.into())
    }

    pub(super) async fn turn(
        &mut self,
        worker: &Sender,
        run: &str,
        input: &str,
    ) -> Result<(), String> {
        let reply = self
            .request(
                "turn/start",
                json!({
                    "threadId":self.thread, "effort":self.effort,
                    "input":[{"type":"text","text":input}]
                }),
            )
            .await?;
        let turn = reply["turn"]["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or(FAILED)?;
        // A single turn can contain multiple agent messages around detail calls.
        // A completed item retains only its ID, never a second copy of its patches.
        let mut messages = std::collections::HashMap::<String, Option<Message>>::new();
        loop {
            let frame = self.read().await?;
            let params = &frame["params"];
            if let Some(id) = frame.get("id") {
                if !is_tool_call(&frame, &self.thread, turn) {
                    self.deny(id).await?;
                    continue;
                }
                let result = if let Some(call) = params["arguments"]["call_id"].as_str() {
                    super::tool_detail(worker, run, call).await
                } else {
                    Err("missing_call_id".into())
                };
                let answer = tool_response(params, result);
                send_rpc(
                    &mut self.stdin,
                    &json!({"jsonrpc":"2.0","id":id,"result":answer}),
                )
                .await
                .map_err(|_| FAILED)?;
                continue;
            }
            if params["threadId"] != self.thread {
                continue;
            }
            if frame["method"] == "turn/completed" && params["turn"]["id"] == turn {
                if params["turn"]["status"] != "completed" {
                    return Err(FAILED.into());
                }
                for message in messages.values_mut().flatten() {
                    message.feed(worker, run, "", true).await?;
                }
                return Ok(());
            }
            if params["turnId"] != turn {
                continue;
            }
            let item = &params["item"];
            let (id, text, finished) = match frame["method"].as_str() {
                Some("item/agentMessage/delta") => (&params["itemId"], &params["delta"], false),
                Some("item/completed") if item["type"] == "agentMessage" => {
                    (&item["id"], &item["text"], true)
                }
                _ => continue,
            };
            let (Some(id), Some(text)) = (id.as_str(), text.as_str()) else {
                continue;
            };
            let slot = messages
                .entry(id.to_owned())
                .or_insert_with(|| Some(Message::default()));
            if let Some(message) = slot {
                message.feed(worker, run, text, finished).await?;
                if finished {
                    *slot = None;
                }
            }
        }
    }
}

#[derive(Default)]
struct Message {
    received: String,
    parser: stream::Stream,
}

impl Message {
    async fn feed(
        &mut self,
        worker: &Sender,
        run: &str,
        text: &str,
        finished: bool,
    ) -> Result<(), String> {
        // item/completed contains the whole message, including every delta already applied.
        let suffix = if finished {
            text.strip_prefix(&self.received).unwrap_or_default()
        } else {
            if self.received.len().saturating_add(text.len()) > DRAW_RPC_BYTES as usize {
                return Err(FAILED.into());
            }
            self.received.push_str(text);
            text
        };
        for patch in self.parser.push(suffix, finished) {
            // Stay on this task: its identity is the worker's write permit.
            match super::submit_drawing(worker, run, patch).await {
                Err(reason) if reason == "partial_drawing" => continue,
                result => result?,
            }
        }
        Ok(())
    }
}

fn isolated_config(mut reply: Value) -> Result<Value, String> {
    let mut servers = reply
        .pointer_mut("/config/mcp_servers")
        .ok_or(UNAVAILABLE)?
        .take();
    for settings in servers.as_object_mut().ok_or(UNAVAILABLE)?.values_mut() {
        *settings = json!({"enabled":false});
    }
    Ok(json!({"mcp_servers":servers}))
}

fn is_tool_call(frame: &Value, thread: &str, turn: &str) -> bool {
    let p = &frame["params"];
    frame["method"] == "item/tool/call"
        && p["threadId"] == thread
        && p["turnId"] == turn
        && p["namespace"].is_null()
        && p["tool"] == DETAIL
}

fn tool_response(params: &Value, result: Result<Value, String>) -> Value {
    if params["supportedResultFormat"] == "structuredContent" {
        match result {
            Ok(value) => json!({"success":true,"structuredContent":value}),
            Err(error) => json!({"success":false,"errorMessage":error}),
        }
    } else {
        let ok = result.is_ok();
        let text = result
            .map(|value| value.to_string())
            .unwrap_or_else(|err| err);
        json!({"success":ok,"contentItems":[{"type":"inputText","text":text}]})
    }
}

#[cfg(test)]
mod tests;
