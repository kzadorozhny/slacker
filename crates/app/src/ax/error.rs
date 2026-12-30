//! Typed errors and refusal reasons for Accessibility operations.

use std::fmt;
use std::time::Duration;

use objc2_application_services::AXError as RawAxError;

use crate::ax::element::error_name;

/// Reasons the safety filter refuses to read or write a focused UI element.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RefusalReason {
    /// The element is not an `AXTextArea` or `AXTextField`.
    NotTextInput,
    /// Password or secure input field (`AXSecureTextField`).
    SecureField,
    /// Search input field (`AXSearchField`).
    SearchField,
    /// `AXTextField` inside an `AXToolbar` before any `AXWebArea` or `AXWindow`.
    ToolbarField,
    /// Small or non-prose control (number, date/time, selector, dropdown, combobox, etc.).
    NonProseField,
    /// Read-only field (`AXEditable == false` or `AXValue` not settable).
    ReadOnly,
    /// Disabled control (`AXEnabled == false`).
    Disabled,
}

impl fmt::Display for RefusalReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::NotTextInput => "focused element is not a text input",
            Self::SecureField => "refusing secure text field",
            Self::SearchField => "refusing search field",
            Self::ToolbarField => "refusing toolbar text field",
            Self::NonProseField => "refusing small or non-prose control",
            Self::ReadOnly => "refusing read-only field",
            Self::Disabled => "refusing disabled field",
        };
        f.write_str(message)
    }
}

/// Reasons a Slack composer AX tree is not classified as a plain-text draft.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RichContentReason {
    /// A direct child of the composer is not an `AXGroup`.
    UnexpectedChildRole { index: usize, role: String },
    /// Paragraph has a non-zero `AXBlockQuoteLevel`.
    BlockQuote { index: usize, level: i64 },
    /// Paragraph carries a block class in `AXDOMClassList` (e.g. `ql-code-block`).
    BlockClass { index: usize },
    /// Paragraph has multiple children or a non-`AXStaticText` child.
    RichChildren { index: usize, roles: Vec<String> },
}

impl fmt::Display for RichContentReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedChildRole { index, role } => {
                write!(f, "child {index} has role {role}")
            }
            Self::BlockQuote { index, level } => {
                write!(f, "paragraph {index} has quote level {level}")
            }
            Self::BlockClass { index } => write!(f, "paragraph {index} has a block class"),
            Self::RichChildren { index, roles } => {
                write!(f, "paragraph {index} holds {roles:?}")
            }
        }
    }
}

/// Errors returned by Accessibility reads, activation, and plain-draft writes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AxError {
    /// Underlying macOS Accessibility API returned a non-success status.
    Api(RawAxError),
    /// The focused element was rejected by the safety filter.
    Refused(RefusalReason),
    /// The composer AX tree contains rich content that cannot use whole-`AXValue` writes.
    RichDraft(RichContentReason),
    /// The composer text changed between reading and writing.
    StaleText,
    /// Corrected text changed the paragraph count, which whole-`AXValue` writes disallow.
    ParagraphCountMismatch { expected: usize, actual: usize },
    /// Writing `AXValue` returned success, but the AX tree did not reflect the new text in time.
    WriteDidNotSettle { timeout: Duration },
    /// The draft could not be read from the AX tree.
    #[expect(dead_code, reason = "kept for exhaustive AxError variant set")]
    Unreadable,
}

impl fmt::Display for AxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Api(status) => write!(f, "accessibility error {}", error_name(*status)),
            Self::Refused(reason) => fmt::Display::fmt(reason, f),
            Self::RichDraft(reason) => write!(f, "draft is not plain: {reason}"),
            Self::StaleText => f.write_str("composer text changed before write"),
            Self::ParagraphCountMismatch { expected, actual } => {
                write!(
                    f,
                    "corrected text has {actual} paragraph(s), expected {expected}"
                )
            }
            Self::WriteDidNotSettle { timeout } => {
                write!(f, "composer tree did not settle within {timeout:?}")
            }
            Self::Unreadable => f.write_str("composer text is unreadable"),
        }
    }
}

impl std::error::Error for AxError {}

impl From<RawAxError> for AxError {
    fn from(status: RawAxError) -> Self {
        Self::Api(status)
    }
}

impl From<RefusalReason> for AxError {
    fn from(reason: RefusalReason) -> Self {
        Self::Refused(reason)
    }
}

impl From<RichContentReason> for AxError {
    fn from(reason: RichContentReason) -> Self {
        Self::RichDraft(reason)
    }
}
