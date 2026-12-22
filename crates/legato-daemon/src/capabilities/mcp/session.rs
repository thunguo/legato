use std::collections::HashSet;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use legato_protocol::{
    ErrorCode, McpBridgeNotificationEvent, McpHealthStatus, McpInstancePolicy, McpTransportKind,
    PushEvent, RpcError,
};
use serde_json::{Value, json};
use tokio::sync::Mutex;
use uuid::Uuid;

use super::oauth::get_valid_oauth_access_token;
use super::scanner::native_fingerprints_for_harness;
use super::store::McpServerRecord;
use super::transport::{McpClientCallbacks, McpUpstreamClient};
use super::{
    DirectMcpSpec, InstanceKey, InstanceScopeKey, McpHub, McpRunInjection, RunMcpRegistration,
    RunMcpSession, ToolGrantSet, parse_prompt_infos, parse_resource_infos, progressive_discovery,
};
use crate::capabilities::skill::SkillHub;
use crate::infra::error::McpRpcError;
use crate::infra::runtime_contracts::RunCapabilityBridge;

impl RunCapabilityBridge for McpHub {
    fn prepare_run_injection(
        &self,
        reg: RunMcpRegistration,
    ) -> Pin<Box<dyn Future<Output = McpRunInjection> + Send + '_>> {
        Box::pin(McpHub::prepare_run_injection(self, reg))
    }

    fn set_run_governance(
        &self,
        run_token: &str,
        permission_mode: legato_protocol::PermissionMode,
        risk_tier: legato_protocol::PermissionRiskTier,
        action_surface: legato_protocol::ActionSurface,
        subrun_depth: u8,
        attempt_epoch: i64,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        let tok = run_token.to_owned();
        Box::pin(async move {
            if let Some(sess) = self.run_sessions.write().await.get_mut(&tok) {
                sess.permission_mode = permission_mode;
                sess.risk_tier = risk_tier;
                sess.action_surface = action_surface;
                sess.subrun_depth = subrun_depth;
                sess.attempt_epoch = attempt_epoch;
            }
        })
    }

    fn grants_for_run(
        &self,
        run_token: &str,
    ) -> Pin<Box<dyn Future<Output = Option<ToolGrantSet>> + Send + '_>> {
        let token = run_token.to_owned();
        Box::pin(async move { McpHub::grants_for_run(self, &token).await })
    }

    fn release_run_session(
        &self,
        run_token: &str,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        let token = run_token.to_owned();
        Box::pin(async move { McpHub::release_run_session(self, &token).await })
    }
}

impl McpHub {
    // -----------------------------------------------------------------------
    // Per-Run Registration, Dedup, Strict Mode & Failover Handoff Continuity
    // -----------------------------------------------------------------------

