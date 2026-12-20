use legato_protocol::{
    McpBridgeRpcParams, McpBridgeRpcResult, MemoryKind, MemoryListParams, MemoryListResult,
    MemoryScope, MemoryState, PatchGetDiffParams, PatchGetDiffResult, PushEvent, RuleListParams,
    RuleListResult, RuleScope, ThreadGetParams, ThreadSearchParams, ThreadSearchResult,
    ThreadSnapshot,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

use crate::client::DaemonClient;

/// Serve the Legato MCP Hub over stdio (`legatod mcp [--run <token>]` or `legato mcp [--run <token>]`).
///
/// - When connected to `legatod`, forwards every MCP JSON-RPC 2.0 request/notification through
///   `mcp.bridge_rpc` into the central `McpHub` (aggregating built-in `legato_*` context tools
///   plus all scoped upstream MCP servers with `<server_slug>__<tool_name>` namespacing,
///   approvals, audit logging, roots, resources, prompts, sampling, and elicitation).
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
        tokio::spawn(async move {
            if let Some(resp) = handle_mcp_request_with_run(&c, tok.as_deref(), &req).await
                && let Ok(encoded) = serde_json::to_string(&resp)
            {
                let _ = tx.send(encoded);
            }
        });
    }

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

/// Handle one JSON-RPC 2.0 MCP message scoped to an optional `run_token`.
/// Routes through `legatod`'s central `McpHub` (`mcp.bridge_rpc`), falling back cleanly
/// to standalone `legato_context` tools if connected to an older daemon without `mcp.bridge_rpc`.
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
        Err(err) if err.detail.contains("unknown RPC method") => {
            handle_legacy_context_request(client, req).await
        }
        Err(err) => {
            let id = req.get("id")?.clone();
            Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32000, "message": err.detail }
            }))
        }
    }
}

async fn handle_legacy_context_request(client: &DaemonClient, req: &Value) -> Option<Value> {
    let id = req.get("id")?.clone();
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

    let result = match method {
        "initialize" => Ok(json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {
                "tools": {}
            },
            "serverInfo": {
                "name": "legato_context",
                "version": env!("CARGO_PKG_VERSION")
            }
        })),
        "notifications/initialized" => return None,
        "tools/list" => Ok(json!({
            "tools": [
                {
                    "name": "legato_search_history",
                    "description": "Search past messages across Legato threads using FTS5 + CJK substring search.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "query": { "type": "string" },
                            "limit": { "type": "integer", "minimum": 1, "maximum": 50 }
                        },
                        "required": ["query"]
                    }
                },
                {
                    "name": "legato_get_thread_context",
                    "description": "Fetch messages, runs, patches, and attention items for a specific Legato thread.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "thread_id": { "type": "string" }
                        },
                        "required": ["thread_id"]
                    }
                },
                {
                    "name": "legato_get_patch_diff",
                    "description": "Fetch the exact unified diff and inline review comments for a Legato Patch.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "patch_id": { "type": "string" }
                        },
                        "required": ["patch_id"]
                    }
                },
                {
                    "name": "legato_list_memory",
                    "description": "List active Legato rules and memories for Personal or Workspace scope.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "scope": { "type": "string", "enum": ["personal", "workspace"] },
                            "kind": { "type": "string", "enum": ["rule", "memory"] }
                        }
                    }
                },
                {
                    "name": "legato_list_rules",
                    "description": "Compatibility alias for legato_list_memory (global, project, or thread scope).",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "scope": { "type": "string", "enum": ["global", "project", "thread"] },
                            "scope_id": { "type": "string" }
                        }
                    }
                }
            ]
        })),
        "tools/call" => dispatch_legacy_tool_call(client, &params).await,
        other => Err((-32601, format!("unknown MCP method '{other}'"))),
    };

    Some(match result {
        Ok(val) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": val
        }),
        Err((code, message)) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message }
        }),
    })
}

async fn dispatch_legacy_tool_call(
    client: &DaemonClient,
    params: &Value,
) -> Result<Value, (i32, String)> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| (-32602, "missing tool name".to_owned()))?;
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));

    let text = match name {
        "legato_search_history" => {
            let query = args
                .get("query")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok());
            let res: ThreadSearchResult = client
                .call("thread.search", &ThreadSearchParams { query, limit })
                .await
                .map_err(|e| (-32000, e.detail))?;
            serde_json::to_string_pretty(&res).map_err(|e| (-32603, e.to_string()))?
        }
        "legato_get_thread_context" => {
            let thread_id = args
                .get("thread_id")
                .and_then(Value::as_str)
                .ok_or_else(|| (-32602, "missing thread_id".to_owned()))?
                .to_owned();
            let snap: ThreadSnapshot = client
                .call("thread.get", &ThreadGetParams { thread_id })
                .await
                .map_err(|e| (-32000, e.detail))?;
            serde_json::to_string_pretty(&snap).map_err(|e| (-32603, e.to_string()))?
        }
        "legato_get_patch_diff" => {
            let patch_id = args
                .get("patch_id")
                .and_then(Value::as_str)
                .ok_or_else(|| (-32602, "missing patch_id".to_owned()))?
                .to_owned();
            let diff: PatchGetDiffResult = client
                .call("patch.get_diff", &PatchGetDiffParams { patch_id })
                .await
                .map_err(|e| (-32000, e.detail))?;
            serde_json::to_string_pretty(&diff).map_err(|e| (-32603, e.to_string()))?
        }
        "legato_list_memory" => {
            let scope = args
                .get("scope")
                .and_then(Value::as_str)
                .and_then(|s| match s {
                    "personal" => Some(MemoryScope::Personal),
                    "workspace" => Some(MemoryScope::Workspace),
                    _ => None,
                });
            let kind = args
                .get("kind")
                .and_then(Value::as_str)
                .and_then(|k| match k {
                    "rule" => Some(MemoryKind::Rule),
                    "memory" => Some(MemoryKind::Memory),
                    _ => None,
                });
            let workspace_id = args
                .get("workspace_id")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let res: MemoryListResult = client
                .call(
                    "memory.list",
                    &MemoryListParams {
                        scope,
                        workspace_id,
                        kind,
                        state: Some(MemoryState::Active),
                        query: None,
                    },
                )
                .await
                .map_err(|e| (-32000, e.detail))?;
            serde_json::to_string_pretty(&json!({ "items": res.items }))
                .map_err(|e| (-32603, e.to_string()))?
        }
        "legato_list_rules" => {
            let scope = args
                .get("scope")
                .and_then(Value::as_str)
                .and_then(|s| match s {
                    "global" => Some(RuleScope::Global),
                    "project" => Some(RuleScope::Project),
                    "thread" => Some(RuleScope::Thread),
                    _ => None,
                });
            let scope_id = args
                .get("scope_id")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let rules: RuleListResult = client
                .call("rule.list", &RuleListParams { scope, scope_id })
                .await
                .map_err(|e| (-32000, e.detail))?;
            serde_json::to_string_pretty(&rules).map_err(|e| (-32603, e.to_string()))?
        }
        other => return Err((-32601, format!("unknown MCP tool '{other}'"))),
    };

    Ok(json!({
        "content": [
            {
                "type": "text",
                "text": text
            }
        ]
    }))
}
