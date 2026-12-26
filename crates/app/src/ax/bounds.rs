//! Accessibility span bounds resolution (`AXBoundsForRange` and `AXBoundsForTextMarkerRange`)
//! with clipping to the field's visible `AppKit` frame and graceful degradation.

use std::collections::BTreeSet;
use std::ptr::NonNull;

use objc2::MainThreadMarker;
use objc2_application_services::{AXError as RawAxError, AXUIElement, AXValue, AXValueType};
use objc2_core_foundation::{CFArray, CFRange, CFRetained, CFType};

use crate::ax::caret_keys::{
    align_text_to_marker, doc_start_marker, marker_offset, read_marker_text,
};
use crate::ax::draft::{editor_offset, locate_joined_offset};
use crate::ax::element::{ax_rect_value, copy_param};
use crate::ax::geometry::{Rect, visible_frame_appkit};
use crate::ax::workspace::{
    RunningApp, is_chromium_browser, is_electron_app, primary_screen_height,
};

/// Minimum visible width (in points) required to render an underline segment after clipping.
pub(crate) const MIN_UNDERLINE_WIDTH: f64 = 2.0;
/// Synthetic underline width (in points) centered on a zero-length insertion span.
pub(crate) const INSERTION_INDICATOR_WIDTH: f64 = 6.0;
/// Ratio above which a span's bounding height relative to its first character indicates a wrap.
const WRAP_HEIGHT_RATIO: f64 = 1.5;
/// Maximum binary-search recursion depth when splitting a soft-wrapped span into lines.
const MAX_WRAP_SPLIT_DEPTH: usize = 6;
/// Maximum total AX bounds IPC probes permitted per span when splitting wrapped lines.
const MAX_WRAP_PROBES: usize = 64;
/// Maximum span length (in UTF-16 code units) for which text markers are walked to split wraps.
const MAX_WRAP_WALK_SPAN: usize = 128;

/// `WebKit` browser bundle IDs that prefer `AXBoundsForTextMarkerRange` over `AXBoundsForRange`.
const WEBKIT_BROWSER_BUNDLE_IDS: &[&str] =
    &["com.apple.Safari", "com.apple.SafariTechnologyPreview"];

/// Whether a span covers a non-empty text range or a zero-length insertion point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SpanKind {
    Range,
    Insertion,
}

/// Which Accessibility attribute resolved a span's screen bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BoundsSource {
    /// Native / `AppKit` `AXBoundsForRange`.
    Range,
    /// Chromium / Electron / `WebKit` `AXBoundsForTextMarkerRange`.
    TextMarker,
}

/// Strategy ordering for resolving character span bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BoundsStrategy {
    /// Try `AXBoundsForRange` first, falling back to `AXBoundsForTextMarkerRange`.
    RangeFirst,
    /// Try `AXBoundsForTextMarkerRange` first, falling back to `AXBoundsForRange`.
    TextMarkerFirst,
}

/// How input UTF-16 spans map to `AXBoundsForRange` offsets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum BoundsOffsetMode {
    /// Input offsets already match `AXValue` UTF-16 positions directly.
    Utf16,
    /// Input offsets are in `paragraphs.join("\n")` and must map through Slack's
    /// `editor_offset` table when calling `AXBoundsForRange`.
    SlackEditor { paragraph_lengths: Vec<usize> },
}

/// Half-open UTF-16 character span inside the checked draft text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RangeSpan {
    pub(crate) start_utf16: usize,
    pub(crate) end_utf16: usize,
}

impl RangeSpan {
    pub(crate) const fn kind(self) -> SpanKind {
        if self.start_utf16 == self.end_utf16 {
            SpanKind::Insertion
        } else {
            SpanKind::Range
        }
    }
}

/// Clipped `AppKit` screen bounds for a single input span.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ResolvedSpanBounds {
    pub(crate) span_index: usize,
    /// One rect per visual line segment in `AppKit` bottom-left screen coordinates.
    pub(crate) rects: Vec<Rect>,
    pub(crate) kind: SpanKind,
    pub(crate) source: BoundsSource,
}