    /// Assemble the exact MCP capability set for one Harness run:
    /// - Filters enabled servers matching scope (Global / Workspace) & Harness allowlist & stdio confirmation.
    /// - Applies native deduplication when strict mode is off (identical `(name, content_hash)` skipped).
    /// - Splits Hub-aggregated servers vs `direct_mode` exceptions.
    /// - Registers an ephemeral `run_token` for `legatod mcp --socket <sock> --run <token>`.
    pub async fn prepare_run_injection(&self, reg: RunMcpRegistration) -> McpRunInjection {
        let strict_mode = self.config_store.is_strict_harness(&reg.agent_id);
        let native_fps = if strict_mode {
            Vec::new()
        } else {
            let agent_id_scan = reg.agent_id.clone();
            let ws_root_scan = reg.workspace_root.clone();
            let home_scan = reg.user_home_override.clone();
            tokio::task::spawn_blocking(move || {
                native_fingerprints_for_harness(
                    &agent_id_scan,
                    Some(&ws_root_scan),
                    home_scan.as_deref(),
                )
            })
            .await
            .unwrap_or_default()
        };

        let explicit_skills = extract_explicit_skill_directives(&reg.original_input);
        let explicit_mcps = extract_explicit_mcp_directives(&reg.original_input);
        let mut prioritized_mcps: Vec<String> = Vec::new();
        let records = self.config_store.list_records();
        let mut active_hub_server_ids = Vec::new();
        let mut direct_servers = Vec::new();
        let mut deduped_native_names = Vec::new();

        for rec in &records {
            if !rec.enabled || !rec.allows_run(&reg.workspace_id, &reg.agent_id) {
                continue;
            }
            if rec.transport == McpTransportKind::Stdio && !rec.stdio_confirmed {
                continue;
            }
            let explicitly_requested = explicit_mcps.iter().any(|tok| {
                rec.slug.eq_ignore_ascii_case(tok)
                    || rec.name.eq_ignore_ascii_case(tok)
                    || rec.id.eq_ignore_ascii_case(tok)
            });
            if explicitly_requested && !prioritized_mcps.iter().any(|s| s == &rec.slug) {
                prioritized_mcps.push(rec.slug.clone());
            }
            // An explicit request can override native deduplication only after scope checks.
            if !explicitly_requested
                && !strict_mode
                && native_fps.iter().any(|(n, h)| {
                    (n.eq_ignore_ascii_case(&rec.name) || n.eq_ignore_ascii_case(&rec.slug))
                        && h == &rec.content_hash
                })
            {
                deduped_native_names.push(rec.name.clone());
                continue;
            }

            if rec.direct_mode {
                let env = self.resolve_env_with_secrets(rec);
                let headers = self.resolve_headers_with_secrets(rec);
                direct_servers.push(DirectMcpSpec {
                    id: rec.id.clone(),
                    slug: rec.slug.clone(),
                    name: rec.name.clone(),
                    transport: rec.transport,
                    command: rec.command.clone(),
                    args: rec.args.clone(),
                    cwd: rec.cwd.clone(),
                    env,
                    url: rec.url.clone(),
                    headers,
                });
            } else {
                active_hub_server_ids.push(rec.id.clone());
            }
        }

        let skill_hub = Arc::clone(&self.skill_hub);
        let agent_id_for_skills = reg.agent_id.clone();
        let ws_id_for_skills = reg.workspace_id.clone();
        let ws_root_for_skills = reg.workspace_root.clone();
        let home_for_skills = reg.user_home_override.clone();
        let explicit_skills_bg = explicit_skills.clone();
        let (active_skills, activated_skills, explicit_skill_blocks) =
            tokio::task::spawn_blocking(move || {
                let active = skill_hub.resolve_active_skills_for_run(
                    &agent_id_for_skills,
                    &ws_id_for_skills,
                    &ws_root_for_skills,
                    strict_mode,
                    home_for_skills.as_deref(),
                );
                let mut activated: Vec<String> = Vec::new();
                let mut blocks: Vec<(String, String, String)> = Vec::new();
                for req_slug in &explicit_skills_bg {
                    let matched = active.iter().find(|sk| {
                        sk.slug.eq_ignore_ascii_case(req_slug)
                            || sk.name.eq_ignore_ascii_case(req_slug)
                    });
                    if let Some(sk) = matched
                        && !activated.iter().any(|s| s == &sk.slug)
                        && let Ok(body) = crate::capabilities::skill::store::read_skill_text_file(
                            &sk.root_path,
                            "SKILL.md",
                        )
                    {
                        let bounded: String = body.chars().take(8_000).collect();
                        activated.push(sk.slug.clone());
                        blocks.push((sk.slug.clone(), sk.root_path.display().to_string(), bounded));
                    }
                }
                (active, activated, blocks)
            })
            .await
            .unwrap_or_default();

        let mut skill_sections = Vec::new();
        if let Some(prog) = SkillHub::build_progressive_disclosure_prompt(&active_skills) {
            skill_sections.push(prog);
        }
        if !explicit_skill_blocks.is_empty() {
            let mut explicit_md = String::from(
                "## Explicitly Activated Skills ($skill)\n\
                 The user explicitly invoked these skills for this turn; follow their instructions directly:\n\n",
            );
            for (slug, root_path, body) in &explicit_skill_blocks {
                explicit_md.push_str(&format!(
                    "### Skill `${slug}` (read-only root: `{root_path}`)\n{body}\n\n"
                ));
            }
            skill_sections.push(explicit_md);
        }
        if !prioritized_mcps.is_empty() {
            let mut mcp_md = String::from(
                "## Explicitly Requested MCP Servers (@mcp)\n\
                 The user explicitly requested these MCP servers for this turn; prioritize their tools when applicable:\n",
            );
            for slug in &prioritized_mcps {
                mcp_md.push_str(&format!("- `@mcp:{slug}` (tools prefixed `{slug}__`)\n"));
            }
            skill_sections.push(mcp_md);
        }
        // Inject concise MCP server catalog summary when progressive tool discovery is active.
        let discovery_cfg = self.config_store.discovery_config();
        let mut cached_total_tools = 0usize;
        let mut server_summaries: Vec<(String, String, usize)> = Vec::new();
        for sid in &active_hub_server_ids {
            if let Some(rec) = records.iter().find(|r| &r.id == sid) {
                let count = self
                    .db
                    .list_mcp_tool_schemas_for_server(&rec.id)
                    .map(|v| {
                        v.iter()
                            .filter(|s| {
                                rec.tool_policies
                                    .get(&s.tool_name)
                                    .is_none_or(|p| p.enabled)
                            })
                            .count()
                    })
                    .unwrap_or(0);
                cached_total_tools += count;
                server_summaries.push((
                    rec.slug.clone(),
                    if rec.description.trim().is_empty() {
                        rec.name.clone()
                    } else {
                        rec.description.clone()
                    },
                    count,
                ));
            }
        }
        let progressive_catalog = if !server_summaries.is_empty()
            && progressive_discovery(&discovery_cfg, cached_total_tools)
        {
            let mut prog_md = String::new();
            for (slug, desc, count) in &server_summaries {
                let summary: String = desc
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .chars()
                    .take(160)
                    .collect();
                prog_md.push_str(&format!("- `{slug}` ({count} tools): {summary}\n"));
            }
            Some(prog_md)
        } else {
            None
        };
        let skill_prompt_section = if skill_sections.is_empty() {
            None
        } else {
            Some(skill_sections.join("\n"))
        };

        let run_token = format!("mcprun_{}", Uuid::new_v4().simple());
        let grants = reg
            .carry_over_grants
            .unwrap_or_else(|| Arc::new(Mutex::new(HashSet::new())));
        let session = RunMcpSession {
            run_token: run_token.clone(),
            workspace_id: reg.workspace_id,
            workspace_name: reg.workspace_name,
            workspace_root: reg.workspace_root,
            thread_id: reg.thread_id,
            thread_title: reg.thread_title,
            run_id: reg.run_id,
            node_id: reg.node_id,
            attempt_epoch: 1,
            mcp_list_changed: self
                .list_changed_lookup
                .get()
                .is_some_and(|lookup| lookup(&reg.agent_id)),
            agent_id: reg.agent_id,
            slot_key: reg.slot_key,
            slot_label: reg.slot_label,
            original_input: reg.original_input,
            gateway_target_id: reg.gateway_target_id,
            gateway_model: reg.gateway_model,
            active_hub_server_ids,
            prioritized_mcps: prioritized_mcps.clone(),
            unlocked_tools: Arc::new(tokio::sync::RwLock::new(HashSet::new())),
            active_skills,
            allow_similar_tools: grants,
            permission_mode: legato_protocol::PermissionMode::Ask,
            risk_tier: legato_protocol::PermissionRiskTier::Interactive,
            action_surface: legato_protocol::ActionSurface::AgentMcp,
            subrun_depth: 0,
        };
        let code_mode_enabled = super::code::enabled(&discovery_cfg, &session);
        self.run_sessions
            .write()
            .await
            .insert(run_token.clone(), session);

        let hub_command = resolve_mcp_bridge_binary(reg.hub_binary_override.as_deref());
        let hub_args = vec![
            "mcp".to_owned(),
            "--socket".to_owned(),
            reg.socket_path.display().to_string(),
            "--run".to_owned(),
            run_token.clone(),
        ];

        McpRunInjection {
            run_token,
            hub_server_name: "legato_hub".to_owned(),
            hub_command,
            hub_args,
            direct_servers,
            strict_mode,
            deduped_native_names,
            skill_prompt_section,
            progressive_catalog,
            code_mode_enabled,
            activated_skills,
            prioritized_mcps,
        }
    }

