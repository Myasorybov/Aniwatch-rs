use smol_str::SmolStr;
use thiserror::Error;

/// Network and API client errors.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NetError {
    #[error("HTTP transport error: {0}")]
    Transport(SmolStr),
    #[error("JSON decode error: {0}")]
    Decode(SmolStr),
    #[error("rate limited by upstream, retry after {retry_after_secs}s")]
    RateLimited { retry_after_secs: u64 },
    #[error("HTTP {status}: {message}")]
    HttpStatus { status: u16, message: SmolStr },
    #[error("GraphQL error: {0}")]
    GraphQl(SmolStr),
    #[error("request cancelled")]
    Cancelled,
    #[error("invalid URL: {0}")]
    InvalidUrl(&'static str),
    #[error("invalid proxy configuration: {0}")]
    InvalidProxy(&'static str),
    #[error("response exceeded {limit} byte limit")]
    ResponseTooLarge { limit: usize },
    #[error("decompression error: {0}")]
    Decompress(SmolStr),
    #[error("integrity mismatch: {0}")]
    IntegrityMismatch(&'static str),
    #[error("singleflight leader dropped before completing")]
    SingleflightClosed,
    #[error("no image URL available")]
    MissingImageUrl,
    #[error("validation error: {0}")]
    Validation(#[from] aniwatch_types::ValidationError),
}

impl From<reqwest::Error> for NetError {
    fn from(err: reqwest::Error) -> Self {
        Self::Transport(SmolStr::from(err.to_string()))
    }
}

impl From<serde_json::Error> for NetError {
    fn from(err: serde_json::Error) -> Self {
        Self::Decode(SmolStr::from(err.to_string()))
    }
}

impl NetError {
    /// Returns `true` if the error indicates transport blocking, timeout, TLS failure, or HTTP 403/451.
    #[must_use]
    pub const fn is_blocking_or_transport(&self) -> bool {
        matches!(
            self,
            Self::Transport(_)
                | Self::HttpStatus {
                    status: 403 | 451,
                    ..
                }
        )
    }
}

const _: () = assert!(std::mem::size_of::<NetError>() <= 48);
