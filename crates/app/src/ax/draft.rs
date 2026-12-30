//! Slack plain-draft AX-tree detector, paragraph reader, and UTF-16 offset helpers.

use objc2_application_services::AXUIElement;

use crate::ax::element::{array_len_attr, children, i64_attr, string_array_attr, text_attr};
use crate::ax::error::RichContentReason;

/// Maximum descendant nodes inspected while gathering placeholder signals.
const MAX_PLACEHOLDER_SCAN_NODES: usize = 16;

/// Explicit empty-editor DOM classes (never matches Tailwind `placeholder:*` utilities).
const EMPTY_EDITOR_DOM_CLASSES: &[&str] = &[
    "ql-blank",
    "is-empty",
    "is-editor-empty",
    "editor-empty",
    "empty-editor",
    "placeholder-shown",
    "is-placeholder",
    "has-placeholder-visible",
    "empty-placeholder",
];

/// Text-bearing child metadata inspected for placeholder/hint exclusion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ChildTextHint {
    pub(crate) role: String,
    pub(crate) subrole: Option<String>,
    pub(crate) dom_id: Option<String>,
    pub(crate) dom_classes: Vec<String>,
    pub(crate) value: Option<String>,
}

/// Origin class of the observed text surface for placeholder/hint detection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SurfaceOrigin {
    Native,
    WebOrElectron,
}

/// Signals gathered from an `AXUIElement` to detect placeholder-only input fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PlaceholderInspection {
    pub(crate) origin: SurfaceOrigin,
    pub(crate) raw_ax_value: Option<String>,
    pub(crate) placeholder_value: Option<String>,
    pub(crate) char_count: Option<i64>,
    pub(crate) field_dom_classes: Vec<String>,
    pub(crate) text_children: Vec<ChildTextHint>,
}

fn has_empty_editor_dom_class(class: &str) -> bool {
    let lower = class.trim().to_ascii_lowercase();
    EMPTY_EDITOR_DOM_CLASSES.contains(&lower.as_str())
}

fn has_placeholder_dom_class(class: &str) -> bool {
    let lower = class.trim().to_ascii_lowercase();
    if lower.starts_with("placeholder:") {
        return false;
    }
    matches!(lower.as_str(), "placeholder" | "hint-text" | "input-hint")
        || lower.ends_with("-placeholder")
        || lower.ends_with("_placeholder")
        || lower.ends_with("-hint")
        || lower.ends_with("_hint")
}

fn has_placeholder_dom_id(dom_id: &str) -> bool {
    let lower = dom_id.trim().to_ascii_lowercase();
    lower == "placeholder" || lower.ends_with("-placeholder") || lower.ends_with("_placeholder")
}

fn child_has_placeholder_marker(child: &ChildTextHint) -> bool {
    if matches!(child.subrole.as_deref(), Some("AXPlaceholder" | "AXHint")) {
        return true;
    }
    if child.dom_id.as_deref().is_some_and(has_placeholder_dom_id) {
        return true;
    }
    child
        .dom_classes
        .iter()
        .any(|class| has_placeholder_dom_class(class))
}

/// Returns `true` when `observed_text` represents an empty field or solely
/// placeholder/hint UI supplied by a web browser or Electron app.
pub(crate) fn is_placeholder_only_draft(observed_text: &str, info: &PlaceholderInspection) -> bool {
    let trimmed = observed_text.trim();
    if trimmed.is_empty() {
        return true;
    }
    if info.char_count == Some(0) {
        return true;
    }
    if info
        .raw_ax_value
        .as_deref()
        .is_some_and(|raw| normalize_raw_value(raw).trim().is_empty())
    {
        return true;
    }
    if info.origin != SurfaceOrigin::WebOrElectron {
        return false;
    }
    if info
        .placeholder_value
        .as_deref()
        .map(str::trim)
        .is_some_and(|placeholder| !placeholder.is_empty() && placeholder == trimmed)
    {
        return true;
    }
    if info
        .field_dom_classes
        .iter()
        .any(|class| has_empty_editor_dom_class(class))
    {
        return true;
    }
    let non_blank_children: Vec<&ChildTextHint> = info
        .text_children
        .iter()
        .filter(|child| {
            child
                .value
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty())
        })
        .collect();
    !non_blank_children.is_empty()
        && non_blank_children
            .iter()
            .all(|child| child_has_placeholder_marker(child))
}