    /// Retrieve the live `allow_similar_tools` grant set for a run token so a failover handoff
    /// (e.g., Claude -> Codex) seamlessly preserves both the capability set and prior approvals.
    pub async fn grants_for_run(&self, run_token: &str) -> Option<ToolGrantSet> {
        self.run_sessions
            .read()
            .await
            .get(run_token)
            .map(|s| Arc::clone(&s.allow_similar_tools))
    }

    /// Active Hub server IDs attached to a run token (useful for inspection & handoff tests).
    pub async fn active_servers_for_run(&self, run_token: &str) -> Vec<String> {
        self.run_sessions
            .read()
            .await
            .get(run_token)
            .map(|s| s.active_hub_server_ids.clone())
            .unwrap_or_default()
    }

    /// Active Skill slugs attached to a run token (useful for inspection & handoff continuity tests).
    pub async fn active_skills_for_run(&self, run_token: &str) -> Vec<String> {
        self.run_sessions
            .read()
            .await
            .get(run_token)
            .map(|s| s.active_skills.iter().map(|sk| sk.slug.clone()).collect())
            .unwrap_or_default()
    }

    /// Cleanly release a finished run token and terminate any `PerRun` MCP server instances.
    pub async fn release_run_session(&self, run_token: &str) {
        self.code_registry.cancel(Some(run_token), None);
        self.run_sessions.write().await.remove(run_token);
        let to_close: Vec<Arc<McpUpstreamClient>> = {
            let mut guard = self.instances.lock().await;
            let keys: Vec<InstanceKey> = guard
                .keys()
                .filter(|k| matches!(&k.scope, InstanceScopeKey::PerRun(tok) if tok == run_token))
                .cloned()
                .collect();
            keys.into_iter().filter_map(|k| guard.remove(&k)).collect()
        };
        for client in to_close {
            client.close().await;
        }
    }

