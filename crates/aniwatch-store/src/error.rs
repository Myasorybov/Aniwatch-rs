use thiserror::Error;

/// Errors returned by `aniwatch-store`.
#[derive(Debug, Error)]
pub enum StoreError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization error: {0}")]
    Serialization(#[from] postcard::Error),
    #[error("validation error: {0}")]
    Validation(#[from] aniwatch_types::ValidationError),
    #[error("invalid store key: {0}")]
    InvalidKey(&'static str),
    #[error("asset size {size} bytes exceeds limit {max} bytes")]
    AssetTooLarge { size: usize, max: usize },
    #[error("token vault error: {0}")]
    Vault(&'static str),
}
