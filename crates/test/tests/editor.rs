//! Tier 1 CoreText headless UI-lint tests for [`slacker_ui::EditorView`].

use nsh_core::platform::ColorScheme;
use nsh_engine::{HostChannel, Root};
use slacker_test::{
    LayoutLintOptions, WCAG_AA_NORMAL, accessibility_tree, assert_clean_layout,
    assert_icon_button_tooltips, assert_labeled_controls, assert_text_contrast,
    assert_theme_differs, measure_work, set_color_scheme, start_core_text, viewport,
};
use slacker_ui::{
    DEFAULT_UI_FONT_SIZE, EDITOR_DEFAULT_HEIGHT, EDITOR_DEFAULT_WIDTH, EditorView, UiTypeScale,
};

fn app_viewport() -> nsh_core::geometry::Size<nsh_core::geometry::Points> {
    viewport(
        f32::from(EDITOR_DEFAULT_WIDTH),
        f32::from(EDITOR_DEFAULT_HEIGHT),
    )
}

/// Moved from `crates/app/src/host.rs::tests::root_renders_title_and_status`.
#[test]
fn root_renders_title_and_status() {
    let app = start_core_text(
        Root::of::<EditorView>(),
        app_viewport(),
        ColorScheme::Light,
        HostChannel::new(),
    );
    let texts = app.screen().texts();
    assert!(
        texts.contains(&"Slacker"),
        "expected heading 'Slacker' in rendered texts: {texts:?}"
    );
    assert!(
        texts.iter().any(|line| line.contains("⇧⌘;")),
        "expected hotkey hint in rendered texts: {texts:?}"
    );

    let scale = UiTypeScale::default();
    let title_pt = app
        .screen()
        .span_style("text:Slacker")
        .expect("read title span style")
        .font_size
        .0;
    let hint_pt = app
        .screen()
        .span_style("text:⇧⌘;")
        .expect("read hint span style")
        .font_size
        .0;
    assert!(
        (scale.base() - DEFAULT_UI_FONT_SIZE).abs() < f32::EPSILON,
        "expected default UI font size {DEFAULT_UI_FONT_SIZE}pt, got {}pt",
        scale.base()
    );
    assert!(
        (title_pt - scale.title()).abs() <= slacker_test::LAYOUT_TOLERANCE,
        "expected EditorView title at {}pt, got {title_pt}pt",
        scale.title()
    );
    assert!(
        (hint_pt - scale.body()).abs() <= slacker_test::LAYOUT_TOLERANCE,
        "expected EditorView hint at {}pt, got {hint_pt}pt",
        scale.body()
    );
}

#[test]
fn app_passes_coretext_layout_contrast_a11y_and_render_work() {
    let size = app_viewport();
    let mut app = start_core_text(
        Root::of::<EditorView>(),
        size,
        ColorScheme::Light,
        HostChannel::new(),
    );

    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

    let (light_title_fg, light_bg) = assert_text_contrast(
        app.screen(),
        "text:Slacker",
        "id:app-root",
        WCAG_AA_NORMAL,
        "EditorView Light title",
    );
    let (light_hint_fg, _) = assert_text_contrast(
        app.screen(),
        "text:⇧⌘;",
        "id:app-root",
        WCAG_AA_NORMAL,
        "EditorView Light status hint",
    );

    let light_tree =
        accessibility_tree(app.screen(), None).expect("accessibility root should exist");
    assert_labeled_controls(&light_tree);
    assert_icon_button_tooltips(&mut app);

    let ((), theme_work) = measure_work(&mut app, |app| {
        set_color_scheme(app, ColorScheme::Dark);
    });
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

    let (dark_title_fg, dark_bg) = assert_text_contrast(
        app.screen(),
        "text:Slacker",
        "id:app-root",
        WCAG_AA_NORMAL,
        "EditorView Dark title",
    );
    let (dark_hint_fg, _) = assert_text_contrast(
        app.screen(),
        "text:⇧⌘;",
        "id:app-root",
        WCAG_AA_NORMAL,
        "EditorView Dark status hint",
    );

    assert_theme_differs(light_bg, dark_bg, "EditorView background");
    assert_theme_differs(light_title_fg, dark_title_fg, "EditorView title foreground");
    assert_theme_differs(light_hint_fg, dark_hint_fg, "EditorView hint foreground");

    assert!(
        theme_work.commits > 0,
        "expected theme switch to commit updates: {theme_work:?}"
    );
    assert_eq!(
        theme_work.text_measures, 0,
        "expected pure color scheme switch not to re-measure unchanged text: {theme_work:?}"
    );

    let ((), idle_work) = measure_work(&mut app, |app| {
        set_color_scheme(app, ColorScheme::Dark);
    });
    assert_eq!(
        idle_work.commits, 0,
        "expected redundant Dark color scheme update to commit nothing: {idle_work:?}"
    );
}
