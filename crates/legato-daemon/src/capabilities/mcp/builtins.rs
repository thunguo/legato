use legato_protocol::{
    MemoryKind, MemoryScope, MemorySource, PermissionMode, RuleListParams, RuleScope,
    SubRunDelegateMode,
};
use serde_json::{Value, json};

use super::{McpHub, RunMcpSession};
use crate::infra::error::McpRpcError;

impl McpHub {
    /// Dispatch Legato's built-in context & memory MCP tools strictly through domain Services
    /// (`ThreadService`, `PatchService`, `MemoryService`) so RPC and MCP share one single source
    /// of truth with identical event emission and validation rules.
    pub(super) async fn try_dispatch_builtin_tool(
        &self,
        name: &str,
        args: &Value,
        sess: Option<&RunMcpSession>,
    ) -> Option<Result<Value, McpRpcError>> {
        let text_res = match name {
            "legato_search_history" => {
                let query = args.get("query").and_then(Value::as_str).unwrap_or("");
                let limit = args
                    .get("limit")
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                    .unwrap_or(20);
                self.threads
                    .search(query, limit)
                    .await
                    .map_err(McpRpcError::from)
                    .and_then(|res| {
                        serde_json::to_string_pretty(&res)
                            .map_err(|e| McpRpcError::Internal(e.to_string()))
                    })
            }
            "legato_get_thread_context" => {
                let Some(tid) = args.get("thread_id").and_then(Value::as_str) else {
                    return Some(Err(McpRpcError::InvalidParams(
                        "missing thread_id".to_owned(),
                    )));
                };
                self.threads
                    .get_snapshot(tid)
                    .await
                    .map_err(McpRpcError::from)
                    .and_then(|snapshot| {
                        serde_json::to_string_pretty(&snapshot)
                            .map_err(|e| McpRpcError::Internal(e.to_string()))
                    })
            }
            "legato_get_patch_diff" => {
                let Some(pid) = args.get("patch_id").and_then(Value::as_str) else {
                    return Some(Err(McpRpcError::InvalidParams(
                        "missing patch_id".to_owned(),
                    )));
                };
                self.patches
                    .get_diff(pid)
                    .await
                    .map_err(McpRpcError::from)
                    .and_then(|diff| {
                        serde_json::to_string_pretty(&diff)
                            .map_err(|e| McpRpcError::Internal(e.to_string()))
                    })
            }
            "legato_read_artifact" => {
                let Some(aid) = args.get("artifact_id").and_then(Value::as_str) else {
                    return Some(Err(McpRpcError::InvalidParams(
                        "missing artifact_id".to_owned(),
                    )));
                };
                self.threads
                    .read_artifact_detail(aid)
                    .await
                    .map_err(McpRpcError::from)
            }
            "legato_remember" => {
                let content = args
                    .get("content")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("");
                if content.is_empty() {
                    return Some(Err(McpRpcError::InvalidParams(
                        "missing or empty content".to_owned(),
                    )));
                }
                let scope_hint = args.get("scope_hint").and_then(Value::as_str);
                let workspace_id = sess
                    .map(|s| s.workspace_id.as_str())
                    .or_else(|| args.get("workspace_id").and_then(Value::as_str))
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let scope = match scope_hint {
                    Some("personal") => MemoryScope::Personal,
                    Some("workspace") => {
                        if workspace_id.is_some() {
                            MemoryScope::Workspace
                        } else {
                            MemoryScope::Personal
                        }
                    }
                    _ => {
                        if workspace_id.is_some() {
                            MemoryScope::Workspace
                        } else {
                            MemoryScope::Personal
                        }
                    }
                };
                let kind = match args.get("kind_hint").and_then(Value::as_str) {
                    Some("rule") => MemoryKind::Rule,
                    _ => MemoryKind::Memory,
                };
                let source = MemorySource::AgentSuggested {
                    agent_id: sess
                        .map(|s| s.agent_id.clone())
                        .unwrap_or_else(|| "mcp".to_owned()),
                    run_id: sess.map(|s| s.run_id.clone()).unwrap_or_default(),
                    thread_id: sess.map(|s| s.thread_id.clone()).unwrap_or_default(),
                };
                let run_id = sess.map(|s| s.run_id.as_str());
                self.memories
                    .suggest_from_agent(scope, workspace_id, kind, content, source, run_id)
                    .await
                    .map_err(McpRpcError::from)
                    .and_then(|created| {
                        if let Some(item) = created {
                            serde_json::to_string_pretty(&json!({
                                "status": "suggested",
                                "active": false,
                                "item": item,
                                "message": "Proposed for user review. It remains Suggested and will NOT become active until the user clicks accept."
                            }))
                            .map_err(|e| McpRpcError::Internal(e.to_string()))
                        } else {
                            serde_json::to_string_pretty(&json!({
                                "status": "skipped",
                                "active": false,
                                "message": "Skipped (duplicate of an existing memory or per-run limit of 3 suggestions reached)."
                            }))
                            .map_err(|e| McpRpcError::Internal(e.to_string()))
                        }
                    })
            }
            "legato_recall" => {
                let query = args
                    .get("query")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                let limit = args
                    .get("limit")
                    .and_then(Value::as_u64)
                    .and_then(|v| usize::try_from(v).ok())
                    .unwrap_or(8)
                    .clamp(1, 20);
                let ws_id = sess
                    .map(|s| s.workspace_id.as_str())
                    .or_else(|| args.get("workspace_id").and_then(Value::as_str))
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                self.memories
                    .recall(ws_id, query, limit)
                    .await
                    .map_err(McpRpcError::from)
                    .and_then(|(memories, rules)| {
                        let mut items = Vec::with_capacity(rules.len() + memories.len());
                        items.extend(rules.iter().cloned());
                        items.extend(memories.iter().cloned());
                        items.truncate(limit);
                        serde_json::to_string_pretty(&json!({
                            "items": items,
                            "rules": rules,
                            "memories": memories
                        }))
                        .map_err(|e| McpRpcError::Internal(e.to_string()))
                    })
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
                let ws_id = sess
                    .map(|s| s.workspace_id.as_str())
                    .or_else(|| args.get("workspace_id").and_then(Value::as_str))
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                if ws_id.is_none() && scope == Some(MemoryScope::Workspace) {
                    return Some(Ok(json!({
                        "content": [{ "type": "text", "text": "{\"items\":[]}" }]
                    })));
                }
                self.memories
                    .list_active(scope, ws_id, kind)
                    .await
                    .map_err(McpRpcError::from)
                    .and_then(|items| {
                        serde_json::to_string_pretty(&json!({ "items": items }))
                            .map_err(|e| McpRpcError::Internal(e.to_string()))
                    })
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
                self.memories
                    .list_rules(RuleListParams { scope, scope_id })
                    .await
                    .map_err(McpRpcError::from)
                    .and_then(|res| {
                        serde_json::to_string_pretty(&res)
                            .map_err(|e| McpRpcError::Internal(e.to_string()))
                    })
            }
            "legato_delegate" => {
                let Some(active) = sess else {
                    return Some(Err(McpRpcError::InvalidParams(
                        "legato_delegate requires an active Legato run session".to_owned(),
                    )));
                };
                if active.subrun_depth >= 3 {
                    return Some(Err(McpRpcError::PolicyDenied(
                        "maximum sub-run delegation depth (3) reached".to_owned(),
                    )));
                }
                let Some(bridge) = self.delegate_bridge.get().and_then(std::sync::Weak::upgrade)
                else {
                    return Some(Err(McpRpcError::Internal(
                        "sub-run delegate bridge is not attached".to_owned(),
                    )));
                };
                let agent_id = args
                    .get("agent_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("codex")
                    .to_owned();
                let prompt = args
                    .get("prompt")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("");
                if prompt.is_empty() {
                    return Some(Err(McpRpcError::InvalidParams(
                        "missing or empty prompt".to_owned(),
                    )));
                }
                let mode = match args.get("mode").and_then(Value::as_str) {
                    Some("plan") => SubRunDelegateMode::Plan,
                    Some("delegate") => SubRunDelegateMode::Delegate,
                    _ => SubRunDelegateMode::Review,
                };
                let model = args
                    .get("model")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned);
                let requested_perm = match mode {
                    SubRunDelegateMode::Review | SubRunDelegateMode::Plan => {
                        Some(PermissionMode::ReadOnly)
                    }
                    SubRunDelegateMode::Delegate => args
                        .get("permission_mode")
                        .and_then(Value::as_str)
                        .and_then(|raw| match raw {
                            "read_only" => Some(PermissionMode::ReadOnly),
                            "ask" => Some(PermissionMode::Ask),
                            "smart" => Some(PermissionMode::Smart),
                            "auto" => Some(PermissionMode::Auto),
                            _ => None,
                        }),
                };
                let requested_tier = requested_perm.map(PermissionMode::to_risk_tier);
                let req = crate::infra::SubRunDelegateRequest {
                    parent_run_id: active.run_id.clone(),
                    thread_id: active.thread_id.clone(),
                    workspace_id: active.workspace_id.clone(),
                    workspace_root: active.workspace_root.clone(),
                    agent_id,
                    model,
                    mode,
                    prompt: prompt.to_owned(),
                    parent_depth: active.subrun_depth,
                    parent_permission_mode: active.permission_mode,
                    requested_permission_mode: requested_perm,
                    parent_risk_tier: active.risk_tier,
                    requested_risk_tier: requested_tier,
                };
                bridge
                    .spawn_delegated_subrun(req)
                    .await
                    .map_err(McpRpcError::from)
                    .and_then(|rec| {
                        serde_json::to_string_pretty(&rec)
                            .map_err(|e| McpRpcError::Internal(e.to_string()))
                    })
            }
            _ => return None,
        };
        Some(text_res.map(|text| {
            json!({
                "content": [{ "type": "text", "text": text }]
            })
        }))
    }
}

