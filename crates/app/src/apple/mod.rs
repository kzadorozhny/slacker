//! Thin wrapper around Apple's on-device `FoundationModels` framework (macOS 26+).
//!
//! Runs `foundation-models` async futures directly on Slacker's shared Tokio
//! runtime with `permissiveContentTransformations` guardrails, paragraph-aware
//! chunking for the smaller on-device context window, and typed errors.

use std::fmt;
use std::future::Future;
use std::time::Duration;

use foundation_models::async_api::AsyncSession;
use foundation_models::{
    Availability, FMError, Guardrails, LanguageModelSession, SystemLanguageModel, Unavailability,
    UseCase,
};

/// Maximum Unicode scalar values per paragraph or grouped chunk.
///
/// Leaves headroom for system instructions, generated output, and formatting
/// inside Apple's on-device context window.
pub(crate) const MAX_PARAGRAPH_CHARS: usize = 2_500;

/// Errors returned by Apple Intelligence on-device inference.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub(crate) enum AppleIntelligenceError {
    /// The on-device model is unavailable on this Mac or in the current system state.
    Unavailable(String),
    /// A paragraph exceeded [`MAX_PARAGRAPH_CHARS`], or the model reported context overflow.
    TooLong { len: usize, max: usize },
    /// The input text or the model's response was empty or whitespace-only.
    Empty,
    /// Apple's safety guardrails or the model refused the request.
    GuardrailRefused(String),
    /// Inference did not finish within the caller-provided timeout budget.
    Timeout,
    /// Any other failure reported by the `FoundationModels` bridge.
    Failed(String),
}

impl AppleIntelligenceError {
    /// Short human-readable label suitable for the menu bar status line.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "used by unit tests; menu reads FixError::label")
    )]
    pub(crate) const fn label(&self) -> &'static str {
        match self {
            Self::Unavailable(_) => "Apple Intelligence unavailable",
            Self::TooLong { .. } => "Text too long",
            Self::Empty => "Empty response",
            Self::GuardrailRefused(_) => "Blocked by guardrails",
            Self::Timeout => "Request timed out",
            Self::Failed(_) => "Apple Intelligence failed",
        }
    }
}

impl fmt::Display for AppleIntelligenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(reason) => write!(f, "apple intelligence unavailable: {reason}"),
            Self::TooLong { len, max } => {
                write!(f, "paragraph too long: {len} chars (max {max})")
            }
            Self::Empty => f.write_str("empty input or response"),
            Self::GuardrailRefused(reason) => write!(f, "guardrail refused: {reason}"),
            Self::Timeout => f.write_str("request timed out"),
            Self::Failed(reason) => write!(f, "apple intelligence failed: {reason}"),
        }
    }
}

impl std::error::Error for AppleIntelligenceError {}

/// Returns `true` when Apple Intelligence is available for content transforms.
pub(crate) fn is_available() -> bool {
    availability_detail().is_ok()
}

/// Returns `Ok(())` when on-device Apple Intelligence is available, or a
/// user-facing explanation of why it is currently unavailable.
pub(crate) fn availability_detail() -> Result<(), String> {
    let model = SystemLanguageModel::with_use_case(
        UseCase::General,
        Guardrails::PermissiveContentTransformations,
    )
    .map_err(|err| format_availability_error(&err))?;
    map_availability(model.availability()).map_err(|err| match err {
        AppleIntelligenceError::Unavailable(reason) => reason,
        other => other.to_string(),
    })
}

fn format_availability_error(err: &FMError) -> String {
    let msg = err.message().trim();
    if msg.is_empty() {
        String::from("on-device model is unavailable")
    } else {
        msg.to_owned()
    }
}

/// Best-effort prewarm of the on-device model to reduce first-check latency.
///
/// Returns immediately while Apple Intelligence loads model weights in the
/// background. Does nothing if the model is unavailable or session setup fails.
pub(crate) fn prewarm() {
    let Ok(session) = create_session(None) else {
        return;
    };
    session.prewarm();
}

