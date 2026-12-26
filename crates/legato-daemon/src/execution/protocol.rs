mod acp;
mod claude;
mod codex;
mod mcp_injection;
mod permission;
mod pi;
pub mod watchdog;

#[cfg(test)]
mod tests;

pub use acp::shutdown_warm_acp_pool;
pub(crate) use codex::{initialize_codex, send_rpc, spawn_codex};

use std::path::{Path, PathBuf};

use legato_db::NewAttentionItem;
use legato_gateway::GatewayRuntime;
use legato_protocol::{
    AttentionDecision, AttentionKind, AttentionOption, AttentionSummaryState, ErrorCode,
    IsolationMode, NodeStatus, NoteDeliveryMode, PermissionMode, PushEvent, RpcError,
    RunActivityEvent, RunActivityKind, RunStatus,
};
use serde_json::Value;
use tokio::sync::{mpsc, oneshot, watch};
use uuid::Uuid;

use crate::execution::harness::injection::{
    build_scoped_gateway_injection, copy_kimi_non_secret_user_settings,
};
pub use crate::execution::types::BridgeAttentionContext;
use crate::execution::types::{AdapterRunOutput, AdapterRunRequest, CliDialect};
use crate::infra::sandbox::home_dir;

#[derive(Debug)]
pub struct ScopedBridgeDirGuard(pub PathBuf);

impl Drop for ScopedBridgeDirGuard {
    fn drop(&mut self) {
        let _ = crate::infra::sandbox::safe_remove_temp_dir(&self.0);
    }
}

/// Scoped environment & prefix arguments for launching any bidirectional Harness subprocess
/// while preserving 100% of A/B process-level gateway injection and zero global CLI mutation.
#[derive(Debug, Default)]
pub struct PreparedBridgeEnv {
    pub env: Vec<(String, String)>,
    pub prefix_args: Vec<String>,
    pub mcp_cli_args: Vec<String>,
    pub acp_mcp_servers: Vec<serde_json::Value>,
    pub scoped_file_arg: Option<(String, PathBuf)>,
    pub resolved_model: Option<String>,
    pub using_gateway: bool,
    pub _guards: Vec<ScopedBridgeDirGuard>,
}

/// Effective permission policy after combining `IsolationMode::ReadOnly` and `PermissionMode`.
#[must_use]
pub fn effective_permission_mode(
    isolation: IsolationMode,
    requested: PermissionMode,
) -> PermissionMode {
    if isolation == IsolationMode::ReadOnly {
        PermissionMode::ReadOnly
    } else {
        requested
    }
}

/// Return a persistent, thread-scoped, zero-global-pollution directory for Gateway-mode CLI
/// session state so Turn 2 `--resume` / `thread/resume` / `session/load` genuinely finds Turn 1's
/// session without ever touching `~/.claude`, `~/.codex`, `~/.gemini`, or `~/.pi`.
pub(crate) fn thread_bridge_session_dir(thread_id: &str, agent_id: &str, cwd: &Path) -> PathBuf {
    let safe_tid: String = thread_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(64)
        .collect();
    let tid_seg = if safe_tid.is_empty() {
        "default".to_owned()
    } else {
        safe_tid
    };
    let in_temp = std::env::temp_dir()
        .canonicalize()
        .ok()
        .zip(cwd.canonicalize().ok())
        .is_some_and(|(tmp, c)| c.starts_with(&tmp));
    let base = if in_temp {
        std::env::temp_dir().join("legato-bridge-sessions")
    } else {
        legato_client::default_home_dir().join("bridge_sessions")
    };
    base.join(tid_seg).join(agent_id)
}

/// Build zero-pollution process-scoped environment and config directories for
/// bidirectional protocol bridges (`claude`, `codex`, `agy`, `kimi`, `opencode`, `dsh`, `pi`).
#[allow(dead_code)]
pub fn prepare_bridge_env(
    dialect: CliDialect,
    gateway: Option<&GatewayRuntime>,
    req: &AdapterRunRequest,
    permission_mode: PermissionMode,
    user_home_override: Option<&Path>,
) -> PreparedBridgeEnv {
    prepare_bridge_env_scoped(
        dialect,
        gateway,
        req,
        permission_mode,
        user_home_override,
        req.attention_ctx.as_ref().map(|c| c.thread_id.as_str()),
    )
}

