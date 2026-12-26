//! Secret credential wrapper with redaction and zeroization on drop.

use std::fmt;

use zeroize::Zeroize;

/// Reason a raw credential string was rejected by [`Token::from_raw`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TokenError {
    /// Credential was empty after trimming a single trailing newline.
    Empty,
    /// Credential spanned more than one line.
    MultiLine,
    /// Credential contained whitespace or non-printable ASCII bytes.
    InvalidChars,
}

impl fmt::Display for TokenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("token is empty"),
            Self::MultiLine => f.write_str("token contains multiple lines"),
            Self::InvalidChars => f.write_str("token must be printable ASCII without whitespace"),
        }
    }
}

impl std::error::Error for TokenError {}

/// Validated Claude API credential.
///
/// Intentionally omits `Display` and `Clone`, prints `<redacted>` in `Debug`,
/// and zeroizes its backing storage when dropped.
pub(crate) struct Token(String);

impl Token {
    /// Validates a raw credential string, stripping at most one trailing `\n`
    /// (and optional preceding `\r`).
    ///
    /// Rejected buffers are zeroized before returning an error so invalid
    /// helper output does not linger in memory.
    pub(crate) fn from_raw(mut raw: String) -> Result<Self, TokenError> {
        if raw.ends_with('\n') {
            raw.pop();
            if raw.ends_with('\r') {
                raw.pop();
            }
        }
        if let Err(err) = validate_token(&raw) {
            raw.zeroize();
            return Err(err);
        }
        Ok(Self(raw))
    }

    /// Borrows the secret credential value for building HTTP auth headers.
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(<redacted>)")
    }
}

impl Drop for Token {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

fn validate_token(value: &str) -> Result<(), TokenError> {
    if value.is_empty() {
        return Err(TokenError::Empty);
    }
    if value.contains(['\n', '\r']) {
        return Err(TokenError::MultiLine);
    }
    if !value.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(TokenError::InvalidChars);
    }
    Ok(())
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Token>();
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_single_printable_ascii_line_and_strips_one_newline() {
        let tok = Token::from_raw("sk-ant-test_123\n".into()).expect("valid token");
        assert_eq!(tok.expose(), "sk-ant-test_123", "token value mismatch");

        let crlf = Token::from_raw("abc-123\r\n".into()).expect("valid CRLF token");
        assert_eq!(crlf.expose(), "abc-123", "CRLF should be stripped");
    }

    #[test]
    fn debug_redacts_secret_value() {
        let secret = "super-secret-value-xyz";
        let tok = Token::from_raw(secret.into()).expect("valid token");
        let debug = format!("{tok:?}");
        assert_eq!(debug, "Token(<redacted>)", "Debug must redact token");
        assert!(!debug.contains(secret), "Debug leaked token bytes");
    }

    #[test]
    fn rejects_empty_multiline_and_non_printable_tokens() {
        assert_eq!(
            Token::from_raw(String::new()).unwrap_err(),
            TokenError::Empty,
            "empty string should fail"
        );
        assert_eq!(
            Token::from_raw("\n".into()).unwrap_err(),
            TokenError::Empty,
            "newline-only string should fail"
        );
        assert_eq!(
            Token::from_raw("first\nsecond\n".into()).unwrap_err(),
            TokenError::MultiLine,
            "two lines should fail"
        );
        assert_eq!(
            Token::from_raw("tok\n\n".into()).unwrap_err(),
            TokenError::MultiLine,
            "extra trailing newline should fail"
        );
        assert_eq!(
            Token::from_raw("has space".into()).unwrap_err(),
            TokenError::InvalidChars,
            "spaces should fail"
        );
        assert_eq!(
            Token::from_raw("tok\u{0007}".into()).unwrap_err(),
            TokenError::InvalidChars,
            "control chars should fail"
        );
        assert_eq!(
            Token::from_raw("tokén".into()).unwrap_err(),
            TokenError::InvalidChars,
            "non-ASCII should fail"
        );
    }

    #[test]
    fn token_implements_drop_and_does_not_clone() {
        assert!(
            std::mem::needs_drop::<Token>(),
            "Token must run Drop to zeroize backing storage"
        );
        let tok = Token::from_raw("secret-token-bytes".into()).expect("valid token");
        assert_eq!(tok.expose(), "secret-token-bytes");
        drop(tok);
    }
}