pub(super) fn builtin_legato_context_tools() -> Vec<Value> {
    vec![
        json!({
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
        }),
        json!({
            "name": "legato_read_artifact",
            "description": "Read a persisted Legato artifact (Discussion Room transcript, Workflow NodeArtifact, or Thread Ledger) by ID.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "artifact_id": { "type": "string" }
                },
                "required": ["artifact_id"]
            }
        }),
        json!({
            "name": "legato_get_thread_context",
            "description": "Fetch messages, runs, patches, and attention items for a specific Legato thread.",
            "inputSchema": {
                "type": "object",
                "properties": { "thread_id": { "type": "string" } },
                "required": ["thread_id"]
            }
        }),
        json!({
            "name": "legato_get_patch_diff",
            "description": "Fetch the exact unified diff and inline review comments for a Legato Patch.",
            "inputSchema": {
                "type": "object",
                "properties": { "patch_id": { "type": "string" } },
                "required": ["patch_id"]
            }
        }),
        json!({
            "name": "legato_remember",
            "description": "Propose a durable repository fact, convention, or user preference for the user to review and confirm. Creates a Suggested item only (never activates silently; max 3 per run).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "content": { "type": "string", "description": "Concise rule or factual memory to propose." },
                    "scope_hint": { "type": "string", "enum": ["personal", "workspace"] },
                    "kind_hint": { "type": "string", "enum": ["rule", "memory"] }
                },
                "required": ["content"]
            }
        }),
        json!({
            "name": "legato_recall",
            "description": "Search active Legato rules and memories relevant to a query in Personal scope and the current workspace.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 20 }
                },
                "required": ["query"]
            }
        }),
        json!({
            "name": "legato_list_memory",
            "description": "List active Legato rules and memories for Personal scope and the current workspace.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scope": { "type": "string", "enum": ["personal", "workspace"] },
                    "kind": { "type": "string", "enum": ["rule", "memory"] }
                }
            }
        }),
        json!({
            "name": "legato_list_rules",
            "description": "Compatibility alias for legato_list_memory (global/project/thread scope).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scope": { "type": "string", "enum": ["global", "project", "thread"] },
                    "scope_id": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "legato_delegate",
            "description": "Delegate a focused review, plan, or sub-task to another Legato Harness (e.g., codex, claude, kimi) with shared ThreadLedger context and monotonic permission attenuation (max depth 3). Returns the completed result directly; NEVER sleep or poll in a loop.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "agent_id": { "type": "string", "description": "Target harness id (e.g. codex, claude, agy, kimi, opencode)." },
                    "mode": { "type": "string", "enum": ["review", "plan", "delegate"] },
                    "prompt": { "type": "string", "description": "Focused task instructions for the delegated harness." },
                    "model": { "type": "string", "description": "Optional explicit model override for the sub-agent." },
                    "permission_mode": { "type": "string", "enum": ["read_only", "ask", "smart", "auto"] }
                },
                "required": ["agent_id", "prompt"]
            }
        }),
    ]
}
