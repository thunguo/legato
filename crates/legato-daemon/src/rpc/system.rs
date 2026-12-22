use std::sync::Arc;
use std::time::Duration;

use legato_protocol::{
    DaemonHelloParams, DaemonHelloResult, ErrorCode, EventsReplayParams, PROTOCOL_VERSION,
    RpcError, ShutdownForUpgradeParams, ShutdownForUpgradeResult,
};
use serde_json::Value;

use super::{DaemonState, decode_params, decode_params_or_default, encode_result};

pub(super) async fn handle(
    state: &Arc<DaemonState>,
    method: &str,
    params: Value,
) -> Result<Value, RpcError> {
    match method {
        "daemon.hello" => {
            let p: DaemonHelloParams = decode_params(params)?;
            if p.protocol_version != PROTOCOL_VERSION {
                return Err(RpcError::new(
                    ErrorCode::ProtocolMismatch,
                    format!(
                        "client protocol v{} incompatible with daemon protocol v{PROTOCOL_VERSION}",
                        p.protocol_version
                    ),
                ));
            }
            let status = state.status().await;
            encode_result(DaemonHelloResult {
                compatible: true,
                daemon_version: status.daemon_version.clone(),
                protocol_version: PROTOCOL_VERSION,
                status,
            })
        }
        "daemon.status" => encode_result(state.status().await),
        "daemon.shutdown_for_upgrade" => {
            let p: ShutdownForUpgradeParams = decode_params_or_default(params)?;
            let grace = Duration::from_millis(p.grace_period_ms.unwrap_or(15_000));
            state.mcp_hub.drain_code().await;
            let drained_runs = state.run_engine.drain(grace).await?;
            let shutdown_tx = state.shutdown_tx.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(25)).await;
                let _ = shutdown_tx.send(true);
            });
            encode_result(ShutdownForUpgradeResult {
                accepted: true,
                drained_runs,
            })
        }
        "events.replay" => {
            let p: EventsReplayParams = decode_params_or_default(params)?;
            let limit = usize::try_from(p.limit.unwrap_or(500)).unwrap_or(500);
            let since_seq = p.since_seq;
            let replay = state
                .store
                .run_read(move |s| s.replay_push_events(since_seq, limit))
                .await
                .map_err(RpcError::from)?;
            encode_result(replay)
        }
        _ => Err(RpcError::new(
            ErrorCode::MethodNotFound,
            format!("unknown RPC method '{method}'"),
        )),
    }
}