fn prepare_bridge_env_scoped(
    dialect: CliDialect,
    gateway: Option<&GatewayRuntime>,
    req: &AdapterRunRequest,
    permission_mode: PermissionMode,
    user_home_override: Option<&Path>,
    thread_id: Option<&str>,
) -> PreparedBridgeEnv {
    let mut env = Vec::new();
    let mut prefix_args = Vec::new();
    let mut mcp_cli_args = Vec::new();
    let mut acp_mcp_servers = Vec::new();
    let mut scoped_file_arg = None;
    let mut resolved_model = req.model.clone();
    let mut using_gateway = false;
    let mut guards = Vec::new();

    if let Some(fake_home) = user_home_override {
        env.push(("HOME".to_owned(), fake_home.display().to_string()));
    }
    if req.agent_id == "claude" && req.disable_claude_auto_memory {
        env.push(("CLAUDE_CODE_DISABLE_AUTO_MEMORY".to_owned(), "1".to_owned()));
    }

    if let Some(gw) = gateway {
        let effective_binding = req
            .binding_override
            .clone()
            .unwrap_or(legato_protocol::AgentBinding::NativeOfficial);
        if let legato_protocol::AgentBinding::LegatoGateway {
            target_id,
            default_model,
        } = effective_binding
        {
            using_gateway = true;
            if resolved_model.is_none() {
                resolved_model = default_model;
            }
            let effective_model = resolved_model
                .as_deref()
                .map(str::trim)
                .filter(|m| !m.is_empty() && *m != "default");
            let base_url = if req.agent_id == "agy"
                && let Some(m) = effective_model
            {
                gw.target_base_url_with_model(&target_id, Some(m))
            } else {
                gw.target_base_url(&target_id)
            };

            let inj = build_scoped_gateway_injection(
                dialect,
                &req.agent_id,
                &base_url,
                &gw.token,
                resolved_model.as_deref(),
            );
            env.extend(inj.env);
            prefix_args.extend(inj.prefix_args);

            // Live-verified bridge overrides (never mutating any global CLI config dir!):
            // When `thread_id` is available and not overridden by a fake test home, persist
            // gateway-bound config dirs per `(thread_id, agent_id)` under Legato's private
            // `bridge_sessions/` so Turn 2 `--resume` / `thread/resume` / `session/load` works!
            let persistent_dir = |agent: &str| -> Option<PathBuf> {
                if user_home_override.is_some() {
                    return None;
                }
                let tid = thread_id.filter(|s| !s.is_empty())?;
                Some(thread_bridge_session_dir(tid, agent, &req.cwd))
            };
            match req.agent_id.as_str() {
                "claude" => {
                    if let Some(dir) = persistent_dir("claude") {
                        if std::fs::create_dir_all(&dir).is_ok() {
                            env.push(("CLAUDE_CONFIG_DIR".to_owned(), dir.display().to_string()));
                        }
                    } else if req.resume_session_id.is_none() {
                        let tmp_cfg = std::env::temp_dir()
                            .join(format!("legato-claude-cfg-{}", Uuid::new_v4().simple()));
                        if std::fs::create_dir_all(&tmp_cfg).is_ok() {
                            env.push((
                                "CLAUDE_CONFIG_DIR".to_owned(),
                                tmp_cfg.display().to_string(),
                            ));
                            guards.push(ScopedBridgeDirGuard(tmp_cfg));
                        }
                    }
                }
                "codex" => {
                    if let Some(dir) = persistent_dir("codex") {
                        if std::fs::create_dir_all(&dir).is_ok() {
                            env.push(("CODEX_HOME".to_owned(), dir.display().to_string()));
                        }
                    } else if req.resume_session_id.is_none() {
                        let tmp_home = std::env::temp_dir()
                            .join(format!("legato-codex-home-{}", Uuid::new_v4().simple()));
                        if std::fs::create_dir_all(&tmp_home).is_ok() {
                            env.push(("CODEX_HOME".to_owned(), tmp_home.display().to_string()));
                            guards.push(ScopedBridgeDirGuard(tmp_home));
                        }
                    }
                }
                "agy" => {
                    // `agy acp` does not accept `--no-server`/`--settings` CLI flags; it reads
                    // `$HOME/.gemini/antigravity-cli/settings.json`. Create an isolated ephemeral
                    // HOME for this gateway-bound run so `~/.gemini` is never touched.
                    prefix_args.clear();
                    let tmp_home = std::env::temp_dir()
                        .join(format!("legato-agy-acp-home-{}", Uuid::new_v4().simple()));
                    let agy_dir = tmp_home.join(".gemini").join("antigravity-cli");
                    if std::fs::create_dir_all(&agy_dir).is_ok()
                        && std::fs::write(
                            agy_dir.join("settings.json"),
                            r#"{"modelProvider":"gemini"}"#,
                        )
                        .is_ok()
                    {
                        env.push(("HOME".to_owned(), tmp_home.display().to_string()));
                        guards.push(ScopedBridgeDirGuard(tmp_home));
                    }
                }
                "opencode" => {
                    // Live-verified against `opencode` v1.19.6 ACP:
                    // 1) Enable `"tool_call": true` on the gateway model so OpenCode registers tools.
                    // 2) Set `"permission"` according to Legato's `PermissionMode` (`ask` / `allow` / read-only).
                    // 3) Isolate XDG dirs so OpenCode never rewrites `~/.config/opencode/opencode.json`.
                    let model_id = effective_model.unwrap_or("default");
                    let v1 = format!("{base_url}/v1");
                    let perm_val = match permission_mode {
                        PermissionMode::Ask | PermissionMode::Smart => serde_json::json!("ask"),
                        PermissionMode::Auto => serde_json::json!("allow"),
                        PermissionMode::ReadOnly => serde_json::json!({
                            "*": "deny",
                            "read": "allow",
                            "glob": "allow",
                            "grep": "allow"
                        }),
                    };
                    let cfg_json = serde_json::json!({
                        "$schema": "https://opencode.ai/config.json",
                        "model": format!("legato/{model_id}"),
                        "permission": perm_val,
                        "provider": {
                            "legato": {
                                "npm": "@ai-sdk/openai-compatible",
                                "name": "Legato Gateway",
                                "options": {
                                    "baseURL": v1,
                                    "apiKey": gw.token,
                                },
                                "models": {
                                    model_id: {
                                        "id": model_id,
                                        "name": model_id,
                                        "tool_call": true,
                                        "limit": {
                                            "context": 128_000,
                                            "output": 16_384
                                        }
                                    }
                                }
                            }
                        }
                    })
                    .to_string();
                    env.retain(|(k, _)| k != "OPENCODE_CONFIG_CONTENT");
                    env.push(("OPENCODE_CONFIG_CONTENT".to_owned(), cfg_json));

                    let xdg_root = std::env::temp_dir()
                        .join(format!("legato-opencode-acp-{}", Uuid::new_v4().simple()));
                    let cfg = xdg_root.join("config");
                    let state = xdg_root.join("state");
                    let cache = xdg_root.join("cache");
                    let data = xdg_root.join("data");
                    if std::fs::create_dir_all(&cfg).is_ok()
                        && std::fs::create_dir_all(&state).is_ok()
                        && std::fs::create_dir_all(&cache).is_ok()
                        && std::fs::create_dir_all(&data).is_ok()
                    {
                        env.push(("XDG_CONFIG_HOME".to_owned(), cfg.display().to_string()));
                        env.push(("XDG_STATE_HOME".to_owned(), state.display().to_string()));
                        env.push(("XDG_CACHE_HOME".to_owned(), cache.display().to_string()));
                        env.push(("XDG_DATA_HOME".to_owned(), data.display().to_string()));
                        guards.push(ScopedBridgeDirGuard(xdg_root));
                    }
                }
                _ => {}
            }

            if let Some((env_key, filename, mut content)) = inj.scoped_config_env {
                // Live-verified for `dsh --profile acp`: the `acp` Cordis plugin declares its own
                // `provider`/`model` block separate from `agent-default-model`, so append `- id: acp`
                // to the ephemeral patch overlay!
                if req.agent_id == "dsh" {
                    let model_id = effective_model.unwrap_or("default").replace('"', "\\\"");
                    content.push_str(&format!(
                        "- id: acp\n\
                         \x20\x20config:\n\
                         \x20\x20\x20\x20provider: legato\n\
                         \x20\x20\x20\x20model: \"{model_id}\"\n"
                    ));
                    if permission_mode == PermissionMode::ReadOnly {
                        content.push_str(
                            "- id: approval\n\
                             \x20\x20config:\n\
                             \x20\x20\x20\x20policy: never\n",
                        );
                    }
                }

                let tmp_dir = std::env::temp_dir().join(format!(
                    "legato-bridge-{}-{}",
                    req.agent_id,
                    Uuid::new_v4().simple()
                ));
                if std::fs::create_dir_all(&tmp_dir).is_ok() {
                    if req.agent_id == "kimi" {
                        let base_home = user_home_override.map(Path::to_path_buf).or_else(home_dir);
                        if let Some(h) = base_home {
                            for candidate in [h.join(".kimi-code"), h.join(".kimi")] {
                                copy_kimi_non_secret_user_settings(&candidate, &tmp_dir);
                            }
                        }
                    }
                    let cfg_file = tmp_dir.join(&filename);
                    if std::fs::write(&cfg_file, content).is_ok() {
                        env.push((env_key, tmp_dir.display().to_string()));
                        if let Some(flag) = inj.scoped_file_flag {
                            scoped_file_arg = Some((flag, cfg_file));
                        }
                        guards.push(ScopedBridgeDirGuard(tmp_dir));
                    }
                }
            }
        }
    }

    // Even in NativeOfficial mode, OpenCode still honors `OPENCODE_CONFIG_CONTENT` for permission
    // policy while keeping the user's real XDG auth intact when we don't override XDG_DATA_HOME.
    // For `dsh`, set `DSH_PERMISSION_MODE` cleanly in both gateway and native modes (fixing the
    // historical bug where `Ask | Smart` erroneously fell back to `read-only` instead of `workspace-write`).
    let native_sel = req.native_permission.as_ref().or_else(|| {
        req.attention_ctx
            .as_ref()
            .and_then(|c| c.native_permission.as_ref())
    });
    if req.agent_id == "dsh" {
        let mode_str = crate::infra::harness_permissions::resolve_dsh_permission_env(
            native_sel,
            permission_mode,
        );
        env.retain(|(k, _)| k != "DSH_PERMISSION_MODE");
        env.push(("DSH_PERMISSION_MODE".to_owned(), mode_str.to_owned()));
    } else if req.agent_id == "opencode" && !using_gateway {
        let wants_auto = match native_sel {
            Some(legato_protocol::NativePermissionSelection::Mode { mode_id }) => {
                mode_id.eq_ignore_ascii_case("auto")
            }
            Some(legato_protocol::NativePermissionSelection::FollowCliDefault) => false,
            None => permission_mode == PermissionMode::Auto,
            _ => false,
        };
        if wants_auto {
            env.retain(|(k, _)| k != "OPENCODE_CONFIG_CONTENT");
            env.push((
                "OPENCODE_CONFIG_CONTENT".to_owned(),
                serde_json::json!({ "permission": { "*": "allow" } }).to_string(),
            ));
        }
    }

    // Process-scoped Legato MCP Hub injection across ALL 7 Harnesses (zero global config mutation!).
    if let Some(mcp) = req.mcp_injection.as_ref() {
        mcp_injection::apply_scoped_mcp_injection(
            &req.agent_id,
            mcp,
            user_home_override,
            &mut env,
            &mut prefix_args,
            &mut mcp_cli_args,
            &mut acp_mcp_servers,
            &mut guards,
        );
    }

    PreparedBridgeEnv {
        env,
        prefix_args,
        mcp_cli_args,
        acp_mcp_servers,
        scoped_file_arg,
        resolved_model,
        using_gateway,
        _guards: guards,
    }
}