    // -----------------------------------------------------------------------
    // Downstream Aggregated MCP Server Protocol (`mcp.bridge_rpc`)
    // -----------------------------------------------------------------------

    // -----------------------------------------------------------------------

    pub(super) async fn get_or_connect_instance(
        self: &Arc<Self>,
        rec: &McpServerRecord,
        workspace_id: Option<&str>,
        workspace_root: Option<&Path>,
        sess: Option<&RunMcpSession>,
    ) -> Result<Arc<McpUpstreamClient>, RpcError> {
        if rec.transport == McpTransportKind::Stdio && !rec.stdio_confirmed {
            return Err(RpcError::new(
                ErrorCode::Unauthorized,
                format!(
                    "stdio MCP server '{}' requires command confirmation",
                    rec.name
                ),
            ));
        }

        let scope_key = match rec.instance_policy {
            McpInstancePolicy::Global => InstanceScopeKey::Global,
            McpInstancePolicy::Workspace => {
                InstanceScopeKey::Workspace(workspace_id.unwrap_or("__default__").to_owned())
            }
            McpInstancePolicy::PerRun => InstanceScopeKey::PerRun(
                sess.map(|s| s.run_token.clone())
                    .unwrap_or_else(|| format!("adhoc_{}", Uuid::new_v4().simple())),
            ),
        };
        let key = InstanceKey {
            server_id: rec.id.clone(),
            scope: scope_key,
        };

        let existing = self.instances.lock().await.get(&key).cloned();
        if let Some(existing) = existing {
            if existing.is_alive().await {
                return Ok(existing);
            }
            self.instances.lock().await.remove(&key);
            existing.close().await;
        }

        let roots_list = build_roots_value(workspace_root, sess);
        let hub_weak = Arc::downgrade(self);
        let rec_for_cb = rec.clone();
        let sess_for_cb = sess.cloned();
        let hub_weak_notif = Arc::downgrade(self);
        let notification_key = key.clone();

        let callbacks = McpClientCallbacks {
            on_server_request: Arc::new(move |method, params| {
                let hub_w = hub_weak.clone();
                let rec_c = rec_for_cb.clone();
                let sess_c = sess_for_cb.clone();
                let roots_c = roots_list.clone();
                Box::pin(async move {
                    match method.as_str() {
                        "ping" => Ok(json!({})),
                        "roots/list" => Ok(json!({ "roots": roots_c })),
                        "sampling/createMessage" => {
                            let Some(hub) = hub_w.upgrade() else {
                                return Err(McpRpcError::UpstreamFailed(
                                    "MCP hub shut down".to_owned(),
                                ));
                            };
                            hub.handle_reverse_sampling(&rec_c, params, sess_c).await
                        }
                        "elicitation/create" => {
                            let Some(hub) = hub_w.upgrade() else {
                                return Err(McpRpcError::UpstreamFailed(
                                    "MCP hub shut down".to_owned(),
                                ));
                            };
                            hub.handle_reverse_elicitation(&rec_c, params, sess_c).await
                        }
                        other => Err(McpRpcError::MethodNotFound(format!(
                            "unsupported MCP reverse request '{other}'"
                        ))),
                    }
                })
            }),
            on_notification: Arc::new(move |method, params| {
                let Some(hub) = hub_weak_notif.upgrade() else {
                    return;
                };
                let key = notification_key.clone();
                tokio::spawn(async move {
                    hub.handle_upstream_notification(&key, &method, params)
                        .await;
                });
            }),
        };

        let timeout = Duration::from_millis(rec.timeout_ms.max(2_000));
        let client =
            match rec.transport {
                McpTransportKind::Stdio => {
                    let cmd = rec.command.as_deref().ok_or_else(|| {
                        RpcError::new(ErrorCode::InvalidParams, "missing stdio command")
                    })?;
                    let env = self.resolve_env_with_secrets(rec);
                    let cwd = rec.cwd.as_deref().map(Path::new).or(workspace_root);
                    McpUpstreamClient::connect_stdio(cmd, &rec.args, cwd, &env, timeout, callbacks)
                        .await?
                }
                McpTransportKind::StreamableHttp => {
                    let url = rec.url.as_deref().ok_or_else(|| {
                        RpcError::new(ErrorCode::InvalidParams, "missing server url")
                    })?;
                    let headers = self.resolve_headers_with_secrets(rec);
                    let bearer = get_valid_oauth_access_token(&rec.id, &self.secrets).await?;
                    let srv_id = rec.id.clone();
                    let secrets = Arc::clone(&self.secrets);
                    let token_provider: crate::capabilities::mcp::transport::BearerTokenProvider =
                        Arc::new(move || {
                            let sid = srv_id.clone();
                            let sec = Arc::clone(&secrets);
                            Box::pin(async move {
                                get_valid_oauth_access_token(&sid, &sec)
                                    .await
                                    .ok()
                                    .flatten()
                            })
                        });
                    McpUpstreamClient::connect_streamable_http(
                        url,
                        &headers,
                        bearer,
                        Some(token_provider),
                        timeout,
                        callbacks,
                    )
                    .await?
                }
                McpTransportKind::Sse => {
                    let url = rec.url.as_deref().ok_or_else(|| {
                        RpcError::new(ErrorCode::InvalidParams, "missing SSE url")
                    })?;
                    let headers = self.resolve_headers_with_secrets(rec);
                    let bearer = get_valid_oauth_access_token(&rec.id, &self.secrets).await?;
                    let srv_id = rec.id.clone();
                    let secrets = Arc::clone(&self.secrets);
                    let token_provider: crate::capabilities::mcp::transport::BearerTokenProvider =
                        Arc::new(move || {
                            let sid = srv_id.clone();
                            let sec = Arc::clone(&secrets);
                            Box::pin(async move {
                                get_valid_oauth_access_token(&sid, &sec)
                                    .await
                                    .ok()
                                    .flatten()
                            })
                        });
                    McpUpstreamClient::connect_sse(
                        url,
                        &headers,
                        bearer,
                        Some(token_provider),
                        timeout,
                        callbacks,
                    )
                    .await?
                }
            };

        let client_arc = Arc::new(client);
        self.instances
            .lock()
            .await
            .insert(key, Arc::clone(&client_arc));
        Ok(client_arc)
    }

