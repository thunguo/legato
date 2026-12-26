mod codec;
pub mod error;
mod migrations;
pub mod pool;
mod repo;
mod tx;
pub mod types;

pub use error::{DbError, DbResult};
pub use pool::Store;
pub use repo::external_effects::{EffectScope, ExternalOperation};
pub use repo::{
    BoardHistory, BoardRecord, McpToolSchemaRecord, NewCodeExecution, NewContextReceipt,
    NewMcpAuditLog, WorkflowFrozenDefRecord,
};
pub use types::{
    AttentionOutboxEntry, BeginResolveOutcome, CasOutcome, CreateAskOutcome, NewAttentionItem,
};

#[cfg(test)]
mod tests;