pub fn apply_bridge_env(cmd: &mut tokio::process::Command, prepared: &PreparedBridgeEnv) {
    // Strip ambient HTTP/HTTPS proxy vars only when routing to loopback Legato Gateway so local
    // requests never fail on corporate proxies while native OAuth endpoints keep user proxy settings.
    if prepared.using_gateway {
        for key in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "http_proxy",
            "https_proxy",
            "ALL_PROXY",
            "all_proxy",
        ] {
            cmd.env_remove(key);
        }
    }
    for (k, v) in &prepared.env {
        cmd.env(k, v);
    }
    // Always enforce loopback NO_PROXY LAST via CommandCompiler so nothing can overwrite localhost bypass.
    if prepared.using_gateway {
        let mut final_env = Vec::new();
        crate::execution::harness::command_compiler::with_loopback_no_proxy(&mut final_env);
        for (k, v) in final_env {
            cmd.env(k, v);
        }
    }
}

/// Unified helper used by all 4 protocol bridges to raise a blocking Attention Bus item,
/// flip run/node status to `WaitingApproval`, await the user's decision or cancellation,
/// and return `(decision, ack_tx)` for two-phase delivery acknowledgement.
#[allow(clippy::too_many_arguments)]
pub async fn request_attention_decision(
    ctx: &BridgeAttentionContext,
    kind: AttentionKind,
    title: String,
    question: String,
    consequence: String,
    evidence_json: String,
    options: Vec<AttentionOption>,
    supports_inline_note: bool,
    resolver_ref: Option<String>,
) -> Result<
    (
        AttentionDecision,
        oneshot::Sender<Result<NoteDeliveryMode, String>>,
    ),
    RpcError,