    async fn handle_upstream_notification(
        self: &Arc<Self>,
        key: &InstanceKey,
        method: &str,
        params: Value,
    ) {
        let server_id = &key.server_id;
        // Refresh cached tool/resource/prompt lists when upstream notifies `list_changed`.
        if matches!(
            method,
            "notifications/tools/list_changed"
                | "notifications/resources/list_changed"
                | "notifications/prompts/list_changed"
        ) && let Some(rec) = self.config_store.get_record(server_id)
        {
            let client_opt = self.instances.lock().await.get(key).cloned();
            if let Some(client) = client_opt {
                // Refresh only the changed list. Unrelated probes can delay a tool
                // notification and overwrite a newer snapshot from another list.
                match method {
                    "notifications/tools/list_changed" => {
                        if self.refresh_tool_catalog(&rec, &client).await.is_err() {
                            return;
                        }
                    }
                    "notifications/resources/list_changed" => {
                        let Ok(raw) = client.list_resources().await else {
                            return;
                        };
                        self.snapshots
                            .write()
                            .await
                            .entry(rec.id.clone())
                            .or_default()
                            .resources = parse_resource_infos(&rec, &raw);
                    }
                    _ => {
                        let Ok(raw) = client.list_prompts().await else {
                            return;
                        };
                        self.snapshots
                            .write()
                            .await
                            .entry(rec.id.clone())
                            .or_default()
                            .prompts = parse_prompt_infos(&rec, &raw);
                    }
                }
                let init = client.initialize_info().await;
                {
                    let mut snapshots = self.snapshots.write().await;
                    let snapshot = snapshots.entry(rec.id.clone()).or_default();
                    snapshot.health = McpHealthStatus::Ready;
                    snapshot.health_error = None;
                    snapshot.protocol_version = init.as_ref().map(|i| i.protocol_version.clone());
                    snapshot.server_version = init.and_then(|i| i.server_version);
                }
                let view = self.view_for_record(&rec).await;
                self.attention
                    .publisher()
                    .emit(PushEvent::McpStateChanged(view));
            }
        }

        // Forward to every active downstream stdio relay subscribed to this server!
        let target_tokens: Vec<String> = {
            let guard = self.run_sessions.read().await;
            guard
                .values()
                .filter(|s| s.active_hub_server_ids.iter().any(|id| id == server_id))
                .filter(|s| match &key.scope {
                    InstanceScopeKey::Global => true,
                    InstanceScopeKey::Workspace(id) => id == &s.workspace_id,
                    InstanceScopeKey::PerRun(token) => token == &s.run_token,
                })
                .filter(|s| method != "notifications/tools/list_changed" || s.mcp_list_changed)
                .map(|s| s.run_token.clone())
                .collect()
        };
        let notif_msg = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params
        });
        for tok in target_tokens {
            self.attention
                .publisher()
                .emit(PushEvent::McpBridgeNotification(
                    McpBridgeNotificationEvent {
                        run_token: tok,
                        notification: notif_msg.clone(),
                    },
                ));
        }
    }
}

