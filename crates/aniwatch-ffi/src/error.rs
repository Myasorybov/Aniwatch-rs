use aniwatch_core::CoreError;
use aniwatch_types::ValidationError;
use thiserror::Error;

/// Typed FFI error exported to Kotlin via UniFFI.
#[derive(Debug, Clone, PartialEq, Eq, Error, uniffi::Error)]
pub enum AniwatchFfiError {
    #[error("validation error: {msg}")]
    Validation { msg: String },
    #[error("storage error: {msg}")]
    Store { msg: String },
    #[error("network error: {msg}")]
    Network { msg: String },
    #[error("cancelled")]
    Cancelled,
    #[error("internal error: {msg}")]
    Internal { msg: String },
}

impl From<ValidationError> for AniwatchFfiError {
    fn from(err: ValidationError) -> Self {
        Self::Validation {
            msg: err.to_string(),
        }
    }
}

impl From<CoreError> for AniwatchFfiError {
    fn from(err: CoreError) -> Self {
        if err.is_cancelled() {
            return Self::Cancelled;
        }
        match err {
            CoreError::Cancelled => Self::Cancelled,
            CoreError::Validation(v) => Self::Validation { msg: v.to_string() },
            CoreError::InvalidMagicLink(m) => Self::Validation {
                msg: (*m).to_owned(),
            },
            CoreError::Store(s) => Self::Store { msg: s.to_string() },
            CoreError::Net(n) => Self::Network { msg: n.to_string() },
            other => Self::Internal {
                msg: other.to_string(),
            },
        }
    }
}
