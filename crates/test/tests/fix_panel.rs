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
    accessibility_tree, assert_clean_layout, assert_labeled_controls, assert_text_contrast,
    assert_theme_differs, contrast_ratio, find_accessibility_node, find_fixture, find_layout_node,
    fixtures_for_surface, format_batch_trace, long_scrolling_text, measure_work, set_color_scheme,
    start_core_text, trace_batches, viewport,
};
use slacker_ui::{
    DEFAULT_UI_FONT_SIZE, DictionaryChoicesContent, FIX_PANEL_EVENT_SHOW, FIX_PANEL_POST_APPLY,
    FIX_PANEL_POST_COPY, FIX_PANEL_POST_DISMISS, FIX_PANEL_POST_IGNORE, FallbackReason,
    FixPanelContent, FixPanelPayload, FixPanelView, MAX_DICTIONARY_CHOICES, MAX_PANEL_HEIGHT,
    MIN_PANEL_HEIGHT, PANEL_WIDTH, SuggestionBadge, SuggestionContent, SuggestionVariantsContent,
    UiTypeScale, estimate_panel_height, estimate_payload_height, fix_panel_capabilities,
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

fn fix_panel_fixtures() -> Vec<Fixture> {
    fixtures_for_surface(FixtureSurface::FixPanel)
}

fn fixture_payload(id: &str) -> FixPanelPayload {
    let fixtures = fix_panel_fixtures();
    let fixture =
        find_fixture(&fixtures, id).unwrap_or_else(|| panic!("expected fix panel fixture {id:?}"));
    match &fixture.content {
        FixtureContent::FixPanel(payload) => payload.clone(),
        other => panic!("expected FixPanel payload for {id:?}, got {other:?}"),
    }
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

fn show_payload(app: &mut Headless, payload: &FixPanelPayload) {
    app.send_host_event(FIX_PANEL_EVENT_SHOW, payload.to_json())
        .expect("send fix_panel.show payload");
    app.wait_for(payload.title())
        .expect("expected updated payload title");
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
        &format!("id:fix-panel-header >> text:{}", payload.title()),
        "id:fix-panel-root",
        WCAG_AA_NORMAL,
        &format!("{context} title"),
    );
    assert_text_contrast(
        screen,
        &format!("id:fix-panel-header >> text:/^{}$/", payload.badge()),
        "id:fix-panel-root",
        WCAG_AA_NORMAL,
        &format!("{context} badge check"),
    );

    match payload {
        FixPanelPayload::DictionaryChoices(dict) => {
            for (idx, choice) in dict.visible_choices().iter().enumerate() {
                assert_text_contrast(
                    screen,
                    &format!("id:fix-panel-choice-{idx} >> text:{choice}"),
                    &format!("id:fix-panel-choice-{idx}"),
                    WCAG_AA_NORMAL,
                    &format!("{context} pill {idx}"),
                );
            }
            assert_text_contrast(
                screen,
                "id:fix-panel-ignore >> text:Ignore",
                "id:fix-panel-root",
                WCAG_AA_NORMAL,
                &format!("{context} Ignore"),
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
                "id:fix-panel-ignore >> text:Ignore",
                "id:fix-panel-root",
                WCAG_AA_NORMAL,
                &format!("{context} Ignore"),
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
                "{context}: expected clickable diff Apply button"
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
    assert!(
        fixtures.len() >= 16,
        "expected full fix panel fixture matrix, got {}",
        fixtures.len()
    );

    for scheme in [ColorScheme::Light, ColorScheme::Dark] {
        for fixture in &fixtures {
            let FixtureContent::FixPanel(ref payload) = fixture.content else {
                panic!("expected FixPanel content for {}", fixture.id);
            };
            let estimated = estimate_payload_height(payload);
            assert!(
                (MIN_PANEL_HEIGHT..=MAX_PANEL_HEIGHT).contains(&estimated),
                "{}: estimate {estimated} outside [{MIN_PANEL_HEIGHT}, {MAX_PANEL_HEIGHT}]",
                fixture.id
            );
            let size = panel_viewport(estimated);
            let channel = HostChannel::new();
            channel
                .send(FIX_PANEL_EVENT_SHOW, payload.to_json())
                .expect("send fixture show event");

            let context = format!("{} ({scheme:?})", fixture.id);
            let mut app = start_core_text(fix_panel_root(), size, scheme, channel);
            app.wait_for(payload.title())
                .unwrap_or_else(|_| panic!("{context}: title {:?} not rendered", payload.title()));

            assert_no_scroll_nodes(app.screen(), &context);
            assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());
            assert!(
                app.shows(payload.badge()),
                "{context}: expected badge {:?}",
                payload.badge()
            );
            assert!(
                !app.shows("Dismiss"),
                "{context}: legacy Dismiss text button must be removed"
            );
            assert_fixture_a11y(app.screen(), payload, &context);
            assert_fixture_contrast(app.screen(), payload, &context);

            let scale = UiTypeScale::new(DEFAULT_UI_FONT_SIZE);
            assert_control_hit_height(
                app.screen(),
                "fix-panel-dismiss",
                scale.control_height(),
                &format!("{context} Close button"),
            );
        }
    }
}

fn assert_fallback_type_scale(screen: &Screen, scale: UiTypeScale) {
    assert_font_size(
        screen,
        "id:fix-panel-header >> text:Large rewrite",
        scale.meta(),
        "fallback title",
    );
    assert_font_size(
        screen,
        "id:fix-panel-header >> text:/^Review$/",
        scale.meta(),
        "fallback badge",
    );
    assert_font_size(
        screen,
        "text:Rewrite changed 42%",
        scale.secondary(),
        "fallback message",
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
    assert_font_size(
        screen,
        "text:Esc to close",
        scale.meta(),
        "Esc to close hint",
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
        panel_viewport(estimate_payload_height(&fallback)),
        ColorScheme::Light,
        ch,
    );
    app.wait_for("Large rewrite").expect("fallback rendered");
    assert_fallback_type_scale(app.screen(), scale);

    let dict = fixture_payload("fix-panel-dictionary-choices");
    show_payload(&mut app, &dict);
    assert_font_size(
        app.screen(),
        "id:fix-panel-choice-0 >> text:the",
        scale.body(),
        "dictionary pill text",
    );
    assert_font_size(
        app.screen(),
        "id:fix-panel-ignore >> text:Ignore",
        scale.secondary(),
        "Ignore label",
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
    show_payload(&mut app, &variants);
    assert_variants_type_scale(app.screen(), scale);
}

#[test]
fn fix_panel_theme_tokens_differ_across_light_and_dark() {
    // Diff span fg/bg pairs
    let suggestion = fixture_payload("fix-panel-suggestion-replace");
    let ch = HostChannel::new();
    ch.send(FIX_PANEL_EVENT_SHOW, suggestion.to_json())
        .expect("send suggestion");
    let mut app = start_core_text(
        fix_panel_root(),
        panel_viewport(estimate_payload_height(&suggestion)),
        ColorScheme::Light,
        ch,
    );
    app.wait_for("Suggested fix").expect("suggestion rendered");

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

    // Dictionary pill fg/bg pairs
    let dict = fixture_payload("fix-panel-dictionary-choices");
    show_payload(&mut app, &dict);
    let (dark_pill_text, dark_pill_fill) = assert_text_contrast(
        app.screen(),
        "id:fix-panel-choice-0 >> text:the",
        "id:fix-panel-choice-0",
        WCAG_AA_NORMAL,
        "Dark pill",
    );
    set_color_scheme(&mut app, ColorScheme::Light);
    let (light_pill_text, light_pill_fill) = assert_text_contrast(
        app.screen(),
        "id:fix-panel-choice-0 >> text:the",
        "id:fix-panel-choice-0",
        WCAG_AA_NORMAL,
        "Light pill",
    );
    assert_theme_differs(light_pill_text, dark_pill_text, "pill fg");
    assert_theme_differs(light_pill_fill, dark_pill_fill, "pill bg");
}

#[test]
fn fix_panel_dictionary_pills_apply_ignore_dismiss_and_cap_at_five() {
    let channel = HostChannel::new();
    let posts = record_channel_posts(&channel);

    let dict_payload = fixture_payload("fix-panel-dictionary-choices-capped");
    let FixPanelPayload::DictionaryChoices(ref dict) = dict_payload else {
        panic!("expected DictionaryChoices");
    };
    channel
        .send(FIX_PANEL_EVENT_SHOW, dict_payload.to_json())
        .expect("send capped dictionary payload");

    let mut app = start_desktop_fix_panel(
        panel_viewport(estimate_payload_height(&dict_payload)),
        ColorScheme::Light,
        channel,
    );
    app.wait_for("Spelling suggestions")
        .expect("dictionary card rendered");
    assert_no_scroll_nodes(app.screen(), "capped dictionary");

    let resting_pill = app
        .screen()
        .view_style("id:fix-panel-choice-0")
        .expect("read resting pill style")
        .expect("pill style present");
    app.hover("id:fix-panel-choice-0")
        .expect("hover first dictionary pill");
    let hovered_pill = app
        .screen()
        .view_style("id:fix-panel-choice-0")
        .expect("read hovered pill style")
        .expect("hovered pill style present");
    assert!(
        hovered_pill.background_color != resting_pill.background_color
            || hovered_pill.border_colors != resting_pill.border_colors,
        "expected dictionary pill hover highlight to change background or border"
    );

    let nodes = app.screen().layout_nodes();
    for idx in 0..MAX_DICTIONARY_CHOICES {
        assert!(
            nodes
                .iter()
                .any(|n| n.test_id.as_deref() == Some(&format!("fix-panel-choice-{idx}"))),
            "expected pill fix-panel-choice-{idx}"
        );
    }
    assert!(
        nodes
            .iter()
            .all(|n| n.test_id.as_deref() != Some("fix-panel-choice-5")),
        "must cap visible dictionary pills at {MAX_DICTIONARY_CHOICES}"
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

    // Click pill 2 -> posts fix_panel.apply with choice[2]
    let expected_choice = dict.suggestion_for_choice(2).expect("choice 2");
    app.press("id:fix-panel-choice-2")
        .expect("press third dictionary pill");
    app.wait_until("apply arrives", Duration::from_secs(1), |_| {
        !posts.applied.lock().expect("applied lock").is_empty()
    })
    .expect("fix_panel.apply should arrive");
    assert_eq!(
        *posts.applied.lock().expect("applied lock"),
        vec![expected_choice]
    );

    // Ignore -> posts fix_panel.ignore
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

    // Close [×] -> posts fix_panel.dismiss WITHOUT incrementing ignore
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

fn assert_truncated_fallback_copy_and_no_hover(app: &mut Headless, posts: &RecordedPosts) {
    let truncated = fixture_payload("fix-panel-long-truncated");
    let full_text = long_scrolling_text();
    let ((), transition_work) = measure_work(app, |app| {
        show_payload(app, &truncated);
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

#[test]
fn fix_panel_suggestion_click_to_apply_and_fallback_copy_full_text() {
    let channel = HostChannel::new();
    let posts = record_channel_posts(&channel);

    let replace = fixture_payload("fix-panel-suggestion-replace");
    channel
        .send(FIX_PANEL_EVENT_SHOW, replace.to_json())
        .expect("send replace payload");

    let mut app = start_desktop_fix_panel(
        panel_viewport(estimate_payload_height(&replace)),
        ColorScheme::Light,
        channel,
    );
    app.wait_for("Suggested fix")
        .expect("replace card rendered");
    assert!(
        !app.shows("Original") && !app.shows("Suggested"),
        "inline diff replaces separate Original/Suggested labels"
    );
    assert!(
        !app.shows("Apply") && !app.shows("Dismiss"),
        "no separate Apply/Dismiss text buttons"
    );

    let resting_diff = app
        .screen()
        .view_style("id:fix-panel-apply")
        .expect("read resting diff style")
        .expect("diff style present");
    app.hover("id:fix-panel-apply")
        .expect("hover clickable diff");
    let hovered_diff = app
        .screen()
        .view_style("id:fix-panel-apply")
        .expect("read hovered diff style")
        .expect("hovered diff style present");
    assert_ne!(
        hovered_diff.background_color, resting_diff.background_color,
        "expected clickable diff hover highlight to change background"
    );

    app.press("id:fix-panel-apply")
        .expect("click inline diff to apply");
    app.wait_until("apply arrives", Duration::from_secs(1), |_| {
        !posts.applied.lock().expect("applied lock").is_empty()
    })
    .expect("fix_panel.apply should arrive");
    assert_eq!(
        posts.applied.lock().expect("applied lock")[0],
        replace.active_suggestion(0).expect("replace suggestion")
    );

    let insert = fixture_payload("fix-panel-suggestion-insert");
    show_payload(&mut app, &insert);
    assert!(
        app.screen()
            .layout_nodes()
            .iter()
            .all(|n| n.test_id.as_deref() != Some("fix-panel-original")),
        "pure insertion must omit removed span"
    );
    let delete = fixture_payload("fix-panel-suggestion-delete");
    show_payload(&mut app, &delete);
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
        panel_viewport(estimate_payload_height(&variants_payload)),
        ColorScheme::Light,
        channel,
    );
    app.wait_for(&group.variants[0].explanation)
        .expect("variant 0 explanation shown");
    assert_stepper_states(
        app.screen(),
        ControlState::Disabled,
        ControlState::Enabled,
        "index 0",
    );

    let ((), step_work) = measure_work(&mut app, |app| {
        app.press("id:fix-panel-next-variant")
            .expect("press next variant");
        app.wait_for(&group.variants[1].explanation)
            .expect("variant 1 explanation shown");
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
    app.wait_for(&group.variants[2].explanation)
        .expect("variant 2 explanation shown");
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
    app.wait_for(&group.variants[0].explanation)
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
        panel_viewport(estimate_payload_height(&single_ai)),
        ColorScheme::Light,
        channel,
    );
    app.wait_for(single_ai.title())
        .expect("single AI rewrite rendered");
    let a11y_single = accessibility_tree(app.screen(), None).expect("single ai a11y");
    assert_variant_controls_a11y(
        &a11y_single,
        SteppersVisibility::Hidden,
        "single-variant AI rewrite",
    );
}

#[test]
fn fix_panel_estimate_panel_height_matches_coretext_truncation() {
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
        ("ai-rewrite", fixture_payload("fix-panel-ai-rewrite")),
        ("variants", fixture_payload("fix-panel-suggestion-variants")),
    ];

    for (label, payload) in cases {
        let estimated = estimate_payload_height(&payload);
        assert!(
            (MIN_PANEL_HEIGHT..=MAX_PANEL_HEIGHT).contains(&estimated),
            "{label}: estimate {estimated} out of [{MIN_PANEL_HEIGHT}, {MAX_PANEL_HEIGHT}]"
        );
        if label == "medium" {
            assert!(
                estimated > MIN_PANEL_HEIGHT && estimated < MAX_PANEL_HEIGHT,
                "{label}: expected medium estimate strictly inside ({MIN_PANEL_HEIGHT}, {MAX_PANEL_HEIGHT}), got {estimated}"
            );
        }
        let size = panel_viewport(estimated);
        let channel = HostChannel::new();
        channel
            .send(FIX_PANEL_EVENT_SHOW, payload.to_json())
            .expect("send height parity payload");
        let mut app = start_core_text(fix_panel_root(), size, ColorScheme::Light, channel);
        app.wait_for(payload.title())
            .expect("expected panel rendered");

        assert_no_scroll_nodes(app.screen(), label);
        assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());
    }

    // Confirm dictionary pill height estimate handles max 5 choices.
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
