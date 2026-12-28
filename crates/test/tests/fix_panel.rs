//! Tier 1 CoreText headless UI-lint tests for [`slacker_ui::FixPanelView`].

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use nsh_core::{AccessibilityRole, MountBatch, MountItem, ViewKind, platform::ColorScheme};
use nsh_engine::{EngineConfig, HostChannel, Root};
use nsh_platform_macos::CoreTextEngine;
use nsh_testing::Headless;
use slacker_test::{
    LAYOUT_TOLERANCE, LayoutLintOptions, WCAG_AA_NORMAL, accessibility_tree, assert_clean_layout,
    assert_labeled_controls, assert_text_contrast, assert_theme_differs, fallback_contents,
    find_accessibility_node, find_layout_node, format_batch_trace, measure_work, set_color_scheme,
    start_core_text, trace_batches, viewport,
};
use slacker_ui::{
    DEFAULT_UI_FONT_SIZE, FIX_PANEL_EVENT_SHOW, FIX_PANEL_POST_APPLY, FIX_PANEL_POST_COPY,
    FIX_PANEL_POST_DISMISS, FallbackReason, FixPanelContent, FixPanelPayload, FixPanelView,
    MAX_PANEL_HEIGHT, MIN_PANEL_HEIGHT, PANEL_WIDTH, SuggestionContent, UiTypeScale,
    estimate_panel_height, estimate_payload_height, fix_panel_capabilities,
};

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "panel dimensions are small positive point values well within f32 precision"
)]
fn panel_viewport(height: f64) -> nsh_core::geometry::Size<nsh_core::geometry::Points> {
    viewport(PANEL_WIDTH as f32, height as f32)
}

fn fix_panel_root() -> Root {
    Root::of::<FixPanelView>().capabilities(fix_panel_capabilities())
}

fn all_fallback_cases() -> Vec<FixPanelContent> {
    fallback_contents()
}

fn show_payload(app: &mut Headless, content: &FixPanelContent) {
    app.send_host_event(FIX_PANEL_EVENT_SHOW, content.to_json())
        .expect("send fix panel show event");
    app.wait_for(content.reason.title())
        .expect("expected updated reason heading");
}

/// Moved from `crates/app/src/panel.rs::tests::headless_renders_fallback_cases_and_posts_actions`.
#[test]
fn headless_renders_fallback_cases_and_posts_actions() {
    let channel = HostChannel::new();
    let copied = Arc::new(Mutex::new(Vec::<String>::new()));
    let dismissed = Arc::new(Mutex::new(0usize));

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
    channel.handle(FIX_PANEL_POST_DISMISS, move |_call| {
        *dismissed_slot.lock().expect("dismissed lock") += 1;
    });

    let payload = FixPanelContent {
        reason: FallbackReason::LargeRewrite {
            distance_percent: Some(42),
        },
        suggested_text: String::from("Fixed draft text ready to copy."),
        detail: None,
    };
    channel
        .send(FIX_PANEL_EVENT_SHOW, payload.to_json())
        .expect("send initial show event");

    let mut app = start_core_text(
        fix_panel_root(),
        panel_viewport(220.0),
        ColorScheme::Light,
        channel,
    );
    app.wait_for("Large rewrite")
        .expect("expected Large rewrite heading");
    assert!(
        app.screen().texts().iter().any(|t| t.contains("42%")),
        "expected percentage in message: {:?}",
        app.screen().texts()
    );
    assert!(
        app.shows("Fixed draft text ready to copy."),
        "expected suggested text: {:?}",
        app.screen().texts()
    );
    assert!(app.shows("Copy"), "expected Copy button");
    assert!(app.shows("Dismiss"), "expected Dismiss button");

    app.press("role:button[Copy suggested fix]")
        .expect("Copy button should be accessible by role and label");
    app.wait_until(
        "Copy post arrives on HostChannel",
        Duration::from_secs(1),
        |_| !copied.lock().expect("copied lock").is_empty(),
    )
    .expect("Copy post should arrive on HostChannel");
    assert_eq!(
        *copied.lock().expect("copied lock"),
        vec![String::from("Fixed draft text ready to copy.")],
        "expected Copy post to carry suggested text"
    );

    let mention_payload = FixPanelContent {
        reason: FallbackReason::RichDraftMentionGuard,
        suggested_text: String::from("Ping @bob tomorrow."),
        detail: Some(String::from("Mention protected at 5..9.")),
    };
    show_payload(&mut app, &mention_payload);
    assert!(
        app.shows("Ping @bob tomorrow."),
        "expected updated suggested text"
    );
    assert!(
        app.shows("Mention protected at 5..9."),
        "expected detail line"
    );

    app.press("role:button[Dismiss]")
        .expect("Dismiss button should be accessible by role and label");
    app.wait_until(
        "Dismiss post arrives on HostChannel",
        Duration::from_secs(1),
        |_| *dismissed.lock().expect("dismissed lock") == 1,
    )
    .expect("Dismiss post should arrive on HostChannel");

    let stale_payload = FixPanelContent {
        reason: FallbackReason::StaleText,
        suggested_text: String::from("Stale draft fix."),
        detail: None,
    };
    show_payload(&mut app, &stale_payload);
    assert!(app.shows("Outdated"), "expected Outdated badge");
}