/// Reads placeholder/hint signals from a live `AXUIElement` with a bounded child scan.
pub(crate) fn inspect_placeholder_signals(
    field: &AXUIElement,
    origin: SurfaceOrigin,
) -> PlaceholderInspection {
    let raw_ax_value = text_attr(field, "AXValue");
    let placeholder_value = text_attr(field, "AXPlaceholderValue");
    let char_count = i64_attr(field, "AXNumberOfCharacters");
    let field_dom_classes = if origin == SurfaceOrigin::WebOrElectron {
        string_array_attr(field, "AXDOMClassList")
    } else {
        Vec::new()
    };
    let mut text_children = Vec::new();
    if origin == SurfaceOrigin::WebOrElectron {
        let mut remaining = MAX_PLACEHOLDER_SCAN_NODES;
        for child in children(field) {
            if remaining == 0 {
                break;
            }
            remaining -= 1;
            let role = text_attr(&child, "AXRole").unwrap_or_default();
            let subrole = text_attr(&child, "AXSubrole");
            let dom_id = text_attr(&child, "AXDOMIdentifier");
            let dom_classes = string_array_attr(&child, "AXDOMClassList");
            let value = text_attr(&child, "AXValue");
            if role == "AXStaticText" || value.as_deref().is_some_and(|v| !v.trim().is_empty()) {
                text_children.push(ChildTextHint {
                    role,
                    subrole,
                    dom_id,
                    dom_classes,
                    value,
                });
                continue;
            }
            for grandchild in children(&child) {
                if remaining == 0 {
                    break;
                }
                remaining -= 1;
                let g_role = text_attr(&grandchild, "AXRole").unwrap_or_default();
                let g_value = text_attr(&grandchild, "AXValue");
                if g_role != "AXStaticText"
                    && g_value.as_deref().is_none_or(|v| v.trim().is_empty())
                {
                    continue;
                }
                let mut merged_classes = dom_classes.clone();
                merged_classes.extend(string_array_attr(&grandchild, "AXDOMClassList"));
                let g_dom_id = text_attr(&grandchild, "AXDOMIdentifier").or_else(|| dom_id.clone());
                text_children.push(ChildTextHint {
                    role: g_role,
                    subrole: text_attr(&grandchild, "AXSubrole").or_else(|| subrole.clone()),
                    dom_id: g_dom_id,
                    dom_classes: merged_classes,
                    value: g_value,
                });
            }
        }
    }

    PlaceholderInspection {
        origin,
        raw_ax_value,
        placeholder_value,
        char_count,
        field_dom_classes,
        text_children,
    }
}

/// Line separator used when writing paragraphs via `AXValue` to avoid the extra
/// empty paragraph Slack inserts for `\n`.
#[expect(
    dead_code,
    reason = "documents the U+2028 join separator used by paragraphs_to_ax_value"
)]
pub(crate) const LINE_SEPARATOR: char = '\u{2028}';

/// Child node inside a composer paragraph `AXGroup`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ParagraphChild {
    pub(crate) role: String,
    pub(crate) value: Option<String>,
}

/// Direct child of the Slack composer representing one paragraph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ParagraphNode {
    pub(crate) role: String,
    pub(crate) subrole: Option<String>,
    pub(crate) quote_level: i64,
    pub(crate) dom_class_count: usize,
    pub(crate) children: Vec<ParagraphChild>,
}

/// Word-level replacement span expressed in UTF-16 offsets of the original text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TextEdit {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) replacement: String,
}

/// Normalizes an empty Slack composer's `"\n"` value to `""`.
pub(crate) fn normalize_raw_value(raw: &str) -> &str {
    if raw == "\n" { "" } else { raw }
}