fn build_roots_value(workspace_root: Option<&Path>, sess: Option<&RunMcpSession>) -> Vec<Value> {
    let root = sess.map(|s| s.workspace_root.as_path()).or(workspace_root);
    let Some(dir) = root else {
        return Vec::new();
    };
    let name = sess
        .map(|s| s.workspace_name.clone())
        .or_else(|| dir.file_name().map(|f| f.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "workspace".to_owned());
    let uri = format!("file://{}", dir.display());
    vec![json!({ "uri": uri, "name": name })]
}

fn resolve_mcp_bridge_binary(override_bin: Option<&Path>) -> String {
    if let Some(p) = override_bin
        && p.is_file()
    {
        return p.display().to_string();
    }
    if let Ok(exe) = std::env::current_exe() {
        if exe
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n == "legatod" || n == "legato")
        {
            return exe.display().to_string();
        }
        // In `cargo test`, `current_exe` can sit under `target/debug/deps/` or
        // `target/debug/build/<crate>/<hash>/out/`; walk up to find `target/debug/legatod`.
        for ancestor in exe.ancestors().skip(1).take(6) {
            for name in ["legatod", "legato"] {
                let cand = ancestor.join(name);
                if cand.is_file() {
                    return cand.display().to_string();
                }
            }
        }
    }
    "legatod".to_owned()
}