#[test]
fn fix_panel_uses_default_16pt_ui_type_scale() {
    let channel = HostChannel::new();
    let payload = FixPanelContent {
        reason: FallbackReason::LargeRewrite {
            distance_percent: Some(42),
        },
        suggested_text: String::from("Fixed draft text ready to copy."),
        detail: Some(String::from("Edit distance exceeded guardrail.")),
    };
    channel
        .send(FIX_PANEL_EVENT_SHOW, payload.to_json())
        .expect("send initial show event");

    let mut app = start_core_text(
        fix_panel_root(),
        panel_viewport(estimate_panel_height(
            &payload.suggested_text,
            payload.detail.as_deref(),
        )),
        ColorScheme::Light,
        channel,
    );
    app.wait_for("Large rewrite")
        .expect("expected Large rewrite heading");

    let scale = UiTypeScale::new(DEFAULT_UI_FONT_SIZE);
    let checks = [
        ("text:Large rewrite", scale.heading(), "title"),
        (
            "id:fix-panel-header >> text:/^Review$/",
            scale.meta(),
            "badge",
        ),
        (
            "text:Edit distance exceeded guardrail.",
            scale.meta(),
            "detail",
        ),
        (
            "id:fix-panel-body >> text:Fixed draft text ready to copy.",
            scale.body(),
            "suggested text",
        ),
        ("id:fix-panel-copy >> text:Copy", scale.secondary(), "Copy"),
        (
            "id:fix-panel-dismiss >> text:Dismiss",
            scale.secondary(),
            "Dismiss",
        ),
    ];
    for (selector, expected, label) in checks {
        let actual = app
            .screen()
            .span_style(selector)
            .unwrap_or_else(|err| panic!("failed to read span_style({selector:?}): {err}"))
            .font_size
            .0;
        assert!(
            (actual - expected).abs() <= LAYOUT_TOLERANCE,
            "FixPanelView default {label}: expected {expected}pt, got {actual}pt"
        );
    }
}

