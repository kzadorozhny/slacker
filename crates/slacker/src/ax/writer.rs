//! Whole-`AXValue` writer for Slack plain drafts.

use std::thread;
use std::time::{Duration, Instant};

use objc2_application_services::{AXError as RawAxError, AXUIElement};
use objc2_core_foundation::CFString;

use crate::ax::draft::{
    compute_restored_caret, paragraphs_equal_utf16, paragraphs_to_ax_value, read_plain_paragraphs,
    split_paragraphs,
};
use crate::ax::element::{select_range, selected_range, set_attr};
use crate::ax::error::AxError;

/// Timing configuration for [`write_plain_draft`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WriteConfig {
    pub(crate) settle_timeout: Duration,
    pub(crate) poll_interval: Duration,
}

impl Default for WriteConfig {
    fn default() -> Self {
        Self {
            settle_timeout: Duration::from_secs(1),
            poll_interval: Duration::from_millis(5),
        }
    }
}

/// Outcome of a plain-draft write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WriteOutcome {
    /// Corrected text matched the existing draft; nothing was written.
    Unchanged,
    /// New text was written, the tree settled, and the caret restore was attempted.
    Written {
        settle_elapsed: Duration,
        widest_selection: usize,
        caret_target: Option<usize>,
        caret_status: Option<RawAxError>,
    },
}

/// Replaces a Slack plain draft via whole-`AXValue` joined with `U+2028`, polls
/// until the AX tree shows the new paragraphs, and restores the caret in editor offsets.
///
/// # Errors
///
/// Returns [`AxError::RichDraft`] if the draft is no longer plain, [`AxError::StaleText`]
/// if the paragraphs changed since reading, [`AxError::ParagraphCountMismatch`] if
/// `corrected` does not have the same number of paragraphs, [`AxError::Api`] if setting
/// `AXValue` fails, or [`AxError::WriteDidNotSettle`] if the tree never reflects the write.
pub(crate) fn write_plain_draft(
    composer: &AXUIElement,
    expected_paragraphs: &[String],
    corrected: &str,
    config: WriteConfig,
) -> Result<WriteOutcome, AxError> {
    let live = read_plain_paragraphs(composer)?;
    if !paragraphs_equal_utf16(&live, expected_paragraphs) {
        return Err(AxError::StaleText);
    }

    let wanted = split_paragraphs(corrected);
    if wanted.len() != expected_paragraphs.len() {
        return Err(AxError::ParagraphCountMismatch {
            expected: expected_paragraphs.len(),
            actual: wanted.len(),
        });
    }
    if paragraphs_equal_utf16(&wanted, expected_paragraphs) {
        return Ok(WriteOutcome::Unchanged);
    }

    let orig_caret = selected_range(composer);
    let caret_target = orig_caret
        .and_then(|(location, _)| compute_restored_caret(expected_paragraphs, &wanted, location));

    let payload = paragraphs_to_ax_value(&wanted);
    let status = set_attr(composer, "AXValue", &CFString::from_str(&payload));
    if status != RawAxError::Success {
        return Err(AxError::Api(status));
    }

    let started = Instant::now();
    let mut widest_selection = 0;
    let settle_elapsed = loop {
        if let Some((_, length)) = selected_range(composer) {
            widest_selection = widest_selection.max(length);
        }
        if read_plain_paragraphs(composer)
            .is_ok_and(|shown| paragraphs_equal_utf16(&shown, &wanted))
        {
            break started.elapsed();
        }
        if started.elapsed() >= config.settle_timeout {
            return Err(AxError::WriteDidNotSettle {
                timeout: config.settle_timeout,
            });
        }
        thread::sleep(config.poll_interval);
    };

    let caret_status = caret_target.map(|location| select_range(composer, location, 0));
    Ok(WriteOutcome::Written {
        settle_elapsed,
        widest_selection,
        caret_target,
        caret_status,
    })
}
