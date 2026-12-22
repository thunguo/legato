use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http::{Method, Request};
use http_body_util::{BodyExt, Full};
use legato_db::NewAttentionItem;
use legato_protocol::{
    AttentionDecisionAction, AttentionKind, AttentionOption, AttentionSummaryState, ErrorCode,
    McpApprovalPolicy, NoteDeliveryMode, RpcError,
};
use serde_json::{Value, json};

use super::store::McpServerRecord;
use super::transport::build_http_client;
use super::{McpHub, RunMcpSession};
use crate::infra::error::McpRpcError;

pub(super) enum ToolApproval {
    Once,
    Similar,
    Denied,
    Expired(McpRpcError),
}

impl McpHub {
    // -----------------------------------------------------------------------
    // Approval (`AttentionKind::McpToolApproval`), Sampling & Elicitation
    // -----------------------------------------------------------------------

    pub(super) async fn request_mcp_tool_approval(
        &self,
        rec: &McpServerRecord,
        raw_tool_name: &str,
        namespaced: &str,
        args_json: &str,
        sess: Option<&RunMcpSession>,
        code: Option<&super::code::CodeCall<'_>>,
    ) -> Result<(ToolApproval, String), McpRpcError> {
        let (ws_id, ws_name, thread_id, thread_title) = self
            .resolve_attention_scope(sess)
            .await
            .map_err(McpRpcError::from)?;

        let once_only = code.and_then(|c| c.decision.get()).is_some_and(|d| {
            d.origin == Some(legato_protocol::PolicyOrigin::BuiltinHardline)
                || d.matched_rule_id.is_some()
        });
        let mut arguments = serde_json::from_str::<Value>(args_json).unwrap_or_else(|_| json!({}));
        if code.is_some() && !super::code_schema::allows_storage(&arguments) {
            arguments = json!({"redacted":true,"sha256":super::code::digest(args_json.as_bytes())});
        }
        let (item, rx) = self
            .attention
            .raise_blocking_with_waiter(
                NewAttentionItem {
                    kind: AttentionKind::McpToolApproval,
                    workspace_id: ws_id,
                    workspace_name: ws_name,
                    thread_id,
                    thread_title,
                    run_id: sess.map(|s| s.run_id.clone()),
                    node_id: sess.map(|s| s.node_id.clone()),
                    agent_id: sess.map(|s| s.agent_id.clone()),
                    slot_key: sess.and_then(|s| s.slot_key.clone()),
                    slot_label: sess.and_then(|s| s.slot_label.clone()),
                    group_key: sess.map(|s| s.run_id.clone()),
                    title: match code {
                        Some(c) => format!(
                            "Code Mode #{} · {} · {}",
                            c.ordinal, rec.name, raw_tool_name
                        ),
                        None => format!("MCP {} · {}", rec.name, raw_tool_name),
                    },
                    question: format!(
                        "允许通过 MCP Server「{}」调用工具 `{}` 吗？",
                        rec.name, raw_tool_name
                    ),
                    consequence: format!(
                        "调用命名空间工具 `{namespaced}`，结果将返回给当前执行者。"
                    ),
                    evidence_json: json!({
                        "tool_name": namespaced,
                        "server_id": rec.id,
                        "server_name": rec.name,
                        "raw_tool": raw_tool_name,
                        "action_surface": sess.map(|s| s.action_surface),
                        "code_execution":code.map(|c|c.execution_id()),
                        "code_ordinal":code.map(|c|c.ordinal),
                        "tool_risk_class":code.and_then(|c|c.risk.get()),
                        "arguments": arguments
                    })
                    .to_string(),
                    options: vec![
                        AttentionOption {
                            id: "allow".to_owned(),
                            label: "允许本次".to_owned(),
                            description: None,
                            action: Some("allow".to_owned()),
                            high_impact: false,
                        },
                        AttentionOption {
                            id: "allow_similar".to_owned(),
                            label: "本会话同类放行".to_owned(),
                            description: Some(format!("本会话允许 {namespaced}，仍须遵守安全护栏")),
                            action: Some("allow_similar".to_owned()),
                            high_impact: false,
                        },
                        AttentionOption {
                            id: "deny".to_owned(),
                            label: "拒绝".to_owned(),
                            description: None,
                            action: Some("deny".to_owned()),
                            high_impact: false,
                        },
                    ]
                    .into_iter()
                    .filter(|o| !once_only || o.id != "allow_similar")
                    .collect(),
                    original_input: sess
                        .map(|s| s.original_input.clone())
                        .unwrap_or_else(|| format!("MCP tool call: {namespaced}")),
                    summary: None,
                    summary_state: AttentionSummaryState::None,
                    resolver_ref: Some(rec.id.clone()),
                },
                false,
            )
            .await
            .map_err(McpRpcError::from)?;

        let item_id = item.id.clone();
        let answer = if let Some(c) = code {
            match c.approval(rx).await {
                Ok(answer) => answer,
                Err(e) => {
                    let _ = self
                        .attention
                        .expire_item(&item_id, "Code Mode cancelled or timed out")
                        .await;
                    return Ok((ToolApproval::Expired(e), item_id));
                }
            }
        } else {
            rx.await
        };
        match answer {
            Ok(envelope) => {
                let decision = match envelope.decision.action {
                    AttentionDecisionAction::Allow => ToolApproval::Once,
                    AttentionDecisionAction::AllowSimilar if !once_only => ToolApproval::Similar,
                    _ => ToolApproval::Denied,
                };
                let _ = envelope.ack_tx.send(Ok(NoteDeliveryMode::None));
                Ok((decision, item_id))
            }
            Err(_) => Ok((ToolApproval::Denied, item_id)),
        }
    }

