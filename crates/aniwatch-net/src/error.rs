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
        Self::Transport(format_reqwest_error(&err))
    }
}

fn format_reqwest_error(err: &reqwest::Error) -> SmolStr {
    let mut out = err.to_string();
    let mut cur = std::error::Error::source(err);
    while let Some(src) = cur {
        append_error_segment(&mut out, &src.to_string());
        cur = src.source();
    }
    SmolStr::from(out)
}

fn append_error_segment(out: &mut String, segment: &str) {
    use std::fmt::Write as _;

    const MAX_LEN: usize = 512;
    if segment.is_empty() || out.contains(segment) || out.len() >= MAX_LEN {
        return;
    }
    if out.len() + 2 + segment.len() > MAX_LEN {
        let avail = MAX_LEN.saturating_sub(out.len() + 5);
        if avail > 0 {
            out.push_str(": ");
            let end = segment
                .char_indices()
                .take_while(|(i, _)| *i <= avail)
                .last()
                .map_or(0, |(i, _)| i);
            out.push_str(&segment[..end]);
            out.push_str("...");
        }
        return;
    }
    let _ = write!(out, ": {segment}");
}

impl From<serde_json::Error> for NetError {
    fn from(err: serde_json::Error) -> Self {
        Self::Decode(SmolStr::from(err.to_string()))
    }
}

impl From<sonic_rs::Error> for NetError {
    fn from(err: sonic_rs::Error) -> Self {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_error_segment_deduplicates_and_preserves_causes() {
        let mut out = String::from("error sending request");
        append_error_segment(&mut out, "error sending request");
        append_error_segment(&mut out, "client error (Connect)");
        append_error_segment(&mut out, "tls handshake eof");
        assert_eq!(
            out,
            "error sending request: client error (Connect): tls handshake eof"
        );
    }

    #[tokio::test]
    async fn reqwest_error_conversion_preserves_source_chain() {
        // Bind then drop a listener so the port immediately refuses connections.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);

        let err = reqwest::Client::new()
            .get(format!("http://{addr}/"))
            .send()
            .await
            .unwrap_err();
        let net_err = NetError::from(err);
        let msg = net_err.to_string();
        assert!(
            msg.contains("Connect") || msg.contains("Connection refused") || msg.contains("tcp"),
            "expected underlying cause in NetError message, got: {msg}"
        );
    }
}