/// Outcome of resolving suggestion span bounds against a live `AXUIElement`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum SpanBoundsResult {
    /// The app exposed bounds and `visible_frame` is valid. `spans` may be empty if
    /// all suggestions scrolled outside the visible frame.
    Resolved {
        visible_frame: Rect,
        spans: Vec<ResolvedSpanBounds>,
        source: BoundsSource,
    },
    /// The app does not expose usable character screen bounds or a visible field frame.
    Unavailable,
}

/// Chooses the preferred bounds resolution strategy for `app`.
pub(crate) fn strategy_for_app(app: &RunningApp) -> BoundsStrategy {
    if is_electron_app(app)
        || is_chromium_browser(&app.bundle_id)
        || WEBKIT_BROWSER_BUNDLE_IDS.contains(&app.bundle_id.as_str())
    {
        BoundsStrategy::TextMarkerFirst
    } else {
        BoundsStrategy::RangeFirst
    }
}

/// Resolves screen bounds for `spans` on `field`, clipping each resulting rect to
/// [`visible_frame_appkit`]. Degrades cleanly to [`SpanBoundsResult::Unavailable`]
/// when the field exposes neither usable character bounds nor a visible frame.
pub(crate) fn resolve_span_bounds(
    field: &AXUIElement,
    source_text: &str,
    spans: &[RangeSpan],
    strategy: BoundsStrategy,
    offset_mode: &BoundsOffsetMode,
    mtm: MainThreadMarker,
) -> SpanBoundsResult {
    if spans.is_empty() {
        return SpanBoundsResult::Unavailable;
    }
    let Some(visible_ns) = visible_frame_appkit(field, mtm) else {
        return SpanBoundsResult::Unavailable;
    };
    let Some(visible_frame) = Rect::from_ns_rect(visible_ns) else {
        return SpanBoundsResult::Unavailable;
    };
    let Some(primary_height) = primary_screen_height(mtm) else {
        return SpanBoundsResult::Unavailable;
    };

    let order = match strategy {
        BoundsStrategy::RangeFirst => [BoundsSource::Range, BoundsSource::TextMarker],
        BoundsStrategy::TextMarkerFirst => [BoundsSource::TextMarker, BoundsSource::Range],
    };

    let units: Vec<u16> = source_text.encode_utf16().collect();
    for source in order {
        let raw_attempt = match source {
            BoundsSource::Range => resolve_via_range(field, &units, spans, offset_mode),
            BoundsSource::TextMarker => resolve_via_text_markers(field, source_text, spans),
        };
        if let Some(raw_spans) = raw_attempt {
            let clipped = finalize_resolved_spans(raw_spans, visible_frame, primary_height, source);
            return SpanBoundsResult::Resolved {
                visible_frame,
                spans: clipped,
                source,
            };
        }
    }

    SpanBoundsResult::Unavailable
}

/// Normalizes a raw CoreGraphics bounds rect. Rejects non-finite coordinates, negative
/// dimensions, and non-positive height. Expands zero-width insertion rects to
/// [`INSERTION_INDICATOR_WIDTH`] centered on `x`.
pub(crate) fn normalize_raw_bounds_cg(
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    kind: SpanKind,
) -> Option<Rect> {
    if !x.is_finite()
        || !y.is_finite()
        || !width.is_finite()
        || !height.is_finite()
        || width < 0.0
        || height <= 0.0
    {
        return None;
    }
    if kind == SpanKind::Insertion {
        let effective_width = width.max(INSERTION_INDICATOR_WIDTH);
        let adjusted_x = if width < INSERTION_INDICATOR_WIDTH {
            x - (INSERTION_INDICATOR_WIDTH - width) * 0.5
        } else {
            x
        };
        return Rect::from_cg(adjusted_x, y, effective_width, height);
    }
    Rect::from_cg(x, y, width, height)
}

/// Converts CoreGraphics span rects to `AppKit` screen coordinates, clips each against
/// `visible_frame_appkit`, merges segments sharing a line, and drops slivers narrower
/// than [`MIN_UNDERLINE_WIDTH`].
pub(crate) fn clip_spans_to_visible_frame(
    raw_cg_rects: &[Rect],
    visible_frame: Rect,
    primary_screen_height: f64,
) -> Vec<Rect> {
    let clipped: Vec<Rect> = raw_cg_rects
        .iter()
        .filter_map(|cg_rect| {
            cg_rect
                .to_appkit(primary_screen_height)
                .intersect(visible_frame)
        })
        .filter(|rect| rect.width >= MIN_UNDERLINE_WIDTH && rect.height > 0.0)
        .collect();
    merge_same_line_rects(clipped)
}

