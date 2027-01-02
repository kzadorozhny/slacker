//! Tier 1 CoreText headless UI-lint tests for [`slacker_ui::FixPanelView`].

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use nsh_core::{
    AccessibilityRole, MountBatch, MountItem, ViewKind,
    platform::{ColorScheme, Os},
};
use nsh_engine::{EngineConfig, HostChannel, Root};
use nsh_platform_macos::CoreTextEngine;
use nsh_testing::{Headless, Screen};
use slacker_test::{
    Fixture, FixtureContent, FixtureSurface, LAYOUT_TOLERANCE, LayoutLintOptions, WCAG_AA_NORMAL,
    accessibility_tree, assert_clean_layout, assert_icon_button_tooltips, assert_labeled_controls,
    assert_text_contrast, assert_theme_differs, contrast_ratio, find_accessibility_node,
    find_fixture, find_layout_node, fixtures_for_surface, format_batch_trace, long_scrolling_text,
    measure_work, set_color_scheme, start_core_text, start_core_text_desktop_manual_clock,
    trace_batches, viewport,
};
use slacker_ui::{
    DEFAULT_UI_FONT_SIZE, DictionaryChoicesContent, FIX_PANEL_EVENT_SHOW,
    FIX_PANEL_EVENT_STEP_CHOICE, FIX_PANEL_EVENT_STEP_VARIANT, FIX_PANEL_EVENT_TRIGGER_ACTION,
    FIX_PANEL_POST_APPLY, FIX_PANEL_POST_COPY, FIX_PANEL_POST_DISMISS, FIX_PANEL_POST_IGNORE,
    FallbackReason, FixPanelContent, FixPanelPayload, FixPanelView, LoadingContent,
    MAX_DICTIONARY_CHOICES, MAX_PANEL_HEIGHT, MIN_PANEL_HEIGHT, MIN_PANEL_WIDTH, PANEL_WIDTH,
    PanelPlacement, SuggestionBadge, SuggestionContent, SuggestionVariantsContent, UiTypeScale,
    estimate_panel_height, estimate_payload_height, estimate_payload_size, fix_panel_capabilities,
};

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "panel dimensions are small positive point values well within f32 precision"
)]
fn panel_viewport(width: f64, height: f64) -> nsh_core::geometry::Size<nsh_core::geometry::Points> {
    viewport(width as f32, height as f32)
}

fn payload_viewport(
    payload: &FixPanelPayload,
) -> nsh_core::geometry::Size<nsh_core::geometry::Points> {
    let (width, height) = estimate_payload_size(payload);
    panel_viewport(width, height)
}

fn fix_panel_root() -> Root {
    Root::of::<FixPanelView>().capabilities(fix_panel_capabilities())
}

fn fix_panel_fixtures() -> Vec<Fixture> {
    fixtures_for_surface(FixtureSurface::FixPanel)
}

fn fixture_entry(id: &str) -> (FixPanelPayload, PanelPlacement) {
    let fixtures = fix_panel_fixtures();
    let fixture =
        find_fixture(&fixtures, id).unwrap_or_else(|| panic!("expected fix panel fixture {id:?}"));
    match &fixture.content {
        FixtureContent::FixPanel { payload, placement } => (payload.clone(), *placement),
        other => panic!("expected FixPanel payload for {id:?}, got {other:?}"),
    }
}

fn fixture_payload(id: &str) -> FixPanelPayload {
    fixture_entry(id).0
}

fn assert_node_inside(
    inner: &nsh_testing::LayoutNode,
    outer: &nsh_testing::LayoutNode,
    context: &str,
) {
    assert!(
        inner.bounds.left().0 >= outer.bounds.left().0 - LAYOUT_TOLERANCE
            && inner.bounds.right().0 <= outer.bounds.right().0 + LAYOUT_TOLERANCE
            && inner.bounds.top().0 >= outer.bounds.top().0 - LAYOUT_TOLERANCE
            && inner.bounds.bottom().0 <= outer.bounds.bottom().0 + LAYOUT_TOLERANCE,
        "{context}: expected inner {:?} inside outer {:?}",
        inner.bounds,
        outer.bounds
    );
}

fn start_desktop_fix_panel(
    size: nsh_core::geometry::Size<nsh_core::geometry::Points>,
    color_scheme: ColorScheme,
    host: HostChannel,
) -> Headless {
    let mut config = EngineConfig::new(fix_panel_root());
    config.host = host;
    config.ui_sets = vec![nsh_base::registry()];
    config.viewport = size;
    config.environment.os = Os::Web;
    config.environment.idiom = nsh_core::platform::Idiom::Desktop;
    config.environment.color_scheme = color_scheme;
    let mut app = Headless::start_with_text_engine(config, CoreTextEngine::default)
        .expect("headless desktop NSH engine with CoreTextEngine should start");
    app.set_viewport(size)
        .expect("viewport should update to requested size");
    app.first_render()
        .expect("initial CoreText render should complete");
    app
}

fn show_payload(app: &mut Headless, payload: &FixPanelPayload, placement: PanelPlacement) {
    app.send_host_event(
        FIX_PANEL_EVENT_SHOW,
        payload.to_json_with_placement(placement),
    )
    .expect("send fix_panel.show payload");
    let expected = payload.category_label();
    app.wait_for(&expected)
        .unwrap_or_else(|_| panic!("expected updated metadata label {expected:?}"));
}

fn assert_no_scroll_nodes(screen: &Screen, context: &str) {
    let scroll_nodes: Vec<_> = screen
        .layout_nodes()
        .into_iter()
        .filter(|node| node.scroll.is_some())
        .collect();
    assert!(
        scroll_nodes.is_empty(),
        "{context}: expected zero scroll() containers, found {scroll_nodes:?}"
    );
}

fn assert_span_contrast(
    screen: &Screen,
    selector: &str,
    min_ratio: f64,
    context: &str,
) -> (u32, u32) {
    let style = screen
        .span_style(selector)
        .unwrap_or_else(|err| panic!("{context}: failed to read span_style({selector:?}): {err}"));
    let fg = style.color.0;
    let bg = style
        .background
        .as_ref()
        .unwrap_or_else(|| panic!("{context}: span {selector:?} is missing tint background"))
        .color
        .0;
    let ratio = contrast_ratio(fg, bg);
    assert!(
        ratio >= min_ratio,
        "{context}: contrast ratio {ratio:.2}:1 below {min_ratio:.2}:1 for {selector:?} (#{fg:08x} on #{bg:08x})"
    );
    (fg, bg)
}

fn assert_font_size(screen: &Screen, selector: &str, expected: f32, label: &str) {
    let actual = screen
        .span_style(selector)
        .unwrap_or_else(|err| panic!("failed to read span_style({selector:?}): {err}"))
        .font_size
        .0;
    assert!(
        (actual - expected).abs() <= LAYOUT_TOLERANCE,
        "{label}: expected {expected}pt, got {actual}pt"
    );
}

fn assert_control_hit_height(screen: &Screen, test_id: &str, min_height: f32, label: &str) {
    let nodes = screen.layout_nodes();
    let node = find_layout_node(&nodes, test_id);
    assert!(
        node.bounds.size.height.0 + LAYOUT_TOLERANCE >= min_height,
        "{label}: expected hit height >= {min_height}pt, got {}pt",
        node.bounds.size.height.0
    );
}

fn single_line_row_height_for(scale: UiTypeScale) -> f32 {
    scale
        .control_height()
        .max((scale.body() * 1.4).ceil() + 8.0)
}