/// Fixes `text` using Apple Intelligence with the given `instructions` and `timeout`.
///
/// Splits multi-paragraph drafts at line boundaries so blank lines and exact
/// line endings (`\r\n`, `\n`, `\u{2028}`) are preserved verbatim and each call
/// stays within [`MAX_PARAGRAPH_CHARS`]. Uses a fresh [`LanguageModelSession`]
/// per chunk so prior chunks do not accumulate in the context window.
///
/// # Errors
///
/// Returns [`AppleIntelligenceError`] if the input is empty or contains a
/// paragraph exceeding [`MAX_PARAGRAPH_CHARS`], the model is unavailable,
/// guardrails refuse the request, the model returns an empty response, the
/// overall `timeout` elapses, or the bridge fails.
pub(crate) async fn fix(
    text: &str,
    instructions: &str,
    timeout: Duration,
) -> Result<String, AppleIntelligenceError> {
    let segments = validate_and_chunk(text, MAX_PARAGRAPH_CHARS)?;
    let instructions_opt = (!instructions.is_empty()).then_some(instructions);

    fix_segments(segments, timeout, |chunk| {
        let input_chars = chunk.chars().count();
        async move {
            // Build the model and session inside a synchronous block so
            // `ConfiguredSystemLanguageModel` (`!Send`) drops before `.await`.
            let future = {
                let session = create_session(instructions_opt)?;
                AsyncSession::new(&session)
                    .respond(chunk)
                    .map_err(|err| map_fm_error(&err, input_chars))?
            };
            let response = future
                .await
                .map_err(|err| map_fm_error(&err, input_chars))?;
            normalize_response(&response.content)
        }
    })
    .await
}

fn create_session(
    instructions: Option<&str>,
) -> Result<LanguageModelSession, AppleIntelligenceError> {
    let model = SystemLanguageModel::with_use_case(
        UseCase::General,
        Guardrails::PermissiveContentTransformations,
    )
    .map_err(|err| map_fm_error(&err, 0))?;
    map_availability(model.availability())?;

    let mut builder = LanguageModelSession::builder().model(&model);
    if let Some(text) = instructions {
        builder = builder
            .instructions(text)
            .map_err(|err| map_fm_error(&err, 0))?;
    }
    builder.build().map_err(|err| map_fm_error(&err, 0))
}

fn map_availability(availability: Availability) -> Result<(), AppleIntelligenceError> {
    match availability {
        Availability::Available => Ok(()),
        Availability::Unavailable(Unavailability::DeviceNotEligible) => {
            Err(AppleIntelligenceError::Unavailable(
                "device is not eligible for Apple Intelligence".to_owned(),
            ))
        }
        Availability::Unavailable(Unavailability::AppleIntelligenceNotEnabled) => {
            Err(AppleIntelligenceError::Unavailable(
                "Apple Intelligence is not enabled in System Settings".to_owned(),
            ))
        }
        Availability::Unavailable(Unavailability::ModelNotReady) => Err(
            AppleIntelligenceError::Unavailable("on-device model assets are not ready".to_owned()),
        ),
        Availability::Unavailable(Unavailability::OsTooOld) => Err(
            AppleIntelligenceError::Unavailable("requires macOS 26.0 or newer".to_owned()),
        ),
        Availability::Unavailable(_) | _ => Err(AppleIntelligenceError::Unavailable(
            "on-device model is unavailable".to_owned(),
        )),
    }
}

