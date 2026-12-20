//! UniFFI bridge exposing `aniwatch-core` to Kotlin/Android without `dyn Trait` or panics.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

pub mod client;
pub mod error;
pub mod types;

uniffi::setup_scaffolding!();

pub use client::{install_panic_hook, AniwatchClient, FfiEventStream, FfiHlsProxySession};
pub use error::AniwatchFfiError;
pub use types::*;