/// Returns `true` when `raw` represents an empty composer (`""` or Slack's `"\n"`).
#[cfg_attr(not(test), expect(dead_code, reason = "used by draft unit tests"))]
pub(crate) fn is_empty_composer(raw: &str) -> bool {
    normalize_raw_value(raw).is_empty()
}

/// Returns `true` when either the paragraph list or `AXValue` represents an empty draft.
#[cfg_attr(not(test), expect(dead_code, reason = "used by draft unit tests"))]
pub(crate) fn is_empty_draft(paragraphs: &[String], ax_value: Option<&str>) -> bool {
    if let Some(raw) = ax_value
        && is_empty_composer(raw)
    {
        return true;
    }
    paragraphs.is_empty() || (paragraphs.len() == 1 && paragraphs[0].is_empty())
}

/// Splits newline-separated text into paragraph strings, preserving empty lines.
pub(crate) fn split_paragraphs(text: &str) -> Vec<String> {
    text.split('\n').map(str::to_owned).collect()
}

/// Joins paragraphs with `"\n"` for sending to the LLM.
pub(crate) fn paragraphs_to_text(paragraphs: &[String]) -> String {
    paragraphs.join("\n")
}

/// Joins paragraphs with `U+2028` for whole-`AXValue` writes into Slack.
pub(crate) fn paragraphs_to_ax_value(paragraphs: &[String]) -> String {
    paragraphs.join("\u{2028}")
}

/// Reads `AXValue` from `element`, normalizing Slack's empty `"\n"` to `""`.
pub(crate) fn read_ax_value(element: &AXUIElement) -> Option<String> {
    text_attr(element, "AXValue").map(|raw| normalize_raw_value(&raw).to_owned())
}

/// Classifies a composer's direct child nodes as a plain draft and extracts paragraph text.
///
/// Plain means every paragraph is an `AXGroup` holding at most one `AXStaticText` child
/// (with `AXBlockQuoteLevel == 0` and no `AXDOMClassList` entries), or an `AXEmptyGroup`
/// (a blank line, which `AXValue` omits).
///
/// # Errors
///
/// Returns [`RichContentReason`] describing the first node that violates the plain-draft rule.
pub(crate) fn classify_plain_paragraphs(
    nodes: &[ParagraphNode],
) -> Result<Vec<String>, RichContentReason> {
    let mut paragraphs = Vec::with_capacity(nodes.len());
    for (index, node) in nodes.iter().enumerate() {
        if node.role != "AXGroup" {
            return Err(RichContentReason::UnexpectedChildRole {
                index,
                role: node.role.clone(),
            });
        }
        if node.quote_level > 0 {
            return Err(RichContentReason::BlockQuote {
                index,
                level: node.quote_level,
            });
        }
        if node.subrole.as_deref() == Some("AXEmptyGroup") {
            paragraphs.push(String::new());
            continue;
        }
        if node.dom_class_count > 0 {
            return Err(RichContentReason::BlockClass { index });
        }
        let has_non_static = node
            .children
            .iter()
            .any(|child| child.role != "AXStaticText");
        if has_non_static || node.children.len() > 1 {
            let roles = node.children.iter().map(|c| c.role.clone()).collect();
            return Err(RichContentReason::RichChildren { index, roles });
        }
        let text = node
            .children
            .first()
            .and_then(|child| child.value.clone())
            .unwrap_or_default();
        paragraphs.push(text);
    }
    Ok(paragraphs)
}

/// Reads and classifies paragraphs directly from a live Slack composer AX tree.
///
/// # Errors
///
/// Returns [`RichContentReason`] if the tree contains rich formatting, mentions, emoji,
/// quotes, lists, or code blocks.
pub(crate) fn read_plain_paragraphs(
    composer: &AXUIElement,
) -> Result<Vec<String>, RichContentReason> {
    let nodes: Vec<ParagraphNode> = children(composer)
        .into_iter()
        .map(|paragraph| {
            let inner = children(&paragraph)
                .into_iter()
                .map(|child| ParagraphChild {
                    role: text_attr(&child, "AXRole").unwrap_or_default(),
                    value: text_attr(&child, "AXValue"),
                })
                .collect();
            ParagraphNode {
                role: text_attr(&paragraph, "AXRole").unwrap_or_default(),
                subrole: text_attr(&paragraph, "AXSubrole"),
                quote_level: i64_attr(&paragraph, "AXBlockQuoteLevel").unwrap_or(0),
                dom_class_count: array_len_attr(&paragraph, "AXDOMClassList"),
                children: inner,
            }
        })
        .collect();
    classify_plain_paragraphs(&nodes)
}

