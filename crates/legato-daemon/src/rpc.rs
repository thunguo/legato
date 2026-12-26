mod attention;
mod capabilities;
mod memory;
mod orchestration;
mod patch_git;
mod policy;
mod run;
mod system;
mod thread;

use std::sync::Arc;

use legato_protocol::{ErrorCode, RpcError, RpcRequest, RpcResponse};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

pub use crate::app::context::DaemonState;
use crate::app::transport::PreviewWatch;

/// Top-level JSON-RPC 2.0 dispatcher routing strictly by method domain prefix.
pub async fn dispatch(
    state: &Arc<DaemonState>,
    watch: &PreviewWatch,
    req: RpcRequest,
) -> RpcResponse {
    let id = req.id.clone();
    match dispatch_inner(state, watch, &req.method, req.params).await {
        Ok(result) => RpcResponse::ok(id, result),
        Err(err) => RpcResponse::err(id, err),
    }
}

/// Boxed dispatcher entry point supplied to `app::lifecycle::start_server_with_dispatcher`.
pub fn dispatch_boxed(
    state: Arc<DaemonState>,
    watch: Arc<PreviewWatch>,
    req: RpcRequest,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = RpcResponse> + Send>> {
    Box::pin(async move { dispatch(&state, &watch, req).await })
}

async fn dispatch_inner(
    state: &Arc<DaemonState>,
    watch: &PreviewWatch,
    method: &str,
    params: Value,
) -> Result<Value, RpcError> {
    let prefix = method.split('.').next().unwrap_or("");
    match prefix {
        "daemon" | "events" => system::handle(state, method, params).await,
        "workspace" | "project" | "thread" | "snapshot" | "terminal" => {
            thread::handle(state, watch, method, params).await
        }
        "run" | "workflow" | "discussion" => run::handle(state, watch, method, params).await,
        "patch" | "git" | "worktree" => patch_git::handle(state, method, params).await,
        "attention" => attention::handle(state, method, params).await,
        "rule" | "memory" | "intent" => memory::handle(state, method, params).await,
        "agent"
        | "gateway"
        | "auto_routing"
        | "provider"
        | "routing"
        | "setup_pty"
        | "orchestration" => orchestration::handle(state, method, params).await,
        "mcp" | "skill" | "capability" => capabilities::handle(state, method, params).await,
        "policy" => policy::handle(state, method, params).await,
        _ => Err(RpcError::new(
            ErrorCode::MethodNotFound,
            format!("unknown RPC method '{method}'"),
        )),
    }
}

pub(crate) fn decode_params<T: DeserializeOwned>(value: Value) -> Result<T, RpcError> {
    serde_json::from_value(value)
        .map_err(|err| RpcError::new(ErrorCode::InvalidParams, err.to_string()))
}

pub(crate) fn decode_params_or_default<T: DeserializeOwned + Default>(
    value: Value,
) -> Result<T, RpcError> {
    if value.is_null() {
        Ok(T::default())
    } else {
        decode_params(value)
    }
}

pub(crate) fn encode_result<T: Serialize>(value: T) -> Result<Value, RpcError> {
    serde_json::to_value(value)
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))
}
