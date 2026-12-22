use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use legato_protocol::{
    ErrorCode, McpAuditListParams, McpAuditListResult, McpCapabilityScope, McpHealthStatus,
    McpImportJsonParams, McpImportJsonResult, McpInstancePolicy, McpListParams,
    McpOAuthRevokeParams, McpOAuthSessionView, McpOAuthStartParams, McpOAuthStatus,
    McpParseJsonParams, McpParseJsonResult, McpScanNativeParams, McpScanNativeResult,
    McpServerView, McpSetScopeParams, McpSetStrictModeParams, McpSetToolPolicyParams,
    McpSourceKind, McpStrictModeResult, McpTestParams, McpTestResult, McpToolPolicy,
    McpToolsParams, McpToolsResult, McpTransportKind, McpUpsertParams, PushEvent, RpcError,
};

use super::oauth::revoke_and_purge_oauth;
use super::scanner::{read_native_mcp_spec_for_import, scan_native_mcp_servers};
use super::store::{McpServerRuntimeSnapshot, parse_mcp_json_text};
use super::{McpHub, parse_prompt_infos, parse_resource_infos};

impl McpHub {
    pub fn parse_json(&self, params: McpParseJsonParams) -> Result<McpParseJsonResult, RpcError> {
        let (entries, warnings) = parse_mcp_json_text(&params.json_text)?;
        Ok(McpParseJsonResult {
            drafts: entries.into_iter().map(|e| e.draft).collect(),
            warnings,
        })
    }

    pub async fn import_json(
        &self,
        params: McpImportJsonParams,
    ) -> Result<McpImportJsonResult, RpcError> {
        let (entries, warnings) = parse_mcp_json_text(&params.json_text)?;
        let mut servers = Vec::new();
        let scope = params.scope.unwrap_or(McpCapabilityScope::Global);
        let workspace_ids = match (scope, params.workspace_id.clone()) {
            (McpCapabilityScope::Workspace, Some(ws)) => vec![ws],
            _ => Vec::new(),
        };
        let source_kind = params.source_kind.unwrap_or(McpSourceKind::PastedJson);

        for entry in entries {
            let existing_id = self
                .config_store
                .find_by_name(&entry.draft.name)
                .map(|r| r.id);
            let view = self
                .upsert(McpUpsertParams {
                    id: existing_id,
                    name: entry.draft.name,
                    description: None,
                    transport: entry.draft.transport,
                    command: entry.draft.command,
                    args: entry.draft.args,
                    cwd: entry.draft.cwd,
                    env: entry.draft.env,
                    secret_env: entry.secret_env,
                    url: entry.draft.url,
                    headers: entry.draft.headers,
                    secret_headers: entry.secret_headers,
                    oauth: None,
                    oauth_client_secret: None,
                    instance_policy: Some(entry.draft.suggested_instance_policy),
                    direct_mode: Some(false),
                    scope: Some(scope),
                    workspace_ids: Some(workspace_ids.clone()),
                    harnesses: None,
                    enabled: Some(true),
                    timeout_ms: None,
                    source_kind: Some(source_kind),
                    source_harness: params.source_harness.clone(),
                    source_path: params.source_path.clone(),
                    stdio_confirmed: Some(
                        entry.draft.transport != McpTransportKind::Stdio || params.confirm_stdio,
                    ),
                    pinned_version: entry.draft.pinned_version,
                    default_tool_approval: None,
                    sampling_policy: None,
                })
                .await?;
            servers.push(view);
        }

        Ok(McpImportJsonResult { servers, warnings })
    }