/// Returns the length of `text` in UTF-16 code units.
pub(crate) fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// Slices UTF-16 `units[start..end]` lossily, returning an empty string if out of bounds.
pub(crate) fn utf16_slice(units: &[u16], start: usize, end: usize) -> String {
    units
        .get(start..end)
        .map(String::from_utf16_lossy)
        .unwrap_or_default()
}

/// Returns the first UTF-16 code unit index where `left` and `right` differ.
pub(crate) fn first_utf16_diff(left: &[u16], right: &[u16]) -> Option<usize> {
    left.iter()
        .zip(right)
        .position(|(a, b)| a != b)
        .or_else(|| (left.len() != right.len()).then(|| left.len().min(right.len())))
}

/// Compares two strings strictly by their UTF-16 code unit sequences.
pub(crate) fn equal_utf16(left: &str, right: &str) -> bool {
    left.encode_utf16().eq(right.encode_utf16())
}

/// Compares two strings in UTF-16 after ignoring `U+FEFF` (zero-width no-break space),
/// which Slack can drop after an edit.
pub(crate) fn same_text_ignoring_bom(left: &str, right: &str) -> bool {
    const BOM: u16 = 0xFEFF;
    left.encode_utf16()
        .filter(|&unit| unit != BOM)
        .eq(right.encode_utf16().filter(|&unit| unit != BOM))
}

/// Compares two paragraph slices element-by-element using UTF-16 equality.
pub(crate) fn paragraphs_equal_utf16(left: &[String], right: &[String]) -> bool {
    left.len() == right.len() && left.iter().zip(right).all(|(a, b)| equal_utf16(a, b))
}

/// Computes the UTF-16 length of each paragraph.
pub(crate) fn paragraph_lengths(paragraphs: &[String]) -> Vec<usize> {
    paragraphs.iter().map(|text| utf16_len(text)).collect()
}

/// Converts `(paragraph, within)` into the offset `AXSelectedTextRange` uses in Slack.
///
/// Fitted to live Slack drafts: each paragraph counts its UTF-16 length, an empty
/// paragraph counts `1`, and the break between paragraphs counts `0`.
pub(crate) fn editor_offset(lengths: &[usize], paragraph: usize, within: usize) -> usize {
    let prefix = lengths.get(..paragraph).unwrap_or(lengths);
    prefix.iter().map(|&len| len.max(1)).sum::<usize>() + within
}

/// Inverse of [`editor_offset`]. A boundary offset belongs to the earlier paragraph.
pub(crate) fn locate_editor_offset(lengths: &[usize], offset: usize) -> Option<(usize, usize)> {
    let mut start = 0;
    for (index, &len) in lengths.iter().enumerate() {
        if offset <= start + len {
            return Some((index, offset - start));
        }
        start += len.max(1);
    }
    None
}

/// Converts `(paragraph, within)` into a UTF-16 offset in newline-joined paragraph text.
pub(crate) fn joined_offset(lengths: &[usize], paragraph: usize, within: usize) -> usize {
    let prefix = lengths.get(..paragraph).unwrap_or(lengths);
    prefix.iter().map(|&len| len + 1).sum::<usize>() + within
}

/// Inverse of [`joined_offset`].
pub(crate) fn locate_joined_offset(lengths: &[usize], offset: usize) -> Option<(usize, usize)> {
    let mut start = 0;
    for (index, &len) in lengths.iter().enumerate() {
        if offset <= start + len {
            return Some((index, offset - start));
        }
        start += len + 1;
    }
    None
}

