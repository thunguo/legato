use legato_ts_derive::TsExport;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Structured error codes shared between daemon, CLI, native bridge, and UI.
///
/// The backend NEVER returns localized prose as an error contract — the UI maps
/// each `ErrorCode` through its i18n dictionary (zh-CN / en-US).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    InvalidParams,
    MethodNotFound,
    NotFound,
    Conflict,
    Unauthorized,
    ProtocolMismatch,
    DaemonUnavailable,
    DaemonUpgrading,
    UnsupportedPlatform,
    DatabaseError,
    AgentUnavailable,
    AgentExecutionFailed,
    WorkflowInvalid,
    WorkflowCycleDetected,
    ApprovalAlreadyResolved,
    PatchApplyConflict,
    IoError,
    InternalError,
}

impl ErrorCode {
    /// Numeric JSON-RPC 2.0 error code associated with this structured code.
    #[must_use]
    pub const fn jsonrpc_code(self) -> i32 {
        match self {
            Self::InvalidParams => -32602,
            Self::MethodNotFound => -32601,
            Self::NotFound => -32001,
            Self::Conflict => -32002,
            Self::Unauthorized => -32003,
            Self::ProtocolMismatch => -32004,
            Self::DaemonUnavailable => -32005,
            Self::DaemonUpgrading => -32006,
            Self::UnsupportedPlatform => -32007,
            Self::DatabaseError => -32008,
            Self::AgentUnavailable => -32009,
            Self::AgentExecutionFailed => -32010,
            Self::WorkflowInvalid => -32011,
            Self::WorkflowCycleDetected => -32012,
            Self::ApprovalAlreadyResolved => -32013,
            Self::PatchApplyConflict => -32014,
            Self::IoError => -32015,
            Self::InternalError => -32603,
        }
    }

    /// All variants in deterministic export order.
    pub const ALL: &'static [Self] = &[
        Self::InvalidParams,
        Self::MethodNotFound,
        Self::NotFound,
        Self::Conflict,
        Self::Unauthorized,
        Self::ProtocolMismatch,
        Self::DaemonUnavailable,
        Self::DaemonUpgrading,
        Self::UnsupportedPlatform,
        Self::DatabaseError,
        Self::AgentUnavailable,
        Self::AgentExecutionFailed,
        Self::WorkflowInvalid,
        Self::WorkflowCycleDetected,
        Self::ApprovalAlreadyResolved,
        Self::PatchApplyConflict,
        Self::IoError,
        Self::InternalError,
    ];
}

/// Wire-level structured RPC error payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Error, TsExport)]
#[error("{code:?}: {detail}")]
pub struct RpcError {
    pub code: ErrorCode,
    pub jsonrpc_code: i32,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retryable: Option<bool>,
}

impl RpcError {
    #[must_use]
    pub fn new(code: ErrorCode, detail: impl Into<String>) -> Self {
        Self {
            code,
            jsonrpc_code: code.jsonrpc_code(),
            detail: detail.into(),
            retryable: None,
        }
    }

    #[must_use]
    pub fn retryable(mut self, retryable: bool) -> Self {
        self.retryable = Some(retryable);
        self
    }
}