/// Returns `true` when two rects lie on vertically distinct visual lines
/// (vertical overlap is strictly less than half the shorter rect's height).
pub(crate) fn lines_are_vertically_separated(a: Rect, b: Rect) -> bool {
    let overlap_bottom = a.y.max(b.y);
    let overlap_top = a.top().min(b.top());
    let overlap = (overlap_top - overlap_bottom).max(0.0);
    let min_height = a.height.min(b.height);
    overlap < min_height * 0.5
}

/// Coalesces consecutive rects that belong to the same visual line into single spans.
pub(crate) fn merge_same_line_rects(rects: Vec<Rect>) -> Vec<Rect> {
    let mut merged: Vec<Rect> = Vec::with_capacity(rects.len());
    for rect in rects {
        if let Some(last) = merged.last_mut()
            && !lines_are_vertically_separated(*last, rect)
        {
            *last = last.union(rect);
            continue;
        }
        merged.push(rect);
    }
    merged
}

/// Returns `true` when `whole` is tall enough relative to a single character rect to
/// indicate a soft-wrapped multi-line span.
pub(crate) fn is_wrapped_rect(whole: Rect, first_char: Rect) -> bool {
    first_char.height > 0.0 && whole.height > first_char.height * WRAP_HEIGHT_RATIO
}

/// Adjusts `index` backward by 1 if it sits between a UTF-16 high and low surrogate pair.
pub(crate) fn clamp_utf16_boundary(units: &[u16], index: usize) -> usize {
    let clamped = index.min(units.len());
    if clamped > 0
        && clamped < units.len()
        && is_high_surrogate(units[clamped - 1])
        && is_low_surrogate(units[clamped])
    {
        clamped - 1
    } else {
        clamped
    }
}

/// Maps a span from `paragraphs.join("\n")` UTF-16 offsets into `AXBoundsForRange` offsets.
pub(crate) fn map_span_for_range_api(
    span: RangeSpan,
    offset_mode: &BoundsOffsetMode,
) -> Option<(usize, usize)> {
    match offset_mode {
        BoundsOffsetMode::Utf16 => Some((span.start_utf16, span.end_utf16)),
        BoundsOffsetMode::SlackEditor { paragraph_lengths } => {
            let (start_p, start_w) = locate_joined_offset(paragraph_lengths, span.start_utf16)?;
            let (end_p, end_w) = locate_joined_offset(paragraph_lengths, span.end_utf16)?;
            Some((
                editor_offset(paragraph_lengths, start_p, start_w),
                editor_offset(paragraph_lengths, end_p, end_w),
            ))
        }
    }
}

fn is_high_surrogate(unit: u16) -> bool {
    (0xD800..=0xDBFF).contains(&unit)
}

fn is_low_surrogate(unit: u16) -> bool {
    (0xDC00..=0xDFFF).contains(&unit)
}

fn finalize_resolved_spans(
    raw_spans: Vec<(usize, SpanKind, Vec<Rect>)>,
    visible_frame: Rect,
    primary_screen_height: f64,
    source: BoundsSource,
) -> Vec<ResolvedSpanBounds> {
    raw_spans
        .into_iter()
        .filter_map(|(span_index, kind, raw_rects)| {
            let rects =
                clip_spans_to_visible_frame(&raw_rects, visible_frame, primary_screen_height);
            (!rects.is_empty()).then_some(ResolvedSpanBounds {
                span_index,
                rects,
                kind,
                source,
            })
        })
        .collect()
}