    pub async fn test_server(
        self: &Arc<Self>,
        params: McpTestParams,
    ) -> Result<McpTestResult, RpcError> {
        let rec = self
            .config_store
            .get_record(&params.server_id)
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::NotFound,
                    format!("MCP server '{}' not found", params.server_id),
                )
            })?;

        if rec.transport == McpTransportKind::Stdio && !rec.stdio_confirmed {
            let err_msg =
                "该 stdio MCP Server 尚未确认完整启动命令，请先确认后再测试连接".to_owned();
            return Ok(McpTestResult {
                ok: false,
                latency_ms: 0,
                protocol_version: None,
                server_name: None,
                server_version: None,
                tools: Vec::new(),
                resources: Vec::new(),
                prompts: Vec::new(),
                error: Some(err_msg),
            });
        }

        let started = Instant::now();
        let workspace_root = if let Some(wid) = params.workspace_id.clone() {
            self.db
                .run_read(move |s| s.get_workspace(&wid))
                .await
                .ok()
                .map(|w| PathBuf::from(w.root_path))
        } else {
            None
        };

        // Force fresh handshake during explicit test.
        let _ = self.stop_server_instances(&rec.id).await;

        let connect_res = self
            .get_or_connect_instance(
                &rec,
                params.workspace_id.as_deref(),
                workspace_root.as_deref(),
                None,
            )
            .await;

        let probe = async {
            let client = connect_res?;
            let tools = self.refresh_tool_catalog(&rec, &client).await?;
            Ok::<_, RpcError>((client, tools))
        }
        .await;
        match probe {
            Ok((client, tools)) => {
                let init = client.initialize_info().await;
                let raw_resources = client.list_resources().await.unwrap_or_default();
                let raw_prompts = client.list_prompts().await.unwrap_or_default();

                let resources = parse_resource_infos(&rec, &raw_resources);
                let prompts = parse_prompt_infos(&rec, &raw_prompts);

                let snap = McpServerRuntimeSnapshot {
                    health: McpHealthStatus::Ready,
                    health_error: None,
                    protocol_version: init.as_ref().map(|i| i.protocol_version.clone()),
                    server_version: init.as_ref().and_then(|i| i.server_version.clone()),
                    tools: tools.clone(),
                    resources: resources.clone(),
                    prompts: prompts.clone(),
                    oauth_status: None,
                };
                self.snapshots.write().await.insert(rec.id.clone(), snap);
                let view = self.view_for_record(&rec).await;
                self.attention
                    .publisher()
                    .emit(PushEvent::McpStateChanged(view));

                // Clean up ephemeral test instance if policy is PerRun.
                if rec.instance_policy == McpInstancePolicy::PerRun {
                    let _ = self.stop_server_instances(&rec.id).await;
                }

                Ok(McpTestResult {
                    ok: true,
                    latency_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(0),
                    protocol_version: init.as_ref().map(|i| i.protocol_version.clone()),
                    server_name: init.as_ref().and_then(|i| i.server_name.clone()),
                    server_version: init.as_ref().and_then(|i| i.server_version.clone()),
                    tools,
                    resources,
                    prompts,
                    error: None,
                })
            }
            Err(err) => {
                if rec.instance_policy == McpInstancePolicy::PerRun {
                    self.stop_server_instances(&rec.id).await;
                }
                let oauth_status = if err.code == ErrorCode::Unauthorized {
                    Some(McpOAuthStatus::Unauthorized)
                } else {
                    None
                };
                self.snapshots.write().await.insert(
                    rec.id.clone(),
                    McpServerRuntimeSnapshot {
                        health: McpHealthStatus::Error,
                        health_error: Some(err.detail.clone()),
                        oauth_status,
                        ..Default::default()
                    },
                );
                let view = self.view_for_record(&rec).await;
                self.attention
                    .publisher()
                    .emit(PushEvent::McpStateChanged(view));

                Ok(McpTestResult {
                    ok: false,
                    latency_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(0),
                    protocol_version: None,
                    server_name: None,
                    server_version: None,
                    tools: Vec::new(),
                    resources: Vec::new(),
                    prompts: Vec::new(),
                    error: Some(err.detail),
                })
            }
        }
    }

    pub async fn list_tools(&self, params: McpToolsParams) -> McpToolsResult {
        let list = self
            .list(McpListParams {
                workspace_id: params.workspace_id,
            })
            .await;
        let mut tools = Vec::new();
        for srv in list.servers {
            if let Some(target_id) = params.server_id.as_deref()
                && srv.id != target_id
            {
                continue;
            }
            tools.extend(srv.tools);
        }
        McpToolsResult { tools }
    }

    pub async fn set_tool_policy(
        &self,
        params: McpSetToolPolicyParams,
    ) -> Result<McpServerView, RpcError> {
        let mut rec = self
            .config_store
            .get_record(&params.server_id)
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::NotFound,
                    format!("MCP server '{}' not found", params.server_id),
                )
            })?;
        let entry = rec
            .tool_policies
            .entry(params.tool_name.clone())
            .or_insert_with(|| McpToolPolicy {
                enabled: true,
                approval: rec.default_tool_approval,
                pinned: false,
            });
        if let Some(en) = params.enabled {
            entry.enabled = en;
        }
        if let Some(app) = params.approval {
            entry.approval = app;
        }
        if let Some(pin) = params.pinned {
            entry.pinned = pin;
        }
        let saved = self.config_store.upsert_record_async(rec).await?;
        let view = self.view_for_record(&saved).await;
        self.attention
            .publisher()
            .emit(PushEvent::McpStateChanged(view.clone()));
        Ok(view)
    }

    pub async fn set_scope(&self, params: McpSetScopeParams) -> Result<McpServerView, RpcError> {
        let mut rec = self
            .config_store
            .get_record(&params.server_id)
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::NotFound,
                    format!("MCP server '{}' not found", params.server_id),
                )
            })?;
        rec.scope = params.scope;
        rec.workspace_ids = params.workspace_ids;
        if let Some(harnesses) = params.harnesses {
            rec.harnesses = harnesses;
        }
        if let Some(enabled) = params.enabled {
            rec.enabled = enabled;
            if !enabled {
                let _ = self.stop_server_instances(&rec.id).await;
            }
        }
        if let Some(direct) = params.direct_mode {
            rec.direct_mode = direct;
        }
        if let Some(policy) = params.instance_policy {
            if rec.instance_policy != policy {
                let _ = self.stop_server_instances(&rec.id).await;
            }
            rec.instance_policy = policy;
        }
        let saved = self.config_store.upsert_record_async(rec).await?;
        let view = self.view_for_record(&saved).await;
        self.attention
            .publisher()
            .emit(PushEvent::McpStateChanged(view.clone()));
        Ok(view)
    }

    pub async fn set_strict_mode(
        &self,
        params: McpSetStrictModeParams,
    ) -> Result<McpStrictModeResult, RpcError> {
        let strict_harnesses = self
            .config_store
            .set_strict_harness_async(params.harness_id, params.strict)
            .await?;
        Ok(McpStrictModeResult { strict_harnesses })
    }

    pub async fn start_oauth(
        self: &Arc<Self>,
        params: McpOAuthStartParams,
    ) -> Result<McpOAuthSessionView, RpcError> {
        let mut rec = self
            .config_store
            .get_record(&params.server_id)
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::NotFound,
                    format!("MCP server '{}' not found", params.server_id),
                )
            })?;
        let url = rec.url.clone().ok_or_else(|| {
            RpcError::new(
                ErrorCode::InvalidParams,
                "OAuth is only supported for remote Streamable HTTP / SSE MCP servers",
            )
        })?;
        if !rec.oauth.enabled {
            rec.oauth.enabled = true;
            let _ = self.config_store.upsert_record_async(rec.clone()).await?;
        }
        let hub_weak = Arc::downgrade(self);
        let srv_id = rec.id.clone();
        let on_authorized: Arc<
            dyn Fn() -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>
                + Send
                + Sync,
        > = Arc::new(move || {
            let hub_w = hub_weak.clone();
            let sid = srv_id.clone();
            Box::pin(async move {
                let Some(hub) = hub_w.upgrade() else {
                    return;
                };
                // Drop stale unauthenticated instances and clear cached Unauthorized status immediately.
                let _ = hub.stop_server_instances(&sid).await;
                {
                    let mut snaps = hub.snapshots.write().await;
                    let entry = snaps.entry(sid.clone()).or_default();
                    entry.oauth_status = Some(McpOAuthStatus::Authorized);
                    if entry.health == McpHealthStatus::Error {
                        entry.health = McpHealthStatus::Idle;
                        entry.health_error = None;
                    }
                }
                if let Some(latest_rec) = hub.config_store.get_record(&sid) {
                    let view = hub.view_for_record(&latest_rec).await;
                    hub.attention
                        .publisher()
                        .emit(PushEvent::McpStateChanged(view));
                }
            })
        });
        self.oauth
            .start_flow(
                rec.id,
                url,
                rec.oauth,
                Arc::clone(&self.secrets),
                self.attention.publisher().clone(),
                params.open_browser.unwrap_or(true),
                Some(on_authorized),
            )
            .await
    }

    pub async fn revoke_oauth(
        &self,
        params: McpOAuthRevokeParams,
    ) -> Result<McpServerView, RpcError> {
        let rec = self
            .config_store
            .get_record(&params.server_id)
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::NotFound,
                    format!("MCP server '{}' not found", params.server_id),
                )
            })?;
        self.oauth.cancel(&rec.id).await;
        let _ = self.stop_server_instances(&rec.id).await;
        let _ = revoke_and_purge_oauth(&rec.id, &rec.oauth, &self.secrets).await;
        if let Some(snap) = self.snapshots.write().await.get_mut(&rec.id) {
            snap.oauth_status = Some(if rec.oauth.enabled {
                McpOAuthStatus::Unauthorized
            } else {
                McpOAuthStatus::None
            });
        }
        let view = self.view_for_record(&rec).await;
        self.attention
            .publisher()
            .emit(PushEvent::McpStateChanged(view.clone()));
        Ok(view)
    }

    pub async fn audit_list(
        &self,
        params: McpAuditListParams,
    ) -> Result<McpAuditListResult, RpcError> {
        let entries = self
            .db
            .run_read(move |s| {
                s.list_mcp_audit_logs(
                    params.server_id.as_deref(),
                    params.workspace_id.as_deref(),
                    params.run_id.as_deref(),
                    params.limit.unwrap_or(100),
                )
            })
            .await
            .map_err(RpcError::from)?;
        Ok(McpAuditListResult { entries })
    }

    pub async fn scan_native(
        &self,
        params: McpScanNativeParams,
        user_home_override: Option<&Path>,
    ) -> McpScanNativeResult {
        let records = self.config_store.list_records();
        let ws_path = params.workspace_root.map(PathBuf::from);
        let home_override = user_home_override.map(Path::to_path_buf);
        let entries = tokio::task::spawn_blocking(move || {
            scan_native_mcp_servers(&records, ws_path.as_deref(), home_override.as_deref())
        })
        .await
        .unwrap_or_default();
        McpScanNativeResult { entries }
    }

    /// Import one detected native/project MCP entry into Legato (copying secrets into `SecretStore`).
    pub async fn import_native_item(
        &self,
        item: &legato_protocol::CapabilityMcpImportItem,
        scope: Option<McpCapabilityScope>,
        workspace_id: Option<String>,
        confirm_stdio: bool,
        conflict_action: legato_protocol::CapabilityConflictAction,
    ) -> Result<Option<McpServerView>, RpcError> {
        let path = PathBuf::from(&item.source_path);
        let item_name = item.name.clone();
        let parsed =
            tokio::task::spawn_blocking(move || read_native_mcp_spec_for_import(&path, &item_name))
                .await
                .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))?;
        let Some((draft, secret_env, secret_headers)) = parsed else {
            return Err(RpcError::new(
                ErrorCode::NotFound,
                format!(
                    "native MCP server '{}' not found in '{}'",
                    item.name, item.source_path
                ),
            ));
        };

        let existing = self.config_store.list_records().into_iter().find(|r| {
            r.name.eq_ignore_ascii_case(&draft.name)
                || r.slug.eq_ignore_ascii_case(&draft.name)
                || r.content_hash == draft.content_hash
        });

        if let Some(ref prev) = existing
            && (prev.content_hash == draft.content_hash
                || conflict_action == legato_protocol::CapabilityConflictAction::KeepCurrent)
        {
            return Ok(None);
        }

        let target_scope = scope.unwrap_or(if item.is_project_level && workspace_id.is_some() {
            McpCapabilityScope::Workspace
        } else {
            McpCapabilityScope::Global
        });
        let workspace_ids = if target_scope == McpCapabilityScope::Workspace {
            workspace_id.into_iter().collect()
        } else {
            Vec::new()
        };

        let view = self
            .upsert(McpUpsertParams {
                id: existing.map(|r| r.id),
                name: draft.name,
                description: None,
                transport: draft.transport,
                command: draft.command,
                args: draft.args,
                cwd: draft.cwd,
                env: draft.env,
                secret_env,
                url: draft.url,
                headers: draft.headers,
                secret_headers,
                oauth: None,
                oauth_client_secret: None,
                instance_policy: Some(draft.suggested_instance_policy),
                direct_mode: Some(false),
                scope: Some(target_scope),
                workspace_ids: Some(workspace_ids),
                harnesses: None,
                enabled: Some(true),
                timeout_ms: None,
                source_kind: Some(if item.is_project_level {
                    McpSourceKind::ProjectFile
                } else {
                    McpSourceKind::Imported
                }),
                source_harness: Some(item.harness_id.clone()),
                source_path: Some(item.source_path.clone()),
                stdio_confirmed: Some(confirm_stdio || draft.transport != McpTransportKind::Stdio),
                pinned_version: draft.pinned_version,
                default_tool_approval: None,
                sampling_policy: None,
            })
            .await?;

        Ok(Some(view))
    }
}