fn map_fm_error(err: &FMError, input_chars: usize) -> AppleIntelligenceError {
    match err {
        FMError::ModelUnavailable { .. } | FMError::AssetsUnavailable(_) => {
            AppleIntelligenceError::Unavailable(err.message().to_owned())
        }
        FMError::ContextWindowExceeded(_) => AppleIntelligenceError::TooLong {
            len: input_chars,
            max: MAX_PARAGRAPH_CHARS,
        },
        FMError::GuardrailViolation(_) | FMError::Refusal(_) => {
            AppleIntelligenceError::GuardrailRefused(err.message().to_owned())
        }
        FMError::Cancelled => AppleIntelligenceError::Timeout,
        _ => AppleIntelligenceError::Failed(err.message().to_owned()),
    }
}

fn normalize_response(raw: &str) -> Result<String, AppleIntelligenceError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppleIntelligenceError::Empty);
    }
    Ok(trimmed.to_owned())
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Segment {
    /// Blank lines and line endings copied verbatim without calling the model.
    Verbatim(String),
    /// One or more contiguous non-blank paragraphs fitting within `max_chars`.
    Text(String),
}

/// Splits `text` into `(line_content, line_ending)` pairs preserving exact endings.
fn split_lines_preserving_endings(text: &str) -> Vec<(&str, &str)> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut iter = text.char_indices().peekable();

    while let Some((idx, ch)) = iter.next() {
        let ending_len = match ch {
            '\r' => {
                if iter.peek().is_some_and(|(_, next)| *next == '\n') {
                    let _ = iter.next();
                    2
                } else {
                    1
                }
            }
            '\n' => 1,
            '\u{2028}' => '\u{2028}'.len_utf8(),
            _ => continue,
        };
        let end = idx + ending_len;
        lines.push((&text[start..idx], &text[idx..end]));
        start = end;
    }

    if start < text.len() {
        lines.push((&text[start..], ""));
    }
    lines
}

fn validate_and_chunk(
    text: &str,
    max_chars: usize,
) -> Result<Vec<Segment>, AppleIntelligenceError> {
    if text.trim().is_empty() {
        return Err(AppleIntelligenceError::Empty);
    }

    let mut segments = Vec::new();
    let mut current = String::new();
    let mut current_chars = 0usize;
    let mut pending_ending = "";
    let mut has_text = false;

    for (line, ending) in split_lines_preserving_endings(text) {
        if line.trim().is_empty() {
            flush_pending(
                &mut segments,
                &mut current,
                &mut current_chars,
                &mut pending_ending,
            );
            push_verbatim(&mut segments, line);
            push_verbatim(&mut segments, ending);
            continue;
        }

        let line_chars = line.chars().count();
        if line_chars > max_chars {
            return Err(AppleIntelligenceError::TooLong {
                len: line_chars,
                max: max_chars,
            });
        }

        has_text = true;
        if current.is_empty() {
            current.push_str(line);
            current_chars = line_chars;
            pending_ending = ending;
            continue;
        }

        let join_chars = pending_ending.chars().count();
        let next_chars = current_chars
            .saturating_add(join_chars)
            .saturating_add(line_chars);
        if next_chars <= max_chars {
            current.push_str(pending_ending);
            current.push_str(line);
            current_chars = next_chars;
            pending_ending = ending;
        } else {
            flush_pending(
                &mut segments,
                &mut current,
                &mut current_chars,
                &mut pending_ending,
            );
            current.push_str(line);
            current_chars = line_chars;
            pending_ending = ending;
        }
    }

    flush_pending(
        &mut segments,
        &mut current,
        &mut current_chars,
        &mut pending_ending,
    );

    if !has_text {
        return Err(AppleIntelligenceError::Empty);
    }
    Ok(segments)
}

fn flush_pending(
    segments: &mut Vec<Segment>,
    current: &mut String,
    current_chars: &mut usize,
    pending_ending: &mut &str,
) {
    if !current.is_empty() {
        segments.push(Segment::Text(std::mem::take(current)));
        *current_chars = 0;
    }
    if !pending_ending.is_empty() {
        push_verbatim(segments, pending_ending);
        *pending_ending = "";
    }
}