fn resolve_via_range(
    field: &AXUIElement,
    units: &[u16],
    spans: &[RangeSpan],
    offset_mode: &BoundsOffsetMode,
) -> Option<Vec<(usize, SpanKind, Vec<Rect>)>> {
    let mut results = Vec::new();
    let mut any_resolved = false;

    for (span_index, &span) in spans.iter().enumerate() {
        let Some((start, end)) = map_span_for_range_api(span, offset_mode) else {
            continue;
        };
        let kind = span.kind();
        let len = end.saturating_sub(start);
        let Ok(whole) = bounds_for_range_cg(field, start, len, kind) else {
            continue;
        };
        any_resolved = true;
        let rects =
            if kind == SpanKind::Range && len > 1 && matches!(offset_mode, BoundsOffsetMode::Utf16)
            {
                split_wrapped_range(field, units, start, end, whole)
            } else {
                vec![whole]
            };
        results.push((span_index, kind, rects));
    }

    any_resolved.then_some(results)
}

fn split_wrapped_range(
    field: &AXUIElement,
    units: &[u16],
    start: usize,
    end: usize,
    whole: Rect,
) -> Vec<Rect> {
    let first_len = if start < units.len() && is_high_surrogate(units[start]) && start + 1 < end {
        2
    } else {
        1
    };
    let Ok(first_char) = bounds_for_range_cg(field, start, first_len, SpanKind::Range) else {
        return vec![whole];
    };
    if !is_wrapped_rect(whole, first_char) {
        return vec![whole];
    }
    let mut probes_left = MAX_WRAP_PROBES;
    let mut out = Vec::new();
    split_range_recursive(
        field,
        units,
        start,
        end,
        whole,
        0,
        &mut probes_left,
        &mut out,
    );
    if out.is_empty() {
        vec![whole]
    } else {
        merge_same_line_rects(out)
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "bounded recursive binary split passes range, depth, and probe budget directly"
)]
fn split_range_recursive(
    field: &AXUIElement,
    units: &[u16],
    start: usize,
    end: usize,
    current_rect: Rect,
    depth: usize,
    probes_left: &mut usize,
    out: &mut Vec<Rect>,
) {
    if depth >= MAX_WRAP_SPLIT_DEPTH || *probes_left < 2 || end <= start + 1 {
        out.push(current_rect);
        return;
    }
    let raw_mid = start + (end - start) / 2;
    let mid = clamp_utf16_boundary(units, raw_mid);
    if mid <= start || mid >= end {
        out.push(current_rect);
        return;
    }
    *probes_left -= 2;
    let Ok(left_rect) = bounds_for_range_cg(field, start, mid - start, SpanKind::Range) else {
        out.push(current_rect);
        return;
    };
    let Ok(right_rect) = bounds_for_range_cg(field, mid, end - mid, SpanKind::Range) else {
        out.push(current_rect);
        return;
    };
    if !lines_are_vertically_separated(left_rect, right_rect)
        && !is_wrapped_rect(current_rect, left_rect)
        && !is_wrapped_rect(current_rect, right_rect)
    {
        out.push(current_rect);
        return;
    }
    split_range_recursive(
        field,
        units,
        start,
        mid,
        left_rect,
        depth + 1,
        probes_left,
        out,
    );
    split_range_recursive(
        field,
        units,
        mid,
        end,
        right_rect,
        depth + 1,
        probes_left,
        out,
    );
}

fn bounds_for_range_cg(
    field: &AXUIElement,
    location: usize,
    length: usize,
    kind: SpanKind,
) -> Result<Rect, RawAxError> {
    let (Ok(location), Ok(length)) = (isize::try_from(location), isize::try_from(length)) else {
        return Err(RawAxError::IllegalArgument);
    };
    let mut range = CFRange { location, length };
    // SAFETY: `range` is a live `CFRange` matching `AXValueType::CFRange` for the duration of the call.
    let param = unsafe { AXValue::new(AXValueType::CFRange, NonNull::from(&mut range).cast()) }
        .ok_or(RawAxError::Failure)?;
    let value = copy_param(field, "AXBoundsForRange", &param)?;
    let rect = ax_rect_value(&value).ok_or(RawAxError::NoValue)?;
    normalize_raw_bounds_cg(
        rect.origin.x,
        rect.origin.y,
        rect.size.width,
        rect.size.height,
        kind,
    )
    .ok_or(RawAxError::NoValue)
}