#[test]
fn fix_panel_all_reasons_pass_layout_a11y_and_contrast_in_light_and_dark() {
    for scheme in [ColorScheme::Light, ColorScheme::Dark] {
        for case in all_fallback_cases() {
            let estimated = estimate_panel_height(&case.suggested_text, case.detail.as_deref());
            let size = panel_viewport(estimated);
            let channel = HostChannel::new();
            channel
                .send(FIX_PANEL_EVENT_SHOW, case.to_json())
                .expect("send initial show payload");
            let mut app = start_core_text(fix_panel_root(), size, scheme, channel);
            app.wait_for(case.reason.title())
                .expect("expected fallback title rendered");

            assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());
            assert!(
                app.shows(case.reason.badge()),
                "{scheme:?} {:?}: expected badge {:?}",
                case.reason,
                case.reason.badge()
            );
            assert!(
                app.shows(&case.suggested_text),
                "{scheme:?} {:?}: expected suggested text",
                case.reason
            );
            if let Some(detail) = &case.detail {
                assert!(
                    app.shows(detail),
                    "{scheme:?} {:?}: expected detail text {detail:?}",
                    case.reason
                );
            }

            let root_a11y =
                accessibility_tree(app.screen(), None).expect("accessibility root should exist");
            assert_labeled_controls(&root_a11y);
            assert!(
                find_accessibility_node(
                    &root_a11y,
                    AccessibilityRole::Dialog,
                    "Slacker fix suggestion"
                )
                .is_some(),
                "{scheme:?} {:?}: expected Dialog role with label",
                case.reason
            );
            assert!(
                find_accessibility_node(&root_a11y, AccessibilityRole::Button, "Dismiss").is_some(),
                "{scheme:?} {:?}: expected Dismiss button in a11y tree",
                case.reason
            );
            assert!(
                find_accessibility_node(
                    &root_a11y,
                    AccessibilityRole::Button,
                    "Copy suggested fix"
                )
                .is_some(),
                "{scheme:?} {:?}: expected Copy button in a11y tree",
                case.reason
            );

            assert_text_contrast(
                app.screen(),
                &format!("text:{}", case.reason.title()),
                "id:fix-panel-root",
                WCAG_AA_NORMAL,
                &format!("{scheme:?} {:?} title", case.reason),
            );
            assert_text_contrast(
                app.screen(),
                &format!("id:fix-panel-body >> text:{}", case.suggested_text),
                "id:fix-panel-body",
                WCAG_AA_NORMAL,
                &format!("{scheme:?} {:?} body", case.reason),
            );
            assert_text_contrast(
                app.screen(),
                "id:fix-panel-copy >> text:Copy",
                "id:fix-panel-copy",
                WCAG_AA_NORMAL,
                &format!("{scheme:?} {:?} Copy button", case.reason),
            );
            assert_text_contrast(
                app.screen(),
                "id:fix-panel-dismiss >> text:Dismiss",
                "id:fix-panel-dismiss",
                WCAG_AA_NORMAL,
                &format!("{scheme:?} {:?} Dismiss button", case.reason),
            );
        }
    }
}

