use legato_protocol::{
    PatchGetDiffParams, PatchGetDiffResult, RuleListParams, RuleListResult, RuleScope,
    ThreadGetParams, ThreadSearchParams, ThreadSearchResult, ThreadSnapshot,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::client::DaemonClient;

/// Serve the `legato_context` MCP protocol over stdio (`legato mcp`).
///
/// Allows any MCP-capable CLI agent (Claude Code, Codex, Antigravity, OpenCode)
/// to pull thread history, active rules, and patch diffs on demand.
pub async fn serve_mcp_stdio(client: DaemonClient) -> std::io::Result<()> {
    let stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let mut lines = BufReader::new(stdin).lines();

    while let Some(line) = lines.next_line().await? {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if let Some(resp) = handle_mcp_request(&client, &req).await
            && let Ok(mut encoded) = serde_json::to_string(&resp)
        {
            encoded.push('\n');
            stdout.write_all(encoded.as_bytes()).await?;
            stdout.flush().await?;
        }
    }
    Ok(())
}

/// Handle one JSON-RPC 2.0 MCP message (exposed for deterministic integration testing).
pub async fn handle_mcp_request(client: &DaemonClient, req: &Value) -> Option<Value> {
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
                    "name": "legato_list_rules",
                    "description": "List active Legato Rules & Memory entries (global, project, or thread scope).",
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
        "tools/call" => dispatch_tool_call(client, &params).await,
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

async fn dispatch_tool_call(client: &DaemonClient, params: &Value) -> Result<Value, (i32, String)> {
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