> {
    request_with_defaults(
        ctx,
        kind,
        title,
        question,
        consequence,
        evidence_json,
        options,
        supports_inline_note,
        resolver_ref,
        None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn request_with_defaults(
    ctx: &BridgeAttentionContext,
    kind: AttentionKind,
    title: String,
    question: String,
    consequence: String,
    mut evidence_json: String,
    mut options: Vec<AttentionOption>,
    supports_inline_note: bool,
    resolver_ref: Option<String>,
    defaults: Option<permission::Defaults<'_>>,
) -> Result<
    (
        AttentionDecision,
        oneshot::Sender<Result<NoteDeliveryMode, String>>,
    ),
    RpcError,
> {
    let store = ctx.attention.store();
    let publisher = ctx.attention.publisher();

    let permission = if kind == AttentionKind::Permission {
        let request = permission::Request::new(ctx, &evidence_json, defaults)?;
        if let Some(decision) = request.immediate_decision(ctx) {
            return Ok((decision, oneshot::channel().0));
        }
        if !request.can_grant_similar() {
            options.retain(|option| option.action.as_deref() != Some("allow_similar"));
        }
        request.normalize_evidence(ctx, &mut evidence_json);
        Some(request)
    } else {
        None
    };

    if let Ok(waiting_node) = store.update_run_node(
        &ctx.node_id,
        NodeStatus::WaitingApproval,
        None,
        None,
        None,
        None,
        None,
    ) {
        publisher.emit(PushEvent::RunNodeUpdated(waiting_node));
    }
    if let Ok(waiting_run) =
        store.update_run_status(&ctx.run_id, RunStatus::WaitingApproval, None, None, None)
    {
        publisher.emit(PushEvent::RunUpdated(waiting_run));
    }

    let (item, rx) = ctx
        .attention
        .raise_blocking_with_waiter(
            NewAttentionItem {
                kind,
                workspace_id: ctx.workspace_id.clone(),
                workspace_name: ctx.workspace_name.clone(),
                thread_id: ctx.thread_id.clone(),
                thread_title: ctx.thread_title.clone(),
                run_id: Some(ctx.run_id.clone()),
                node_id: Some(ctx.node_id.clone()),
                agent_id: Some(ctx.agent_id.clone()),
                slot_key: ctx.slot_key.clone(),
                slot_label: ctx.slot_label.clone(),
                group_key: Some(ctx.run_id.clone()),
                title,
                question,
                consequence,
                evidence_json,
                options,
                original_input: ctx.original_input.clone(),
                summary: None,
                summary_state: AttentionSummaryState::None,
                resolver_ref,
            },
            supports_inline_note,
        )
        .await?;

    let mut cancel_rx = ctx.cancel_rx.clone();
    let outcome = tokio::select! {
        res = rx => match res {
            Ok(env) => Ok((env.decision, env.ack_tx)),
            Err(_) => {
                let _ = ctx.attention.expire_item(&item.id, "请求通道已关闭").await;
                Err(RpcError::new(
                    ErrorCode::AgentExecutionFailed,
                    "attention decision channel closed unexpectedly",
                ))
            }
        },
        _ = wait_for_cancel(&mut cancel_rx) => {
            let _ = ctx.attention.expire_item(&item.id, "运行已取消").await;
            Err(RpcError::new(
                ErrorCode::AgentExecutionFailed,
                "run cancelled while awaiting attention decision",
            ))
        }
    };

    if outcome.is_ok() {
        if let Ok(running_node) = store.update_run_node(
            &ctx.node_id,
            NodeStatus::Running,
            None,
            None,
            None,
            None,
            None,
        ) {
            publisher.emit(PushEvent::RunNodeUpdated(running_node));
        }
        if let Ok(running_run) =
            store.update_run_status(&ctx.run_id, RunStatus::Running, None, None, None)
        {
            publisher.emit(PushEvent::RunUpdated(running_run));
        }
    }

    let (mut decision, ack) = outcome?;
    if let Some(request) = permission
        && let Err(error) = request.authorize(ctx, &mut decision)
    {
        let _ = ack.send(Err(error.detail.clone()));
        return Err(error);
    }
    Ok((decision, ack))
}

/// Emit a normalized structured live activity event (`PushEvent::RunActivity`) from any
/// bidirectional protocol bridge (`claude`, `codex`, `acp`, `pi`) or demo adapter.
#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_activity(
    ctx: &BridgeAttentionContext,
    kind: RunActivityKind,
    label: impl Into<String>,
    detail: Option<String>,
    path: Option<String>,
    command: Option<String>,
    status: Option<String>,
    duration_ms: Option<u64>,
    additions: Option<u32>,
    deletions: Option<u32>,
) {
    emit_call(
        ctx,
        None,
        kind,
        label,
        detail,
        path,
        command,
        status,
        duration_ms,
        additions,
        deletions,
    );
}

#[allow(clippy::too_many_arguments)]
fn emit_call(
    ctx: &BridgeAttentionContext,
    call: Option<&Value>,
    kind: RunActivityKind,
    label: impl Into<String>,
    detail: Option<String>,
    path: Option<String>,
    command: Option<String>,
    status: Option<String>,
    duration_ms: Option<u64>,
    additions: Option<u32>,
    deletions: Option<u32>,
) {
    ctx.attention
        .publisher()
        .emit(PushEvent::RunActivity(RunActivityEvent {
            tool_call_id: call
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty() && id.len() <= 256)
                .map(str::to_owned),
            detail,
            path,
            command,
            status,
            duration_ms,
            additions,
            deletions,
            ..ctx.activity(kind, label)
        }));
}