    pub(super) async fn handle_reverse_sampling(
        self: &Arc<Self>,
        rec: &McpServerRecord,
        params: Value,
        sess: Option<RunMcpSession>,
    ) -> Result<Value, McpRpcError> {
        match rec.sampling_policy {
            McpApprovalPolicy::Deny => {
                return Err(McpRpcError::PolicyDenied(format!(
                    "MCP server '{}' sampling request denied by policy",
                    rec.name
                )));
            }
            McpApprovalPolicy::Ask => {
                let (ws_id, ws_name, thread_id, thread_title) = self
                    .resolve_attention_scope(sess.as_ref())
                    .await
                    .map_err(McpRpcError::from)?;
                let preview = params
                    .pointer("/messages/0/content/text")
                    .and_then(Value::as_str)
                    .unwrap_or("请求通过 Legato 网关生成模型补全");
                let (_item, rx) = self
                    .attention
                    .raise_blocking_with_waiter(
                        NewAttentionItem {
                            kind: AttentionKind::McpSampling,
                            workspace_id: ws_id,
                            workspace_name: ws_name,
                            thread_id,
                            thread_title,
                            run_id: sess.as_ref().map(|s| s.run_id.clone()),
                            node_id: sess.as_ref().map(|s| s.node_id.clone()),
                            agent_id: sess.as_ref().map(|s| s.agent_id.clone()),
                            slot_key: sess.as_ref().and_then(|s| s.slot_key.clone()),
                            slot_label: sess.as_ref().and_then(|s| s.slot_label.clone()),
                            group_key: sess.as_ref().map(|s| s.run_id.clone()),
                            title: format!("MCP 采样请求 · {}", rec.name),
                            question: format!(
                                "MCP Server「{}」发起模型采样（sampling/createMessage），是否允许经 Legato 网关执行？",
                                rec.name
                            ),
                            consequence: "将消耗 Legato 网关所配模型源的 1 次调用额度。".to_owned(),
                            evidence_json: json!({
                                "server_name": rec.name,
                                "preview": preview,
                                "sampling_request": params
                            })
                            .to_string(),
                            options: vec![
                                AttentionOption {
                                    id: "allow".to_owned(),
                                    label: "允许经网关采样".to_owned(),
                                    description: None,
                                    action: Some("allow".to_owned()),
                                    high_impact: false,
                                },
                                AttentionOption {
                                    id: "deny".to_owned(),
                                    label: "拒绝".to_owned(),
                                    description: None,
                                    action: Some("deny".to_owned()),
                                    high_impact: false,
                                },
                            ],
                            original_input: sess
                                .as_ref()
                                .map(|s| s.original_input.clone())
                                .unwrap_or_else(|| preview.to_owned()),
                            summary: None,
                            summary_state: AttentionSummaryState::None,
                            resolver_ref: Some(rec.id.clone()),
                        },
                        false,
                    )
                    .await
                    .map_err(McpRpcError::from)?;

                let approved = match rx.await {
                    Ok(env) => {
                        let ok = matches!(
                            env.decision.action,
                            AttentionDecisionAction::Allow | AttentionDecisionAction::AllowSimilar
                        );
                        let _ = env.ack_tx.send(Ok(NoteDeliveryMode::None));
                        ok
                    }
                    Err(_) => false,
                };
                if !approved {
                    return Err(McpRpcError::PolicyDenied(
                        "user denied MCP sampling request".to_owned(),
                    ));
                }
            }
            McpApprovalPolicy::Auto => {}
        }

        // Route sampling/createMessage directly through Legato's embedded AI Gateway!
        let (target_id, default_model) = self
            .resolve_sampling_gateway_target(sess.as_ref())
            .ok_or_else(|| {
                McpRpcError::UpstreamFailed(
                    "no enabled Legato Gateway provider configured for MCP sampling/createMessage"
                        .to_owned(),
                )
            })?;

        let requested_model = params
            .pointer("/modelPreferences/hints/0/name")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or(default_model);

        let mut messages = Vec::new();
        if let Some(sys) = params.get("systemPrompt").and_then(Value::as_str)
            && !sys.trim().is_empty()
        {
            messages.push(json!({ "role": "system", "content": sys }));
        }
        if let Some(arr) = params.get("messages").and_then(Value::as_array) {
            for m in arr {
                let role = m.get("role").and_then(Value::as_str).unwrap_or("user");
                let text = m
                    .pointer("/content/text")
                    .and_then(Value::as_str)
                    .or_else(|| m.get("content").and_then(Value::as_str))
                    .unwrap_or("");
                messages.push(json!({ "role": role, "content": text }));
            }
        }
        let max_tokens = params
            .get("maxTokens")
            .and_then(Value::as_u64)
            .unwrap_or(1024);

        let endpoint = format!(
            "{}/v1/chat/completions",
            self.gateway.target_base_url(&target_id)
        );
        let req_body = json!({
            "model": requested_model,
            "messages": messages,
            "max_tokens": max_tokens,
            "stream": false
        });
        let http = build_http_client().map_err(McpRpcError::from)?;
        let http_req = Request::builder()
            .method(Method::POST)
            .uri(&endpoint)
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {}", self.gateway.token))
            .body(Full::new(Bytes::from(
                serde_json::to_vec(&req_body).unwrap_or_default(),
            )))
            .map_err(|e| McpRpcError::UpstreamFailed(e.to_string()))?;

        let resp = tokio::time::timeout(Duration::from_secs(60), http.request(http_req))
            .await
            .map_err(|_| {
                McpRpcError::UpstreamFailed("Legato Gateway sampling request timed out".to_owned())
            })?
            .map_err(|e| {
                McpRpcError::UpstreamFailed(format!("Legato Gateway sampling failed: {e}"))
            })?;

        let status = resp.status();
        let bytes = resp
            .into_body()
            .collect()
            .await
            .map_err(|e| McpRpcError::UpstreamFailed(e.to_string()))?
            .to_bytes();
        if !status.is_success() {
            return Err(McpRpcError::UpstreamFailed(format!(
                "Legato Gateway returned HTTP {}: {}",
                status.as_u16(),
                String::from_utf8_lossy(&bytes).trim()
            )));
        }

        let val: Value = serde_json::from_slice(&bytes)
            .map_err(|e| McpRpcError::UpstreamFailed(e.to_string()))?;
        let content_text = val
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let model_used = val
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or(&requested_model)
            .to_owned();
        let stop_reason = val
            .pointer("/choices/0/finish_reason")
            .and_then(Value::as_str)
            .unwrap_or("endTurn")
            .to_owned();

        Ok(json!({
            "role": "assistant",
            "content": {
                "type": "text",
                "text": content_text
            },
            "model": model_used,
            "stopReason": stop_reason
        }))
    }

