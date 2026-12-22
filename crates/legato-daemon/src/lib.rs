mod app;
mod capabilities;
mod execution;
mod infra;
mod rpc;
mod services;

pub use app::{DaemonConfig, DaemonHandle, ServerError};

/// Semantic version string reported by `legatod` during `daemon.hello`.
pub const DAEMON_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Start `legatod` with UDS listener, independent loopback AI gateway, and optional WS listener.
pub async fn start_server(config: DaemonConfig) -> Result<DaemonHandle, ServerError> {
    app::start_server_with_dispatcher(config, std::sync::Arc::new(rpc::dispatch_boxed)).await
}

/// Internal integration-test hooks (intentionally hidden from external crate consumers).
#[doc(hidden)]
pub mod test_support {
    pub use crate::app::DaemonState;
    pub use crate::execution::diff_hunks::{
        extract_file_diff_section, filter_unified_diff_by_hunks, parse_unified_diff,
    };
    pub use crate::execution::isolation::{
        apply_raw_diff_elastic, capture_snapshot, diff_workspace_against_manifest,
        restore_snapshot, unified_diff_file,
    };
    pub use crate::execution::ledger::{
        advance_thread_ledger, append_negative_lesson_to_ledger, commit_compare_outcome_to_ledger,
        commit_decision_packet_to_ledger, format_away_delta_markdown, format_ledger_markdown,
    };
    pub use crate::execution::protocol::{
        BridgeAttentionContext, request_attention_decision, run_bidirectional,
        shutdown_warm_acp_pool,
    };
    pub use crate::execution::types::CliDialect;
    pub use crate::execution::{AdapterRunOutput, AdapterRunRequest, AgentAdapter, BoxFuture};
    pub use crate::infra::EventPublisher;
    pub use crate::infra::attention_bus::AttentionBus;
    pub use crate::infra::memory_support::agents_md::{
        LEGATO_BLOCK_BEGIN_LINE, LEGATO_BLOCK_END_LINE, write_shared_rules_to_agents_md,
    };
    pub use crate::infra::DefaultRiskAnalyzer;
    pub use crate::infra::harness_permissions::{
        DiscoveredAcpMode, downgrade_selection_for_tier, permission_schema_for_harness,
        risk_tier_of_selection,
    };
    pub use crate::infra::policy::{
        PolicyEvalContext, PolicyEvaluator, evaluate_command_pure, evaluate_mcp_rules_pure,
        evaluate_patch_paths_pure, validate_workflow_with_policy,
    };
    pub use crate::infra::runtime_contracts::RunMcpRegistration;
    pub use crate::infra::sandbox::list_safe_workspace_files;
    pub use crate::services::memory::import_export::export_memory_to_cli;
}