impl BridgeAttentionContext {
    fn activity(&self, kind: RunActivityKind, label: impl Into<String>) -> RunActivityEvent {
        RunActivityEvent {
            id: format!("act_{}", Uuid::new_v4().simple()),
            run_id: self.run_id.clone(),
            node_id: self.node_id.clone(),
            thread_id: self.thread_id.clone(),
            agent_id: Some(self.agent_id.clone()),
            tool_call_id: None,
            run_epoch: self.run_epoch,
            attempt_epoch: self.native_session_epoch,
            attempt_count: self.attempt_count,
            kind,
            label: label.into(),
            tool_title: None,
            detail: None,
            path: None,
            command: None,
            status: None,
            duration_ms: None,
            additions: None,
            deletions: None,
            created_at: chrono::Utc::now().timestamp_millis(),
        }
    }
}

/// Wait for a mid-run live steering instruction if a steer channel is attached; otherwise pend forever.
pub(crate) async fn recv_steer(ctx: &BridgeAttentionContext) -> Option<String> {
    let Some(ref rx_arc) = ctx.steer_rx else {
        return std::future::pending::<Option<String>>().await;
    };
    let mut guard = rx_arc.lock().await;
    match guard.recv().await {
        Some(text) => Some(text),
        None => std::future::pending::<Option<String>>().await,
    }
}

