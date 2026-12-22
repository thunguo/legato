pub mod auth_flow;
pub mod catalog;
pub mod context_spine;
pub mod diff_hunks;
pub mod engine;
pub(crate) mod external_effects;
pub mod git_ops;
pub mod harness;
pub mod isolation;
pub mod ledger;
pub mod protocol;
pub mod pty;
pub mod routing;
pub mod terminal;
pub mod types;

pub use auth_flow::AuthFlowManager;
pub use harness::{
    ALL_HARNESSES, AgentRegistry, HarnessSpec, extract_https_url, find_harness,
    run_setup_command_streaming,
};
pub use pty::SetupPtyManager;
#[cfg(test)]
pub use types::CliDialect;
pub use types::{AdapterRunOutput, AdapterRunRequest, AgentAdapter, BoxFuture};