fn resolve_via_text_markers(
    field: &AXUIElement,
    source_text: &str,
    spans: &[RangeSpan],
) -> Option<Vec<(usize, SpanKind, Vec<Rect>)>> {
    let marker_text = read_marker_text(field)?;
    let aligned = align_text_to_marker(source_text, &marker_text).ok()?;
    let marker_units: Vec<u16> = marker_text.encode_utf16().collect();

    let mut mapped_spans = Vec::with_capacity(spans.len());
    let mut needed_offsets = BTreeSet::new();
    for (span_index, &span) in spans.iter().enumerate() {
        let Ok((marker_start, marker_end)) =
            aligned.map_span(span.start_utf16, span.end_utf16, &marker_units)
        else {
            continue;
        };
        let kind = if marker_start == marker_end {
            SpanKind::Insertion
        } else {
            SpanKind::Range
        };
        needed_offsets.insert(marker_start);
        needed_offsets.insert(marker_end);
        mapped_spans.push((span_index, marker_start, marker_end, kind));
    }
    if mapped_spans.is_empty() {
        return None;
    }

    let max_offset = *needed_offsets.iter().next_back()?;
    let markers = walk_markers_for_offsets(field, &needed_offsets, max_offset)?;

    let mut results = Vec::new();
    let mut any_resolved = false;
    for (span_index, marker_start, marker_end, kind) in mapped_spans {
        let (Some(start_marker), Some(end_marker)) =
            (markers.get(&marker_start), markers.get(&marker_end))
        else {
            continue;
        };
        let Ok(whole) = bounds_for_marker_pair_cg(field, start_marker, end_marker, kind) else {
            continue;
        };
        any_resolved = true;
        let rects = if kind == SpanKind::Range
            && marker_end > marker_start + 1
            && marker_end - marker_start <= MAX_WRAP_WALK_SPAN
        {
            split_wrapped_marker_span(field, &marker_units, marker_start, marker_end, whole)
        } else {
            vec![whole]
        };
        results.push((span_index, kind, rects));
    }

    any_resolved.then_some(results)
}

fn walk_markers_for_offsets(
    field: &AXUIElement,
    needed: &BTreeSet<usize>,
    max_offset: usize,
) -> Option<std::collections::HashMap<usize, CFRetained<CFType>>> {
    let start = doc_start_marker(field).ok()?;
    let mut found = std::collections::HashMap::with_capacity(needed.len());
    let mut current = start.clone();
    let budget = max_offset.saturating_mul(2).saturating_add(8);

    for _ in 0..=budget {
        let Some(covered) = marker_offset(field, &start, &current) else {
            break;
        };
        if needed.contains(&covered) {
            found.entry(covered).or_insert_with(|| current.clone());
            if found.len() == needed.len() {
                break;
            }
        }
        if covered >= max_offset {
            break;
        }
        let Ok(next) = copy_param(field, "AXNextTextMarkerForTextMarker", &current) else {
            break;
        };
        current = next;
    }

    (!found.is_empty()).then_some(found)
}