/// Wait until a `watch::Receiver<bool>` becomes `true` (returns immediately if already `true`).
pub async fn wait_for_cancel(cancel_rx: &mut watch::Receiver<bool>) {
    if *cancel_rx.borrow() {
        return;
    }
    while cancel_rx.changed().await.is_ok() {
        if *cancel_rx.borrow() {
            return;
        }
    }
    // Sender dropped: never spuriously treat a dropped watch sender as cancellation.
    std::future::pending::<()>().await;
}

impl BridgeAttentionContext {
    /// Commit before sending a prompt or forwarding output. A crash may prevent the
    /// adapter from ever returning an AdapterRunOutput to the engine.
    pub async fn checkpoint_native_session(
        &self,
        cwd: &Path,
        session_id: &str,
    ) -> Result<(), RpcError> {
        if session_id.trim().is_empty() {
            return Err(RpcError::new(
                ErrorCode::AgentExecutionFailed,
                "adapter returned an empty native session ID",
            ));
        }
        self.set_native_session(cwd, Some(session_id)).await
    }

    async fn set_native_session(
        &self,
        cwd: &Path,
        session_id: Option<&str>,
    ) -> Result<(), RpcError> {
        let Some(epoch) = self.native_session_epoch else {
            return Ok(());
        };
        let slot = self.slot_key.clone().ok_or_else(|| {
            RpcError::new(
                ErrorCode::InternalError,
                "native session missing execution slot",
            )
        })?;
        let node_id = self.node_id.clone();
        let cwd = cwd.display().to_string();
        let sid = session_id.map(str::to_owned);
        self.attention
            .store()
            .run_write(move |store| {
                store.set_run_node_native_session(&node_id, epoch, &slot, &cwd, sid.as_deref())
            })
            .await?;
        Ok(())
    }
}

