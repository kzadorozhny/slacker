//! Prompt construction, Anthropic response parsing, and edit-distance guardrails.

use serde_json::{Value, json};

use super::error::GatewayError;
#[cfg(test)]
use crate::backend::is_large_rewrite;
pub(crate) use crate::backend::{Correction, GATEWAY_SYSTEM_PROMPT as SYSTEM_PROMPT};

/// Maximum input length accepted by the gateway (in Unicode scalar values).
pub(crate) const MAX_INPUT_CHARS: usize = 4_000;

const OUTPUT_TOKEN_BASE: usize = 256;
const MAX_OUTPUT_TOKENS_CAP: usize = 4_096;

/// Computes `max_tokens = min(len / 2 + 256, 4096)`.
///
/// Uses UTF-8 byte length so multi-byte text receives at least as much headroom
/// as ASCII while staying capped at 4,096 tokens.
pub(crate) fn max_tokens_for(input: &str) -> usize {
    (input.len() / 2 + OUTPUT_TOKEN_BASE).min(MAX_OUTPUT_TOKENS_CAP)
}

/// Validates that `input` is non-empty and within [`MAX_INPUT_CHARS`].
pub(crate) fn validate_input(input: &str) -> Result<(), GatewayError> {
    if input.trim().is_empty() {
        return Err(GatewayError::EmptyInput);
    }
    let char_len = input.chars().count();
    if char_len > MAX_INPUT_CHARS {
        return Err(GatewayError::TooLong {
            len: char_len,
            max: MAX_INPUT_CHARS,
        });
    }
    Ok(())
}

/// Validates `input` and serializes a non-streaming Anthropic `/v1/messages` request body.
pub(crate) fn build_request_body(model: &str, input: &str) -> Result<Vec<u8>, GatewayError> {
    validate_input(input)?;

    let payload = json!({
        "model": model,
        "max_tokens": max_tokens_for(input),
        "stream": false,
        "system": SYSTEM_PROMPT,
        "messages": [
            {
                "role": "user",
                "content": format!("<text>\n{input}\n</text>")
            }
        ]
    });

    serde_json::to_vec(&payload)
        .map_err(|err| GatewayError::InvalidResponse(format!("failed to encode request: {err}")))
}

/// Parses an Anthropic `/v1/messages` JSON response and applies output guardrails.
pub(crate) fn parse_response_body(input: &str, body: &[u8]) -> Result<Correction, GatewayError> {
    let value: Value = serde_json::from_slice(body)
        .map_err(|err| GatewayError::InvalidResponse(format!("malformed JSON: {err}")))?;

    if value.get("stop_reason").and_then(Value::as_str) == Some("max_tokens") {
        return Err(GatewayError::Truncated);
    }

    let content = value
        .get("content")
        .and_then(Value::as_array)
        .ok_or_else(|| GatewayError::InvalidResponse("missing content array".into()))?;

    let mut text = String::new();
    for block in content {
        if block.get("type").and_then(Value::as_str) == Some("text")
            && let Some(chunk) = block.get("text").and_then(Value::as_str)
        {
            text.push_str(chunk);
        }
    }

    if text.trim().is_empty() {
        return Err(GatewayError::Empty);
    }

    Ok(Correction::from_non_empty(input, text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn max_tokens_formula_and_cap() {
        assert_eq!(max_tokens_for(""), 256);
        assert_eq!(max_tokens_for(&"a".repeat(100)), 306);
        assert_eq!(max_tokens_for(&"a".repeat(4_000)), 2_256);
        assert_eq!(max_tokens_for(&"é".repeat(4_000)), 4_096);
    }

    #[test]
    fn builds_wrapped_request_and_enforces_input_limits() {
        let body = build_request_body("claude-haiku-5-5", "teh quick fox")
            .expect("valid input should encode");
        let parsed: Value = serde_json::from_slice(&body).expect("valid JSON");
        assert_eq!(parsed["model"], "claude-haiku-5-5");
        assert_eq!(parsed["stream"], false);
        assert_eq!(parsed["system"], SYSTEM_PROMPT);
        assert_eq!(
            parsed["messages"][0]["content"],
            "<text>\nteh quick fox\n</text>"
        );

        assert_eq!(
            build_request_body("m", "   \n\t "),
            Err(GatewayError::EmptyInput)
        );
        let too_long = "x".repeat(MAX_INPUT_CHARS + 1);
        assert_eq!(
            build_request_body("m", &too_long),
            Err(GatewayError::TooLong {
                len: MAX_INPUT_CHARS + 1,
                max: MAX_INPUT_CHARS
            })
        );
        let exact = "x".repeat(MAX_INPUT_CHARS);
        assert!(build_request_body("m", &exact).is_ok());
    }

    #[test]
    fn parses_response_guardrails() {
        let ok = json!({
            "stop_reason": "end_turn",
            "content": [
                { "type": "text", "text": "the quick " },
                { "type": "text", "text": "brown fox" }
            ]
        });
        let corr = parse_response_body("teh quick brown fox", &serde_json::to_vec(&ok).unwrap())
            .expect("valid response");
        assert_eq!(corr.text, "the quick brown fox");
        assert!(!corr.large_rewrite);

        let truncated = json!({
            "stop_reason": "max_tokens",
            "content": [{ "type": "text", "text": "partial" }]
        });
        assert_eq!(
            parse_response_body("hello", &serde_json::to_vec(&truncated).unwrap()),
            Err(GatewayError::Truncated)
        );

        let empty = json!({
            "stop_reason": "end_turn",
            "content": [{ "type": "text", "text": "   " }]
        });
        assert_eq!(
            parse_response_body("hello", &serde_json::to_vec(&empty).unwrap()),
            Err(GatewayError::Empty)
        );

        let missing_content = json!({ "stop_reason": "end_turn" });
        assert!(matches!(
            parse_response_body("hello", &serde_json::to_vec(&missing_content).unwrap()),
            Err(GatewayError::InvalidResponse(_))
        ));
    }

    #[test]
    fn word_edit_distance_threshold_is_strictly_over_thirty_percent() {
        let orig = "one two three four five six seven eight nine ten";
        let three_edits = "ONE TWO THREE four five six seven eight nine ten";
        let four_edits = "ONE TWO THREE FOUR five six seven eight nine ten";

        assert!(
            !is_large_rewrite(orig, three_edits),
            "exactly 30% should not flag large_rewrite"
        );
        assert!(
            is_large_rewrite(orig, four_edits),
            "40% should flag large_rewrite"
        );
        assert!(
            !is_large_rewrite("teh cat sat on the mat", "the cat sat on the mat"),
            "single typo in 6 words (16.7%) should not flag large_rewrite"
        );
        assert!(
            is_large_rewrite("hello world", "completely different sentence here"),
            "rewrite should flag large_rewrite"
        );
    }
}
