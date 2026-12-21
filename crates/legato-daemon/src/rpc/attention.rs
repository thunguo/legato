use std::sync::Arc;

use legato_protocol::{
    AttentionAskParams, AttentionGetParams, AttentionListParams, AttentionMarkReadParams,
    AttentionMarkSeenParams, AttentionNotifyParams, AttentionResolveParams,
    AttentionRetrySummaryParams, AttentionRewriteCommandParams, ErrorCode, RpcError,
};
use serde_json::Value;

use super::{DaemonState, decode_params, decode_params_or_default, encode_result};

pub(super) async fn handle(
    state: &Arc<DaemonState>,
    method: &str,
    params: Value,
) -> Result<Value, RpcError> {
    match method {
        "attention.list" => {
            let p: AttentionListParams = decode_params_or_default(params)?;
            encode_result(state.attention_service.list(p).await?)
        }
        "attention.get" => {
            let p: AttentionGetParams = decode_params(params)?;
            encode_result(state.attention_service.get(&p.item_id).await?)
        }
        "attention.resolve" => {
            let p: AttentionResolveParams = decode_params(params)?;
            encode_result(state.attention_service.resolve(p).await?)
        }
        "attention.ask" => {
            let p: AttentionAskParams = decode_params(params)?;
            encode_result(state.attention_service.ask(p).await?)
        }
        "attention.mark_read" => {
            let p: AttentionMarkReadParams = decode_params(params)?;
            encode_result(state.attention_service.mark_read(p.item_ids).await?)
        }
        "attention.mark_seen" => {
            let p: AttentionMarkSeenParams = decode_params(params)?;
            encode_result(state.attention_service.mark_seen(p.item_ids).await?)
        }
        "attention.retry_summary" => {
            let p: AttentionRetrySummaryParams = decode_params(params)?;
            encode_result(state.attention_service.retry_summary(&p.item_id).await?)
        }
        "attention.rewrite_command" => {
            let p: AttentionRewriteCommandParams = decode_params(params)?;
            encode_result(state.attention_service.rewrite_command(p).await?)
        }
        "attention.notify" => {
            let p: AttentionNotifyParams = decode_params(params)?;
            encode_result(state.attention_service.notify(p).await?)
        }
        _ => Err(RpcError::new(
            ErrorCode::MethodNotFound,
            format!("unknown RPC method '{method}'"),
        )),
    }
}