/// Computes the post-write caret offset in Slack editor offsets for `original_caret`.
pub(crate) fn compute_restored_caret(
    old_paragraphs: &[String],
    new_paragraphs: &[String],
    original_caret: usize,
) -> Option<usize> {
    let old_lengths = paragraph_lengths(old_paragraphs);
    let new_lengths = paragraph_lengths(new_paragraphs);
    let (paragraph, within) = locate_editor_offset(&old_lengths, original_caret)?;
    let mut caret = joined_offset(&old_lengths, paragraph, within);

    let before = paragraphs_to_text(old_paragraphs);
    let after = paragraphs_to_text(new_paragraphs);
    let edits = word_edits(&before, &after);
    for edit in edits.iter().rev() {
        let added = utf16_len(&edit.replacement);
        if caret >= edit.end {
            caret = caret.saturating_sub(edit.end.saturating_sub(edit.start)) + added;
        } else if caret > edit.start {
            caret = edit.start + added;
        }
    }

    let (new_paragraph, new_within) = locate_joined_offset(&new_lengths, caret)?;
    Some(editor_offset(&new_lengths, new_paragraph, new_within))
}

/// Word-level edits turning `original` into `corrected`, in UTF-16 offsets of `original`.
pub(crate) fn word_edits(original: &str, corrected: &str) -> Vec<TextEdit> {
    let orig_units: Vec<u16> = original.encode_utf16().collect();
    let corr_units: Vec<u16> = corrected.encode_utf16().collect();
    let orig_words = word_ranges(&orig_units);
    let corr_words = word_ranges(&corr_units);
    let orig_text: Vec<String> = orig_words
        .iter()
        .map(|&(start, end)| utf16_slice(&orig_units, start, end))
        .collect();
    let corr_text: Vec<String> = corr_words
        .iter()
        .map(|&(start, end)| utf16_slice(&corr_units, start, end))
        .collect();

    let mut matched = lcs_pairs(&orig_text, &corr_text);
    matched.push((orig_text.len(), corr_text.len()));

    let mut edits = Vec::new();
    let (mut orig_index, mut corr_index) = (0, 0);
    for (next_orig, next_corr) in matched {
        if orig_index != next_orig || corr_index != next_corr {
            let orig_count = next_orig - orig_index;
            let corr_count = next_corr - corr_index;
            if orig_count == corr_count && orig_count > 0 {
                for step in 0..orig_count {
                    let (start, end) = orig_words[orig_index + step];
                    let (repl_start, repl_end) = corr_words[corr_index + step];
                    edits.push(TextEdit {
                        start,
                        end,
                        replacement: utf16_slice(&corr_units, repl_start, repl_end),
                    });
                }
            } else {
                let start = orig_words
                    .get(orig_index)
                    .map_or(orig_units.len(), |&(at, _)| at);
                let end = if next_orig > orig_index {
                    orig_words[next_orig - 1].1
                } else {
                    start
                };
                let repl_start = corr_words
                    .get(corr_index)
                    .map_or(corr_units.len(), |&(at, _)| at);
                let repl_end = if next_corr > corr_index {
                    corr_words[next_corr - 1].1
                } else {
                    repl_start
                };
                edits.push(TextEdit {
                    start,
                    end,
                    replacement: utf16_slice(&corr_units, repl_start, repl_end),
                });
            }
        }
        orig_index = next_orig + 1;
        corr_index = next_corr + 1;
    }
    edits
}

