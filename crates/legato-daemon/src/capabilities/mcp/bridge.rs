use std::sync::Arc;
use std::time::Instant;

use legato_protocol::{
    McpBridgeNotificationEvent, McpCapabilityScope, McpTransportKind, PolicyEffect, PolicyOrigin,
    PushEvent,
};
use serde_json::{Value, json};

use super::builtins::builtin_legato_context_tools;
use super::store::McpServerRecord;
use super::transport::McpUpstreamClient;
use super::{
    InstanceScopeKey, McpHub, RunMcpSession, decode_namespaced_uri, encode_namespaced_uri,
    progressive_discovery,
};
use crate::capabilities::skill::SkillHub;
use crate::infra::PolicyEvalContext;
use crate::infra::error::McpRpcError;

/// Built-in progressive discovery meta-tools (`mcp_*` prefix preserves `architecture_layers.rs` contract).
pub(crate) fn progressive_mcp_meta_tools() -> Vec<Value> {
    vec![
        json!({
            "name": "mcp_search_tools",
            "description": "Search available MCP tools across connected and lazy servers by keyword or server slug. Returns matching namespaced tool names, descriptions, and input schemas, and unlocks them for this run.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Keywords matching tool name, description, or server slug (empty lists top tools)"
                    },
                    "server": {
                        "type": "string",
                        "description": "Optional MCP server slug filter"
                    },
                    "detail": {"type":"string","enum":["full","signature"],"description":"Use signature for compact, non-executable field hints."},
                    "limit": {
                        "type": "integer",
                        "description": "Maximum tools to return (1..=20, default 8)"
                    }
                }
            }
        }),
        json!({
            "name": "mcp_call_tool",
            "description": "Invoke any discovered MCP tool by its namespaced name (`<server_slug>__<tool_name>`). Enforces full Legato PolicyEvaluator guardrails, schema quarantine, Inbox approval, and audit logging.",
            "inputSchema": {
                "type": "object",
                "required": ["tool_name"],
                "properties": {
                    "tool_name": {
                        "type": "string",
                        "description": "Namespaced MCP tool name (`<server_slug>__<tool_name>`)"
                    },
                    "arguments": {
                        "type": "object",
                        "description": "JSON arguments object forwarded to the upstream MCP tool"
                    }
                }
            }
        }),
    ]
}