fn split_wrapped_marker_span(
    field: &AXUIElement,
    marker_units: &[u16],
    marker_start: usize,
    marker_end: usize,
    whole: Rect,
) -> Vec<Rect> {
    let first_end = clamp_utf16_boundary(
        marker_units,
        if marker_start < marker_units.len()
            && is_high_surrogate(marker_units[marker_start])
            && marker_start + 1 < marker_end
        {
            marker_start + 2
        } else {
            marker_start + 1
        },
    )
    .max(marker_start + 1)
    .min(marker_end);

    let sub_offsets: BTreeSet<usize> = (marker_start..=marker_end).collect();
    let Some(markers) = walk_markers_for_offsets(field, &sub_offsets, marker_end) else {
        return vec![whole];
    };
    let (Some(start_m), Some(first_end_m)) = (markers.get(&marker_start), markers.get(&first_end))
    else {
        return vec![whole];
    };
    let Ok(first_char) = bounds_for_marker_pair_cg(field, start_m, first_end_m, SpanKind::Range)
    else {
        return vec![whole];
    };
    if !is_wrapped_rect(whole, first_char) {
        return vec![whole];
    }

    let mut probes_left = MAX_WRAP_PROBES;
    let mut out = Vec::new();
    split_marker_recursive(
        field,
        &markers,
        marker_units,
        marker_start,
        marker_end,
        whole,
        0,
        &mut probes_left,
        &mut out,
    );
    if out.is_empty() {
        vec![whole]
    } else {
        merge_same_line_rects(out)
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "bounded recursive binary split passes pre-walked marker map and probe budget directly"
)]
fn split_marker_recursive(
    field: &AXUIElement,
    markers: &std::collections::HashMap<usize, CFRetained<CFType>>,
    marker_units: &[u16],
    start: usize,
    end: usize,
    current_rect: Rect,
    depth: usize,
    probes_left: &mut usize,
    out: &mut Vec<Rect>,
) {
    if depth >= MAX_WRAP_SPLIT_DEPTH || *probes_left < 2 || end <= start + 1 {
        out.push(current_rect);
        return;
    }
    let mid = clamp_utf16_boundary(marker_units, start + (end - start) / 2);
    if mid <= start || mid >= end {
        out.push(current_rect);
        return;
    }
    let (Some(start_m), Some(mid_m), Some(end_m)) =
        (markers.get(&start), markers.get(&mid), markers.get(&end))
    else {
        out.push(current_rect);
        return;
    };
    *probes_left -= 2;
    let Ok(left_rect) = bounds_for_marker_pair_cg(field, start_m, mid_m, SpanKind::Range) else {
        out.push(current_rect);
        return;
    };
    let Ok(right_rect) = bounds_for_marker_pair_cg(field, mid_m, end_m, SpanKind::Range) else {
        out.push(current_rect);
        return;
    };
    if !lines_are_vertically_separated(left_rect, right_rect)
        && !is_wrapped_rect(current_rect, left_rect)
        && !is_wrapped_rect(current_rect, right_rect)
    {
        out.push(current_rect);
        return;
    }
    split_marker_recursive(
        field,
        markers,
        marker_units,
        start,
        mid,
        left_rect,
        depth + 1,
        probes_left,
        out,
    );
    split_marker_recursive(
        field,
        markers,
        marker_units,
        mid,
        end,
        right_rect,
        depth + 1,
        probes_left,
        out,
    );
}

