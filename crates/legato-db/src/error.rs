use legato_protocol::{ErrorCode, RpcError};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum DbError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),
    #[error("lock poisoned")]
    LockPoisoned,
    #[error("blocking task failed: {0}")]
    Join(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("approval already resolved: {0}")]
    ApprovalAlreadyResolved(String),
    #[error("invalid input: {0}")]
    Invalid(String),
    #[error("conflict: {0}")]
    Conflict(String),
}

impl From<DbError> for RpcError {
    fn from(value: DbError) -> Self {
        match value {
            DbError::NotFound(msg) => RpcError::new(ErrorCode::NotFound, msg),
            DbError::ApprovalAlreadyResolved(id) => {
                RpcError::new(ErrorCode::ApprovalAlreadyResolved, id)
            }
            DbError::Invalid(msg) => RpcError::new(ErrorCode::InvalidParams, msg),
            DbError::Conflict(msg) => RpcError::new(ErrorCode::Conflict, msg),
            DbError::Sqlite(err) => RpcError::new(ErrorCode::DatabaseError, err.to_string()),
            DbError::Serde(err) => RpcError::new(ErrorCode::InternalError, err.to_string()),
            DbError::Join(msg) => RpcError::new(ErrorCode::InternalError, msg),
            DbError::LockPoisoned => {
                RpcError::new(ErrorCode::InternalError, "database lock poisoned")
            }
        }
    }
}

pub type DbResult<T> = Result<T, DbError>;
