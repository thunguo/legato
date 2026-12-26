//! Short, isolated Codex requests. The caller owns the deadline. No Legato run,
//! native-session binding, project cwd or interactive approval channel is created.
use std::{io, path::Path, process::Stdio};

use legato_gateway::ProviderVault;
use process_wrap::tokio::ChildWrapper;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Lines, Take};
use tokio::process::{ChildStdin, ChildStdout, Command};

use super::{SmallModelError, config};
use crate::infra::process_group::spawn_tokio_process_group;

// The logged-in account and model list can change independently of Gateway.
// Read them from this process without copying login tokens into Legato.
pub(super) async fn complete(
    binary: &Path,
    vault: &ProviderVault,
    instruction: &str,
    input: &str,
) -> Result<String, SmallModelError> {
    use SmallModelError as Error;

    let failed = |err: io::Error| {
        tracing::warn!(kind=?err.kind(), "Codex SmallModel request failed");
        Error::InferenceFailed
    };
    let mut client = Client::launch(binary).await.map_err(failed)?;
    let auth = client
        .request("account/read", json!({"refreshToken":false}))
        .await
        .map_err(failed)?;
    if auth["account"]["type"] != "chatgpt" {
        return Err(Error::Unavailable);
    }
    let catalog = client
        .request("model/list", json!({"limit":100}))
        .await
        .map_err(failed)?;
    let model = select_model(&catalog);
    if !vault.has_no_providers() {
        return Err(Error::Unavailable);
    }
    let thread = client.start(model, instruction).await.map_err(failed)?;
    #[cfg(test)]
    eprintln!("SmallModel native Codex {:?}", model);
    // A provider may have been added during CLI startup.
    if !vault.has_no_providers() {
        return Err(Error::Unavailable);
    }
    // failover::run bounds this entire CLI call, including discovery, with CODEX_TIMEOUT.
    // Complex structured responses can need more than the Gateway's per-provider timeout.
    let text = client.turn(&thread, input).await.map_err(failed)?;
    if text.trim().is_empty() {
        return Err(Error::InvalidResponse);
    }
    Ok(text)
}

fn select_model(catalog: &Value) -> Option<&str> {
    let models = catalog["data"].as_array()?;
    models
        .iter()
        .filter(|m| m["hidden"] != true)
        .filter_map(|m| m["model"].as_str())
        .find(|&id| id == config::CODEX_MODEL)
        .or_else(|| {
            models
                .iter()
                .find(|m| m["isDefault"] == true && m["hidden"] != true)
                .and_then(|m| m["model"].as_str())
        })
}

pub(crate) struct Client {
    stdin: ChildStdin,
    lines: Lines<BufReader<Take<ChildStdout>>>,
    id: u32,
    // The group is killed on drop, including cancellation and daemon shutdown.
    _child: Box<dyn ChildWrapper>,
    _work: tempfile::TempDir,
}

impl Client {
    pub(crate) async fn launch(binary: &Path) -> io::Result<Self> {
        let work = tempfile::tempdir()?;
        let mut cmd = Command::new(binary);
        cmd.args([
            "app-server",
            "--stdio",
            "-c",
            "mcp_servers={}",
            "-c",
            "plugins={}",
            "-c",
            "web_search=\"disabled\"",
            "--disable",
            "shell_tool",
            "--disable",
            "hooks",
        ])
        .current_dir(work.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
        let mut child = spawn_tokio_process_group(cmd)?;
        let stdin = child
            .stdin()
            .take()
            .ok_or_else(|| io::Error::other("no stdin"))?;
        let stdout = child
            .stdout()
            .take()
            .ok_or_else(|| io::Error::other("no stdout"))?;
        let mut client = Self {
            stdin,
            lines: BufReader::new(stdout.take(config::MAX_RESPONSE_BYTES as u64)).lines(),
            id: 0,
            _child: child,
            _work: work,
        };
        client
            .request(
                "initialize",
                json!({
                    "clientInfo":{"name":"legato","version":env!("CARGO_PKG_VERSION")},
                    "capabilities":{"experimentalApi":true}
                }),
            )
            .await?;
        client
            .send(json!({"jsonrpc":"2.0","method":"initialized","params":{}}))
            .await?;
        Ok(client)
    }

    async fn send(&mut self, message: Value) -> io::Result<()> {
        self.stdin
            .write_all(format!("{message}\n").as_bytes())
            .await
    }

    async fn read(&mut self) -> io::Result<Value> {
        let line = self
            .lines
            .next_line()
            .await?
            .ok_or_else(|| io::Error::other("Codex closed its output"))?;
        let frame: Value = serde_json::from_str(&line)?;
        // Never return raw RPC errors or prompts to logs. No interactive tools.
        if frame.get("error").is_some()
            || (frame.get("id").is_some() && frame.get("method").is_some())
        {
            return Err(io::Error::other("unexpected Codex response"));
        }
        Ok(frame)
    }

    async fn request(&mut self, method: &str, params: Value) -> io::Result<Value> {
        self.id += 1;
        self.send(json!({"jsonrpc":"2.0","id":self.id,"method":method,"params":params}))
            .await?;
        loop {
            let frame = self.read().await?;
            if frame["id"] == self.id {
                return Ok(frame["result"].clone());
            }
        }
    }

    pub(crate) async fn start(
        &mut self,
        model: Option<&str>,
        instructions: &str,
    ) -> io::Result<String> {
        let reply = self.request("thread/start", json!({
            "model":model, "allowProviderModelFallback":false, "baseInstructions":instructions,
            "sandbox":"read-only", "approvalPolicy":"never", "ephemeral":true,
            "selectedCapabilityRoots":[],
        })).await?;
        if reply["modelProvider"] != "openai"
            || reply["thread"]["ephemeral"] != true
            || model.is_some_and(|m| reply["model"] != m)
        {
            return Err(io::Error::other("unexpected Codex thread configuration"));
        }
        reply["thread"]["id"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| io::Error::other("missing thread id"))
    }

    pub(crate) async fn turn(&mut self, thread: &str, input: &str) -> io::Result<String> {
        let turn = self
            .request(
                "turn/start",
                json!({
                    "threadId":thread, "effort":"low",
                    "input":[{"type":"text","text":input}]
                }),
            )
            .await?;
        let turn_id = turn["turn"]["id"]
            .as_str()
            .ok_or_else(|| io::Error::other("missing turn id"))?;
        let mut text = None;
        loop {
            let frame = self.read().await?;
            let params = &frame["params"];
            if params["threadId"] != thread {
                continue;
            }
            match frame["method"].as_str() {
                Some("item/completed")
                    if params["turnId"] == turn_id && params["item"]["type"] == "agentMessage" =>
                {
                    text = params["item"]["text"].as_str().map(str::to_owned);
                }
                Some("turn/completed") if params["turn"]["id"] == turn_id => {
                    if params["turn"]["status"] != "completed" {
                        return Err(io::Error::other("Codex turn did not complete"));
                    }
                    return text.ok_or_else(|| io::Error::other("missing Codex reply"));
                }
                _ => {}
            }
        }
    }
}
