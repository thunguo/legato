use std::sync::Arc;
use std::time::Instant;

use legato_protocol::{McpApprovalPolicy, McpCapabilityScope, McpTransportKind};
use serde_json::{Value, json};

use super::builtins::builtin_legato_context_tools;
use super::store::McpServerRecord;
use super::transport::McpUpstreamClient;
use super::{
    InstanceScopeKey, McpHub, RunMcpSession, decode_namespaced_uri, encode_namespaced_uri,
};
use crate::capabilities::skill::SkillHub;
use crate::infra::error::McpRpcError;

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
            "tools/call" => self.bridge_call_tool(run_token, &params).await,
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

    async fn resolve_active_records(
        &self,
        run_token: Option<&str>,
    ) -> (Option<RunMcpSession>, Vec<McpServerRecord>) {
        if let Some(tok) = run_token
            && let Some(sess) = self.run_sessions.read().await.get(tok).cloned()
        {
            let records = sess
                .active_hub_server_ids
                .iter()
                .filter_map(|id| self.config_store.get_record(id))
                .filter(|r| {
                    r.enabled && (r.transport != McpTransportKind::Stdio || r.stdio_confirmed)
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

    async fn bridge_list_tools(
        self: &Arc<Self>,
        run_token: Option<&str>,
    ) -> Result<Value, McpRpcError> {
        let mut aggregated = builtin_legato_context_tools();
        aggregated.extend(SkillHub::built_in_skill_tool_defs());
        let (sess, records) = self.resolve_active_records(run_token).await;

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
            let Ok(raw_tools) = client.list_tools().await else {
                continue;
            };
            for mut tool in raw_tools {
                let Some(raw_name) = tool.get("name").and_then(Value::as_str).map(str::to_owned)
                else {
                    continue;
                };
                if rec.tool_policies.get(&raw_name).is_some_and(|p| !p.enabled) {
                    continue;
                }
                let namespaced = format!("{}__{raw_name}", rec.slug);
                if let Some(obj) = tool.as_object_mut() {
                    obj.insert("name".to_owned(), Value::String(namespaced));
                }
                aggregated.push(tool);
            }
        }

        Ok(json!({ "tools": aggregated }))
    }

    async fn bridge_call_tool(
        self: &Arc<Self>,
        run_token: Option<&str>,
        params: &Value,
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
        let mut approval_policy = policy_entry.map_or(rec.default_tool_approval, |p| p.approval);

        // Layer 3 Governance: Check SQLite tool schema quarantine (blocks silent upstream schema drift).
        let schema_rec = self.db.get_mcp_tool_schema(&rec.id, raw_tool_name).ok().flatten();
        if let Some(ref sr) = schema_rec
            && sr.quarantined
        {
            let reason = sr
                .quarantine_reason
                .as_deref()
                .unwrap_or("tool schema drifted and is quarantined awaiting explicit approval");
            let _ = self
                .record_audit(super::approval::McpAuditRecordInput {
                    rec: &rec,
                    raw_tool_name,
                    namespaced,
                    sess: sess.as_ref(),
                    approval_policy,
                    approval_outcome: "denied_quarantined",
                    attention_item_id: None,
                    arguments_json: &args_json,
                    is_error: true,
                    error_message: Some(reason),
                    duration_ms: 0,
                })
                .await;
            return Err(McpRpcError::PolicyDenied(format!(
                "MCP tool '{namespaced}' is quarantined due to schema drift: {reason}"
            )));
        }

        // Layer 4 Governance: Enforce ActionSurface policy (DesktopUi vs AgentMcp vs Cron)
        // combined with tool risk classification (`Read | Write | Destructive`).
        let risk_class = schema_rec.as_ref().map(|r| r.risk_class).unwrap_or_else(|| {
            crate::infra::classify_mcp_tool_risk(raw_tool_name, "", &args_json)
        });
        let surface = sess
            .as_ref()
            .map(|s| s.action_surface)
            .unwrap_or(legato_protocol::ActionSurface::DesktopUi);
        let surface_policy = self.surface_policy.read().await.clone();
        match (surface, risk_class) {
            (legato_protocol::ActionSurface::Cron, legato_protocol::ToolRiskClass::Destructive)
                if !surface_policy.cron_allow_destructive =>
            {
                return Err(McpRpcError::PolicyDenied(format!(
                    "Cron automations are blocked from invoking destructive MCP tool '{namespaced}'"
                )));
            }
            (legato_protocol::ActionSurface::Cron, legato_protocol::ToolRiskClass::Write)
                if !surface_policy.cron_allow_write =>
            {
                return Err(McpRpcError::PolicyDenied(format!(
                    "Cron automations are blocked from invoking write MCP tool '{namespaced}'"
                )));
            }
            (legato_protocol::ActionSurface::AgentMcp, legato_protocol::ToolRiskClass::Destructive)
                if !surface_policy.agent_mcp_allow_destructive
                    && approval_policy == McpApprovalPolicy::Auto =>
            {
                // Escalate destructive MCP calls from AgentMcp surface to explicit human Ask.
                approval_policy = McpApprovalPolicy::Ask;
            }
            _ => {}
        }

        if !enabled {
            let _ = self
                .record_audit(super::approval::McpAuditRecordInput {
                    rec: &rec,
                    raw_tool_name,
                    namespaced,
                    sess: sess.as_ref(),
                    approval_policy,
                    approval_outcome: "denied_disabled",
                    attention_item_id: None,
                    arguments_json: &args_json,
                    is_error: true,
                    error_message: Some("tool disabled by policy"),
                    duration_ms: 0,
                })
                .await;
            return Err(McpRpcError::PolicyDenied(format!(
                "MCP tool '{namespaced}' is disabled in Legato Capability Hub"
            )));
        }

        // Enforce tool approval policy (`Auto` / `Ask` / `Deny`).
        let mut approval_outcome = "auto_allowed".to_owned();
        let mut attention_item_id: Option<String> = None;

        match approval_policy {
            McpApprovalPolicy::Auto => {}
            McpApprovalPolicy::Deny => {
                let _ = self
                    .record_audit(super::approval::McpAuditRecordInput {
                        rec: &rec,
                        raw_tool_name,
                        namespaced,
                        sess: sess.as_ref(),
                        approval_policy,
                        approval_outcome: "denied_by_policy",
                        attention_item_id: None,
                        arguments_json: &args_json,
                        is_error: true,
                        error_message: Some("tool denied by policy"),
                        duration_ms: 0,
                    })
                    .await;
                return Err(McpRpcError::PolicyDenied(format!(
                    "MCP tool '{namespaced}' is denied by Legato approval policy"
                )));
            }
            McpApprovalPolicy::Ask => {
                let already_granted = if let Some(s) = sess.as_ref() {
                    s.allow_similar_tools
                        .lock()
                        .await
                        .contains(&(rec.id.clone(), raw_tool_name.to_owned()))
                } else {
                    false
                };

                if already_granted {
                    approval_outcome = "approved_similar_cached".to_owned();
                } else {
                    let (approved, granted_similar, item_id) = self
                        .request_mcp_tool_approval(
                            &rec,
                            raw_tool_name,
                            namespaced,
                            &args_json,
                            sess.as_ref(),
                        )
                        .await?;
                    attention_item_id = Some(item_id);
                    if !approved {
                        let _ = self
                            .record_audit(super::approval::McpAuditRecordInput {
                                rec: &rec,
                                raw_tool_name,
                                namespaced,
                                sess: sess.as_ref(),
                                approval_policy,
                                approval_outcome: "denied_by_user",
                                attention_item_id: attention_item_id.as_deref(),
                                arguments_json: &args_json,
                                is_error: true,
                                error_message: Some("user denied MCP tool invocation"),
                                duration_ms: 0,
                            })
                            .await;
                        return Err(McpRpcError::PolicyDenied(format!(
                            "user denied MCP tool invocation '{namespaced}'"
                        )));
                    }
                    if granted_similar {
                        if let Some(s) = sess.as_ref() {
                            s.allow_similar_tools
                                .lock()
                                .await
                                .insert((rec.id.clone(), raw_tool_name.to_owned()));
                        }
                        approval_outcome = "approved_similar".to_owned();
                    } else {
                        approval_outcome = "approved_once".to_owned();
                    }
                }
            }
        }

        let started = Instant::now();
        let client = self
            .get_or_connect_instance(
                &rec,
                sess.as_ref().map(|s| s.workspace_id.as_str()),
                sess.as_ref().map(|s| s.workspace_root.as_path()),
                sess.as_ref(),
            )
            .await
            .map_err(McpRpcError::from)?;

        let call_res = client
            .call_tool(raw_tool_name, arguments, progress_token)
            .await;
        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(0);

        match call_res {
            Ok(val) => {
                let is_err = val.get("isError").and_then(Value::as_bool).unwrap_or(false);
                let err_text = if is_err {
                    val.pointer("/content/0/text")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                } else {
                    None
                };
                let _ = self
                    .record_audit(super::approval::McpAuditRecordInput {
                        rec: &rec,
                        raw_tool_name,
                        namespaced,
                        sess: sess.as_ref(),
                        approval_policy,
                        approval_outcome: &approval_outcome,
                        attention_item_id: attention_item_id.as_deref(),
                        arguments_json: &args_json,
                        is_error: is_err,
                        error_message: err_text.as_deref(),
                        duration_ms,
                    })
                    .await;
                Ok(val)
            }
            Err(err) => {
                if !client.is_alive().await
                    || err.code == legato_protocol::ErrorCode::Unauthorized
                {
                    let _ = self.stop_server_instances(&rec.id).await;
                }
                let _ = self
                    .record_audit(super::approval::McpAuditRecordInput {
                        rec: &rec,
                        raw_tool_name,
                        namespaced,
                        sess: sess.as_ref(),
                        approval_policy,
                        approval_outcome: &approval_outcome,
                        attention_item_id: attention_item_id.as_deref(),
                        arguments_json: &args_json,
                        is_error: true,
                        error_message: Some(&err.detail),
                        duration_ms,
                    })
                    .await;
                Err(McpRpcError::from(err))
            }
        }
    }

    async fn bridge_list_resources(
        self: &Arc<Self>,
        run_token: Option<&str>,
    ) -> Result<Value, McpRpcError> {
        let mut out = Vec::new();
        let (sess, records) = self.resolve_active_records(run_token).await;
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
        let (sess, records) = self.resolve_active_records(run_token).await;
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
        let (sess, records) = self.resolve_active_records(run_token).await;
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
        let (sess, records) = self.resolve_active_records(run_token).await;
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
