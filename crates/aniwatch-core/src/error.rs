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
    Net(NetError),
    #[error("validation error: {0}")]
    Validation(#[from] ValidationError),
    #[error("invalid magic link: {0}")]
    InvalidMagicLink(&'static str),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("operation cancelled")]
    Cancelled,
    #[error("background task failed: {0}")]
    TaskJoin(#[from] tokio::task::JoinError),
}

impl CoreError {
    /// Returns `true` if this error represents an intentional cancellation.
    #[must_use]
    pub const fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled | Self::Net(NetError::Cancelled))
    }
}

impl From<NetError> for CoreError {
    fn from(err: NetError) -> Self {
        match err {
            NetError::Cancelled => Self::Cancelled,
            other => Self::Net(other),
        }
    }
}