fn is_subsequence(needle: &str, haystack: &str) -> bool {
    let mut hay = haystack.chars();
    needle
        .chars()
        .all(|ch| hay.by_ref().any(|candidate| candidate == ch))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowHeight {
    SingleLine,
    Multiline,
}

fn assert_ignore_button_geometry(
    ignore: &nsh_testing::LayoutNode,
    row: &nsh_testing::LayoutNode,
    expected_square: f32,
    row_height: RowHeight,
    context: &str,
) {
    let width = ignore.bounds.size.width.0;
    let height = ignore.bounds.size.height.0;
    assert!(
        (width - expected_square).abs() <= 1.0,
        "{context}: Ignore width ({width}pt) must match single-line row height ({expected_square}pt)"
    );
    match row_height {
        RowHeight::Multiline => {
            assert!(
                row.bounds.size.height.0 > expected_square + 4.0,
                "{context}: expected multiline row taller than single-line height ({expected_square}pt), got {}pt",
                row.bounds.size.height.0
            );
            assert!(
                (height - row.bounds.size.height.0).abs() <= 1.0,
                "{context}: multiline Ignore height ({height}pt) must stretch to full row height ({}pt)",
                row.bounds.size.height.0
            );
        }
        RowHeight::SingleLine => {
            assert!(
                (height - expected_square).abs() <= 1.0,
                "{context}: single-line Ignore height ({height}pt) must match single-line row height ({expected_square}pt)"
            );
            assert!(
                (width - height).abs() <= 1.0,
                "{context}: single-line Ignore hit area must be square ({width}pt x {height}pt)"
            );
        }
    }
}

fn choice_text_start_x(nodes: &[nsh_testing::LayoutNode], idx: usize, context: &str) -> f32 {
    let choice_btn = find_layout_node(nodes, &format!("fix-panel-choice-{idx}"));
    let text_node = nodes
        .iter()
        .find(|n| n.parent == choice_btn.id && n.kind == ViewKind::Text)
        .unwrap_or_else(|| panic!("{context}: missing text child inside fix-panel-choice-{idx}"));
    text_node.bounds.left().0
}

fn assert_dictionary_text_start_aligned(
    nodes: &[nsh_testing::LayoutNode],
    visible_count: usize,
    context: &str,
) {
    assert!(
        visible_count > 0,
        "{context}: expected at least one dictionary choice row"
    );
    let baseline_x = choice_text_start_x(nodes, 0, context);
    for idx in 1..visible_count {
        let row_x = choice_text_start_x(nodes, idx, context);
        assert!(
            (row_x - baseline_x).abs() <= LAYOUT_TOLERANCE,
            "{context}: choice row {idx} text-start x ({row_x}pt) jumped relative to row 0 ({baseline_x}pt)"
        );
    }
}

fn assert_dictionary_band_layout(
    nodes: &[nsh_testing::LayoutNode],
    root: &nsh_testing::LayoutNode,
    body: &nsh_testing::LayoutNode,
    dict: &DictionaryChoicesContent,
    context: &str,
) {
    let visible_count = dict.visible_choices().len();
    assert!(
        (1..=MAX_DICTIONARY_CHOICES).contains(&visible_count),
        "{context}: expected 1..={MAX_DICTIONARY_CHOICES} visible choices, got {visible_count}"
    );
    let mut prev_bottom: Option<f32> = None;
    for idx in 0..visible_count {
        let row = find_layout_node(nodes, &format!("fix-panel-choice-row-{idx}"));
        let choice = find_layout_node(nodes, &format!("fix-panel-choice-{idx}"));
        assert_node_inside(
            row,
            body,
            &format!("{context}: choice row {idx} inside body"),
        );
        assert_node_inside(
            choice,
            row,
            &format!("{context}: choice button {idx} inside row {idx}"),
        );
        if let Some(prev) = prev_bottom {
            assert!(
                row.bounds.top().0 + LAYOUT_TOLERANCE >= prev,
                "{context}: dictionary rows must stack vertically (row {idx} top={} < prev bottom={prev})",
                row.bounds.top().0
            );
        }
        prev_bottom = Some(row.bounds.bottom().0);
    }
    assert_dictionary_text_start_aligned(nodes, visible_count, context);
    assert!(
        nodes
            .iter()
            .all(|n| n.test_id.as_deref() != Some("fix-panel-choice-row-5")),
        "{context}: dictionary rows must cap at {MAX_DICTIONARY_CHOICES}"
    );
    let ignore_count = nodes
        .iter()
        .filter(|n| n.test_id.as_deref() == Some("fix-panel-ignore"))
        .count();
    assert_eq!(
        ignore_count, 1,
        "{context}: dictionary mode must render exactly one Ignore icon button (active row only)"
    );
    let ignore = find_layout_node(nodes, "fix-panel-ignore");
    let active_row = find_layout_node(nodes, "fix-panel-choice-row-0");
    assert_node_inside(
        ignore,
        active_row,
        &format!("{context}: Ignore icon button inside active choice row 0"),
    );
    let expected_square = single_line_row_height_for(UiTypeScale::new(DEFAULT_UI_FONT_SIZE));
    assert_ignore_button_geometry(
        ignore,
        active_row,
        expected_square,
        RowHeight::SingleLine,
        context,
    );
    assert!(
        ignore.bounds.right().0 >= root.bounds.right().0 - 24.0,
        "{context}: Ignore icon button must stay pinned to trailing edge of active row (ignore_right={}, root_right={})",
        ignore.bounds.right().0,
        root.bounds.right().0
    );
}

fn assert_suggestion_band_layout(
    nodes: &[nsh_testing::LayoutNode],
    root: &nsh_testing::LayoutNode,
    body: &nsh_testing::LayoutNode,
    row_height: RowHeight,
    context: &str,
) {
    let row = find_layout_node(nodes, "fix-panel-suggestion-row");
    let apply = find_layout_node(nodes, "fix-panel-apply");
    let ignore = find_layout_node(nodes, "fix-panel-ignore");
    assert_node_inside(row, body, &format!("{context}: suggestion row inside body"));
    assert_node_inside(
        apply,
        row,
        &format!("{context}: apply button inside suggestion row"),
    );
    assert_node_inside(
        ignore,
        row,
        &format!("{context}: Ignore icon button inside suggestion row"),
    );
    assert!(
        ignore.bounds.right().0 >= root.bounds.right().0 - 24.0,
        "{context}: Ignore icon button must stay pinned to trailing edge of suggestion row (ignore_right={}, root_right={})",
        ignore.bounds.right().0,
        root.bounds.right().0
    );
    let expected_square = single_line_row_height_for(UiTypeScale::new(DEFAULT_UI_FONT_SIZE));
    assert_ignore_button_geometry(ignore, row, expected_square, row_height, context);
}

fn assert_band_order(
    screen: &Screen,
    placement: PanelPlacement,
    payload: &FixPanelPayload,
    context: &str,
) {
    let nodes = screen.layout_nodes();
    let root = find_layout_node(&nodes, "fix-panel-root");
    let body = find_layout_node(&nodes, "fix-panel-body");
    let meta = find_layout_node(&nodes, "fix-panel-meta");
    let close = find_layout_node(&nodes, "fix-panel-dismiss");

    match placement {
        PanelPlacement::Below => {
            assert!(
                body.bounds.top().0 < meta.bounds.top().0,
                "{context}: Below placement must render action band above meta band (body={}, meta={})",
                body.bounds.top().0,
                meta.bounds.top().0
            );
        }
        PanelPlacement::Above => {
            assert!(
                meta.bounds.top().0 < body.bounds.top().0,
                "{context}: Above placement must render meta band above action band (meta={}, body={})",
                meta.bounds.top().0,
                body.bounds.top().0
            );
        }
    }

    assert!(
        close.bounds.top().0 >= meta.bounds.top().0 - LAYOUT_TOLERANCE
            && close.bounds.bottom().0 <= meta.bounds.bottom().0 + LAYOUT_TOLERANCE,
        "{context}: Close button must stay inside meta band in both placements (close={:?}, meta={:?})",
        close.bounds,
        meta.bounds
    );
    assert!(
        close.bounds.right().0 >= root.bounds.right().0 - 24.0,
        "{context}: Close button must stay pinned to trailing edge of meta band (close_right={}, root_right={})",
        close.bounds.right().0,
        root.bounds.right().0
    );

    match payload {
        FixPanelPayload::Loading(_) => {
            assert!(
                nodes
                    .iter()
                    .all(|n| n.test_id.as_deref() != Some("fix-panel-ignore")),
                "{context}: Loading mode must hide Ignore icon button"
            );
            assert!(
                nodes
                    .iter()
                    .all(|n| n.test_id.as_deref() != Some("fix-panel-copy")),
                "{context}: Loading mode must hide Copy button"
            );
            assert!(
                nodes
                    .iter()
                    .all(|n| n.test_id.as_deref() != Some("fix-panel-apply")),
                "{context}: Loading mode must hide Apply button"
            );
            let loading = find_layout_node(&nodes, "fix-panel-loading");
            assert_node_inside(
                loading,
                body,
                &format!("{context}: Loading row inside body"),
            );
        }
        FixPanelPayload::Fallback(_) => {
            assert!(
                nodes
                    .iter()
                    .all(|n| n.test_id.as_deref() != Some("fix-panel-ignore")),
                "{context}: Fallback mode must hide Ignore icon button"
            );
            let copy = find_layout_node(&nodes, "fix-panel-copy");
            assert_node_inside(copy, body, &format!("{context}: Copy button inside body"));
        }
        FixPanelPayload::DictionaryChoices(dict) => {
            assert_dictionary_band_layout(&nodes, root, body, dict, context);
        }
        FixPanelPayload::Suggestion(_) => {
            assert_suggestion_band_layout(&nodes, root, body, RowHeight::SingleLine, context);
        }
        FixPanelPayload::SuggestionVariants(_) => {
            assert_suggestion_band_layout(&nodes, root, body, RowHeight::Multiline, context);
        }
    }
}

struct RecordedPosts {
    applied: Arc<Mutex<Vec<SuggestionContent>>>,
    ignored: Arc<Mutex<Vec<SuggestionContent>>>,
    copied: Arc<Mutex<Vec<String>>>,
    dismissed: Arc<Mutex<Vec<Option<SuggestionContent>>>>,
}

fn record_channel_posts(channel: &HostChannel) -> RecordedPosts {
    let applied = Arc::new(Mutex::new(Vec::<SuggestionContent>::new()));
    let ignored = Arc::new(Mutex::new(Vec::<SuggestionContent>::new()));
    let copied = Arc::new(Mutex::new(Vec::<String>::new()));
    let dismissed = Arc::new(Mutex::new(Vec::<Option<SuggestionContent>>::new()));

    let applied_slot = Arc::clone(&applied);
    channel.handle(FIX_PANEL_POST_APPLY, move |call| {
        if let Some(suggestion) = SuggestionContent::from_json(call.data()) {
            applied_slot.lock().expect("applied lock").push(suggestion);
        }
    });
    let ignored_slot = Arc::clone(&ignored);
    channel.handle(FIX_PANEL_POST_IGNORE, move |call| {
        if let Some(suggestion) = SuggestionContent::from_json(call.data()) {
            ignored_slot.lock().expect("ignored lock").push(suggestion);
        }
    });
    let copied_slot = Arc::clone(&copied);
    channel.handle(FIX_PANEL_POST_COPY, move |call| {
        if let Some(value) = call.data().get("text").and_then(serde_json::Value::as_str) {
            copied_slot
                .lock()
                .expect("copied lock")
                .push(value.to_owned());
        }
    });
    let dismissed_slot = Arc::clone(&dismissed);
    channel.handle(FIX_PANEL_POST_DISMISS, move |call| {
        let payload = if call.data().is_null() {
            None
        } else {
            SuggestionContent::from_json(call.data())
        };
        dismissed_slot.lock().expect("dismissed lock").push(payload);
    });

    RecordedPosts {
        applied,
        ignored,
        copied,
        dismissed,
    }
}

fn assert_fixture_contrast(screen: &Screen, payload: &FixPanelPayload, context: &str) {
    assert_text_contrast(
        screen,
        &format!("id:fix-panel-meta >> text:{}", payload.category_label()),
        "id:fix-panel-root",
        WCAG_AA_NORMAL,
        &format!("{context} meta label"),
    );

    match payload {
        FixPanelPayload::DictionaryChoices(dict) => {
            let active_choice = dict.visible_choices().first().map_or("", String::as_str);
            if !dict.original.is_empty() && !is_subsequence(&dict.original, active_choice) {
                assert_span_contrast(
                    screen,
                    "id:fix-panel-original",
                    WCAG_AA_NORMAL,
                    &format!("{context} active choice removed diff span"),
                );
            }
            if !active_choice.is_empty() && !is_subsequence(active_choice, &dict.original) {
                assert_span_contrast(
                    screen,
                    "id:fix-panel-replacement",
                    WCAG_AA_NORMAL,
                    &format!("{context} active choice added diff span"),
                );
            }
            for (idx, choice) in dict.visible_choices().iter().enumerate().skip(1) {
                assert_text_contrast(
                    screen,
                    &format!("id:fix-panel-choice-{idx} >> text:{choice}"),
                    "id:fix-panel-root",
                    WCAG_AA_NORMAL,
                    &format!("{context} inactive choice {idx}"),
                );
            }
            assert_text_contrast(
                screen,
                "id:fix-panel-ignore >> text:⊘",
                "id:fix-panel-choice-row-0",
                WCAG_AA_NORMAL,
                &format!("{context} Ignore on active row"),
            );
        }
        FixPanelPayload::Suggestion(_) | FixPanelPayload::SuggestionVariants(_) => {
            let suggestion = payload
                .active_suggestion(payload.initial_variant_index())
                .expect("active suggestion");
            if !suggestion.original.is_empty() {
                assert_span_contrast(
                    screen,
                    "id:fix-panel-original",
                    WCAG_AA_NORMAL,
                    &format!("{context} removed diff span"),
                );
            }
            if !suggestion.replacement.is_empty() {
                assert_span_contrast(
                    screen,
                    "id:fix-panel-replacement",
                    WCAG_AA_NORMAL,
                    &format!("{context} added diff span"),
                );
            }
            assert_text_contrast(
                screen,
                "id:fix-panel-ignore >> text:⊘",
                "id:fix-panel-root",
                WCAG_AA_NORMAL,
                &format!("{context} Ignore"),
            );
        }
        FixPanelPayload::Loading(loading) => {
            assert_text_contrast(
                screen,
                &format!("id:fix-panel-loading >> text:{}", loading.message),
                "id:fix-panel-root",
                WCAG_AA_NORMAL,
                &format!("{context} loading message"),
            );
        }
        FixPanelPayload::Fallback(fallback) => {
            let snippet_prefix: String = fallback.suggested_text.chars().take(18).collect();
            assert_text_contrast(
                screen,
                &format!("id:fix-panel-body >> text:{snippet_prefix}"),
                "id:fix-panel-root",
                WCAG_AA_NORMAL,
                &format!("{context} fallback body"),
            );
            assert_text_contrast(
                screen,
                "id:fix-panel-copy >> text:Copy",
                "id:fix-panel-copy",
                WCAG_AA_NORMAL,
                &format!("{context} Copy"),
            );
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SteppersVisibility {
    Visible,
    Hidden,
}

fn assert_variant_controls_a11y(
    root_a11y: &slacker_test::A11yNode,
    expected: SteppersVisibility,
    context: &str,
) {
    let has_prev = find_accessibility_node(
        root_a11y,
        AccessibilityRole::Button,
        "Previous suggestion variant",
    )
    .is_some();
    let has_next = find_accessibility_node(
        root_a11y,
        AccessibilityRole::Button,
        "Next suggestion variant",
    )
    .is_some();
    match expected {
        SteppersVisibility::Visible => assert!(
            has_prev && has_next,
            "{context}: expected < / > controls to be visible"
        ),
        SteppersVisibility::Hidden => assert!(
            !has_prev && !has_next,
            "{context}: expected < / > controls to be hidden"
        ),
    }
}

fn assert_button_absent(root_a11y: &slacker_test::A11yNode, label: &str, context: &str) {
    assert!(
        find_accessibility_node(root_a11y, AccessibilityRole::Button, label).is_none(),
        "{context}: must not expose button {label:?}"
    );
}

fn assert_fixture_a11y(screen: &Screen, payload: &FixPanelPayload, context: &str) {
    let root_a11y = accessibility_tree(screen, None).expect("accessibility root should exist");
    assert_labeled_controls(&root_a11y);
    assert!(
        find_accessibility_node(
            &root_a11y,
            AccessibilityRole::Dialog,
            "Slacker fix suggestion"
        )
        .is_some(),
        "{context}: expected Dialog role with label"
    );
    assert!(
        find_accessibility_node(&root_a11y, AccessibilityRole::Button, "Close").is_some(),
        "{context}: expected Close button in a11y tree"
    );

    match payload {
        FixPanelPayload::DictionaryChoices(dict) => {
            for choice in dict.visible_choices() {
                let label = format!("Apply \"{choice}\"");
                assert!(
                    find_accessibility_node(&root_a11y, AccessibilityRole::Button, &label)
                        .is_some(),
                    "{context}: expected dictionary pill {label:?}"
                );
            }
            assert!(
                find_accessibility_node(&root_a11y, AccessibilityRole::Button, "Ignore suggestion")
                    .is_some(),
                "{context}: expected Ignore button"
            );
            assert_variant_controls_a11y(&root_a11y, SteppersVisibility::Hidden, context);
        }
        FixPanelPayload::Suggestion(_) | FixPanelPayload::SuggestionVariants(_) => {
            assert!(
                find_accessibility_node(
                    &root_a11y,
                    AccessibilityRole::Button,
                    "Apply suggested fix"
                )
                .is_some(),
                "{context}: expected clickable Apply button"
            );
            assert!(
                find_accessibility_node(&root_a11y, AccessibilityRole::Button, "Ignore suggestion")
                    .is_some(),
                "{context}: expected Ignore button"
            );
            let steppers = if payload.has_multiple_variants() {
                SteppersVisibility::Visible
            } else {
                SteppersVisibility::Hidden
            };
            assert_variant_controls_a11y(&root_a11y, steppers, context);
        }
        FixPanelPayload::Loading(_) => {
            for label in [
                "Apply suggested fix",
                "Ignore suggestion",
                "Copy suggested fix",
            ] {
                assert_button_absent(&root_a11y, label, context);
            }
            assert_variant_controls_a11y(&root_a11y, SteppersVisibility::Hidden, context);
        }
        FixPanelPayload::Fallback(_) => {
            assert!(
                find_accessibility_node(
                    &root_a11y,
                    AccessibilityRole::Button,
                    "Copy suggested fix"
                )
                .is_some(),
                "{context}: expected Copy button"
            );
            assert!(
                find_accessibility_node(
                    &root_a11y,
                    AccessibilityRole::Button,
                    "Apply suggested fix"
                )
                .is_none(),
                "{context}: fallback preview must not expose Apply button"
            );
        }
    }
}

#[test]
fn fix_panel_all_fixtures_pass_zero_scroll_layout_a11y_and_contrast() {
    let fixtures = fix_panel_fixtures();
    assert_eq!(
        fixtures.len(),
        19,
        "expected full 19-fixture fix panel matrix, got {}",
        fixtures.len()
    );

    for scheme in [ColorScheme::Light, ColorScheme::Dark] {
        for fixture in &fixtures {
            let FixtureContent::FixPanel {
                ref payload,
                placement,
            } = fixture.content
            else {
                panic!("expected FixPanel content for {}", fixture.id);
            };
            let (width, height) = estimate_payload_size(payload);
            assert!(
                (MIN_PANEL_WIDTH..=PANEL_WIDTH).contains(&width),
                "{}: width {width} outside [{MIN_PANEL_WIDTH}, {PANEL_WIDTH}]",
                fixture.id
            );
            assert!(
                (MIN_PANEL_HEIGHT..=MAX_PANEL_HEIGHT).contains(&height),
                "{}: height {height} outside [{MIN_PANEL_HEIGHT}, {MAX_PANEL_HEIGHT}]",
                fixture.id
            );
            let size = panel_viewport(width, height);
            let channel = HostChannel::new();
            channel
                .send(
                    FIX_PANEL_EVENT_SHOW,
                    payload.to_json_with_placement(placement),
                )
                .expect("send fixture show event");

            let context = format!("{} ({scheme:?})", fixture.id);
            let mut app = start_core_text(fix_panel_root(), size, scheme, channel);
            let expected_label = payload.category_label();
            app.wait_for(&expected_label)
                .unwrap_or_else(|_| panic!("{context}: label {expected_label:?} not rendered"));

            assert_no_scroll_nodes(app.screen(), &context);
            assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());
            assert!(
                !app.shows("Dismiss"),
                "{context}: legacy Dismiss text button must be removed"
            );
            assert_band_order(app.screen(), placement, payload, &context);
            assert_fixture_a11y(app.screen(), payload, &context);
            assert_fixture_contrast(app.screen(), payload, &context);

            let scale = UiTypeScale::new(DEFAULT_UI_FONT_SIZE);
            assert_control_hit_height(
                app.screen(),
                "fix-panel-dismiss",
                scale.control_height(),
                &format!("{context} Close button"),
            );
            if !payload.is_fallback() && !payload.is_loading() {
                assert_control_hit_height(
                    app.screen(),
                    "fix-panel-ignore",
                    scale.control_height(),
                    &format!("{context} Ignore button"),
                );
            }
        }
    }
}

fn assert_fallback_type_scale(screen: &Screen, scale: UiTypeScale) {
    assert_font_size(
        screen,
        "id:fix-panel-meta >> text:Large rewrite (42%)",
        scale.meta(),
        "fallback meta label",
    );
    assert_font_size(
        screen,
        "id:fix-panel-body >> text:A substantially rewritten message.",
        scale.body(),
        "fallback preview",
    );
    assert_font_size(
        screen,
        "id:fix-panel-copy >> text:Copy",
        scale.secondary(),
        "Copy label",
    );
    assert_font_size(
        screen,
        "id:fix-panel-dismiss >> text:×",
        scale.body(),
        "Close glyph",
    );
    assert_control_hit_height(
        screen,
        "fix-panel-copy",
        scale.control_height(),
        "Copy button height",
    );
}

fn assert_variants_type_scale(screen: &Screen, scale: UiTypeScale) {
    assert_font_size(
        screen,
        "id:fix-panel-original",
        scale.body(),
        "diff removed span",
    );
    assert_font_size(
        screen,
        "id:fix-panel-replacement",
        scale.body(),
        "diff added span",
    );
    assert_font_size(
        screen,
        "id:fix-panel-prev-variant >> text:<",
        scale.body(),
        "prev glyph",
    );
    assert_font_size(
        screen,
        "id:fix-panel-next-variant >> text:>",
        scale.body(),
        "next glyph",
    );
    assert_control_hit_height(
        screen,
        "fix-panel-prev-variant",
        scale.control_height(),
        "prev button hit height",
    );
    assert_control_hit_height(
        screen,
        "fix-panel-next-variant",
        scale.control_height(),
        "next button hit height",
    );
}

#[test]
fn fix_panel_uses_default_16pt_ui_type_scale_across_modes() {
    let scale = UiTypeScale::new(DEFAULT_UI_FONT_SIZE);

    let fallback = fixture_payload("fix-panel-large-rewrite-pct");
    let ch = HostChannel::new();
    ch.send(FIX_PANEL_EVENT_SHOW, fallback.to_json())
        .expect("send fallback payload");
    let mut app = start_core_text(
        fix_panel_root(),
        payload_viewport(&fallback),
        ColorScheme::Light,
        ch,
    );
    app.wait_for("Large rewrite (42%)")
        .expect("fallback rendered");
    assert_fallback_type_scale(app.screen(), scale);

    let dict = fixture_payload("fix-panel-dictionary-choices");
    let dict_size = payload_viewport(&dict);
    app.set_viewport(dict_size).expect("set dict viewport");
    show_payload(&mut app, &dict, PanelPlacement::Below);
    assert_font_size(
        app.screen(),
        "id:fix-panel-choice-0 >> id:fix-panel-original",
        scale.body(),
        "active dictionary choice removed diff span",
    );
    assert_font_size(
        app.screen(),
        "id:fix-panel-choice-0 >> id:fix-panel-replacement",
        scale.body(),
        "active dictionary choice added diff span",
    );
    assert_font_size(
        app.screen(),
        "id:fix-panel-choice-1 >> text:ten",
        scale.body(),
        "inactive dictionary choice text",
    );
    assert_font_size(
        app.screen(),
        "id:fix-panel-ignore >> text:⊘",
        scale.body(),
        "Ignore glyph",
    );
    assert_control_hit_height(
        app.screen(),
        "fix-panel-choice-0",
        scale.control_height(),
        "pill hit height",
    );
    assert_control_hit_height(
        app.screen(),
        "fix-panel-ignore",
        scale.control_height(),
        "Ignore hit height",
    );

    let variants = fixture_payload("fix-panel-suggestion-variants");
    app.set_viewport(payload_viewport(&variants))
        .expect("set variants viewport");
    show_payload(&mut app, &variants, PanelPlacement::Below);
    assert_variants_type_scale(app.screen(), scale);
}

#[test]
fn fix_panel_theme_tokens_differ_across_light_and_dark() {
    let rewrite = fixture_payload("fix-panel-ai-rewrite");
    let ch = HostChannel::new();
    ch.send(FIX_PANEL_EVENT_SHOW, rewrite.to_json())
        .expect("send ai rewrite");
    let mut app = start_core_text(
        fix_panel_root(),
        payload_viewport(&rewrite),
        ColorScheme::Light,
        ch,
    );
    app.wait_for("AI Rewrite").expect("ai rewrite rendered");

    let light_popover = app
        .screen()
        .view_style("id:fix-panel-root")
        .expect("read root style")
        .and_then(|s| s.background_color)
        .expect("root bg");
    let (light_rem_text, light_rem_fill) = assert_span_contrast(
        app.screen(),
        "id:fix-panel-original",
        WCAG_AA_NORMAL,
        "Light removed diff",
    );
    let (light_add_text, light_add_fill) = assert_span_contrast(
        app.screen(),
        "id:fix-panel-replacement",
        WCAG_AA_NORMAL,
        "Light added diff",
    );

    let ((), switch_work) = measure_work(&mut app, |app| {
        set_color_scheme(app, ColorScheme::Dark);
    });
    assert!(
        switch_work.commits > 0,
        "expected Light->Dark switch to commit updates: {switch_work:?}"
    );
    assert_eq!(
        switch_work.text_measures, 0,
        "expected Light->Dark switch not to re-measure unchanged text: {switch_work:?}"
    );

    let dark_popover = app
        .screen()
        .view_style("id:fix-panel-root")
        .expect("read dark root style")
        .and_then(|s| s.background_color)
        .expect("dark root bg");
    let (dark_rem_text, dark_rem_fill) = assert_span_contrast(
        app.screen(),
        "id:fix-panel-original",
        WCAG_AA_NORMAL,
        "Dark removed diff",
    );
    let (dark_add_text, dark_add_fill) = assert_span_contrast(
        app.screen(),
        "id:fix-panel-replacement",
        WCAG_AA_NORMAL,
        "Dark added diff",
    );

    assert_theme_differs(light_popover, dark_popover, "popover background");
    assert_theme_differs(light_rem_text, dark_rem_text, "diff removed fg");
    assert_theme_differs(light_rem_fill, dark_rem_fill, "diff removed bg");
    assert_theme_differs(light_add_text, dark_add_text, "diff added fg");
    assert_theme_differs(light_add_fill, dark_add_fill, "diff added bg");

    assert_dictionary_theme_differs(&mut app);
}

fn assert_dictionary_theme_differs(app: &mut Headless) {
    let dict = fixture_payload("fix-panel-dictionary-choices");
    app.set_viewport(payload_viewport(&dict))
        .expect("set dict viewport");
    show_payload(app, &dict, PanelPlacement::Above);
    let dark_active_row_bg = app
        .screen()
        .view_style("id:fix-panel-choice-row-0")
        .expect("read dark active row style")
        .and_then(|s| s.background_color)
        .expect("dark active row bg");
    let (dark_inactive_text, _) = assert_text_contrast(
        app.screen(),
        "id:fix-panel-choice-1 >> text:ten",
        "id:fix-panel-root",
        WCAG_AA_NORMAL,
        "Dark inactive choice",
    );
    set_color_scheme(app, ColorScheme::Light);
    let light_active_row_bg = app
        .screen()
        .view_style("id:fix-panel-choice-row-0")
        .expect("read light active row style")
        .and_then(|s| s.background_color)
        .expect("light active row bg");
    let (light_inactive_text, _) = assert_text_contrast(
        app.screen(),
        "id:fix-panel-choice-1 >> text:ten",
        "id:fix-panel-root",
        WCAG_AA_NORMAL,
        "Light inactive choice",
    );
    assert_theme_differs(
        light_active_row_bg,
        dark_active_row_bg,
        "active choice row bg",
    );
    assert_theme_differs(
        light_inactive_text,
        dark_inactive_text,
        "inactive choice fg",
    );
}

fn assert_active_dictionary_row(
    screen: &Screen,
    active_idx: usize,
    original: &str,
    visible_choices: &[String],
    context: &str,
) {
    let nodes = screen.layout_nodes();
    let expected_square = single_line_row_height_for(UiTypeScale::new(DEFAULT_UI_FONT_SIZE));
    assert_dictionary_text_start_aligned(&nodes, visible_choices.len(), context);
    for (idx, choice) in visible_choices.iter().enumerate() {
        let row_id = format!("fix-panel-choice-row-{idx}");
        let bg = screen
            .view_style(&format!("id:{row_id}"))
            .expect("read choice row style")
            .and_then(|s| s.background_color);
        if idx == active_idx {
            assert!(
                bg.is_some(),
                "{context}: active choice row {idx} must have highlight background"
            );
            let row = find_layout_node(&nodes, &row_id);
            let ignore = find_layout_node(&nodes, "fix-panel-ignore");
            assert_node_inside(
                ignore,
                row,
                &format!("{context}: Ignore inside active row {idx}"),
            );
            assert_ignore_button_geometry(
                ignore,
                row,
                expected_square,
                RowHeight::SingleLine,
                &format!("{context}: active row {idx}"),
            );
            let expects_removed = !original.is_empty() && !is_subsequence(original, choice);
            let expects_added = !choice.is_empty() && !is_subsequence(choice, original);
            assert_eq!(
                screen
                    .span_style(&format!(
                        "id:fix-panel-choice-{idx} >> id:fix-panel-original"
                    ))
                    .is_ok(),
                expects_removed,
                "{context}: active choice {idx} ({original:?} -> {choice:?}) removed span presence mismatch"
            );
            assert_eq!(
                screen
                    .span_style(&format!(
                        "id:fix-panel-choice-{idx} >> id:fix-panel-replacement"
                    ))
                    .is_ok(),
                expects_added,
                "{context}: active choice {idx} ({original:?} -> {choice:?}) added span presence mismatch"
            );
        } else {
            assert!(
                bg.is_none(),
                "{context}: inactive choice row {idx} must not have highlight background, got {bg:?}"
            );
            assert!(
                screen
                    .span_style(&format!(
                        "id:fix-panel-choice-{idx} >> id:fix-panel-original"
                    ))
                    .is_err(),
                "{context}: inactive choice {idx} must not render original diff span"
            );
            assert!(
                screen
                    .span_style(&format!(
                        "id:fix-panel-choice-{idx} >> id:fix-panel-replacement"
                    ))
                    .is_err(),
                "{context}: inactive choice {idx} must not render replacement diff span"
            );
            assert!(
                screen
                    .span_style(&format!("id:fix-panel-choice-{idx} >> text:{choice}"))
                    .is_ok(),
                "{context}: inactive choice {idx} must render plain word {choice:?}"
            );
        }
    }
    let ignore_count = nodes
        .iter()
        .filter(|n| n.test_id.as_deref() == Some("fix-panel-ignore"))
        .count();
    assert_eq!(
        ignore_count, 1,
        "{context}: expected exactly one Ignore icon button"
    );
}

#[test]
fn fix_panel_dictionary_rows_hover_apply_ignore_dismiss_and_cap_at_five() {
    let channel = HostChannel::new();
    let posts = record_channel_posts(&channel);

    let dict_payload = fixture_payload("fix-panel-dictionary-choices-capped");
    let FixPanelPayload::DictionaryChoices(ref dict) = dict_payload else {
        panic!("expected DictionaryChoices");
    };
    channel
        .send(FIX_PANEL_EVENT_SHOW, dict_payload.to_json())
        .expect("send capped dictionary payload");

    let mut app =
        start_desktop_fix_panel(payload_viewport(&dict_payload), ColorScheme::Light, channel);
    app.wait_for(&dict_payload.category_label())
        .expect("dictionary card rendered");
    assert_no_scroll_nodes(app.screen(), "capped dictionary");
    assert_band_order(
        app.screen(),
        PanelPlacement::Above,
        &dict_payload,
        "capped dictionary default above",
    );
    assert_active_dictionary_row(
        app.screen(),
        0,
        &dict.original,
        dict.visible_choices(),
        "capped dictionary initial",
    );

    // Hovering row 1 moves active highlight, inline diff, and Ignore icon to row 1
    // without rebuilding the other dictionary choice rows.
    let ((), hover_work) = measure_work(&mut app, |app| {
        app.hover("id:fix-panel-choice-row-1")
            .expect("hover second dictionary row");
    });
    assert_eq!(
        hover_work.commits, 1,
        "dictionary hover must commit in a single frame: {hover_work:?}"
    );
    assert!(
        hover_work.mount_items <= 24,
        "dictionary hover must update only the two affected rows: {hover_work:?}"
    );
    assert_active_dictionary_row(
        app.screen(),
        1,
        &dict.original,
        dict.visible_choices(),
        "capped dictionary after hover row 1",
    );
    assert!(
        posts.applied.lock().expect("applied lock").is_empty()
            && posts.dismissed.lock().expect("dismissed lock").is_empty(),
        "hovering a dictionary row must not apply or dismiss"
    );

    assert_choice_cap_and_no_steppers(app.screen());

    let expected_choice = dict.suggestion_for_choice(2).expect("choice 2");
    app.press("id:fix-panel-choice-2")
        .expect("press third dictionary row");
    app.wait_until("apply arrives", Duration::from_secs(1), |_| {
        !posts.applied.lock().expect("applied lock").is_empty()
    })
    .expect("fix_panel.apply should arrive");
    assert_eq!(
        *posts.applied.lock().expect("applied lock"),
        vec![expected_choice]
    );

    app.press("role:button[Ignore suggestion]")
        .expect("press Ignore");
    app.wait_until("ignore arrives", Duration::from_secs(1), |_| {
        !posts.ignored.lock().expect("ignored lock").is_empty()
    })
    .expect("fix_panel.ignore should arrive");
    assert_eq!(
        *posts.ignored.lock().expect("ignored lock"),
        vec![dict.primary_suggestion()]
    );

    app.press("role:button[Close]").expect("press Close");
    app.wait_until("dismiss arrives", Duration::from_secs(1), |_| {
        !posts.dismissed.lock().expect("dismissed lock").is_empty()
    })
    .expect("fix_panel.dismiss should arrive");
    assert_eq!(
        posts.ignored.lock().expect("ignored lock").len(),
        1,
        "Close must not emit an extra ignore signal"
    );
    assert_eq!(
        *posts.dismissed.lock().expect("dismissed lock"),
        vec![Some(dict.primary_suggestion())]
    );
}

fn assert_choice_cap_and_no_steppers(screen: &Screen) {
    let nodes = screen.layout_nodes();
    for idx in 0..MAX_DICTIONARY_CHOICES {
        assert!(
            nodes
                .iter()
                .any(|n| n.test_id.as_deref() == Some(&format!("fix-panel-choice-{idx}"))),
            "expected choice fix-panel-choice-{idx}"
        );
    }
    assert!(
        nodes
            .iter()
            .all(|n| n.test_id.as_deref() != Some("fix-panel-choice-5")),
        "must cap visible dictionary choices at {MAX_DICTIONARY_CHOICES}"
    );
    assert!(
        nodes.iter().all(|n| {
            !matches!(
                n.test_id.as_deref(),
                Some("fix-panel-prev-variant" | "fix-panel-next-variant")
            )
        }),
        "dictionary mode must hide < / >"
    );
}

fn assert_truncated_fallback_copy_and_no_hover(app: &mut Headless, posts: &RecordedPosts) {
    let truncated = fixture_payload("fix-panel-long-truncated");
    let full_text = long_scrolling_text();
    app.set_viewport(payload_viewport(&truncated))
        .expect("set truncated viewport");
    let ((), transition_work) = measure_work(app, |app| {
        show_payload(app, &truncated, PanelPlacement::Below);
    });
    assert!(
        transition_work.commits > 0 && transition_work.mount_items > 0,
        "expected mode transition to commit updates: {transition_work:?}"
    );
    assert_no_scroll_nodes(app.screen(), "long truncated fallback");

    let before_body_style = app.screen().view_style("id:fix-panel-body").ok().flatten();
    app.hover("id:fix-panel-body")
        .expect("hover fallback body should succeed");
    let after_body_style = app.screen().view_style("id:fix-panel-body").ok().flatten();
    assert_eq!(
        before_body_style, after_body_style,
        "fallback preview hover must not change surface style"
    );
    let applied_before = posts.applied.lock().expect("applied lock").len();
    let _ = app.press("id:fix-panel-body");
    assert_eq!(
        posts.applied.lock().expect("applied lock").len(),
        applied_before,
        "clicking fallback preview must not post fix_panel.apply"
    );

    app.press("role:button[Copy suggested fix]")
        .expect("press Copy button");
    app.wait_until("copy arrives", Duration::from_secs(1), |_| {
        !posts.copied.lock().expect("copied lock").is_empty()
    })
    .expect("fix_panel.copy should arrive");
    assert_eq!(
        *posts.copied.lock().expect("copied lock"),
        vec![full_text],
        "Copy must post the FULL suggested_text even when snippet is truncated"
    );

    app.press("role:button[Close]").expect("press Close");
    app.wait_until("dismiss arrives", Duration::from_secs(1), |_| {
        !posts.dismissed.lock().expect("dismissed lock").is_empty()
    })
    .expect("fix_panel.dismiss should arrive");
    assert_eq!(
        *posts.dismissed.lock().expect("dismissed lock"),
        vec![None],
        "fallback Close posts null payload"
    );
}

fn assert_single_word_diff_spans(screen: &Screen) {
    assert!(
        screen
            .span_style("id:fix-panel-apply >> id:fix-panel-original")
            .is_ok(),
        "single-word original diff span must render inside fix-panel-apply"
    );
    assert!(
        screen
            .span_style("id:fix-panel-apply >> id:fix-panel-replacement")
            .is_ok(),
        "single-word replacement diff span must render inside fix-panel-apply"
    );
    assert!(
        screen.span_style("id:fix-panel-apply >> text:the").is_err()
            && screen
                .span_style("id:fix-panel-apply >> text:teh the")
                .is_err(),
        "single-word replacement \"teh\" -> \"the\" must use letter-level diff spans, not whole-word spans"
    );
    assert!(
        screen.span_style("id:fix-panel-apply >> text:t").is_ok()
            && screen.span_style("id:fix-panel-apply >> text:h").is_ok()
            && screen.texts().contains(&"tehe"),
        "single-word letter-level diff for \"teh\" -> \"the\" must render \"t\" + -\"e\" + \"h\" + +\"e\" (\"tehe\"), got {:?}",
        screen.texts()
    );
}

#[test]
fn fix_panel_suggestion_click_to_apply_and_fallback_copy_full_text() {
    let channel = HostChannel::new();
    let posts = record_channel_posts(&channel);

    let replace = fixture_payload("fix-panel-suggestion-replace");
    channel
        .send(FIX_PANEL_EVENT_SHOW, replace.to_json())
        .expect("send replace payload");

    let mut app = start_desktop_fix_panel(payload_viewport(&replace), ColorScheme::Light, channel);
    app.wait_for("Spelling").expect("replace card rendered");
    assert!(
        !app.shows("teh → the"),
        "single-word replacement must render inline word diff, not arrow syntax: {:?}",
        app.screen().texts()
    );
    assert!(
        !app.shows("Apply") && !app.shows("Dismiss"),
        "no separate Apply/Dismiss text buttons"
    );
    // Omitted placement defaults to PanelPlacement::Above.
    assert_band_order(
        app.screen(),
        PanelPlacement::Above,
        &replace,
        "replace default above",
    );
    assert_single_word_diff_spans(app.screen());

    // Switching placement to Below inverts band order cleanly.
    show_payload(&mut app, &replace, PanelPlacement::Below);
    assert_band_order(
        app.screen(),
        PanelPlacement::Below,
        &replace,
        "replace below",
    );

    let resting_row = app
        .screen()
        .view_style("id:fix-panel-suggestion-row")
        .expect("read resting suggestion row style")
        .expect("suggestion row style present");
    app.hover("id:fix-panel-apply")
        .expect("hover clickable suggestion diff");
    let hovered_row = app
        .screen()
        .view_style("id:fix-panel-suggestion-row")
        .expect("read hovered suggestion row style")
        .expect("hovered suggestion row style present");
    assert_ne!(
        hovered_row.background_color, resting_row.background_color,
        "expected clickable suggestion row hover highlight to change background"
    );

    app.press("id:fix-panel-apply")
        .expect("click suggestion row to apply");
    app.wait_until("apply arrives", Duration::from_secs(1), |_| {
        !posts.applied.lock().expect("applied lock").is_empty()
    })
    .expect("fix_panel.apply should arrive");
    assert_eq!(
        posts.applied.lock().expect("applied lock")[0],
        replace.active_suggestion(0).expect("replace suggestion")
    );

    let insert = fixture_payload("fix-panel-suggestion-insert");
    app.set_viewport(payload_viewport(&insert))
        .expect("set insert viewport");
    show_payload(&mut app, &insert, PanelPlacement::Below);
    assert!(
        app.screen()
            .layout_nodes()
            .iter()
            .all(|n| n.test_id.as_deref() != Some("fix-panel-original")),
        "pure insertion must omit removed span"
    );
    let delete = fixture_payload("fix-panel-suggestion-delete");
    app.set_viewport(payload_viewport(&delete))
        .expect("set delete viewport");
    show_payload(&mut app, &delete, PanelPlacement::Below);
    assert!(
        app.screen()
            .layout_nodes()
            .iter()
            .all(|n| n.test_id.as_deref() != Some("fix-panel-replacement")),
        "pure deletion must omit added span"
    );

    assert_truncated_fallback_copy_and_no_hover(&mut app, &posts);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ControlState {
    Enabled,
    Disabled,
}

fn assert_stepper_states(
    screen: &Screen,
    prev_state: ControlState,
    next_state: ControlState,
    ctx: &str,
) {
    let a11y = accessibility_tree(screen, None).expect("a11y tree");
    let prev = find_accessibility_node(
        &a11y,
        AccessibilityRole::Button,
        "Previous suggestion variant",
    )
    .expect("prev button");
    let next = find_accessibility_node(&a11y, AccessibilityRole::Button, "Next suggestion variant")
        .expect("next button");
    assert_eq!(
        prev.disabled,
        prev_state == ControlState::Disabled,
        "{ctx}: prev state mismatch"
    );
    assert_eq!(
        next.disabled,
        next_state == ControlState::Disabled,
        "{ctx}: next state mismatch"
    );
}

#[test]
fn fix_panel_variant_cycling_bounds_apply_and_reset_on_show() {
    let channel = HostChannel::new();
    let posts = record_channel_posts(&channel);

    let variants_payload = fixture_payload("fix-panel-suggestion-variants");
    let FixPanelPayload::SuggestionVariants(ref group) = variants_payload else {
        panic!("expected SuggestionVariants");
    };
    assert_eq!(group.variants.len(), 3);

    channel
        .send(FIX_PANEL_EVENT_SHOW, variants_payload.to_json())
        .expect("send variants payload");

    let mut app = start_core_text(
        fix_panel_root(),
        payload_viewport(&variants_payload),
        ColorScheme::Light,
        channel,
    );
    app.wait_until("variant 0 diff shown", Duration::from_secs(1), |s| {
        s.texts().iter().any(|t| t.contains("review"))
    })
    .expect("variant 0 diff shown");
    assert_stepper_states(
        app.screen(),
        ControlState::Disabled,
        ControlState::Enabled,
        "index 0",
    );

    let ((), step_work) = measure_work(&mut app, |app| {
        app.press("id:fix-panel-next-variant")
            .expect("press next variant");
        app.wait_until("variant 1 diff shown", Duration::from_secs(1), |s| {
            s.texts().iter().any(|t| t.contains("Can we meet"))
        })
        .expect("variant 1 diff shown");
    });
    assert!(
        step_work.commits > 0,
        "variant step should commit update: {step_work:?}"
    );
    assert!(
        posts.applied.lock().expect("applied lock").is_empty()
            && posts.dismissed.lock().expect("dismissed lock").is_empty(),
        "stepping variants must not post host events"
    );

    app.press("id:fix-panel-next-variant")
        .expect("press next variant again");
    app.wait_until("variant 2 diff shown", Duration::from_secs(1), |s| {
        s.texts().iter().any(|t| t.contains("I suggest"))
    })
    .expect("variant 2 diff shown");
    assert_stepper_states(
        app.screen(),
        ControlState::Enabled,
        ControlState::Disabled,
        "last index (no wrap)",
    );

    app.press("id:fix-panel-apply")
        .expect("apply active variant 2");
    app.wait_until("apply variant 2", Duration::from_secs(1), |_| {
        !posts.applied.lock().expect("applied lock").is_empty()
    })
    .expect("fix_panel.apply for variant 2 should arrive");
    assert_eq!(
        *posts.applied.lock().expect("applied lock"),
        vec![group.variants[2].clone()]
    );

    // Re-sending the same SuggestionVariants payload resets active variant to initial_index (0)
    app.send_host_event(FIX_PANEL_EVENT_SHOW, variants_payload.to_json())
        .expect("re-send identical variants payload");
    app.wait_until("reset to variant 0 diff", Duration::from_secs(1), |s| {
        s.texts().iter().any(|t| t.contains("review"))
    })
    .expect("re-sending fix_panel.show must reset active variant to index 0");

    let ((), dup_work) = measure_work(&mut app, |app| {
        app.send_host_event(FIX_PANEL_EVENT_SHOW, variants_payload.to_json())
            .expect("re-send identical variants payload at index 0");
    });
    assert_eq!(
        dup_work.commits, 0,
        "expected resending identical payload at initial index to skip commits: {dup_work:?}"
    );
}

#[test]
fn fix_panel_single_variant_ai_rewrite_hides_steppers() {
    let channel = HostChannel::new();
    let variants_payload = fixture_payload("fix-panel-suggestion-variants");
    let FixPanelPayload::SuggestionVariants(ref group) = variants_payload else {
        panic!("expected SuggestionVariants");
    };
    let single_ai = FixPanelPayload::SuggestionVariants(SuggestionVariantsContent {
        badge: SuggestionBadge::AiRewrite,
        initial_index: 0,
        variants: vec![group.variants[0].clone()],
    });
    channel
        .send(FIX_PANEL_EVENT_SHOW, single_ai.to_json())
        .expect("send single ai payload");
    let mut app = start_core_text(
        fix_panel_root(),
        payload_viewport(&single_ai),
        ColorScheme::Light,
        channel,
    );
    app.wait_for("AI Rewrite")
        .expect("single AI rewrite rendered");
    let a11y_single = accessibility_tree(app.screen(), None).expect("single ai a11y");
    assert_variant_controls_a11y(
        &a11y_single,
        SteppersVisibility::Hidden,
        "single-variant AI rewrite",
    );
}

#[test]
fn fix_panel_estimate_panel_size_matches_coretext_truncation() {
    let cases = [
        (
            "short",
            FixPanelPayload::Fallback(FixPanelContent {
                reason: FallbackReason::StaleText,
                suggested_text: String::from("Short draft ready to copy."),
                detail: None,
            }),
        ),
        ("medium", fixture_payload("fix-panel-medium-text")),
        ("long", fixture_payload("fix-panel-long-truncated")),
        ("dict", fixture_payload("fix-panel-dictionary-choices")),
        (
            "dict-capped",
            fixture_payload("fix-panel-dictionary-choices-capped"),
        ),
        (
            "single-word",
            fixture_payload("fix-panel-suggestion-replace"),
        ),
        ("ai-rewrite", fixture_payload("fix-panel-ai-rewrite")),
        ("variants", fixture_payload("fix-panel-suggestion-variants")),
    ];

    for (label, payload) in cases {
        let (width, height) = estimate_payload_size(&payload);
        assert!(
            (MIN_PANEL_WIDTH..=PANEL_WIDTH).contains(&width),
            "{label}: width {width} out of [{MIN_PANEL_WIDTH}, {PANEL_WIDTH}]"
        );
        assert!(
            (MIN_PANEL_HEIGHT..=MAX_PANEL_HEIGHT).contains(&height),
            "{label}: height {height} out of [{MIN_PANEL_HEIGHT}, {MAX_PANEL_HEIGHT}]"
        );
        if label == "medium" {
            assert!(
                height > MIN_PANEL_HEIGHT && height < MAX_PANEL_HEIGHT,
                "{label}: expected medium height strictly inside ({MIN_PANEL_HEIGHT}, {MAX_PANEL_HEIGHT}), got {height}"
            );
        }
        let size = panel_viewport(width, height);
        let channel = HostChannel::new();
        channel
            .send(FIX_PANEL_EVENT_SHOW, payload.to_json())
            .expect("send height parity payload");
        let mut app = start_core_text(fix_panel_root(), size, ColorScheme::Light, channel);
        app.wait_for(&payload.category_label())
            .expect("expected panel rendered");

        assert_no_scroll_nodes(app.screen(), label);
        assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());
    }

    let dict_capped = DictionaryChoicesContent {
        paragraph_index: 0,
        span_index: 0,
        start_utf16: 0,
        end_utf16: 3,
        original: String::from("teh"),
        choices: (0..8).map(|i| format!("choice{i}")).collect(),
        explanation: DictionaryChoicesContent::default_explanation("teh"),
        detail: Some(String::from("Top 5 shown.")),
    };
    let h = estimate_payload_height(&FixPanelPayload::DictionaryChoices(dict_capped));
    assert!(
        (MIN_PANEL_HEIGHT..=MAX_PANEL_HEIGHT).contains(&h),
        "expected capped dictionary height within bounds, got {h}"
    );
    let _ = estimate_panel_height(&long_scrolling_text(), Some("detail"));
}

#[test]
fn print_batch_trace_helper_formats_coretext_batches() {
    let mut config = EngineConfig::new(fix_panel_root());
    config.ui_sets = vec![nsh_base::registry()];
    config.viewport = panel_viewport(MIN_PANEL_WIDTH, MIN_PANEL_HEIGHT);
    let mut app = Headless::start_with_text_engine(config, CoreTextEngine::default)
        .expect("headless CoreTextEngine should start");

    let mut trace_out = Vec::new();
    let count = trace_batches(
        &mut app,
        "fix_panel_init",
        &mut trace_out,
        Duration::from_millis(250),
    );
    let trace_text = String::from_utf8(trace_out).expect("trace output should be UTF-8");
    assert!(
        count > 0 && trace_text.contains("fix_panel_init"),
        "expected trace_batches to capture at least one batch: count={count}, trace={trace_text:?}"
    );

    let sample = MountBatch {
        items: vec![MountItem::Create {
            id: 1,
            kind: ViewKind::View,
        }],
    };
    let formatted = format_batch_trace(&sample, "step-check");
    assert!(
        formatted.contains("step-check: 1 items"),
        "expected formatted print_batch header, got {formatted:?}"
    );
}

#[test]
fn fix_panel_multiline_ignore_button_fills_suggestion_row_height() {
    let scale = UiTypeScale::new(DEFAULT_UI_FONT_SIZE);
    for id in ["fix-panel-ai-rewrite", "fix-panel-suggestion-variants"] {
        let payload = fixture_payload(id);
        let ch = HostChannel::new();
        ch.send(
            FIX_PANEL_EVENT_SHOW,
            payload.to_json_with_placement(PanelPlacement::Above),
        )
        .expect("send multiline payload");
        let mut app = start_core_text(
            fix_panel_root(),
            payload_viewport(&payload),
            ColorScheme::Light,
            ch,
        );
        app.wait_for(&payload.category_label())
            .expect("multiline payload rendered");

        let nodes = app.screen().layout_nodes();
        let row = find_layout_node(&nodes, "fix-panel-suggestion-row");
        let ignore = find_layout_node(&nodes, "fix-panel-ignore");
        assert_ignore_button_geometry(
            ignore,
            row,
            single_line_row_height_for(scale),
            RowHeight::Multiline,
            id,
        );
    }
}

fn send_step_choice(app: &mut Headless, delta: i32) {
    app.send_host_event(
        FIX_PANEL_EVENT_STEP_CHOICE,
        serde_json::json!({ "delta": delta }),
    )
    .expect("send fix_panel.step_choice");
}

fn assert_active_choice_char_diff(
    screen: &Screen,
    idx: usize,
    removed: &str,
    added: &str,
    combined: &str,
) {
    assert!(
        screen
            .span_style(&format!("id:fix-panel-choice-{idx} >> text:{removed}"))
            .is_ok()
            && screen
                .span_style(&format!("id:fix-panel-choice-{idx} >> text:{added}"))
                .is_ok()
            && screen.texts().contains(&combined),
        "active row {idx} must render letter-level diff {combined:?} (-{removed}/+{added}), got {:?}",
        screen.texts()
    );
}

#[test]
fn fix_panel_step_choice_cycles_dictionary_highlight_wraps_resets_and_ignores_non_dictionary() {
    let channel = HostChannel::new();
    let posts = record_channel_posts(&channel);

    let dict_payload = fixture_payload("fix-panel-dictionary-choices");
    let FixPanelPayload::DictionaryChoices(ref dict) = dict_payload else {
        panic!("expected DictionaryChoices");
    };
    let visible = dict.visible_choices();
    channel
        .send(
            FIX_PANEL_EVENT_SHOW,
            dict_payload.to_json_with_placement(PanelPlacement::Above),
        )
        .expect("send dictionary payload");

    let mut app = start_core_text(
        fix_panel_root(),
        payload_viewport(&dict_payload),
        ColorScheme::Light,
        channel,
    );
    app.wait_for(&dict_payload.category_label())
        .expect("dictionary card rendered");

    assert_active_dictionary_row(
        app.screen(),
        0,
        &dict.original,
        visible,
        "step_choice initial",
    );
    assert!(
        app.screen().texts().contains(&"tehe"),
        "active row 0 (\"teh\" -> \"the\") must render letter-level diff \"tehe\", got {:?}",
        app.screen().texts()
    );

    // Forward step: 0 -> 1 ("teh" -> "ten": -h/+n) and 1 -> 2 ("teh" -> "tea": -h/+a).
    send_step_choice(&mut app, 1);
    assert_active_dictionary_row(
        app.screen(),
        1,
        &dict.original,
        visible,
        "step_choice 0 -> 1",
    );
    assert_active_choice_char_diff(app.screen(), 1, "h", "n", "tehn");

    send_step_choice(&mut app, 1);
    assert_active_dictionary_row(
        app.screen(),
        2,
        &dict.original,
        visible,
        "step_choice 1 -> 2",
    );
    assert_active_choice_char_diff(app.screen(), 2, "h", "a", "teha");

    // Forward wrap (2 -> 0) and backward wrap (0 -> 2).
    send_step_choice(&mut app, 1);
    assert_active_dictionary_row(
        app.screen(),
        0,
        &dict.original,
        visible,
        "step_choice wrap 2 -> 0",
    );
    send_step_choice(&mut app, -1);
    assert_active_dictionary_row(
        app.screen(),
        2,
        &dict.original,
        visible,
        "step_choice wrap 0 -> 2",
    );

    // Stepping never applies or dismisses.
    assert!(
        posts.applied.lock().expect("applied lock").is_empty()
            && posts.dismissed.lock().expect("dismissed lock").is_empty(),
        "step_choice must not post apply or dismiss"
    );

    // fix_panel.show resets active choice back to 0.
    show_payload(&mut app, &dict_payload, PanelPlacement::Above);
    assert_active_dictionary_row(
        app.screen(),
        0,
        &dict.original,
        visible,
        "step_choice reset on show",
    );

    assert_step_choice_noop_outside_dictionary(&mut app);
}

fn assert_step_choice_noop_outside_dictionary(app: &mut Headless) {
    for id in [
        "fix-panel-suggestion-replace",
        "fix-panel-suggestion-variants",
        "fix-panel-mention-guard",
    ] {
        let payload = fixture_payload(id);
        app.set_viewport(payload_viewport(&payload))
            .expect("set viewport for non-dictionary mode");
        show_payload(app, &payload, PanelPlacement::Above);
        let ((), noop_work) = measure_work(app, |app| {
            app.send_host_event(
                FIX_PANEL_EVENT_STEP_CHOICE,
                serde_json::json!({ "delta": 1 }),
            )
            .expect("send step_choice to non-dictionary mode");
        });
        assert_eq!(
            noop_work.commits, 0,
            "{id}: step_choice must be a no-op outside dictionary mode ({noop_work:?})"
        );
    }
}

#[test]
fn fix_panel_icon_buttons_show_expected_tooltips_on_hover() {
    let variants = fixture_payload("fix-panel-suggestion-variants");
    let ch = HostChannel::new();
    ch.send(
        FIX_PANEL_EVENT_SHOW,
        variants.to_json_with_placement(PanelPlacement::Above),
    )
    .expect("send variants payload");
    let mut app = start_core_text_desktop_manual_clock(
        fix_panel_root(),
        payload_viewport(&variants),
        ColorScheme::Light,
        ch,
    );
    app.wait_for(&variants.category_label())
        .expect("variants rendered");

    // Step once so both < and > are enabled and hoverable, then verify all 4 icon buttons.
    app.press("id:fix-panel-next-variant")
        .expect("advance to middle variant");
    app.wait_until("middle variant shown", Duration::from_secs(1), |s| {
        s.texts().iter().any(|t| t.contains("Can we meet"))
    })
    .expect("middle variant rendered");

    let tooltips = assert_icon_button_tooltips(&mut app);
    for (selector, expected) in [
        ("id:fix-panel-ignore", "Ignore"),
        ("id:fix-panel-dismiss", "Close"),
        ("id:fix-panel-prev-variant", "Previous variant"),
        ("id:fix-panel-next-variant", "Next variant"),
    ] {
        let actual = tooltips
            .iter()
            .find(|(sel, _)| sel == selector)
            .map(|(_, text)| text.as_str());
        assert_eq!(
            actual,
            Some(expected),
            "expected tooltip {expected:?} for {selector}, got {tooltips:?}"
        );
    }

    // Fallback mode exposes only the Close icon button (Copy is text-labeled).
    let fallback = fixture_payload("fix-panel-mention-guard");
    app.set_viewport(payload_viewport(&fallback))
        .expect("set fallback viewport");
    show_payload(&mut app, &fallback, PanelPlacement::Above);
    let fallback_tooltips = assert_icon_button_tooltips(&mut app);
    assert_eq!(
        fallback_tooltips,
        vec![(String::from("id:fix-panel-dismiss"), String::from("Close"))],
        "expected only Close icon tooltip in fallback mode"
    );
}

#[test]
fn fix_panel_word_level_multiword_and_ignore_hover_contrast() {
    // Multi-word suggestion stays word-level (whole removed/added words + space separator).
    let multiword = FixPanelPayload::Suggestion(SuggestionContent {
        paragraph_index: 0,
        span_index: 0,
        start_utf16: 0,
        end_utf16: 7,
        original: String::from("teh cat"),
        replacement: String::from("the cat"),
        explanation: String::from("Fix typo in phrase."),
        detail: None,
    });
    let ch = HostChannel::new();
    ch.send(
        FIX_PANEL_EVENT_SHOW,
        multiword.to_json_with_placement(PanelPlacement::Above),
    )
    .expect("send multiword payload");
    let mut app = start_desktop_fix_panel(payload_viewport(&multiword), ColorScheme::Light, ch);
    app.wait_for("Suggestion")
        .expect("multiword suggestion rendered");
    assert!(
        app.screen()
            .span_style("id:fix-panel-apply >> id:fix-panel-original")
            .is_ok()
            && app
                .screen()
                .span_style("id:fix-panel-apply >> id:fix-panel-replacement")
                .is_ok()
            && app
                .screen()
                .span_style("id:fix-panel-apply >> text:teh")
                .is_ok()
            && app
                .screen()
                .span_style("id:fix-panel-apply >> text:the")
                .is_ok(),
        "multi-word suggestion must remain word-level with \"teh\" and \"the\" spans, got {:?}",
        app.screen().texts()
    );

    // Ignore (⊘) hover on an active dictionary row produces a distinct, WCAG-AA background in
    // both Light and Dark appearances.
    let dict = fixture_payload("fix-panel-dictionary-choices");
    app.set_viewport(payload_viewport(&dict))
        .expect("set dictionary viewport");
    show_payload(&mut app, &dict, PanelPlacement::Above);

    let [light_hover_bg, dark_hover_bg] = [ColorScheme::Light, ColorScheme::Dark].map(|scheme| {
        set_color_scheme(&mut app, scheme);
        app.hover("id:fix-panel-meta")
            .expect("park pointer on metadata band");
        let active_row_bg = app
            .screen()
            .view_style("id:fix-panel-choice-row-0")
            .expect("read active row style")
            .and_then(|s| s.background_color)
            .expect("active row bg");
        let resting_ignore_bg = app
            .screen()
            .view_style("id:fix-panel-ignore")
            .expect("read resting ignore style")
            .and_then(|s| s.background_color);
        assert_eq!(
            resting_ignore_bg, None,
            "{scheme:?}: resting Ignore button must be transparent over active row surface"
        );

        app.hover("id:fix-panel-ignore")
            .expect("hover Ignore button on active row");
        let hovered_ignore_bg = app
            .screen()
            .view_style("id:fix-panel-ignore")
            .expect("read hovered ignore style")
            .and_then(|s| s.background_color)
            .unwrap_or_else(|| panic!("{scheme:?}: hovered Ignore button must have background"));
        assert_ne!(
            hovered_ignore_bg, active_row_bg,
            "{scheme:?}: hovered Ignore bg (#{hovered_ignore_bg:08x}) must differ from active row highlight (#{active_row_bg:08x})"
        );
        assert_text_contrast(
            app.screen(),
            "id:fix-panel-ignore >> text:⊘",
            "id:fix-panel-ignore",
            WCAG_AA_NORMAL,
            &format!("{scheme:?} hovered Ignore icon"),
        );
        hovered_ignore_bg
    });
    assert_theme_differs(light_hover_bg, dark_hover_bg, "Ignore hover background");
}

fn collect_fix_panel_posts(host: &HostChannel) -> Arc<Mutex<Vec<(String, serde_json::Value)>>> {
    let posts: Arc<Mutex<Vec<(String, serde_json::Value)>>> = Arc::new(Mutex::new(Vec::new()));
    for event_name in [
        FIX_PANEL_POST_APPLY,
        FIX_PANEL_POST_COPY,
        FIX_PANEL_POST_DISMISS,
        FIX_PANEL_POST_IGNORE,
    ] {
        let log = Arc::clone(&posts);
        let name = event_name.to_owned();
        host.handle(event_name, move |call| {
            log.lock()
                .expect("posts lock")
                .push((name.clone(), call.data().clone()));
        });
    }
    posts
}

#[test]
fn fix_panel_hotkey_steps_choices_and_variants() {
    let host = HostChannel::new();
    let posts = collect_fix_panel_posts(&host);

    let dict = fixture_payload("fix-panel-dictionary-choices");
    let mut app = start_desktop_fix_panel(payload_viewport(&dict), ColorScheme::Light, host);
    show_payload(&mut app, &dict, PanelPlacement::Above);

    // Stepping backward wraps around from index 0 to index 2 ("tea"), then Enter applies "tea".
    app.send_host_event(
        FIX_PANEL_EVENT_STEP_VARIANT,
        serde_json::json!({ "delta": -1 }),
    )
    .expect("step dictionary choice backward with wrap");
    app.send_host_event(
        FIX_PANEL_EVENT_TRIGGER_ACTION,
        serde_json::json!({ "action": "apply" }),
    )
    .expect("trigger apply on wrapped choice");
    {
        let mut recorded = posts.lock().expect("posts lock");
        assert_eq!(recorded.len(), 1, "expected one apply post");
        assert_eq!(recorded[0].0, FIX_PANEL_POST_APPLY);
        assert_eq!(recorded[0].1["replacement"], "tea");
        recorded.clear();
    }

    // Trigger ignore in dictionary mode emits fix_panel.ignore.
    app.send_host_event(
        FIX_PANEL_EVENT_TRIGGER_ACTION,
        serde_json::json!({ "action": "ignore" }),
    )
    .expect("trigger ignore on dictionary choice");
    {
        let mut recorded = posts.lock().expect("posts lock");
        assert_eq!(recorded.len(), 1, "expected one ignore post");
        assert_eq!(recorded[0].0, FIX_PANEL_POST_IGNORE);
        recorded.clear();
    }

    // SuggestionVariants steps bounded (no wrap) and applies the selected variant.
    let variants = fixture_payload("fix-panel-suggestion-variants");
    app.set_viewport(payload_viewport(&variants))
        .expect("set variants viewport");
    show_payload(&mut app, &variants, PanelPlacement::Above);
    app.send_host_event(
        FIX_PANEL_EVENT_STEP_VARIANT,
        serde_json::json!({ "delta": -1 }),
    )
    .expect("bounded step before index 0 stays at 0");
    app.send_host_event(
        FIX_PANEL_EVENT_STEP_VARIANT,
        serde_json::json!({ "delta": 1 }),
    )
    .expect("step to variant 1");
    app.send_host_event(
        FIX_PANEL_EVENT_TRIGGER_ACTION,
        serde_json::json!({ "action": "apply" }),
    )
    .expect("apply variant 1");
    let recorded = posts.lock().expect("posts lock");
    assert_eq!(recorded.len(), 1, "expected one apply post for variant 1");
    assert_eq!(recorded[0].0, FIX_PANEL_POST_APPLY);
    assert_eq!(
        recorded[0].1["replacement"],
        "Can we meet briefly to discuss the proposal?"
    );
}

#[test]
fn fix_panel_hotkey_fallback_copy_ignore_and_dismiss() {
    let host = HostChannel::new();
    let posts = collect_fix_panel_posts(&host);

    let fallback = fixture_payload("fix-panel-long-truncated");
    let mut app = start_desktop_fix_panel(payload_viewport(&fallback), ColorScheme::Light, host);
    show_payload(&mut app, &fallback, PanelPlacement::Above);

    app.send_host_event(
        FIX_PANEL_EVENT_TRIGGER_ACTION,
        serde_json::json!({ "action": "ignore" }),
    )
    .expect("ignore in fallback mode is a no-op");
    assert!(
        posts.lock().expect("posts lock").is_empty(),
        "fallback mode must ignore Del/ignore trigger"
    );

    app.send_host_event(
        FIX_PANEL_EVENT_TRIGGER_ACTION,
        serde_json::json!({ "action": "apply" }),
    )
    .expect("apply in fallback mode copies full suggested_text");
    app.send_host_event(
        FIX_PANEL_EVENT_TRIGGER_ACTION,
        serde_json::json!({ "action": "dismiss" }),
    )
    .expect("dismiss in fallback mode posts fix_panel.dismiss");
    let recorded = posts.lock().expect("posts lock");
    assert_eq!(recorded.len(), 2, "expected copy then dismiss posts");
    assert_eq!(recorded[0].0, FIX_PANEL_POST_COPY);
    assert_eq!(recorded[0].1["text"], long_scrolling_text());
    assert_eq!(recorded[1].0, FIX_PANEL_POST_DISMISS);
}

#[test]
fn fix_panel_loading_dismiss_and_in_place_transition_to_ai_rewrite() {
    let host = HostChannel::new();
    let posts = collect_fix_panel_posts(&host);

    let loading = fixture_payload("fix-panel-ai-loading");
    let mut app = start_desktop_fix_panel(payload_viewport(&loading), ColorScheme::Light, host);
    show_payload(&mut app, &loading, PanelPlacement::Above);
    assert!(
        app.shows(LoadingContent::DEFAULT_MESSAGE),
        "expected default loading copy"
    );

    // Apply and Ignore keyboard actions are no-ops during loading.
    app.send_host_event(
        FIX_PANEL_EVENT_TRIGGER_ACTION,
        serde_json::json!({ "action": "apply" }),
    )
    .expect("apply during loading is a no-op");
    app.send_host_event(
        FIX_PANEL_EVENT_TRIGGER_ACTION,
        serde_json::json!({ "action": "ignore" }),
    )
    .expect("ignore during loading is a no-op");
    assert!(
        posts.lock().expect("posts lock").is_empty(),
        "Loading mode must not emit apply or ignore posts"
    );

    // Dismissing during loading posts null payload.
    app.send_host_event(
        FIX_PANEL_EVENT_TRIGGER_ACTION,
        serde_json::json!({ "action": "dismiss" }),
    )
    .expect("dismiss during loading");
    {
        let mut recorded = posts.lock().expect("posts lock");
        assert_eq!(recorded.len(), 1, "expected one dismiss post");
        assert_eq!(recorded[0].0, FIX_PANEL_POST_DISMISS);
        assert!(recorded[0].1.is_null(), "dismiss payload must be null");
        recorded.clear();
    }

    // In-place transition from Loading -> AI Rewrite stays within WorkDelta budget.
    let rewrite = fixture_payload("fix-panel-ai-rewrite");
    let rewrite_viewport = payload_viewport(&rewrite);
    app.set_viewport(rewrite_viewport)
        .expect("set rewrite viewport");
    let ((), delta) = measure_work(&mut app, |app| {
        show_payload(app, &rewrite, PanelPlacement::Above);
    });
    assert!(
        delta.commits > 0,
        "expected Loading -> AI Rewrite transition to commit updates: {delta:?}"
    );
    let screen = app.screen();
    assert_clean_layout(screen, rewrite_viewport, &LayoutLintOptions::default());
    assert_fixture_a11y(screen, &rewrite, "loading-to-ai-rewrite");
}