fn bounds_for_marker_pair_cg(
    field: &AXUIElement,
    start_marker: &CFType,
    end_marker: &CFType,
    kind: SpanKind,
) -> Result<Rect, RawAxError> {
    let pair = CFArray::<CFType>::from_objects(&[start_marker, end_marker]);
    let marker_range = copy_param(field, "AXTextMarkerRangeForUnorderedTextMarkers", &pair)?;
    let value = copy_param(field, "AXBoundsForTextMarkerRange", &marker_range)?;
    let rect = ax_rect_value(&value).ok_or(RawAxError::NoValue)?;
    normalize_raw_bounds_cg(
        rect.origin.x,
        rect.origin.y,
        rect.size.width,
        rect.size.height,
        kind,
    )
    .ok_or(RawAxError::NoValue)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_strategy_for_native_chromium_and_webkit_apps() {
        let chrome = RunningApp {
            pid: 1,
            bundle_id: String::from("com.google.Chrome"),
            localized_name: Some(String::from("Google Chrome")),
            bundle_path: None,
        };
        assert_eq!(strategy_for_app(&chrome), BoundsStrategy::TextMarkerFirst);

        let safari = RunningApp {
            pid: 2,
            bundle_id: String::from("com.apple.Safari"),
            localized_name: Some(String::from("Safari")),
            bundle_path: None,
        };
        assert_eq!(strategy_for_app(&safari), BoundsStrategy::TextMarkerFirst);

        let notes = RunningApp {
            pid: 3,
            bundle_id: String::from("com.apple.Notes"),
            localized_name: Some(String::from("Notes")),
            bundle_path: None,
        };
        assert_eq!(strategy_for_app(&notes), BoundsStrategy::RangeFirst);
    }

    #[test]
    fn normalizes_regular_and_insertion_rects_and_rejects_invalid() {
        assert_eq!(
            normalize_raw_bounds_cg(10.0, 20.0, 42.0, 16.0, SpanKind::Range),
            Some(Rect {
                x: 10.0,
                y: 20.0,
                width: 42.0,
                height: 16.0,
            })
        );
        assert_eq!(
            normalize_raw_bounds_cg(10.0, 20.0, 0.0, 16.0, SpanKind::Range),
            None
        );
        assert_eq!(
            normalize_raw_bounds_cg(10.0, 20.0, 10.0, 0.0, SpanKind::Range),
            None
        );
        assert_eq!(
            normalize_raw_bounds_cg(f64::NAN, 20.0, 10.0, 16.0, SpanKind::Range),
            None
        );

        assert_eq!(
            normalize_raw_bounds_cg(100.0, 50.0, 0.0, 16.0, SpanKind::Insertion),
            Some(Rect {
                x: 97.0,
                y: 50.0,
                width: 6.0,
                height: 16.0,
            })
        );
        assert_eq!(
            normalize_raw_bounds_cg(100.0, 50.0, 10.0, 16.0, SpanKind::Insertion),
            Some(Rect {
                x: 100.0,
                y: 50.0,
                width: 10.0,
                height: 16.0,
            })
        );
    }

    #[test]
    fn clips_converts_merges_and_drops_slivers() {
        let primary_height = 900.0;
        let visible = Rect::from_cg(100.0, 700.0, 200.0, 100.0).expect("valid visible");

        let partial = Rect::from_cg(280.0, 120.0, 60.0, 18.0).expect("valid partial");
        let offscreen = Rect::from_cg(400.0, 120.0, 40.0, 18.0).expect("valid offscreen");
        let sliver = Rect::from_cg(299.0, 120.0, 20.0, 18.0).expect("valid sliver");

        let result = clip_spans_to_visible_frame(&[partial, offscreen], visible, primary_height);
        assert_eq!(
            result,
            vec![Rect {
                x: 280.0,
                y: 762.0,
                width: 20.0,
                height: 18.0,
            }]
        );

        assert!(
            clip_spans_to_visible_frame(&[sliver], visible, primary_height).is_empty(),
            "1pt sliver should be dropped"
        );
    }

    #[test]
    fn detects_wrapped_lines_and_merges_same_line_segments() {
        let line1_a = Rect::from_cg(10.0, 100.0, 20.0, 16.0).expect("rect");
        let line1_b = Rect::from_cg(30.0, 100.0, 25.0, 16.0).expect("rect");
        let line2 = Rect::from_cg(10.0, 82.0, 40.0, 16.0).expect("rect");
        let wrapped_union = line1_a.union(line2);

        assert!(!lines_are_vertically_separated(line1_a, line1_b));
        assert!(lines_are_vertically_separated(line1_a, line2));
        assert!(is_wrapped_rect(wrapped_union, line1_a));
        assert!(!is_wrapped_rect(line1_a.union(line1_b), line1_a));

        let merged = merge_same_line_rects(vec![line1_a, line1_b, line2]);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0], line1_a.union(line1_b));
        assert_eq!(merged[1], line2);
    }

    #[test]
    fn clamps_utf16_boundary_off_surrogate_pair() {
        let units: Vec<u16> = "a😀b".encode_utf16().collect();
        assert_eq!(units.len(), 4);
        assert_eq!(clamp_utf16_boundary(&units, 0), 0);
        assert_eq!(clamp_utf16_boundary(&units, 1), 1);
        assert_eq!(clamp_utf16_boundary(&units, 2), 1);
        assert_eq!(clamp_utf16_boundary(&units, 3), 3);
        assert_eq!(clamp_utf16_boundary(&units, 10), 4);
    }

    #[test]
    fn maps_slack_editor_offsets_across_blank_lines() {
        let lengths = vec![2, 0, 3];
        let span = RangeSpan {
            start_utf16: 4,
            end_utf16: 7,
        };
        assert_eq!(
            map_span_for_range_api(
                span,
                &BoundsOffsetMode::SlackEditor {
                    paragraph_lengths: lengths,
                },
            ),
            Some((3, 6))
        );
        assert_eq!(
            map_span_for_range_api(span, &BoundsOffsetMode::Utf16),
            Some((4, 7))
        );
    }
}
