use legato_protocol::{McpBridgeRpcParams, McpBridgeRpcResult, PushEvent};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

use crate::client::DaemonClient;

/// Serve the Legato MCP Hub over stdio (`legatod mcp [--run <token>]` or `legato mcp [--run <token>]`).
///
/// Pure thin stdio <-> UDS relay:
/// - Forwards every MCP JSON-RPC 2.0 request/notification through `mcp.bridge_rpc` into `legatod`'s
///   central `McpHub` (aggregating built-in `legato_*` context/memory tools, progressive-disclosure
///   `skill_*` tools, and all scoped upstream MCP servers with `<server_slug>__<tool_name>` namespacing).
/// - Streams live `McpBridgeNotification` events (`notifications/progress`, `notifications/message`,
///   `notifications/*list_changed`) directly back to stdout.
pub async fn serve_mcp_stdio(client: DaemonClient) -> std::io::Result<()> {
    serve_mcp_stdio_with_run(client, None).await
}

pub async fn serve_mcp_stdio_with_run(
    client: DaemonClient,
    run_token: Option<String>,
) -> std::io::Result<()> {
    let stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();

    let writer_task = tokio::spawn(async move {
        while let Some(mut line) = out_rx.recv().await {
            line.push('\n');
            if stdout.write_all(line.as_bytes()).await.is_err() {
                break;
            }
            if stdout.flush().await.is_err() {
                break;
            }
        }
    });

    // Forward daemon-pushed MCP bridge notifications targeting this `run_token` to stdout.
    let notif_task = if let Some(expected_tok) = run_token.clone() {
        let mut sub = client.subscribe();
        let tx = out_tx.clone();
        Some(tokio::spawn(async move {
            while let Ok((_, evt)) = sub.recv().await {
                if let PushEvent::McpBridgeNotification(n) = evt
                    && n.run_token == expected_tok
                    && let Ok(encoded) = serde_json::to_string(&n.notification)
                {
                    let _ = tx.send(encoded);
                }
            }
        }))
    } else {
        None
    };

    // Keep Code Mode tasks scoped to the relay. On EOF, their client and
    // writer clones must not keep the connection alive for an Inbox timeout.
    let mut scripts = tokio::task::JoinSet::new();
    let mut lines = BufReader::new(stdin).lines();
    while let Some(line) = lines.next_line().await? {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let c = client.clone();
        let tok = run_token.clone();
        let tx = out_tx.clone();
        // Handle each MCP message concurrently so a tool call waiting on Inbox approval
        // never blocks `ping`, `notifications/cancelled`, or parallel tool calls.
        let script = req["method"] == "tools/call"
            && req
                .pointer("/params/name")
                .is_some_and(|v| v == "mcp_execute");
        let relay = async move {
            if let Some(resp) = handle_mcp_request_with_run(&c, tok.as_deref(), &req).await
                && let Ok(encoded) = serde_json::to_string(&resp)
            {
                let _ = tx.send(encoded);
            }
        };
        while scripts.try_join_next().is_some() {}
        if script {
            scripts.spawn(relay);
        } else {
            tokio::spawn(relay);
        }
    }

    scripts.shutdown().await;
    drop(out_tx);
    if let Some(t) = notif_task {
        t.abort();
    }
    let _ = writer_task.await;
    Ok(())
}

/// Handle one JSON-RPC 2.0 MCP message (exposed for deterministic integration testing).
pub async fn handle_mcp_request(client: &DaemonClient, req: &Value) -> Option<Value> {
    handle_mcp_request_with_run(client, None, req).await
}

/// Handle one JSON-RPC 2.0 MCP message scoped to an optional `run_token`,
/// forwarding strictly through `legatod`'s central `McpHub` (`mcp.bridge_rpc`).
pub async fn handle_mcp_request_with_run(
    client: &DaemonClient,
    run_token: Option<&str>,
    req: &Value,
) -> Option<Value> {
    let bridge_res: Result<McpBridgeRpcResult, _> = client
        .call(
            "mcp.bridge_rpc",
            &McpBridgeRpcParams {
                run_token: run_token.map(str::to_owned),
                request: req.clone(),
            },
        )
        .await;

    match bridge_res {
        Ok(res) => res.response,
        Err(err) => req.get("id").cloned().map(|id| {
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32000, "message": err.detail }
            })
        }),
    }
}