impl McpHub {
    /// Handle one MCP JSON-RPC 2.0 request/notification arriving from a `legatod mcp --run <token>`
    /// stdio relay process (or standalone `legato mcp` without `--run`).
    pub async fn handle_bridge_rpc(
        self: &Arc<Self>,
        run_token: Option<&str>,
        req: &Value,
    ) -> Option<Value> {
        let method = req.get("method").and_then(Value::as_str).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

        // Expired run tokens must never fall back to standalone DesktopUi access.
        if let Some(token) = run_token
            && !self.run_sessions.read().await.contains_key(token)
        {
            return req.get("id").map(|id| json!({
                "jsonrpc": "2.0", "id": id,
                "error": McpRpcError::PolicyDenied("inactive MCP run".to_owned()).to_json_error()
            }));
        }

        // Notifications (no `id`):
        let Some(id) = req.get("id").cloned() else {
            match method {
                "notifications/cancelled" => {
                    self.forward_cancellation(run_token, &params).await;
                }
                "notifications/roots/list_changed" => {
                    self.forward_roots_changed(run_token).await;
                }
                _ => {}
            }
            return None;
        };

        let result: Result<Value, McpRpcError> = match method {
            "initialize" => Ok(json!({
                "protocolVersion": crate::capabilities::mcp::transport::MCP_PROTOCOL_VERSION,
                "capabilities": {
                    "tools": { "listChanged": true },
                    "resources": { "subscribe": true, "listChanged": true },
                    "prompts": { "listChanged": true },
                    "logging": {}
                },
                "serverInfo": {
                    "name": "legato_hub",
                    "version": env!("CARGO_PKG_VERSION")
                }
            })),
            "ping" => Ok(json!({})),
            "tools/list" => self.bridge_list_tools(run_token).await,
            "tools/call" => self.bridge_call_tool(run_token, &params, &id).await,
            "resources/list" => self.bridge_list_resources(run_token).await,
            "resources/templates/list" => self.bridge_list_resource_templates(run_token).await,
            "resources/read" => self.bridge_read_resource(run_token, &params).await,
            "resources/subscribe" => {
                self.bridge_subscribe_resource(run_token, &params, true)
                    .await
            }
            "resources/unsubscribe" => {
                self.bridge_subscribe_resource(run_token, &params, false)
                    .await
            }
            "prompts/list" => self.bridge_list_prompts(run_token).await,
            "prompts/get" => self.bridge_get_prompt(run_token, &params).await,
            "logging/setLevel" => self.bridge_set_logging_level(run_token, &params).await,
            other => Err(McpRpcError::MethodNotFound(format!(
                "unknown MCP method '{other}'"
            ))),
        };

        Some(match result {
            Ok(val) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": val
            }),
            Err(err) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": err.to_json_error()
            }),
        })
    }

    pub(super) fn notify_tool_change(&self, s: &RunMcpSession) {
        self.attention
            .publisher()
            .emit(PushEvent::McpBridgeNotification(
                McpBridgeNotificationEvent {
                    run_token: s.run_token.clone(),
                    notification: json!({
                        "jsonrpc": "2.0",
                        "method": "notifications/tools/list_changed",
                        "params": {}
                    }),
                },
            ));
    }

    pub(super) async fn resolve_active_records(
        &self,
        run_token: Option<&str>,
    ) -> (Option<RunMcpSession>, Vec<McpServerRecord>) {
        if let Some(tok) = run_token {
            let Some(sess) = self.run_sessions.read().await.get(tok).cloned() else {
                return (None, Vec::new());
            };
            let records = sess
                .active_hub_server_ids
                .iter()
                .filter_map(|id| self.config_store.get_record(id))
                .filter(|r| {
                    r.enabled
                        && !r.direct_mode
                        && r.allows_run(&sess.workspace_id, &sess.agent_id)
                        && (r.transport != McpTransportKind::Stdio || r.stdio_confirmed)
                })
                .collect();
            return (Some(sess), records);
        }
        // Standalone `legato mcp` without `--run`: expose all globally enabled confirmed Hub servers.
        let records = self
            .config_store
            .list_records()
            .into_iter()
            .filter(|r| {
                r.enabled
                    && !r.direct_mode
                    && r.scope == McpCapabilityScope::Global
                    && (r.transport != McpTransportKind::Stdio || r.stdio_confirmed)
            })
            .collect();
        (None, records)
    }

    async fn probe_catalog(
        self: &Arc<Self>,
        rec: &McpServerRecord,
        sess: Option<&RunMcpSession>,
    ) -> Result<Vec<legato_db::McpToolSchemaRecord>, McpRpcError> {
        let client = self
            .get_or_connect_instance(
                rec,
                sess.map(|s| s.workspace_id.as_str()),
                sess.map(|s| s.workspace_root.as_path()),
                sess,
            )
            .await?;
        self.refresh_tool_catalog(rec, &client).await?;
        Ok(self.db.list_mcp_tool_schemas_for_server(&rec.id)?)
    }

    async fn bridge_list_tools(
        self: &Arc<Self>,
        run_token: Option<&str>,
    ) -> Result<Value, McpRpcError> {
        let mut aggregated = builtin_legato_context_tools();
        aggregated.extend(SkillHub::built_in_skill_tool_defs());
        let (sess, records) = self.resolve_active_records(run_token).await;
        let cfg = self.config_store.discovery_config();
        if sess.as_ref().is_some_and(|s| super::code::enabled(&cfg, s)) {
            aggregated.push(super::code::definition());
        }
        let mut catalogs = Vec::new();
        let mut total = 0;
        // Count ALL warm catalogs before deciding to connect any cold server.
        for rec in &records {
            let rows = self.db.list_mcp_tool_schemas_for_server(&rec.id)?;
            total += rows
                .iter()
                .filter(|row| {
                    rec.tool_policies
                        .get(&row.tool_name)
                        .is_none_or(|p| p.enabled)
                })
                .count();
            catalogs.push((rec, rows));
        }
        for (rec, rows) in &mut catalogs {
            if rows.is_empty()
                && (rec.directly_requested(sess.as_ref()) || !progressive_discovery(&cfg, total))
                && let Ok(fresh) = self.probe_catalog(rec, sess.as_ref()).await
            {
                total += fresh
                    .iter()
                    .filter(|row| {
                        rec.tool_policies
                            .get(&row.tool_name)
                            .is_none_or(|p| p.enabled)
                    })
                    .count();
                *rows = fresh;
            }
        }
        let progressive = !records.is_empty() && progressive_discovery(&cfg, total);
        if progressive {
            aggregated.extend(progressive_mcp_meta_tools());
        }
        let unlocked = if let Some(s) = &sess {
            s.unlocked_tools.read().await.clone()
        } else {
            Default::default()
        };
        for (rec, rows) in catalogs {
            let prioritized = sess
                .as_ref()
                .is_some_and(|s| s.prioritized_mcps.contains(&rec.slug));
            for row in rows {
                let policy = rec.tool_policies.get(&row.tool_name);
                let name = format!("{}__{}", rec.slug, row.tool_name);
                if policy.is_some_and(|p| !p.enabled)
                    || (progressive
                        && !prioritized
                        && !policy.is_some_and(|p| p.pinned)
                        && !unlocked.contains(&name))
                {
                    continue;
                }
                let schema = serde_json::from_str::<Value>(&row.input_schema_json)
                    .unwrap_or_else(|_| json!({"type":"object"}));
                aggregated.push(
                    json!({"name": name, "description": row.description, "inputSchema": schema}),
                );
            }
        }
        Ok(json!({ "tools": aggregated }))
    }

    // Harness initialization often lists prompts/resources and sets logging
    // immediately after tools/list. Keep hidden progressive servers asleep.
    async fn discovery_records(
        &self,
        run_token: Option<&str>,
    ) -> Result<(Option<RunMcpSession>, Vec<McpServerRecord>), McpRpcError> {
        let (sess, mut records) = self.resolve_active_records(run_token).await;
        let cfg = self.config_store.discovery_config();
        let mut total = 0;
        if cfg.mode == legato_protocol::McpToolDiscoveryMode::Auto {
            for rec in &records {
                total += self
                    .db
                    .list_mcp_tool_schemas_for_server(&rec.id)?
                    .iter()
                    .filter(|row| {
                        rec.tool_policies
                            .get(&row.tool_name)
                            .is_none_or(|p| p.enabled)
                    })
                    .count();
            }
        }
        if progressive_discovery(&cfg, total) {
            let instances = self.instances.lock().await;
            records.retain(|rec| {
                rec.directly_requested(sess.as_ref())
                    || instances.keys().any(|key| {
                        key.server_id == rec.id
                            && match &key.scope {
                                InstanceScopeKey::Global => true,
                                InstanceScopeKey::Workspace(id) => {
                                    id == sess.as_ref().map_or("__default__", |s| &s.workspace_id)
                                }
                                InstanceScopeKey::PerRun(token) => {
                                    sess.as_ref().is_some_and(|s| &s.run_token == token)
                                }
                            }
                    })
            });
        }
        Ok((sess, records))
    }

    async fn dispatch_mcp_search_tools(
        self: &Arc<Self>,
        run_token: Option<&str>,
        arguments: &Value,
    ) -> Result<Value, McpRpcError> {
        let compact = match arguments.get("detail") {
            None => false,
            Some(v) if v == "full" => false,
            Some(v) if v == "signature" => true,
            _ => {
                return Err(McpRpcError::InvalidParams(
                    "detail must be full or signature".into(),
                ));
            }
        };
        let query = arguments
            .get("query")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_lowercase();
        let server_filter = arguments
            .get("server")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase);
        let limit = arguments
            .get("limit")
            .and_then(Value::as_u64)
            .map(|n| usize::try_from(n).unwrap_or(8))
            .unwrap_or(8)
            .clamp(1, 20);

        let (sess, records) = self.resolve_active_records(run_token).await;
        let query_tokens: Vec<&str> = query.split_whitespace().collect();

        struct ScoredTool {
            score: i32,
            namespaced: String,
            server_slug: String,
            raw_name: String,
            description: String,
            input_schema: Value,
            quarantined: bool,
        }

        let mut scored: Vec<ScoredTool> = Vec::new();
        for rec in &records {
            if let Some(ref sf) = server_filter
                && !rec.slug.eq_ignore_ascii_case(sf)
                && !rec.name.eq_ignore_ascii_case(sf)
                && !rec.id.eq_ignore_ascii_case(sf)
            {
                continue;
            }
            let mut rows = self.db.list_mcp_tool_schemas_for_server(&rec.id)?;
            if rows.is_empty() && server_filter.is_some() {
                rows = self.probe_catalog(rec, sess.as_ref()).await?;
            }

            for row in rows {
                if rec
                    .tool_policies
                    .get(&row.tool_name)
                    .is_some_and(|p| !p.enabled)
                {
                    continue;
                }
                let ns = format!("{}__{}", rec.slug, row.tool_name);
                let hay_name = ns.to_lowercase();
                let hay_desc = row.description.to_lowercase();
                let score = if query_tokens.is_empty() {
                    1
                } else {
                    let mut s = 0i32;
                    for tok in &query_tokens {
                        if row.tool_name.eq_ignore_ascii_case(tok) || hay_name == *tok {
                            s += 100;
                        } else if hay_name.contains(tok) {
                            s += 30;
                        } else if hay_desc.contains(tok) || rec.slug.to_lowercase().contains(tok) {
                            s += 10;
                        }
                    }
                    s
                };
                if score > 0 {
                    let input_schema = serde_json::from_str::<Value>(&row.input_schema_json)
                        .unwrap_or_else(|_| json!({ "type": "object" }));
                    scored.push(ScoredTool {
                        score,
                        namespaced: ns,
                        server_slug: rec.slug.clone(),
                        raw_name: row.tool_name,
                        description: row.description,
                        input_schema,
                        quarantined: row.quarantined,
                    });
                }
            }
        }

        scored.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| a.namespaced.cmp(&b.namespaced))
        });
        scored.truncate(limit);

        // Unlock top K (<= 8) matched tools in RunMcpSession and notify Harness if `mcp_list_changed` is supported!
        let mut list_changed_emitted = false;
        if let Some(ref s) = sess {
            let mut guard = s.unlocked_tools.write().await;
            let mut newly_unlocked = false;
            for item in scored.iter().take(8) {
                if guard.insert(item.namespaced.clone()) {
                    newly_unlocked = true;
                }
            }
            drop(guard);
            if newly_unlocked && s.mcp_list_changed {
                list_changed_emitted = true;
                self.notify_tool_change(s);
            }
        }

        let unlocked = if let Some(s) = &sess {
            s.unlocked_tools.read().await.clone()
        } else {
            Default::default()
        };
        let results: Vec<Value> = scored
            .into_iter()
            .map(|t| {
                if compact {
                    return json!({"tool_name":t.namespaced,"signature":super::code_schema::signature(&t.input_schema),"quarantined":t.quarantined,"unlocked":unlocked.contains(&t.namespaced)});
                }
                json!({
                    "tool_name": t.namespaced,
                    "server": t.server_slug,
                    "raw_name": t.raw_name,
                    "description": t.description,
                    "inputSchema": t.input_schema,
                    "quarantined": t.quarantined,
                })
            })
            .collect();
        let text = serde_json::to_string_pretty(&json!({
            "tools": results,
            "list_changed_emitted": list_changed_emitted,
            "hint": "Call any discovered tool directly (if list_changed supported) or via mcp_call_tool(tool_name, arguments)."
        }))
        .unwrap_or_else(|_| "{}".to_owned());

        Ok(json!({
            "content": [{ "type": "text", "text": text }],
            "isError": false
        }))
    }

    async fn bridge_call_tool(
        self: &Arc<Self>,
        run_token: Option<&str>,
        params: &Value,
        request_id: &Value,
    ) -> Result<Value, McpRpcError> {
        let namespaced = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| McpRpcError::InvalidParams("missing tool name".to_owned()))?;
        let arguments = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let progress_token = params.pointer("/_meta/progressToken").cloned();

        // Progressive MCP Discovery meta-tools (`mcp_search_tools` & `mcp_call_tool`).
        if namespaced == "mcp_execute" {
            return self.execute_code(run_token, &arguments, request_id).await;
        }
        if namespaced == "mcp_search_tools" {
            return self.dispatch_mcp_search_tools(run_token, &arguments).await;
        }
        if namespaced == "mcp_call_tool" {
            let target_tool = arguments
                .get("tool_name")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    McpRpcError::InvalidParams(
                        "mcp_call_tool requires string `tool_name`".to_owned(),
                    )
                })?;
            let target_args = arguments
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            return self
                .bridge_call_upstream_tool(
                    run_token,
                    target_tool,
                    target_args,
                    progress_token,
                    request_id,
                    None,
                )
                .await;
        }

        // Built-in `legato_*` context tools (with active run session context for memory tools).
        let run_session = match run_token {
            Some(tok) => self.run_sessions.read().await.get(tok).cloned(),
            None => None,
        };
        if let Some(builtin_res) = self
            .try_dispatch_builtin_tool(namespaced, &arguments, run_session.as_ref())
            .await
        {
            return builtin_res;
        }

        // Built-in progressive Skill disclosure tools (`skill_list`, `skill_read`, `skill_files`).
        if matches!(namespaced, "skill_list" | "skill_read" | "skill_files") {
            let active_skills = if let Some(tok) = run_token
                && let Some(sess) = self.run_sessions.read().await.get(tok).cloned()
            {
                sess.active_skills
            } else {
                let skill_hub = Arc::clone(&self.skill_hub);
                tokio::task::spawn_blocking(move || skill_hub.global_active_skills())
                    .await
                    .unwrap_or_default()
            };
            let tool = namespaced.to_owned();
            return tokio::task::spawn_blocking(move || {
                SkillHub::execute_skill_tool(&tool, &arguments, &active_skills)
            })
            .await
            .unwrap_or_else(|e| Err(McpRpcError::Internal(e.to_string())));
        }

        self.bridge_call_upstream_tool(
            run_token,
            namespaced,
            arguments,
            progress_token,
            request_id,
            None,
        )
        .await
    }

    pub(super) async fn tool_context<'a>(
        &self,
        sess: Option<&'a RunMcpSession>,
        schema: Option<&'a legato_db::McpToolSchemaRecord>,
        raw_tool_name: &str,
        approval_policy: legato_protocol::McpApprovalPolicy,
    ) -> PolicyEvalContext<'a> {
        PolicyEvalContext {
            workspace_id: sess.map(|s| s.workspace_id.as_str()),
            workspace_root: sess.map(|s| s.workspace_root.as_path()),
            thread_id: sess.map(|s| s.thread_id.as_str()),
            run_id: sess.map(|s| s.run_id.as_str()),
            action_surface: sess.map_or(legato_protocol::ActionSurface::DesktopUi, |s| {
                s.action_surface
            }),
            surface_policy: self.surface_policy.read().await.clone(),
            tool_risk_class: schema.map_or_else(
                || crate::infra::classify_mcp_tool_risk(raw_tool_name, "", "{}"),
                |r| r.risk_class,
            ),
            schema_quarantined: schema.is_some_and(|r| r.quarantined),
            schema_quarantine_reason: schema.and_then(|r| r.quarantine_reason.as_deref()),
            base_approval: approval_policy,
        }
    }

    pub(super) async fn bridge_call_upstream_tool(
        self: &Arc<Self>,
        run_token: Option<&str>,
        namespaced: &str,
        arguments: Value,
        progress_token: Option<Value>,
        request_id: &Value,
        code: Option<&super::code::CodeCall<'_>>,
    ) -> Result<Value, McpRpcError> {
        let (server_slug, raw_tool_name) = namespaced.split_once("__").ok_or_else(|| {
            McpRpcError::MethodNotFound(format!("unknown MCP tool '{namespaced}'"))
        })?;

        let (sess, records) = self.resolve_active_records(run_token).await;
        let rec = records
            .into_iter()
            .find(|r| r.slug == server_slug)
            .ok_or_else(|| {
                McpRpcError::MethodNotFound(format!(
                    "MCP server '{server_slug}' is not active for this run"
                ))
            })?;

        let args_json = serde_json::to_string(&arguments).unwrap_or_else(|_| "{}".to_owned());
        let policy_entry = rec.tool_policies.get(raw_tool_name);
        let enabled = policy_entry.is_none_or(|p| p.enabled);
        let approval_policy = policy_entry.map_or(rec.default_tool_approval, |p| p.approval);

        let started = Instant::now();
        let mut approval_outcome = "validation_failed";
        let mut idempotency_key = None;
        let mut attention_item_id = None;
        // Keep one audit exit for direct and nested calls, including failures
        // during catalog verification, connection and Inbox delivery.
        let result: Result<Value, McpRpcError> = async {
            if !enabled {
                approval_outcome = "denied_disabled";
                return Err(McpRpcError::PolicyDenied(format!(
                    "MCP tool '{namespaced}' is disabled in Legato Capability Hub"
                )));
            }
            if !arguments.is_object() || raw_tool_name.is_empty() {
                return Err(McpRpcError::InvalidParams(
                    "expected a tool name and object arguments".to_owned(),
                ));
            }
            let mut client: Option<Arc<McpUpstreamClient>> = None;
            let mut grant_similar = false;
            let mut approved_decision = None;
            let mut grant_id = None;
            // Reject known denials before starting a lazy server. Repeat policy
            // evaluation after the handshake and after any Inbox wait.
            loop {
                let schema = self.db.get_mcp_tool_schema(&rec.id, raw_tool_name)?;
                let ctx = self
                    .tool_context(
                        sess.as_ref(),
                        schema.as_ref(),
                        raw_tool_name,
                        approval_policy,
                    )
                    .await;
                let decision = if code.is_some() {
                    self.policy.evaluate_code_tool(
                        &rec.id,
                        &rec.slug,
                        raw_tool_name,
                        &arguments,
                        &ctx,
                    )
                } else {
                    self.policy.evaluate_mcp_tool(
                        &rec.id,
                        &rec.slug,
                        raw_tool_name,
                        &arguments,
                        &ctx,
                    )
                };
                if decision.effect == PolicyEffect::Deny {
                    approval_outcome = if ctx.schema_quarantined {
                        "denied_quarantined"
                    } else {
                        "denied_by_policy"
                    };
                    return Err(McpRpcError::PolicyDenied(decision.reason));
                }
                if let Some(c) = code {
                    c.verify(self).await?;
                    c.check(&rec, schema.as_ref(), &arguments)?;
                    if approved_decision.as_ref().is_some_and(|d| d != &decision) {
                        approval_outcome = "denied_by_policy";
                        return Err(McpRpcError::PolicyDenied(
                            "MCP approval policy changed".into(),
                        ));
                    }
                }
                let Some(upstream) = client.as_ref() else {
                    approval_outcome = "connection_failed";
                    let connecting = self.get_or_connect_instance(
                        &rec,
                        ctx.workspace_id,
                        ctx.workspace_root,
                        sess.as_ref(),
                    );
                    let upstream = if let Some(c) = code {
                        c.upstream(connecting).await??
                    } else {
                        connecting.await?
                    };
                    approval_outcome = "schema_verification_failed";
                    if upstream.tool_hashes.lock().await.is_none() {
                        let refresh = self.refresh_tool_catalog(&rec, &upstream);
                        if let Some(c) = code {
                            c.upstream(refresh).await??;
                        } else {
                            refresh.await?;
                        }
                    }
                    client = Some(upstream);
                    continue;
                };
                let hashes = upstream.tool_hashes.lock().await;
                let live_hash = hashes.as_ref().and_then(|h| h.get(raw_tool_name));
                if !schema.as_ref().is_some_and(|r| {
                    !r.input_schema_json.is_empty() && live_hash == Some(&r.approved_hash)
                }) {
                    approval_outcome = "schema_verification_failed";
                    return Err(McpRpcError::PolicyDenied(format!(
                        "MCP tool '{namespaced}' missing or schema unverified"
                    )));
                }
                drop(hashes);
                let expired = if let Some(token) = run_token {
                    !self.run_sessions.read().await.contains_key(token)
                } else {
                    false
                };
                if expired || self.config_store.get_record(&rec.id).as_ref() != Some(&rec) {
                    approval_outcome = "denied_by_policy";
                    return Err(McpRpcError::PolicyDenied(
                        "MCP configuration or session changed during dispatch".to_owned(),
                    ));
                }
                // A carried grant is informational only. The persisted session
                // rule may have been revoked, or a stronger Ask may apply.
                if decision.effect == PolicyEffect::Ask && attention_item_id.is_none() {
                    approval_outcome = "approval_failed";
                    if let Some(c) = code {
                        let _ = c.risk.set(ctx.tool_risk_class);
                        let _ = c.decision.set(decision.clone());
                    }
                    use super::approval::ToolApproval;
                    let (answer, item_id) = self
                        .request_mcp_tool_approval(
                            &rec,
                            raw_tool_name,
                            namespaced,
                            &args_json,
                            sess.as_ref(),
                            code,
                        )
                        .await?;
                    approved_decision = Some(decision);
                    attention_item_id = Some(item_id);
                    grant_similar = match answer {
                        ToolApproval::Once => false,
                        ToolApproval::Similar => true,
                        ToolApproval::Expired(error) => {
                            approval_outcome = "approval_expired";
                            return Err(error);
                        }
                        ToolApproval::Denied => {
                            approval_outcome = "denied_by_user";
                            return Err(McpRpcError::PolicyDenied(format!(
                                "user denied MCP tool invocation '{namespaced}'"
                            )));
                        }
                    };
                    continue;
                }
                approval_outcome = if attention_item_id.is_some() {
                    if grant_similar && let Some(s) = sess.as_ref() {
                        let granted = self.policy.register_session_mcp_allow_similar(
                            &s.thread_id,
                            &rec.id,
                            &rec.name,
                            raw_tool_name,
                        )?;
                        grant_id = Some(granted.id);
                        s.allow_similar_tools
                            .lock()
                            .await
                            .insert((rec.id.clone(), raw_tool_name.to_owned()));
                        "approved_similar"
                    } else {
                        "approved_once"
                    }
                } else if decision.origin == Some(PolicyOrigin::SessionAllowSimilar) {
                    "approved_similar_cached"
                } else {
                    "auto_allowed"
                };
                // Reserve only after the last schema, policy and session check.
                // Direct and progressive tool calls share this dispatch boundary.
                if ctx.tool_risk_class != legato_protocol::ToolRiskClass::Read {
                    let identity = if let Some(c) = code {
                        Some(format!("code:{}:{}", c.execution_id(), c.ordinal))
                    } else {
                        run_token.map(|token| format!("{token}:{request_id}"))
                    };
                    let session = sess.clone();
                    let name = namespaced.to_owned();
                    idempotency_key = Some(
                        self.db
                            .run_write(move |db| {
                                let scope = session.as_ref().map_or(
                                    legato_db::EffectScope::Standalone,
                                    |s| legato_db::EffectScope::Node {
                                        run_id: &s.run_id,
                                        node_id: &s.node_id,
                                        attempt_epoch: s.attempt_epoch,
                                    },
                                );
                                db.begin_external_side_effect(
                                    scope,
                                    legato_db::ExternalOperation::McpWrite(&name),
                                    identity.as_deref(),
                                )
                            })
                            .await?,
                    );
                }
                let call = if let Some(c) = code {
                    let authorization = async {
                        let live = c
                            .revalidate(
                                self,
                                namespaced,
                                &arguments,
                                &decision,
                                grant_id.as_deref(),
                            )
                            .await?;
                        if upstream
                            .tool_hashes
                            .lock()
                            .await
                            .as_ref()
                            .and_then(|h| h.get(raw_tool_name))
                            .map(String::as_str)
                            != Some(c.hash())
                        {
                            return Err(McpRpcError::PolicyDenied(
                                "Code tool schema changed".into(),
                            ));
                        }
                        c.verify(self).await?;
                        let _ = c.authorized.set(live);
                        Ok(())
                    }
                    .await;
                    if let Err(error) = authorization {
                        approval_outcome = "denied_by_policy";
                        if let Some(key) = idempotency_key.clone() {
                            self.db
                                .run_write(move |db| {
                                    db.finish_external_side_effect(
                                        &key,
                                        legato_protocol::ExternalSideEffectStatus::Failed,
                                    )
                                })
                                .await?;
                        }
                        return Err(error);
                    }
                    match c
                        .upstream(upstream.call_code_tool(
                            raw_tool_name,
                            arguments,
                            progress_token,
                            idempotency_key.as_deref(),
                        ))
                        .await
                    {
                        Ok(Ok(v))
                            if v.get("isError").is_none_or(Value::is_boolean)
                                && (v["content"].is_array()
                                    || v.get("structuredContent").is_some()) =>
                        {
                            Ok(v)
                        }
                        other => {
                            let kind = match other {
                                Ok(Err(e)) => e.code,
                                _ => legato_protocol::ErrorCode::InternalError,
                            };
                            Err(legato_protocol::RpcError::new(
                                kind,
                                "Code tool failed, do not replay uncertain writes",
                            ))
                        }
                    }
                } else {
                    upstream
                        .call_tool(
                            raw_tool_name,
                            arguments,
                            progress_token,
                            idempotency_key.as_deref(),
                        )
                        .await
                };
                if let Some(key) = idempotency_key.clone() {
                    use legato_protocol::ExternalSideEffectStatus as Status;
                    let status = match &call {
                        Ok(value) if value["isError"] == true => Status::Failed,
                        Ok(value) if value.is_object() => Status::Completed,
                        _ => Status::Unknown,
                    };
                    self.db
                        .run_write(move |db| db.finish_external_side_effect(&key, status))
                        .await?;
                }
                if let Err(err) = &call
                    && (err.code == legato_protocol::ErrorCode::Unauthorized
                        || !upstream.is_alive().await)
                {
                    self.stop_server_instances(&rec.id).await;
                }
                return call.map_err(McpRpcError::from);
            }
        }
        .await;
        let error = match &result {
            Err(err) => Some(err.to_string()),
            Ok(val) if val["isError"] == true => Some(
                val.pointer("/content/0/text")
                    .and_then(Value::as_str)
                    .unwrap_or("MCP tool failed")
                    .to_owned(),
            ),
            Ok(_) => None,
        };
        let args_hash = super::code::digest(args_json.as_bytes());
        let audit_args = if code.is_some() {
            json!({"sha256":args_hash}).to_string()
        } else {
            args_json
        };
        self.record_audit(super::approval::McpAuditRecordInput {
            code: code.map(|c| {
                (
                    c.execution_id().to_owned(),
                    c.ordinal,
                    args_hash,
                    c.hash().to_owned(),
                )
            }),
            rec: &rec,
            raw_tool_name,
            namespaced,
            sess: sess.as_ref(),
            approval_policy,
            approval_outcome,
            attention_item_id: attention_item_id.as_deref(),
            arguments_json: &audit_args,
            idempotency_key: idempotency_key.as_deref(),
            is_error: error.is_some(),
            error_message: if code.is_some() {
                error.as_ref().map(|_| "Code tool rejected or failed")
            } else {
                error.as_deref()
            },
            duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(0),
        })
        .await?;
        result
    }

    async fn bridge_list_resources(
        self: &Arc<Self>,
        run_token: Option<&str>,
    ) -> Result<Value, McpRpcError> {
        let mut out = Vec::new();
        let (sess, records) = self.discovery_records(run_token).await?;
        for rec in records {
            let Ok(client) = self
                .get_or_connect_instance(
                    &rec,
                    sess.as_ref().map(|s| s.workspace_id.as_str()),
                    sess.as_ref().map(|s| s.workspace_root.as_path()),
                    sess.as_ref(),
                )
                .await
            else {
                continue;
            };
            let Ok(items) = client.list_resources().await else {
                continue;
            };
            for mut r in items {
                if let Some(orig_uri) = r.get("uri").and_then(Value::as_str).map(str::to_owned) {
                    let ns_uri = encode_namespaced_uri(&rec.slug, &orig_uri);
                    if let Some(obj) = r.as_object_mut() {
                        obj.insert("uri".to_owned(), Value::String(ns_uri));
                    }
                    out.push(r);
                }
            }
        }
        Ok(json!({ "resources": out }))
    }

    async fn bridge_list_resource_templates(
        self: &Arc<Self>,
        run_token: Option<&str>,
    ) -> Result<Value, McpRpcError> {
        let mut out = Vec::new();
        let (sess, records) = self.discovery_records(run_token).await?;
        for rec in records {
            let Ok(client) = self
                .get_or_connect_instance(
                    &rec,
                    sess.as_ref().map(|s| s.workspace_id.as_str()),
                    sess.as_ref().map(|s| s.workspace_root.as_path()),
                    sess.as_ref(),
                )
                .await
            else {
                continue;
            };
            let Ok(items) = client.list_resource_templates().await else {
                continue;
            };
            for mut r in items {
                if let Some(orig) = r
                    .get("uriTemplate")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                {
                    let ns = encode_namespaced_uri(&rec.slug, &orig);
                    if let Some(obj) = r.as_object_mut() {
                        obj.insert("uriTemplate".to_owned(), Value::String(ns));
                    }
                    out.push(r);
                }
            }
        }
        Ok(json!({ "resourceTemplates": out }))
    }

    async fn bridge_read_resource(
        self: &Arc<Self>,
        run_token: Option<&str>,
        params: &Value,
    ) -> Result<Value, McpRpcError> {
        let uri = params
            .get("uri")
            .and_then(Value::as_str)
            .ok_or_else(|| McpRpcError::InvalidParams("missing resource uri".to_owned()))?;
        let (slug, orig_uri) = decode_namespaced_uri(uri).ok_or_else(|| {
            McpRpcError::InvalidParams(format!(
                "expected namespaced resource uri legato-mcp://<server>/<uri>, got '{uri}'"
            ))
        })?;
        let (sess, records) = self.resolve_active_records(run_token).await;
        let rec = records
            .into_iter()
            .find(|r| r.slug == slug)
            .ok_or_else(|| {
                McpRpcError::MethodNotFound(format!("MCP server '{slug}' not active"))
            })?;
        let client = self
            .get_or_connect_instance(
                &rec,
                sess.as_ref().map(|s| s.workspace_id.as_str()),
                sess.as_ref().map(|s| s.workspace_root.as_path()),
                sess.as_ref(),
            )
            .await
            .map_err(McpRpcError::from)?;
        client
            .read_resource(&orig_uri)
            .await
            .map_err(McpRpcError::from)
    }

    async fn bridge_subscribe_resource(
        self: &Arc<Self>,
        run_token: Option<&str>,
        params: &Value,
        subscribe: bool,
    ) -> Result<Value, McpRpcError> {
        let uri = params
            .get("uri")
            .and_then(Value::as_str)
            .ok_or_else(|| McpRpcError::InvalidParams("missing resource uri".to_owned()))?;
        let (slug, orig_uri) = decode_namespaced_uri(uri).ok_or_else(|| {
            McpRpcError::InvalidParams(format!("invalid namespaced resource uri '{uri}'"))
        })?;
        let (sess, records) = self.resolve_active_records(run_token).await;
        let rec = records
            .into_iter()
            .find(|r| r.slug == slug)
            .ok_or_else(|| {
                McpRpcError::MethodNotFound(format!("MCP server '{slug}' not active"))
            })?;
        let client = self
            .get_or_connect_instance(
                &rec,
                sess.as_ref().map(|s| s.workspace_id.as_str()),
                sess.as_ref().map(|s| s.workspace_root.as_path()),
                sess.as_ref(),
            )
            .await
            .map_err(McpRpcError::from)?;
        let res = if subscribe {
            client.subscribe_resource(&orig_uri).await
        } else {
            client.unsubscribe_resource(&orig_uri).await
        };
        res.map_err(McpRpcError::from)
    }

    async fn bridge_list_prompts(
        self: &Arc<Self>,
        run_token: Option<&str>,
    ) -> Result<Value, McpRpcError> {
        let mut out = Vec::new();
        let (sess, records) = self.discovery_records(run_token).await?;
        for rec in records {
            let Ok(client) = self
                .get_or_connect_instance(
                    &rec,
                    sess.as_ref().map(|s| s.workspace_id.as_str()),
                    sess.as_ref().map(|s| s.workspace_root.as_path()),
                    sess.as_ref(),
                )
                .await
            else {
                continue;
            };
            let Ok(items) = client.list_prompts().await else {
                continue;
            };
            for mut p in items {
                if let Some(orig) = p.get("name").and_then(Value::as_str).map(str::to_owned) {
                    if let Some(obj) = p.as_object_mut() {
                        obj.insert(
                            "name".to_owned(),
                            Value::String(format!("{}__{orig}", rec.slug)),
                        );
                    }
                    out.push(p);
                }
            }
        }
        Ok(json!({ "prompts": out }))
    }

    async fn bridge_get_prompt(
        self: &Arc<Self>,
        run_token: Option<&str>,
        params: &Value,
    ) -> Result<Value, McpRpcError> {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| McpRpcError::InvalidParams("missing prompt name".to_owned()))?;
        let arguments = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let (slug, orig) = name
            .split_once("__")
            .ok_or_else(|| McpRpcError::MethodNotFound(format!("unknown MCP prompt '{name}'")))?;
        let (sess, records) = self.resolve_active_records(run_token).await;
        let rec = records
            .into_iter()
            .find(|r| r.slug == slug)
            .ok_or_else(|| {
                McpRpcError::MethodNotFound(format!("MCP server '{slug}' not active"))
            })?;
        let client = self
            .get_or_connect_instance(
                &rec,
                sess.as_ref().map(|s| s.workspace_id.as_str()),
                sess.as_ref().map(|s| s.workspace_root.as_path()),
                sess.as_ref(),
            )
            .await
            .map_err(McpRpcError::from)?;
        client
            .get_prompt(orig, arguments)
            .await
            .map_err(McpRpcError::from)
    }

    async fn bridge_set_logging_level(
        self: &Arc<Self>,
        run_token: Option<&str>,
        params: &Value,
    ) -> Result<Value, McpRpcError> {
        let level = params
            .get("level")
            .and_then(Value::as_str)
            .unwrap_or("info");
        let (sess, records) = self.discovery_records(run_token).await?;
        for rec in records {
            if let Ok(client) = self
                .get_or_connect_instance(
                    &rec,
                    sess.as_ref().map(|s| s.workspace_id.as_str()),
                    sess.as_ref().map(|s| s.workspace_root.as_path()),
                    sess.as_ref(),
                )
                .await
            {
                let _ = client.set_logging_level(level).await;
            }
        }
        Ok(json!({}))
    }

    async fn forward_cancellation(&self, run_token: Option<&str>, params: &Value) {
        let Some(req_id) = params.get("requestId").cloned() else {
            return;
        };
        if run_token.is_some() && self.code_registry.cancel(run_token, Some(&req_id)) {
            return;
        }
        let reason = params.get("reason").and_then(Value::as_str);
        let clients: Vec<Arc<McpUpstreamClient>> = {
            let guard = self.instances.lock().await;
            guard
                .iter()
                .filter(|(k, _)| match (&k.scope, run_token) {
                    (InstanceScopeKey::PerRun(tok), Some(rt)) => tok == rt,
                    (InstanceScopeKey::Global | InstanceScopeKey::Workspace(_), _) => true,
                    _ => false,
                })
                .map(|(_, c)| Arc::clone(c))
                .collect()
        };
        for c in clients {
            let _ = c.cancel_request(req_id.clone(), reason).await;
        }
    }

    async fn forward_roots_changed(&self, run_token: Option<&str>) {
        let ws_id = if let Some(rt) = run_token {
            self.run_sessions
                .read()
                .await
                .get(rt)
                .map(|s| s.workspace_id.clone())
        } else {
            None
        };
        let clients: Vec<Arc<McpUpstreamClient>> = {
            let guard = self.instances.lock().await;
            guard
                .iter()
                .filter(|(k, _)| match (&k.scope, ws_id.as_deref(), run_token) {
                    (InstanceScopeKey::PerRun(tok), _, Some(rt)) => tok == rt,
                    (InstanceScopeKey::Workspace(w), Some(target), _) => w == target,
                    (InstanceScopeKey::Global, _, _) => true,
                    _ => false,
                })
                .map(|(_, c)| Arc::clone(c))
                .collect()
        };
        for c in clients {
            let _ = c.notify_roots_changed().await;
        }
    }

    // -----------------------------------------------------------------------
    // Internal Instance Pool & Helpers
}