fn push_verbatim(segments: &mut Vec<Segment>, value: &str) {
    if value.is_empty() {
        return;
    }
    if let Some(Segment::Verbatim(existing)) = segments.last_mut() {
        existing.push_str(value);
    } else {
        segments.push(Segment::Verbatim(value.to_owned()));
    }
}

async fn fix_segments<F, Fut>(
    segments: Vec<Segment>,
    timeout: Duration,
    mut call: F,
) -> Result<String, AppleIntelligenceError>
where
    F: FnMut(String) -> Fut,
    Fut: Future<Output = Result<String, AppleIntelligenceError>>,
{
    tokio::time::timeout(timeout, async {
        let mut output = String::new();
        for segment in segments {
            match segment {
                Segment::Verbatim(literal) => output.push_str(&literal),
                Segment::Text(chunk) => {
                    let fixed = call(chunk).await?;
                    output.push_str(&fixed);
                }
            }
        }
        if output.trim().is_empty() {
            return Err(AppleIntelligenceError::Empty);
        }
        Ok(output)
    })
    .await
    .map_err(|_| AppleIntelligenceError::Timeout)?
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<AppleIntelligenceError>();
};

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    #[test]
    fn fix_future_is_send() {
        fn assert_send<F: Future + Send>(_: F) {}
        assert_send(fix("hello", "fix grammar", Duration::from_secs(1)));
    }

    #[test]
    fn empty_and_whitespace_inputs_return_empty() {
        for input in ["", " ", "\n\n", "\t\r\n", "\u{2028}"] {
            assert_eq!(
                validate_and_chunk(input, MAX_PARAGRAPH_CHARS),
                Err(AppleIntelligenceError::Empty),
                "expected Empty for input {input:?}"
            );
        }
    }

    #[test]
    fn oversized_paragraph_returns_too_long() {
        let input = "a".repeat(MAX_PARAGRAPH_CHARS + 1);
        assert_eq!(
            validate_and_chunk(&input, MAX_PARAGRAPH_CHARS),
            Err(AppleIntelligenceError::TooLong {
                len: MAX_PARAGRAPH_CHARS + 1,
                max: MAX_PARAGRAPH_CHARS,
            }),
            "expected TooLong for oversized paragraph"
        );
    }

    #[test]
    fn paragraph_at_exact_limit_is_accepted() {
        let input = "é".repeat(MAX_PARAGRAPH_CHARS);
        let segments = validate_and_chunk(&input, MAX_PARAGRAPH_CHARS)
            .expect("multibyte paragraph at exact char limit should be accepted");
        assert_eq!(
            segments,
            vec![Segment::Text(input)],
            "exact-limit multibyte paragraph should stay intact"
        );
    }

    #[test]
    fn preserves_blank_lines_and_exact_endings() {
        let input = "first\r\n\r\nsecond\u{2028}third\n";
        let segments = validate_and_chunk(input, MAX_PARAGRAPH_CHARS)
            .expect("multi-paragraph draft should chunk cleanly");
        assert_eq!(
            segments,
            vec![
                Segment::Text("first".to_owned()),
                Segment::Verbatim("\r\n\r\n".to_owned()),
                Segment::Text("second\u{2028}third".to_owned()),
                Segment::Verbatim("\n".to_owned()),
            ],
            "blank lines and exact separators should be preserved verbatim"
        );
    }

    #[test]
    fn splits_contiguous_lines_when_combined_exceeds_limit() {
        let segments =
            validate_and_chunk("aaaa\nbbbb\ncccc", 9).expect("lines within limit should split");
        assert_eq!(
            segments,
            vec![
                Segment::Text("aaaa\nbbbb".to_owned()),
                Segment::Verbatim("\n".to_owned()),
                Segment::Text("cccc".to_owned()),
            ],
            "contiguous lines should pack up to max_chars and split on line boundaries"
        );
    }

    #[test]
    fn maps_availability_variants_to_unavailable() {
        assert_eq!(
            map_availability(Availability::Available),
            Ok(()),
            "available model should succeed"
        );
        for reason in [
            Unavailability::DeviceNotEligible,
            Unavailability::AppleIntelligenceNotEnabled,
            Unavailability::ModelNotReady,
            Unavailability::OsTooOld,
            Unavailability::Unknown,
        ] {
            let err = map_availability(Availability::Unavailable(reason))
                .expect_err("unavailable state should map to error");
            assert!(
                matches!(err, AppleIntelligenceError::Unavailable(_)),
                "unexpected mapping for {reason:?}: {err:?}"
            );
            assert_eq!(
                err.label(),
                "Apple Intelligence unavailable",
                "unexpected label for {reason:?}"
            );
        }
        assert_eq!(
            map_availability(Availability::Unavailable(Unavailability::DeviceNotEligible))
                .expect_err("not eligible")
                .to_string(),
            "apple intelligence unavailable: device is not eligible for Apple Intelligence"
        );
        assert_eq!(
            map_availability(Availability::Unavailable(
                Unavailability::AppleIntelligenceNotEnabled
            ))
            .expect_err("not enabled")
            .to_string(),
            "apple intelligence unavailable: Apple Intelligence is not enabled in System Settings"
        );
        assert_eq!(
            format_availability_error(&FMError::AssetsUnavailable("  ".into())),
            "on-device model is unavailable"
        );
        assert_eq!(
            format_availability_error(&FMError::AssetsUnavailable("  downloading ".into())),
            "downloading"
        );
    }

    #[test]
    fn maps_fm_errors_to_typed_errors() {
        let cases = [
            (
                FMError::ModelUnavailable {
                    reason: Unavailability::ModelNotReady,
                    message: "downloading".into(),
                },
                AppleIntelligenceError::Unavailable("downloading".to_owned()),
            ),
            (
                FMError::AssetsUnavailable("missing".into()),
                AppleIntelligenceError::Unavailable("missing".to_owned()),
            ),
            (
                FMError::ContextWindowExceeded("too big".into()),
                AppleIntelligenceError::TooLong {
                    len: 123,
                    max: MAX_PARAGRAPH_CHARS,
                },
            ),
            (
                FMError::GuardrailViolation("unsafe".into()),
                AppleIntelligenceError::GuardrailRefused("unsafe".to_owned()),
            ),
            (
                FMError::Refusal("declined".into()),
                AppleIntelligenceError::GuardrailRefused("declined".to_owned()),
            ),
            (FMError::Cancelled, AppleIntelligenceError::Timeout),
            (
                FMError::RateLimited("slow down".into()),
                AppleIntelligenceError::Failed("slow down".to_owned()),
            ),
        ];

        for (fm_err, expected) in cases {
            assert_eq!(
                map_fm_error(&fm_err, 123),
                expected,
                "unexpected mapping for {fm_err:?}"
            );
        }
    }

    #[test]
    fn normalize_response_trims_and_rejects_empty() {
        assert_eq!(
            normalize_response("  \n\t "),
            Err(AppleIntelligenceError::Empty),
            "whitespace-only model output should map to Empty"
        );
        assert_eq!(
            normalize_response("  Fixed text.\n"),
            Ok("Fixed text.".to_owned()),
            "surrounding whitespace should be trimmed"
        );
    }

    #[test]
    fn error_display_and_labels_are_concise() {
        let cases = [
            (
                AppleIntelligenceError::Unavailable("off".to_owned()),
                "apple intelligence unavailable: off",
                "Apple Intelligence unavailable",
            ),
            (
                AppleIntelligenceError::TooLong {
                    len: 2_600,
                    max: 2_500,
                },
                "paragraph too long: 2600 chars (max 2500)",
                "Text too long",
            ),
            (
                AppleIntelligenceError::Empty,
                "empty input or response",
                "Empty response",
            ),
            (
                AppleIntelligenceError::GuardrailRefused("policy".to_owned()),
                "guardrail refused: policy",
                "Blocked by guardrails",
            ),
            (
                AppleIntelligenceError::Timeout,
                "request timed out",
                "Request timed out",
            ),
            (
                AppleIntelligenceError::Failed("boom".to_owned()),
                "apple intelligence failed: boom",
                "Apple Intelligence failed",
            ),
        ];

        for (err, display, label) in cases {
            assert_eq!(err.to_string(), display, "display mismatch for {err:?}");
            assert_eq!(err.label(), label, "label mismatch for {err:?}");
        }
    }

    #[tokio::test]
    async fn fix_segments_preserves_verbatim_and_calls_only_text_chunks() {
        let segments = validate_and_chunk("teh cat\n\nsat on teh mat\n", MAX_PARAGRAPH_CHARS)
            .expect("input should chunk");
        let mut seen = Vec::new();
        let output = fix_segments(segments, Duration::from_secs(1), |chunk| {
            seen.push(chunk.clone());
            async move { normalize_response(&chunk.replace("teh", "the")) }
        })
        .await
        .expect("segment fixing should succeed");

        assert_eq!(
            seen,
            vec!["teh cat".to_owned(), "sat on teh mat".to_owned()],
            "blank lines should not be sent to the model"
        );
        assert_eq!(
            output, "the cat\n\nsat on the mat\n",
            "output should preserve blank lines and trailing newline"
        );
    }

    #[tokio::test]
    async fn fix_segments_times_out_and_drops_in_flight_future() {
        struct DropFlag(Arc<AtomicBool>);
        impl Drop for DropFlag {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }

        let dropped = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&dropped);
        let segments = vec![Segment::Text("slow draft".to_owned())];

        let err = fix_segments(segments, Duration::from_millis(20), move |_| {
            let guard = DropFlag(Arc::clone(&flag));
            async move {
                tokio::time::sleep(Duration::from_secs(5)).await;
                drop(guard);
                Ok("never".to_owned())
            }
        })
        .await
        .expect_err("slow future should time out");

        assert_eq!(err, AppleIntelligenceError::Timeout, "expected Timeout");
        assert!(
            dropped.load(Ordering::SeqCst),
            "in-flight future should be dropped on timeout to cancel Swift task"
        );
    }

    #[tokio::test]
    async fn fix_segments_short_circuits_on_error() {
        let segments = vec![
            Segment::Text("first".to_owned()),
            Segment::Verbatim("\n\n".to_owned()),
            Segment::Text("second".to_owned()),
        ];
        let mut calls = 0usize;
        let err = fix_segments(segments, Duration::from_secs(1), |_| {
            calls += 1;
            async { Err(AppleIntelligenceError::GuardrailRefused("nope".to_owned())) }
        })
        .await
        .expect_err("error should propagate");

        assert_eq!(
            err,
            AppleIntelligenceError::GuardrailRefused("nope".to_owned()),
            "expected GuardrailRefused"
        );
        assert_eq!(calls, 1, "subsequent chunks should not run after an error");
    }

    #[tokio::test]
    #[ignore = "requires an Apple Intelligence-enabled macOS 26+ device"]
    async fn smoke_fix_sample_text_on_device() {
        assert!(
            is_available(),
            "Apple Intelligence must be available to run this smoke test"
        );
        prewarm();
        let fixed = fix(
            "Teh quick brown fox jumpd over the laxy dog.",
            "Fix typos and grammar only. Return only the corrected text without quotes or commentary.",
            Duration::from_secs(30),
        )
        .await
        .expect("on-device fix should succeed");
        assert!(
            !fixed.is_empty(),
            "on-device fix should return non-empty text"
        );
        assert!(
            fixed.contains("The") || fixed.contains("jumped") || fixed.contains("lazy"),
            "expected corrected words in response: {fixed:?}"
        );
    }
}
