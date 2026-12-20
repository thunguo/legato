use legato_db::DbError;
use legato_protocol::{ErrorCode, RpcError};

/// Domain errors produced by memory / rules persistence, `AGENTS.md` sync, and CLI export.
/// Converted into structured `RpcError` at the RPC boundary (never raw localized strings).
#[derive(Debug, thiserror::Error)]
pub enum MemoryError {
    #[error("database error: {0}")]
    Db(#[from] DbError),

    #[error("workspace directory does not exist: {0}")]
    WorkspaceDirMissing(String),

    #[error("refused to access AGENTS.md outside workspace boundary")]
    PathOutsideWorkspace,

    #[error("failed to read AGENTS.md: {0}")]
    AgentsMdRead(String),

    #[error("failed to write AGENTS.md (check directory permissions): {0}")]
    AgentsMdWrite(String),

    #[error("unknown harness id for memory export: {0}")]
    UnknownExportHarness(String),

    #[error("unable to resolve user HOME directory")]
    HomeDirUnavailable,

    #[error("workspace_id is required when exporting workspace-scoped memory")]
    MissingWorkspaceId,

    #[error("failed to read export target '{path}': {detail}")]
    ExportRead { path: String, detail: String },

    #[error("failed to create export directory '{path}': {detail}")]
    ExportCreateDir { path: String, detail: String },

    #[error("failed to back up export target '{path}': {detail}")]
    ExportBackup { path: String, detail: String },

    #[error("failed to write export target '{path}': {detail}")]
    ExportWrite { path: String, detail: String },

    #[error("invalid parameters: {0}")]
    InvalidParams(String),

    #[error("internal error: {0}")]
    Internal(String),
}

impl From<MemoryError> for RpcError {
    fn from(err: MemoryError) -> Self {
        match err {
            MemoryError::Db(db) => RpcError::from(db),
            MemoryError::WorkspaceDirMissing(_)
            | MemoryError::UnknownExportHarness(_)
            | MemoryError::MissingWorkspaceId
            | MemoryError::InvalidParams(_) => {
                RpcError::new(ErrorCode::InvalidParams, err.to_string())
            }
            MemoryError::PathOutsideWorkspace
            | MemoryError::AgentsMdRead(_)
            | MemoryError::AgentsMdWrite(_)
            | MemoryError::HomeDirUnavailable
            | MemoryError::ExportRead { .. }
            | MemoryError::ExportCreateDir { .. }
            | MemoryError::ExportBackup { .. }
            | MemoryError::ExportWrite { .. } => RpcError::new(ErrorCode::IoError, err.to_string()),
            MemoryError::Internal(_) => RpcError::new(ErrorCode::InternalError, err.to_string()),
        }
    }
}

/// Strongly-typed JSON-RPC 2.0 errors emitted by the MCP Capability Hub bridge,
/// built-in tools, progressive Skill tools, and upstream reverse-request handlers.
#[derive(Debug, Clone, thiserror::Error)]
pub enum McpRpcError {
    #[error("{0}")]
    InvalidParams(String),

    #[error("{0}")]
    MethodNotFound(String),

    #[error("{0}")]
    PolicyDenied(String),

    #[error("{0}")]
    UpstreamFailed(String),

    #[error("{0}")]
    Internal(String),
}

impl McpRpcError {
    #[must_use]
    pub const fn jsonrpc_code(&self) -> i32 {
        match self {
            Self::MethodNotFound(_) => -32601,
            Self::InvalidParams(_) => -32602,
            Self::Internal(_) => -32603,
            Self::PolicyDenied(_) | Self::UpstreamFailed(_) => -32000,
        }
    }

    #[must_use]
    pub fn to_json_error(&self) -> serde_json::Value {
        serde_json::json!({
            "code": self.jsonrpc_code(),
            "message": self.to_string(),
        })
    }
}

impl From<RpcError> for McpRpcError {
    fn from(err: RpcError) -> Self {
        Self::UpstreamFailed(err.detail)
    }
}

impl From<DbError> for McpRpcError {
    fn from(err: DbError) -> Self {
        Self::Internal(err.to_string())
    }
}