    pub(super) async fn handle_reverse_elicitation(
        self: &Arc<Self>,
        rec: &McpServerRecord,
        params: Value,
        sess: Option<RunMcpSession>,
    ) -> Result<Value, McpRpcError> {
        let (ws_id, ws_name, thread_id, thread_title) = self
            .resolve_attention_scope(sess.as_ref())
            .await
            .map_err(McpRpcError::from)?;

        let message = params
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("MCP Server 需要你补充信息")
            .to_owned();
        let schema = params
            .get("requestedSchema")
            .cloned()
            .unwrap_or_else(|| json!({}));

        // Extract enum options & primary property name from JSON Schema so the Inbox renders
        // crisp selectable options whenever available.
        let mut primary_field = "value".to_owned();
        let mut options = Vec::new();
        if let Some(props) = schema.get("properties").and_then(Value::as_object)
            && let Some((first_key, first_spec)) = props.iter().next()
        {
            primary_field = first_key.clone();
            if let Some(enum_vals) = first_spec.get("enum").and_then(Value::as_array) {
                for ev in enum_vals {
                    if let Some(s) = ev.as_str() {
                        options.push(AttentionOption {
                            id: s.to_owned(),
                            label: s.to_owned(),
                            description: first_spec
                                .get("description")
                                .and_then(Value::as_str)
                                .map(str::to_owned),
                            action: Some("answer".to_owned()),
                            high_impact: false,
                        });
                    }
                }
            }
        }

        let (_item, rx) = self
            .attention
            .raise_blocking_with_waiter(
                NewAttentionItem {
                    kind: AttentionKind::McpElicitation,
                    workspace_id: ws_id,
                    workspace_name: ws_name,
                    thread_id,
                    thread_title,
                    run_id: sess.as_ref().map(|s| s.run_id.clone()),
                    node_id: sess.as_ref().map(|s| s.node_id.clone()),
                    agent_id: sess.as_ref().map(|s| s.agent_id.clone()),
                    slot_key: sess.as_ref().and_then(|s| s.slot_key.clone()),
                    slot_label: sess.as_ref().and_then(|s| s.slot_label.clone()),
                    group_key: sess.as_ref().map(|s| s.run_id.clone()),
                    title: format!("MCP 信息补充 · {}", rec.name),
                    question: message.clone(),
                    consequence: format!(
                        "你的答复将直接返回给 MCP Server「{}」以继续当前工具执行。",
                        rec.name
                    ),
                    evidence_json: json!({
                        "server_name": rec.name,
                        "requestedSchema": schema
                    })
                    .to_string(),
                    options,
                    original_input: sess
                        .as_ref()
                        .map(|s| s.original_input.clone())
                        .unwrap_or(message),
                    summary: None,
                    summary_state: AttentionSummaryState::None,
                    resolver_ref: Some(rec.id.clone()),
                },
                true,
            )
            .await
            .map_err(McpRpcError::from)?;

        match rx.await {
            Ok(env) => {
                let _ = env.ack_tx.send(Ok(NoteDeliveryMode::InlineWithResponse));
                match env.decision.action {
                    AttentionDecisionAction::Deny => Ok(json!({ "action": "decline" })),
                    AttentionDecisionAction::Answer | AttentionDecisionAction::Allow => {
                        let raw_val = env
                            .decision
                            .answer_text
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                            .or_else(|| env.decision.selected_option_ids.first().cloned())
                            .or_else(|| env.decision.note.clone())
                            .unwrap_or_default();
                        // If user supplied a JSON object matching the full schema, pass it directly.
                        let content = if raw_val.starts_with('{')
                            && let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw_val)
                        {
                            Value::Object(map)
                        } else {
                            let mut map = serde_json::Map::new();
                            map.insert(primary_field, Value::String(raw_val));
                            Value::Object(map)
                        };
                        Ok(json!({
                            "action": "accept",
                            "content": content
                        }))
                    }
                    _ => Ok(json!({ "action": "cancel" })),
                }
            }
            Err(_) => Ok(json!({ "action": "cancel" })),
        }
    }

    fn resolve_sampling_gateway_target(
        &self,
        sess: Option<&RunMcpSession>,
    ) -> Option<(String, String)> {
        if let Some(tid) = sess.and_then(|s| s.gateway_target_id.clone()) {
            let mdl = sess
                .and_then(|s| s.gateway_model.clone())
                .unwrap_or_else(|| "default".to_owned());
            return Some((tid, mdl));
        }
        let providers = self.gateway.vault.list_providers();
        let first = providers.into_iter().find(|p| p.enabled)?;
        let mdl = first
            .default_model
            .or_else(|| first.models.first().cloned())
            .unwrap_or_else(|| "default".to_owned());
        Some((first.id, mdl))
    }

    async fn resolve_attention_scope(
        &self,
        sess: Option<&RunMcpSession>,
    ) -> Result<(String, String, String, String), RpcError> {
        if let Some(s) = sess {
            return Ok((
                s.workspace_id.clone(),
                s.workspace_name.clone(),
                s.thread_id.clone(),
                s.thread_title.clone(),
            ));
        }
        self.db
            .run_write(|s| {
                let workspaces = s.list_workspaces()?;
                let Some(ws) = workspaces.first() else {
                    return Err(legato_db::DbError::NotFound(
                        "no workspace available for MCP attention prompt".to_owned(),
                    ));
                };
                let threads = s.list_threads(Some(&ws.id), true)?;
                let thread = if let Some(t) = threads.into_iter().next() {
                    t
                } else {
                    s.create_thread(&ws.id, None, "MCP Hub", ws.mode)?
                };
                Ok((ws.id.clone(), ws.name.clone(), thread.id, thread.title))
            })
            .await
            .map_err(|err| match err {
                legato_db::DbError::NotFound(msg) => RpcError::new(ErrorCode::InvalidParams, msg),
                other => RpcError::from(other),
            })
    }

    pub(super) async fn record_audit(
        &self,
        entry: McpAuditRecordInput<'_>,
    ) -> Result<String, RpcError> {
        let server_id = entry.rec.id.clone();
        let server_name = entry.rec.name.clone();
        let raw_tool_name = entry.raw_tool_name.to_owned();
        let namespaced = entry.namespaced.to_owned();
        let workspace_id = entry.sess.map(|s| s.workspace_id.clone());
        let thread_id = entry.sess.map(|s| s.thread_id.clone());
        let run_id = entry.sess.map(|s| s.run_id.clone());
        let node_id = entry.sess.map(|s| s.node_id.clone());
        let agent_id = entry.sess.map(|s| s.agent_id.clone());
        let approval_policy = entry.approval_policy;
        let approval_outcome = entry.approval_outcome.to_owned();
        let attention_item_id = entry.attention_item_id.map(str::to_owned);
        let arguments_json = entry.arguments_json.to_owned();
        let idempotency_key = entry.idempotency_key.map(str::to_owned);
        let is_error = entry.is_error;
        let error_message = entry.error_message.map(str::to_owned);
        let duration_ms = entry.duration_ms;
        let code = entry.code;

        self.db
            .run_write(move |s| {
                let audit = legato_db::NewMcpAuditLog {
                    server_id: &server_id,
                    server_name: &server_name,
                    tool_name: &raw_tool_name,
                    namespaced_name: &namespaced,
                    workspace_id: workspace_id.as_deref(),
                    thread_id: thread_id.as_deref(),
                    run_id: run_id.as_deref(),
                    node_id: node_id.as_deref(),
                    agent_id: agent_id.as_deref(),
                    approval_policy,
                    approval_outcome: &approval_outcome,
                    attention_item_id: attention_item_id.as_deref(),
                    arguments_json: &arguments_json,
                    idempotency_key: idempotency_key.as_deref(),
                    is_error,
                    error_message: error_message.as_deref(),
                    duration_ms,
                };
                if let Some((execution, ordinal, args_hash, schema_hash)) = code {
                    s.insert_code_call_audit(audit, &execution, ordinal, &args_hash, &schema_hash)
                } else {
                    s.insert_mcp_audit_log(audit)
                }
                .map(|entry| entry.id)
            })
            .await
            .map_err(RpcError::from)
    }
}

pub(super) struct McpAuditRecordInput<'a> {
    pub rec: &'a McpServerRecord,
    pub raw_tool_name: &'a str,
    pub namespaced: &'a str,
    pub sess: Option<&'a RunMcpSession>,
    pub approval_policy: McpApprovalPolicy,
    pub approval_outcome: &'a str,
    pub attention_item_id: Option<&'a str>,
    pub arguments_json: &'a str,
    pub idempotency_key: Option<&'a str>,
    pub is_error: bool,
    pub error_message: Option<&'a str>,
    pub duration_ms: u64,
    pub code: Option<(String, u32, String, String)>,
}
