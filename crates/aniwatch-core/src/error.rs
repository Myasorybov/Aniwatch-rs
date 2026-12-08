use aniwatch_net::NetError;
use aniwatch_store::StoreError;
use aniwatch_types::ValidationError;
use thiserror::Error;

/// Unified error type returned by `aniwatch-core`.
#[derive(Debug, Error)]
pub enum CoreError {
    #[error("store error: {0}")]
    Store(#[from] StoreError),
    #[error("network error: {0}")]
    Net(#[from] NetError),
    #[error("validation error: {0}")]
    Validation(#[from] ValidationError),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("operation cancelled")]
    Cancelled,
    #[error("background task failed: {0}")]
    TaskJoin(#[from] tokio::task::JoinError),
}