#[test]
fn fix_panel_theme_colors_differ_and_render_work_stays_bounded() {
    let payload = FixPanelContent {
        reason: FallbackReason::RichDraftStructureGuard,
        suggested_text: String::from("Updated draft ready for review."),
        detail: Some(String::from("Guard triggered on bold span.")),
    };
    let size = panel_viewport(estimate_panel_height(
        &payload.suggested_text,
        payload.detail.as_deref(),
    ));
    let channel = HostChannel::new();
    channel
        .send(FIX_PANEL_EVENT_SHOW, payload.to_json())
        .expect("send initial payload");
    let mut app = start_core_text(fix_panel_root(), size, ColorScheme::Light, channel);
    app.wait_for(payload.reason.title())
        .expect("expected initial payload");

    let (light_title_fg, light_bg) = assert_text_contrast(
        app.screen(),
        &format!("text:{}", payload.reason.title()),
        "id:fix-panel-root",
        WCAG_AA_NORMAL,
        "FixPanel Light title",
    );
    let (light_body_text, light_body_bg) = assert_text_contrast(
        app.screen(),
        "id:fix-panel-body >> text:Updated draft",
        "id:fix-panel-body",
        WCAG_AA_NORMAL,
        "FixPanel Light body",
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

    let (dark_title_fg, dark_bg) = assert_text_contrast(
        app.screen(),
        &format!("text:{}", payload.reason.title()),
        "id:fix-panel-root",
        WCAG_AA_NORMAL,
        "FixPanel Dark title",
    );
    let (dark_body_text, dark_body_bg) = assert_text_contrast(
        app.screen(),
        "id:fix-panel-body >> text:Updated draft",
        "id:fix-panel-body",
        WCAG_AA_NORMAL,
        "FixPanel Dark body",
    );
    assert_theme_differs(light_bg, dark_bg, "FixPanel popover background");
    assert_theme_differs(light_title_fg, dark_title_fg, "FixPanel title foreground");
    assert_theme_differs(light_body_bg, dark_body_bg, "FixPanel body background");
    assert_theme_differs(light_body_text, dark_body_text, "FixPanel body foreground");

    let ((), same_payload_work) = measure_work(&mut app, |app| {
        app.send_host_event(FIX_PANEL_EVENT_SHOW, payload.to_json())
            .expect("resend identical payload");
    });
    assert_eq!(
        same_payload_work.commits, 0,
        "expected resending identical FixPanelContent to skip redundant commits: {same_payload_work:?}"
    );

    let next_payload = FixPanelContent {
        reason: FallbackReason::StaleText,
        suggested_text: String::from("Newer text after edit."),
        detail: None,
    };
    let ((), update_work) = measure_work(&mut app, |app| {
        show_payload(app, &next_payload);
    });
    assert!(
        update_work.commits > 0 && update_work.mount_items > 0,
        "expected new payload to commit updates: {update_work:?}"
    );
}

#[test]
fn fix_panel_estimate_panel_height_matches_coretext_wrapping() {
    let cases = [
        ("short", "Short draft ready to copy.", None, false),
        (
            "medium",
            "This is a medium-length draft spanning multiple lines so CoreText wrapping and estimate_panel_height must both grow beyond the minimum panel height without causing internal scrollbars.",
            Some("Overlaps mention node at 12..19."),
            false,
        ),
        (
            "long",
            "Long draft line with realistic grammar feedback repeated enough times to exceed the maximum floating panel height and require clean internal scrolling inside the suggestion body. ",
            Some("Guard detail line."),
            true,
        ),
    ];

    for (label, base_text, detail, expect_scroll) in cases {
        let suggested_text = if expect_scroll {
            base_text.repeat(12)
        } else {
            String::from(base_text)
        };
        let estimated = estimate_panel_height(&suggested_text, detail);
        if expect_scroll {
            assert!(
                (estimated - MAX_PANEL_HEIGHT).abs() < f64::EPSILON,
                "{label}: expected estimate clamped to MAX_PANEL_HEIGHT ({MAX_PANEL_HEIGHT}), got {estimated}"
            );
        } else if label == "medium" {
            assert!(
                estimated > MIN_PANEL_HEIGHT && estimated < MAX_PANEL_HEIGHT,
                "{label}: expected medium estimate strictly inside ({MIN_PANEL_HEIGHT}, {MAX_PANEL_HEIGHT}), got {estimated}"
            );
        } else {
            assert!(
                (MIN_PANEL_HEIGHT..=MAX_PANEL_HEIGHT).contains(&estimated),
                "{label}: estimate {estimated} out of [{MIN_PANEL_HEIGHT}, {MAX_PANEL_HEIGHT}]"
            );
        }

        let size = panel_viewport(estimated);
        let payload = FixPanelContent {
            reason: FallbackReason::LargeRewrite {
                distance_percent: Some(38),
            },
            suggested_text,
            detail: detail.map(ToOwned::to_owned),
        };
        let channel = HostChannel::new();
        channel
            .send(FIX_PANEL_EVENT_SHOW, payload.to_json())
            .expect("send height parity payload");
        let mut app = start_core_text(fix_panel_root(), size, ColorScheme::Light, channel);
        app.wait_for("Large rewrite")
            .expect("expected panel rendered");

        assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

        let nodes = app.screen().layout_nodes();
        let body = find_layout_node(&nodes, "fix-panel-body");
        let scroll_node = nodes
            .iter()
            .find(|node| node.parent == body.id && node.scroll.is_some())
            .expect("expected Scroll node inside fix-panel-body");
        let content_height = scroll_node
            .scroll
            .as_ref()
            .and_then(|scroll| scroll.content_size)
            .map_or(0.0, |content| content.height.0);
        let viewport_height = scroll_node.bounds.size.height.0;

        if expect_scroll {
            assert!(
                content_height > viewport_height,
                "{label}: expected long draft to scroll inside MAX_PANEL_HEIGHT (content={content_height}, viewport={viewport_height})"
            );
        } else {
            assert!(
                content_height <= viewport_height + LAYOUT_TOLERANCE,
                "{label}: expected draft to fit without vertical scrolling at estimated height {estimated} (content={content_height}, viewport={viewport_height})"
            );
        }
    }
}

#[test]
fn print_batch_trace_helper_formats_coretext_batches() {
    let mut config = EngineConfig::new(fix_panel_root());
    config.ui_sets = vec![nsh_base::registry()];
    config.viewport = panel_viewport(MIN_PANEL_HEIGHT);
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

fn sample_suggestion() -> SuggestionContent {
    SuggestionContent {
        paragraph_index: 1,
        span_index: 2,
        start_utf16: 10,
        end_utf16: 13,
        original: String::from("teh"),
        replacement: String::from("the"),
        explanation: String::from("Replace \"teh\" with \"the\"."),
        detail: Some(String::from("Spelling error in paragraph 2.")),
    }
}

struct RecordedPosts {
    applied: Arc<Mutex<Vec<SuggestionContent>>>,
    copied: Arc<Mutex<Vec<String>>>,
    dismissed: Arc<Mutex<usize>>,
}

fn record_channel_posts(channel: &HostChannel) -> RecordedPosts {
    let applied = Arc::new(Mutex::new(Vec::<SuggestionContent>::new()));
    let copied = Arc::new(Mutex::new(Vec::<String>::new()));
    let dismissed = Arc::new(Mutex::new(0usize));

    let applied_slot = Arc::clone(&applied);
    channel.handle(FIX_PANEL_POST_APPLY, move |call| {
        if let Some(suggestion) = SuggestionContent::from_json(call.data()) {
            applied_slot.lock().expect("applied lock").push(suggestion);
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
    channel.handle(FIX_PANEL_POST_DISMISS, move |_call| {
        *dismissed_slot.lock().expect("dismissed lock") += 1;
    });

    RecordedPosts {
        applied,
        copied,
        dismissed,
    }
}

#[test]
fn headless_suggestion_mode_emits_apply_dismiss_and_switches_with_fallback() {
    let channel = HostChannel::new();
    let posts = record_channel_posts(&channel);

    let suggestion = sample_suggestion();
    let payload = FixPanelPayload::Suggestion(suggestion.clone());
    channel
        .send(FIX_PANEL_EVENT_SHOW, payload.to_json())
        .expect("send initial suggestion payload");

    let mut app = start_core_text(
        fix_panel_root(),
        panel_viewport(estimate_payload_height(&payload)),
        ColorScheme::Light,
        channel,
    );
    app.wait_for("Suggested fix")
        .expect("expected Suggested fix heading");
    assert!(app.shows("Suggestion"), "expected Suggestion badge");
    assert!(app.shows("Original"), "expected Original label");
    assert!(app.shows("Suggested"), "expected Suggested label");
    assert!(app.shows("teh"), "expected original snippet");
    assert!(app.shows("the"), "expected replacement snippet");
    assert!(app.shows("Apply"), "expected Apply button");
    assert!(app.shows("Dismiss"), "expected Dismiss button");
    assert!(
        !app.shows("Copy"),
        "expected Copy hidden in suggestion mode"
    );

    app.press("role:button[Apply suggested fix]")
        .expect("Apply button should be accessible by role and label");
    app.wait_until(
        "Apply post arrives on HostChannel",
        Duration::from_secs(1),
        |_| !posts.applied.lock().expect("applied lock").is_empty(),
    )
    .expect("Apply post should arrive on HostChannel");
    assert_eq!(
        *posts.applied.lock().expect("applied lock"),
        vec![suggestion],
        "expected Apply post to carry full SuggestionContent"
    );

    app.press("role:button[Dismiss]")
        .expect("Dismiss button should be accessible by role and label");
    app.wait_until(
        "Dismiss post arrives on HostChannel",
        Duration::from_secs(1),
        |_| *posts.dismissed.lock().expect("dismissed lock") == 1,
    )
    .expect("Dismiss post should arrive on HostChannel");

    let fallback = FixPanelContent {
        reason: FallbackReason::RichDraftMentionGuard,
        suggested_text: String::from("Hi @alice, ready to ship."),
        detail: Some(String::from("Overlaps mention node.")),
    };
    show_payload(&mut app, &fallback);
    assert!(app.shows("Copy"), "expected Copy button in fallback mode");
    assert!(
        !app.shows("Apply"),
        "expected Apply hidden in fallback mode"
    );

    app.press("role:button[Copy suggested fix]")
        .expect("Copy button should be accessible after mode switch");
    app.wait_until(
        "Copy post arrives after mode switch",
        Duration::from_secs(1),
        |_| !posts.copied.lock().expect("copied lock").is_empty(),
    )
    .expect("Copy post should arrive on HostChannel");
    assert_eq!(
        *posts.copied.lock().expect("copied lock"),
        vec![String::from("Hi @alice, ready to ship.")],
        "expected Copy post to carry fallback suggested text"
    );

    let insertion = FixPanelPayload::Suggestion(SuggestionContent {
        paragraph_index: 0,
        span_index: 0,
        start_utf16: 5,
        end_utf16: 5,
        original: String::new(),
        replacement: String::from("very"),
        explanation: SuggestionContent::default_explanation("", "very"),
        detail: None,
    });
    app.send_host_event(FIX_PANEL_EVENT_SHOW, insertion.to_json())
        .expect("send insertion suggestion payload");
    app.wait_for("(none)")
        .expect("expected insertion placeholder for empty original");
    assert!(app.shows("very"), "expected replacement snippet");
    assert!(app.shows("Apply"), "expected Apply restored");
}

fn assert_suggestion_layout_a11y_and_contrast(scheme: ColorScheme, suggestion: &SuggestionContent) {
    let payload = FixPanelPayload::Suggestion(suggestion.clone());
    let size = panel_viewport(estimate_payload_height(&payload));
    let channel = HostChannel::new();
    channel
        .send(FIX_PANEL_EVENT_SHOW, payload.to_json())
        .expect("send suggestion payload");
    let mut app = start_core_text(fix_panel_root(), size, scheme, channel);
    app.wait_for("Suggested fix")
        .expect("expected Suggested fix rendered");

    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

    let root_a11y =
        accessibility_tree(app.screen(), None).expect("accessibility root should exist");
    assert_labeled_controls(&root_a11y);
    assert!(
        find_accessibility_node(
            &root_a11y,
            AccessibilityRole::Dialog,
            "Slacker fix suggestion"
        )
        .is_some(),
        "{scheme:?}: expected Dialog role with label"
    );
    assert!(
        find_accessibility_node(&root_a11y, AccessibilityRole::Button, "Dismiss").is_some(),
        "{scheme:?}: expected Dismiss button in a11y tree"
    );
    assert!(
        find_accessibility_node(&root_a11y, AccessibilityRole::Button, "Apply suggested fix")
            .is_some(),
        "{scheme:?}: expected Apply button in a11y tree"
    );

    assert_text_contrast(
        app.screen(),
        "text:Suggested fix",
        "id:fix-panel-root",
        WCAG_AA_NORMAL,
        &format!("{scheme:?} suggestion title"),
    );
    let expected_orig = if suggestion.original.is_empty() {
        "(none)"
    } else {
        &suggestion.original
    };
    let expected_repl = if suggestion.replacement.is_empty() {
        "(delete)"
    } else {
        &suggestion.replacement
    };
    assert_text_contrast(
        app.screen(),
        &format!("id:fix-panel-original >> text:{expected_orig}"),
        "id:fix-panel-body",
        WCAG_AA_NORMAL,
        &format!("{scheme:?} suggestion original text"),
    );
    assert_text_contrast(
        app.screen(),
        &format!("id:fix-panel-replacement >> text:{expected_repl}"),
        "id:fix-panel-body",
        WCAG_AA_NORMAL,
        &format!("{scheme:?} suggestion replacement text"),
    );
    assert_text_contrast(
        app.screen(),
        "id:fix-panel-apply >> text:Apply",
        "id:fix-panel-apply",
        WCAG_AA_NORMAL,
        &format!("{scheme:?} Apply button"),
    );
    assert_text_contrast(
        app.screen(),
        "id:fix-panel-dismiss >> text:Dismiss",
        "id:fix-panel-dismiss",
        WCAG_AA_NORMAL,
        &format!("{scheme:?} Dismiss button"),
    );
}

#[test]
fn fix_panel_suggestion_mode_passes_layout_a11y_and_contrast() {
    let cases = [
        sample_suggestion(),
        SuggestionContent {
            paragraph_index: 0,
            span_index: 1,
            start_utf16: 4,
            end_utf16: 9,
            original: String::from("extra"),
            replacement: String::new(),
            explanation: SuggestionContent::default_explanation("extra", ""),
            detail: None,
        },
    ];
    for scheme in [ColorScheme::Light, ColorScheme::Dark] {
        for suggestion in &cases {
            assert_suggestion_layout_a11y_and_contrast(scheme, suggestion);
        }
    }
}

#[test]
fn fix_panel_suggestion_mode_theme_switch_and_dedup_stay_bounded() {
    let payload = FixPanelPayload::Suggestion(sample_suggestion());
    let size = panel_viewport(estimate_payload_height(&payload));
    let channel = HostChannel::new();
    channel
        .send(FIX_PANEL_EVENT_SHOW, payload.to_json())
        .expect("send initial suggestion payload");
    let mut app = start_core_text(fix_panel_root(), size, ColorScheme::Light, channel);
    app.wait_for("Suggested fix")
        .expect("expected initial suggestion");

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

    let ((), dup_work) = measure_work(&mut app, |app| {
        app.send_host_event(FIX_PANEL_EVENT_SHOW, payload.to_json())
            .expect("resend identical suggestion payload");
    });
    assert_eq!(
        dup_work.commits, 0,
        "expected resending identical suggestion payload to skip commits: {dup_work:?}"
    );
}