fn word_ranges(units: &[u16]) -> Vec<(usize, usize)> {
    let is_break = |unit: u16| {
        unit == 0xFFFC || char::from_u32(u32::from(unit)).is_some_and(char::is_whitespace)
    };
    let mut words = Vec::new();
    let mut start = None;
    for (index, &unit) in units.iter().enumerate() {
        match (start, is_break(unit)) {
            (None, false) => start = Some(index),
            (Some(from), true) => {
                words.push((from, index));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(from) = start {
        words.push((from, units.len()));
    }
    words
}

fn lcs_pairs(left: &[String], right: &[String]) -> Vec<(usize, usize)> {
    let mut scores = vec![vec![0_u32; right.len() + 1]; left.len() + 1];
    for row in (0..left.len()).rev() {
        for column in (0..right.len()).rev() {
            scores[row][column] = if left[row] == right[column] {
                scores[row + 1][column + 1] + 1
            } else {
                scores[row + 1][column].max(scores[row][column + 1])
            };
        }
    }
    let mut pairs = Vec::new();
    let (mut row, mut column) = (0, 0);
    while row < left.len() && column < right.len() {
        if left[row] == right[column] {
            pairs.push((row, column));
            row += 1;
            column += 1;
        } else if scores[row + 1][column] >= scores[row][column + 1] {
            row += 1;
        } else {
            column += 1;
        }
    }
    pairs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain_node(text: &str) -> ParagraphNode {
        ParagraphNode {
            role: "AXGroup".to_owned(),
            subrole: None,
            quote_level: 0,
            dom_class_count: 0,
            children: vec![ParagraphChild {
                role: "AXStaticText".to_owned(),
                value: Some(text.to_owned()),
            }],
        }
    }

    fn empty_node() -> ParagraphNode {
        ParagraphNode {
            role: "AXGroup".to_owned(),
            subrole: Some("AXEmptyGroup".to_owned()),
            quote_level: 0,
            dom_class_count: 0,
            children: Vec::new(),
        }
    }

    #[test]
    fn normalizes_slack_empty_newline() {
        assert_eq!(normalize_raw_value("\n"), "");
        assert_eq!(normalize_raw_value(""), "");
        assert_eq!(normalize_raw_value("hi\n"), "hi\n");
        assert!(is_empty_composer("\n"));
        assert!(is_empty_composer(""));
        assert!(!is_empty_composer("a"));
        assert!(is_empty_draft(&[String::new()], None));
        assert!(is_empty_draft(&["hi".to_owned()], Some("\n")));
        assert!(!is_empty_draft(&["hi".to_owned()], Some("hi")));
    }

    #[test]
    fn plain_classifier_preserves_blank_lines() {
        let nodes = vec![
            plain_node("Helo wrold,"),
            empty_node(),
            plain_node("teh doc"),
        ];
        let paragraphs = classify_plain_paragraphs(&nodes).expect("plain draft should pass");
        assert_eq!(paragraphs, vec!["Helo wrold,", "", "teh doc"]);
        assert_eq!(paragraphs_to_text(&paragraphs), "Helo wrold,\n\nteh doc");
        assert_eq!(
            paragraphs_to_ax_value(&paragraphs),
            "Helo wrold,\u{2028}\u{2028}teh doc"
        );
    }

    #[test]
    fn plain_classifier_rejects_rich_markers() {
        let list = vec![ParagraphNode {
            role: "AXList".to_owned(),
            subrole: Some("AXContentList".to_owned()),
            quote_level: 0,
            dom_class_count: 0,
            children: Vec::new(),
        }];
        assert!(matches!(
            classify_plain_paragraphs(&list),
            Err(RichContentReason::UnexpectedChildRole { index: 0, .. })
        ));

        let quote = vec![ParagraphNode {
            quote_level: 1,
            ..plain_node("quoted")
        }];
        assert_eq!(
            classify_plain_paragraphs(&quote),
            Err(RichContentReason::BlockQuote { index: 0, level: 1 })
        );

        let code_block = vec![ParagraphNode {
            dom_class_count: 1,
            ..plain_node("let x = 1;")
        }];
        assert_eq!(
            classify_plain_paragraphs(&code_block),
            Err(RichContentReason::BlockClass { index: 0 })
        );

        let mention = vec![ParagraphNode {
            children: vec![
                ParagraphChild {
                    role: "AXStaticText".to_owned(),
                    value: Some("hi ".to_owned()),
                },
                ParagraphChild {
                    role: "AXStaticText".to_owned(),
                    value: Some("@bob".to_owned()),
                },
            ],
            ..plain_node("")
        }];
        assert!(matches!(
            classify_plain_paragraphs(&mention),
            Err(RichContentReason::RichChildren { index: 0, .. })
        ));

        let bold = vec![ParagraphNode {
            children: vec![ParagraphChild {
                role: "AXStrongStyleGroup".to_owned(),
                value: None,
            }],
            ..plain_node("")
        }];
        assert!(matches!(
            classify_plain_paragraphs(&bold),
            Err(RichContentReason::RichChildren { index: 0, .. })
        ));
    }

    #[test]
    fn utf16_helpers_handle_surrogate_pairs_and_bom() {
        let emoji = "hi 😀!";
        assert_eq!(utf16_len(emoji), 6, "😀 takes two UTF-16 code units");
        let units: Vec<u16> = emoji.encode_utf16().collect();
        assert_eq!(utf16_slice(&units, 3, 5), "😀");
        assert_eq!(
            first_utf16_diff(&units, &"hi 😀?".encode_utf16().collect::<Vec<_>>()),
            Some(5)
        );
        assert_eq!(first_utf16_diff(&units, &units), None);
        assert!(equal_utf16(emoji, emoji));
        assert!(!equal_utf16("a\u{FEFF}b", "ab"));
        assert!(same_text_ignoring_bom("a\u{FEFF}b", "ab"));
        assert!(paragraphs_equal_utf16(
            &["hi 😀".to_owned(), String::new()],
            &["hi 😀".to_owned(), String::new()]
        ));
    }

    #[test]
    fn editor_and_joined_offsets_match_recorded_slack_drafts() {
        let two = [10, 7];
        assert_eq!(editor_offset(&two, 1, 7), 17);
        assert_eq!(locate_editor_offset(&two, 17), Some((1, 7)));

        let three = [11, 0, 7];
        assert_eq!(editor_offset(&three, 2, 7), 19);
        assert_eq!(locate_editor_offset(&three, 19), Some((2, 7)));
        assert_eq!(locate_editor_offset(&three, 11), Some((0, 11)));
        assert_eq!(locate_editor_offset(&three, 20), None);

        assert_eq!(joined_offset(&three, 2, 7), 20);
        assert_eq!(locate_joined_offset(&three, 12), Some((1, 0)));
        assert_eq!(locate_joined_offset(&three, 20), Some((2, 7)));
    }

    #[test]
    fn restores_caret_across_blank_lines_and_edits() {
        let old = vec![
            "Helo wrold,".to_owned(),
            String::new(),
            "teh doc".to_owned(),
        ];
        let new = vec![
            "Hello world,".to_owned(),
            String::new(),
            "the doc".to_owned(),
        ];
        // End of "teh doc": old editor offset 19 -> "Hello world," (12) + blank (1) + "the doc" (7) = 20.
        assert_eq!(compute_restored_caret(&old, &new, 19), Some(20));

        // Caret inside "Helo" (offset 2): clamp to end of "Hello" (offset 5).
        assert_eq!(compute_restored_caret(&old, &new, 2), Some(5));

        // Start of "teh doc" (offset 12): shifts by +1 for "Helo wrold," -> "Hello world,".
        assert_eq!(compute_restored_caret(&old, &new, 12), Some(13));
    }

    #[test]
    fn restores_caret_with_non_bmp_emoji_and_empty_draft() {
        let old = vec!["😀 teh doc".to_owned()];
        let new = vec!["😀 the doc".to_owned()];
        // "😀 " is 3 UTF-16 units; "teh" (3..6) -> "the" (3..6), end stays at 10.
        assert_eq!(compute_restored_caret(&old, &new, 10), Some(10));
        assert_eq!(compute_restored_caret(&old, &new, 11), None);

        let empty_quote = vec![ParagraphNode {
            quote_level: 1,
            ..empty_node()
        }];
        assert_eq!(
            classify_plain_paragraphs(&empty_quote),
            Err(RichContentReason::BlockQuote { index: 0, level: 1 })
        );
        assert_eq!(classify_plain_paragraphs(&[]), Ok(Vec::new()));
    }

    #[test]
    fn word_edits_keep_only_changed_words() {
        let edits = word_edits("Helo world teh doc", "Hello world the doc");
        let summary: Vec<_> = edits
            .iter()
            .map(|e| (e.start, e.end, e.replacement.as_str()))
            .collect();
        assert_eq!(summary, vec![(0, 4, "Hello"), (11, 14, "the")]);
    }

    fn base_inspection(origin: SurfaceOrigin) -> PlaceholderInspection {
        PlaceholderInspection {
            origin,
            raw_ax_value: None,
            placeholder_value: None,
            char_count: None,
            field_dom_classes: Vec::new(),
            text_children: Vec::new(),
        }
    }

    #[test]
    fn placeholder_detection_ignores_empty_hints_and_keeps_real_text() {
        let mut exact_match = base_inspection(SurfaceOrigin::WebOrElectron);
        exact_match.placeholder_value = Some(String::from("Ask Gemini"));
        assert!(
            is_placeholder_only_draft("Ask Gemini", &exact_match),
            "AXPlaceholderValue exact match must be ignored"
        );
        assert!(
            !is_placeholder_only_draft("Ask Gemini about Rust", &exact_match),
            "user draft extending past placeholder text must be checked"
        );

        let mut empty_value = base_inspection(SurfaceOrigin::WebOrElectron);
        empty_value.raw_ax_value = Some(String::from("\n"));
        assert!(
            is_placeholder_only_draft("Message #channel", &empty_value),
            "empty/newline AXValue with placeholder child text must be ignored"
        );

        let mut zero_chars = base_inspection(SurfaceOrigin::Native);
        zero_chars.char_count = Some(0);
        assert!(
            is_placeholder_only_draft("Ask Gemini", &zero_chars),
            "AXNumberOfCharacters == 0 must be ignored"
        );

        let mut blank_class = base_inspection(SurfaceOrigin::WebOrElectron);
        blank_class.field_dom_classes = vec![String::from("ql-blank")];
        assert!(
            is_placeholder_only_draft("Message #channel", &blank_class),
            "ql-blank empty editor class must be ignored"
        );

        let mut tailwind = base_inspection(SurfaceOrigin::WebOrElectron);
        tailwind.field_dom_classes = vec![
            String::from("placeholder:text-gray-400"),
            String::from("placeholder-slate-500"),
        ];
        assert!(
            !is_placeholder_only_draft("real draft text", &tailwind),
            "Tailwind placeholder utility classes must NOT mark a field empty"
        );

        let mut child_placeholder = base_inspection(SurfaceOrigin::WebOrElectron);
        child_placeholder.text_children = vec![ChildTextHint {
            role: String::from("AXStaticText"),
            subrole: None,
            dom_id: Some(String::from("input-placeholder")),
            dom_classes: Vec::new(),
            value: Some(String::from("Ask Gemini")),
        }];
        assert!(
            is_placeholder_only_draft("Ask Gemini", &child_placeholder),
            "DOM placeholder child node must be ignored"
        );

        let mut mixed_children = base_inspection(SurfaceOrigin::WebOrElectron);
        mixed_children.text_children = vec![
            ChildTextHint {
                role: String::from("AXStaticText"),
                subrole: Some(String::from("AXPlaceholder")),
                dom_id: None,
                dom_classes: Vec::new(),
                value: Some(String::from("Hint")),
            },
            ChildTextHint {
                role: String::from("AXStaticText"),
                subrole: None,
                dom_id: None,
                dom_classes: Vec::new(),
                value: Some(String::from("User typed text")),
            },
        ];
        assert!(
            !is_placeholder_only_draft("User typed text", &mixed_children),
            "mixed real text and hint children must still be checked"
        );

        let mut native_app = base_inspection(SurfaceOrigin::Native);
        native_app.placeholder_value = Some(String::from("Ask Gemini"));
        assert!(
            !is_placeholder_only_draft("Ask Gemini", &native_app),
            "native non-web apps only check emptiness/char_count/raw_ax_value"
        );
    }
}
