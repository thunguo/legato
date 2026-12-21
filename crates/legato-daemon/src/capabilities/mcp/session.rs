use std::collections::HashSet;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use legato_protocol::{
    ErrorCode, McpBridgeNotificationEvent, McpCapabilityScope, McpHealthStatus, McpInstancePolicy,
    McpTransportKind, PushEvent, RpcError,
};
use serde_json::{Value, json};
use tokio::sync::Mutex;
use uuid::Uuid;

use super::oauth::get_valid_oauth_access_token;
use super::scanner::native_fingerprints_for_harness;
use super::store::{McpServerRecord, McpServerRuntimeSnapshot};
use super::transport::{McpClientCallbacks, McpUpstreamClient};
use super::{
    DirectMcpSpec, InstanceKey, InstanceScopeKey, McpHub, McpRunInjection, RunMcpRegistration,
    RunMcpSession, ToolGrantSet, parse_prompt_infos, parse_resource_infos, parse_tool_infos,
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

        let records = self.config_store.list_records();
        let mut active_hub_server_ids = Vec::new();
        let mut direct_servers = Vec::new();
        let mut deduped_native_names = Vec::new();

        for rec in records {
            if !rec.enabled {
                continue;
            }
            if rec.transport == McpTransportKind::Stdio && !rec.stdio_confirmed {
                continue;
            }
            if rec.scope == McpCapabilityScope::Workspace
                && !rec.workspace_ids.iter().any(|w| w == &reg.workspace_id)
            {
                continue;
            }
            if !rec.harnesses.is_empty()
                && !rec
                    .harnesses
                    .iter()
                    .any(|h| h.eq_ignore_ascii_case(&reg.agent_id))
            {
                continue;
            }

            // Dedup rule (when strict_mode == false): skip if native Harness already has the
            // exact same server name AND canonical content hash.
            if !strict_mode
                && native_fps.iter().any(|(n, h)| {
                    (n.eq_ignore_ascii_case(&rec.name) || n.eq_ignore_ascii_case(&rec.slug))
                        && h == &rec.content_hash
                })
            {
                deduped_native_names.push(rec.name.clone());
                continue;
            }

            if rec.direct_mode {
                let env = self.resolve_env_with_secrets(&rec);
                let headers = self.resolve_headers_with_secrets(&rec);
                direct_servers.push(DirectMcpSpec {
                    id: rec.id,
                    slug: rec.slug,
                    name: rec.name,
                    transport: rec.transport,
                    command: rec.command,
                    args: rec.args,
                    cwd: rec.cwd,
                    env,
                    url: rec.url,
                    headers,
                });
            } else {
                active_hub_server_ids.push(rec.id);
            }
        }

        let skill_hub = Arc::clone(&self.skill_hub);
        let agent_id_for_skills = reg.agent_id.clone();
        let ws_id_for_skills = reg.workspace_id.clone();
        let ws_root_for_skills = reg.workspace_root.clone();
        let home_for_skills = reg.user_home_override.clone();
        let active_skills = tokio::task::spawn_blocking(move || {
            skill_hub.resolve_active_skills_for_run(
                &agent_id_for_skills,
                &ws_id_for_skills,
                &ws_root_for_skills,
                strict_mode,
                home_for_skills.as_deref(),
            )
        })
        .await
        .unwrap_or_default();
        let skill_prompt_section = SkillHub::build_progressive_disclosure_prompt(&active_skills);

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
            agent_id: reg.agent_id,
            slot_key: reg.slot_key,
            slot_label: reg.slot_label,
            original_input: reg.original_input,
            gateway_target_id: reg.gateway_target_id,
            gateway_model: reg.gateway_model,
            active_hub_server_ids,
            active_skills,
            allow_similar_tools: grants,
        };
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

        if let Some(existing) = self.instances.lock().await.get(&key).cloned() {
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
        let server_id_notif = rec.id.clone();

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
                let srv_id = server_id_notif.clone();
                tokio::spawn(async move {
                    hub.handle_upstream_notification(&srv_id, &method, params)
                        .await;
                });
            }),
        };

        let timeout = Duration::from_millis(rec.timeout_ms.max(2_000));
        let client = match rec.transport {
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
                let url = rec
                    .url
                    .as_deref()
                    .ok_or_else(|| RpcError::new(ErrorCode::InvalidParams, "missing server url"))?;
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
                let url = rec
                    .url
                    .as_deref()
                    .ok_or_else(|| RpcError::new(ErrorCode::InvalidParams, "missing SSE url"))?;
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
        server_id: &str,
        method: &str,
        params: Value,
    ) {
        // Forward to every active downstream stdio relay subscribed to this server!
        let target_tokens: Vec<String> = {
            let guard = self.run_sessions.read().await;
            guard
                .values()
                .filter(|s| s.active_hub_server_ids.iter().any(|id| id == server_id))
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

        // Refresh cached tool/resource/prompt lists when upstream notifies `list_changed`.
        if matches!(
            method,
            "notifications/tools/list_changed"
                | "notifications/resources/list_changed"
                | "notifications/prompts/list_changed"
        ) && let Some(rec) = self.config_store.get_record(server_id)
        {
            let client_opt = {
                let guard = self.instances.lock().await;
                guard
                    .iter()
                    .find(|(k, _)| k.server_id == server_id)
                    .map(|(_, c)| Arc::clone(c))
            };
            if let Some(client) = client_opt {
                let raw_tools = client.list_tools().await.unwrap_or_default();
                let raw_resources = client.list_resources().await.unwrap_or_default();
                let raw_prompts = client.list_prompts().await.unwrap_or_default();
                let init = client.initialize_info().await;
                self.snapshots.write().await.insert(
                    rec.id.clone(),
                    McpServerRuntimeSnapshot {
                        health: McpHealthStatus::Ready,
                        health_error: None,
                        protocol_version: init.as_ref().map(|i| i.protocol_version.clone()),
                        server_version: init.as_ref().and_then(|i| i.server_version.clone()),
                        tools: parse_tool_infos(&rec, &raw_tools),
                        resources: parse_resource_infos(&rec, &raw_resources),
                        prompts: parse_prompt_infos(&rec, &raw_prompts),
                        oauth_status: None,
                    },
                );
                let view = self.view_for_record(&rec).await;
                self.attention
                    .publisher()
                    .emit(PushEvent::McpStateChanged(view));
            }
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