/// Extract explicit `$skill-slug` directives from user prompt while ignoring shell env vars
/// (`$HOME`, `$API_KEY`) and numeric placeholders (`$1`, `$100`).
pub(crate) fn extract_explicit_skill_directives(prompt: &str) -> Vec<String> {
    let mut out = Vec::new();
    let chars: Vec<char> = prompt.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$'
            && (i == 0
                || chars[i - 1].is_whitespace()
                || matches!(
                    chars[i - 1],
                    '(' | '[' | '{' | '"' | '\'' | ',' | '，' | '。' | '：' | ':'
                ))
        {
            let start = i + 1;
            let mut end = start;
            while end < chars.len()
                && (chars[end].is_ascii_alphanumeric() || chars[end] == '-' || chars[end] == '_')
            {
                end += 1;
            }
            if end > start {
                let tok: String = chars[start..end].iter().collect();
                let first_alpha = tok.chars().next().is_some_and(|c| c.is_ascii_alphabetic());
                let is_upper_env = tok.chars().any(|c| c.is_ascii_uppercase())
                    && tok
                        .chars()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
                if first_alpha
                    && !is_upper_env
                    && !out
                        .iter()
                        .any(|existing: &String| existing.eq_ignore_ascii_case(&tok))
                {
                    out.push(tok);
                }
                i = end;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// Extract explicit `@mcp:<slug>` directives from user prompt.
pub(crate) fn extract_explicit_mcp_directives(prompt: &str) -> Vec<String> {
    let mut out = Vec::new();
    let lower = prompt.to_ascii_lowercase();
    let bytes = prompt.as_bytes();
    let mut search_from = 0usize;
    while let Some(rel) = lower[search_from..].find("@mcp:") {
        let pos = search_from + rel;
        let preceded_ok = pos == 0
            || bytes[pos - 1].is_ascii_whitespace()
            || matches!(
                bytes[pos - 1],
                b'(' | b'[' | b'{' | b'"' | b'\'' | b',' | b':'
            );
        let start = pos + 5;
        let mut end = start;
        while end < bytes.len()
            && (bytes[end].is_ascii_alphanumeric() || matches!(bytes[end], b'-' | b'_' | b'.'))
        {
            end += 1;
        }
        if preceded_ok && end > start {
            let tok = prompt[start..end].trim_end_matches('.');
            if !tok.is_empty()
                && !out
                    .iter()
                    .any(|existing: &String| existing.eq_ignore_ascii_case(tok))
            {
                out.push(tok.to_owned());
            }
        }
        search_from = end.max(pos + 5);
    }
    out
}

#[cfg(test)]
mod directive_tests {
    use super::*;

    #[test]
    fn parses_explicit_skill_and_mcp_directives_without_env_false_positives() {
        let prompt = "Please run $code-review and $fix_lint with @mcp:github and @mcp:postgres. Ignore $HOME, $API_KEY, $100.";
        assert_eq!(
            extract_explicit_skill_directives(prompt),
            vec!["code-review".to_owned(), "fix_lint".to_owned()]
        );
        assert_eq!(
            extract_explicit_mcp_directives(prompt),
            vec!["github".to_owned(), "postgres".to_owned()]
        );
    }
}
