use std::sync::Arc;

use legato_protocol::{
    ErrorCode, IntentAnalyzeParams, MemoryAutoSettings, MemoryDeleteParams,
    MemoryExportToCliParams, MemoryImportApplyParams, MemoryImportScanParams, MemoryListParams,
    MemoryPreviewInjectionParams, MemoryResolveSuggestionParams, MemoryRevisionsParams,
    MemoryRunDreamingParams, MemoryUndoParams, MemoryUpsertParams, RpcError, RuleDeleteParams,
    RuleListParams, RulePromoteFromRunParams, RuleUpsertParams,
};
use serde_json::Value;

use super::{DaemonState, decode_params, decode_params_or_default, encode_result};

pub(super) async fn handle(
    state: &Arc<DaemonState>,
    method: &str,
    params: Value,
) -> Result<Value, RpcError> {
    match method {
        "rule.list" => {
            let p: RuleListParams = decode_params_or_default(params)?;
            encode_result(state.memory_service.list_rules(p).await?)
        }
        "rule.upsert" => {
            let p: RuleUpsertParams = decode_params(params)?;
            encode_result(state.memory_service.upsert_rule(p).await?)
        }
        "rule.promote_from_run" => {
            let p: RulePromoteFromRunParams = decode_params(params)?;
            encode_result(state.memory_service.promote_rule_from_run(p).await?)
        }
        "rule.delete" => {
            let p: RuleDeleteParams = decode_params(params)?;
            encode_result(state.memory_service.delete_rule(&p.rule_id).await?)
        }
        "memory.list" => {
            let p: MemoryListParams = decode_params_or_default(params)?;
            encode_result(state.memory_service.list(p).await?)
        }
        "memory.upsert" => {
            let p: MemoryUpsertParams = decode_params(params)?;
            encode_result(state.memory_service.upsert(p).await?)
        }
        "memory.delete" => {
            let p: MemoryDeleteParams = decode_params(params)?;
            encode_result(state.memory_service.delete(&p.id).await?)
        }
        "memory.undo" => {
            let p: MemoryUndoParams = decode_params(params)?;
            encode_result(state.memory_service.undo(&p.id).await?)
        }
        "memory.revisions" => {
            let p: MemoryRevisionsParams = decode_params(params)?;
            encode_result(state.memory_service.revisions(&p.memory_id).await?)
        }
        "memory.resolve_suggestion" => {
            let p: MemoryResolveSuggestionParams = decode_params(params)?;
            encode_result(state.memory_service.resolve_suggestion(p).await?)
        }
        "memory.preview_injection" => {
            let p: MemoryPreviewInjectionParams = decode_params_or_default(params)?;
            encode_result(state.memory_service.preview_injection(p).await?)
        }
        "memory.import_scan" => {
            let p: MemoryImportScanParams = decode_params_or_default(params)?;
            encode_result(state.memory_service.import_scan(p).await?)
        }
        "memory.import_apply" => {
            let p: MemoryImportApplyParams = decode_params(params)?;
            encode_result(state.memory_service.import_apply(p).await?)
        }
        "memory.export_to_cli" => {
            let p: MemoryExportToCliParams = decode_params(params)?;
            encode_result(state.memory_service.export_to_cli(p).await?)
        }
        "memory.settings_get" => encode_result(state.memory_service.settings_get().await?),
        "memory.settings_set" => {
            let p: MemoryAutoSettings = decode_params(params)?;
            encode_result(state.memory_service.settings_set(p).await?)
        }
        "memory.run_dreaming" => {
            let p: MemoryRunDreamingParams = decode_params_or_default(params)?;
            encode_result(state.memory_service.run_dreaming(p).await?)
        }
        "intent.analyze" => {
            let p: IntentAnalyzeParams = decode_params(params)?;
            encode_result(state.intent_service.analyze(p).await?)
        }
        _ => Err(RpcError::new(
            ErrorCode::MethodNotFound,
            format!("unknown RPC method '{method}'"),
        )),
    }
}
