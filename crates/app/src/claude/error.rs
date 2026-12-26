//! Closed error type returned by the Claude API client.

use std::fmt;

/// Errors returned by [`super::ClaudeClient::fix`].
///
/// Messages and `Debug` output never contain credential values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ClaudeError {
    /// `~/.claude/settings.json` is missing, unreadable, malformed, or lacks required fields.
    NotConfigured(String),
    /// Input exceeded the character limit.
    TooLong { len: usize, max: usize },
    /// Input text was empty or whitespace-only.
    EmptyInput,
    /// `apiKeyHelper` failed to run, timed out, or returned an invalid token.
    HelperFailed(String),
    /// Claude API rejected the credential (HTTP 401 or 403) even after a helper refresh.
    Unauthorized(u16),
    /// Claude API rate-limited or returned a server error (HTTP 429, 529, or 5xx) after retry.
    Overloaded(u16),
    /// Claude API returned an unexpected non-2xx HTTP status.
    HttpStatus(u16),
    /// Network or `NSURLSession` transport error.
    Network(String),
    /// End-to-end 30 s budget or per-request timeout elapsed.
    Timeout,
    /// Response body was invalid JSON or missing expected fields.
    InvalidResponse(String),
    /// Model stopped with `stop_reason == "max_tokens"`.
    Truncated,
    /// Model returned an empty body.
    Empty,
}

impl ClaudeError {
    /// Returns a short label suitable for the menu bar's last-failure line.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "used by unit tests; menu reads FixError::label")
    )]
    pub(crate) const fn label(&self) -> &'static str {
        match self {
            Self::NotConfigured(_) => "Claude not configured",
            Self::TooLong { .. } => "Text too long",
            Self::EmptyInput => "No text to check",
            Self::HelperFailed(_) => "Auth helper failed",
            Self::Unauthorized(_) => "Auth rejected",
            Self::Overloaded(_) => "Claude API busy",
            Self::HttpStatus(_) => "Claude API error",
            Self::Network(_) => "Network error",
            Self::Timeout => "Timed out",
            Self::InvalidResponse(_) => "Bad response",
            Self::Truncated => "Response truncated",
            Self::Empty => "Empty response",
        }
    }
}

impl fmt::Display for ClaudeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotConfigured(detail) => write!(f, "claude not configured: {detail}"),
            Self::TooLong { len, max } => write!(f, "input too long ({len} chars, max {max})"),
            Self::EmptyInput => f.write_str("input text is empty"),
            Self::HelperFailed(detail) => write!(f, "apiKeyHelper failed: {detail}"),
            Self::Unauthorized(status) => {
                write!(f, "claude API rejected credentials (HTTP {status})")
            }
            Self::Overloaded(status) => write!(f, "claude API unavailable (HTTP {status})"),
            Self::HttpStatus(status) => write!(f, "claude API returned HTTP {status}"),
            Self::Network(detail) => write!(f, "network error: {detail}"),
            Self::Timeout => f.write_str("claude API request timed out"),
            Self::InvalidResponse(detail) => write!(f, "invalid claude API response: {detail}"),
            Self::Truncated => f.write_str("claude API response was truncated at max_tokens"),
            Self::Empty => f.write_str("claude API returned an empty response"),
        }
    }
}

impl std::error::Error for ClaudeError {}

const _: () = {
    const fn assert_send_sync_static<T: Send + Sync + 'static>() {}
    assert_send_sync_static::<ClaudeError>();
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_short_and_non_empty() {
        let cases = [
            ClaudeError::NotConfigured("missing".into()),
            ClaudeError::TooLong {
                len: 4001,
                max: 4000,
            },
            ClaudeError::EmptyInput,
            ClaudeError::HelperFailed("exit 1".into()),
            ClaudeError::Unauthorized(401),
            ClaudeError::Overloaded(529),
            ClaudeError::HttpStatus(400),
            ClaudeError::Network("offline".into()),
            ClaudeError::Timeout,
            ClaudeError::InvalidResponse("bad json".into()),
            ClaudeError::Truncated,
            ClaudeError::Empty,
        ];
        for err in cases {
            let label = err.label();
            assert!(!label.is_empty(), "empty label for {err:?}");
            assert!(
                !label.ends_with('.'),
                "label should not end with period: {label:?}"
            );
            assert!(
                !err.to_string().is_empty(),
                "empty Display string for {err:?}"
            );
        }
    }
}