/// Dispatch an interactive run through the exact bidirectional protocol bridge for `req.agent_id`.
pub async fn run_bidirectional(
    binary_path: &Path,
    dialect: CliDialect,
    gateway: Option<&GatewayRuntime>,
    req: &AdapterRunRequest,
    ctx: &BridgeAttentionContext,
    chunks: &mpsc::UnboundedSender<String>,
    user_home_override: Option<&Path>,
) -> Result<AdapterRunOutput, RpcError> {
    let perm_mode = effective_permission_mode(req.isolation_mode, ctx.permission_mode);
    let prepared = prepare_bridge_env_scoped(
        dialect,
        gateway,
        req,
        perm_mode,
        user_home_override,
        Some(&ctx.thread_id),
    );
    match req.agent_id.as_str() {
        "claude" => claude::run(binary_path, req, ctx, &prepared, perm_mode, chunks).await,
        "codex" => codex::run(binary_path, req, ctx, &prepared, perm_mode, chunks).await,
        "agy" | "kimi" | "opencode" | "dsh" => {
            acp::run(binary_path, req, ctx, &prepared, perm_mode, chunks).await
        }
        "pi" => pi::run(binary_path, req, ctx, &prepared, perm_mode, chunks).await,
        _ if ctx.custom_acp_spec.is_some() || dialect == CliDialect::GenericAcp => {
            acp::run(binary_path, req, ctx, &prepared, perm_mode, chunks).await
        }
        other => Err(RpcError::new(
            ErrorCode::AgentUnavailable,
            format!("no bidirectional protocol bridge registered for agent '{other}'"),
        )),
    }
}
