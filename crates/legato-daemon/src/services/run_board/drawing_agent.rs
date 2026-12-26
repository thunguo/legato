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

const UPDATE: &str = "legato_board_update";
const DETAIL: &str = "get_tool_detail";
const UNAVAILABLE: &str = "model_unavailable";
const FAILED: &str = "drawing_failed";

fn tools() -> Value {
    json!([
        {
            "type":"function", "name":UPDATE,
            "description":"Draw the current board now. Initially send layout and components. Later send changed fields only. Never put drawing code in chat.",
            "inputSchema":{
                "type":"object",
                "properties":{
                    "layout":{"description":"Complete layout tree: component ID, row, column, or panel.",
                              "anyOf":[{"type":"string"},{"type":"object","additionalProperties":true}]},
                    "components":{
                        "type":"object",
                        "description":"Stable ID to {type, data}. Omit type when updating existing data.",
                        "additionalProperties":{
                            "type":"object",
                            "properties":{
                                "type":{"type":"string"},
                                "data":{"type":"object","additionalProperties":true}
                            },
                            "required":["data"],"additionalProperties":false
                        }
                    }
                },
                "additionalProperties":false
            }
        },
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
    ) -> Result<bool, String> {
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
        let mut changed = false;
        let mut rejected = false;
        loop {
            let frame = self.read().await?;
            let params = &frame["params"];
            if let Some(id) = frame.get("id") {
                if !is_tool_call(&frame, &self.thread, turn) {
                    self.deny(id).await?;
                    continue;
                }
                let update = params["tool"] == UPDATE;
                let result = if update {
                    super::submit_drawing(worker, run, params["arguments"].clone())
                        .await
                        .map(|()| json!({"ok":true}))
                } else if let Some(call) = params["arguments"]["call_id"].as_str() {
                    super::tool_detail(worker, run, call).await
                } else {
                    Err("missing_call_id".into())
                };
                if update {
                    changed |= result.is_ok();
                    rejected = result.is_err();
                }
                let answer = tool_response(params, result);
                send_rpc(
                    &mut self.stdin,
                    &json!({"jsonrpc":"2.0","id":id,"result":answer}),
                )
                .await
                .map_err(|_| FAILED)?;
            } else if frame["method"] == "turn/completed"
                && params["threadId"] == self.thread
                && params["turn"]["id"] == turn
            {
                if params["turn"]["status"] != "completed" || (rejected && !changed) {
                    return Err(FAILED.into());
                }
                return Ok(changed);
            }
        }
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
        && matches!(p["tool"].as_str(), Some(UPDATE | DETAIL))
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
