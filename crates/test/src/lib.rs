//! Shared Tier 1 headless `CoreTextEngine` UI-lint helpers for Slacker views.
//!
//! Used by `crates/test/tests/*` (and future editor/settings suites) to verify
//! layout bounds, clipping/overflow, sibling overlap, Light/Dark contrast,
//! accessibility trees, and render-work budgets with real macOS CoreText metrics.

use std::{collections::HashMap, io::Write, time::Duration};

use nsh_core::{
    AccessibilityRole, MountBatch, NodeId, WorkCounts,
    access::Capabilities,
    element::{Component, Registry, desktop::window, native_module},
    geometry::{Bounds, Points, Size},
    platform::{ColorScheme, Idiom, Os},
    prelude::{
        Interactive, IntoElement, ParentElement, Styled, component, dynamic, idiom, on_host_event,
        os, signal, view,
    },
};
use nsh_engine::{EngineConfig, HostChannel, Root};
use nsh_platform_macos::CoreTextEngine;
use nsh_testing::{Headless, LayoutNode, Screen, print_batch, windowed_root};
use serde_json::{Value as JsonValue, json};
use slacker_ui::{
    EditorView, FIX_PANEL_POST_APPLY, FIX_PANEL_POST_COPY, FIX_PANEL_POST_DISMISS, FixPanelView,
    SETTINGS_POST_SECTION_CHANGED, SettingsView,
};

mod fixtures;
mod menu_bar_preview;
mod overlay_preview;
mod storybook;

pub use fixtures::{
    Fixture, FixtureContent, FixtureSurface, MEDIUM_WRAPPING_TEXT, all_fixtures, fallback_contents,
    find_fixture, fixture_viewport, fixtures_for_surface, long_scrolling_text, suggestion_contents,
};
pub use menu_bar_preview::{
    APPS_SUBMENU_WIDTH, MENU_BAR_STRIP_HEIGHT, MENU_DROPDOWN_WIDTH, MenuBarPreviewPayload,
    StatusIconPreview, default_status_icon_previews, render_menu_bar_preview,
};
pub use overlay_preview::{
    DraftSurfaceKind, FieldLine, FieldRun, OVERLAY_PREVIEW_HEIGHT, OVERLAY_PREVIEW_WIDTH,
    OverlayFixtureSpec, OverlayPopupState, OverlayPreviewFixture, OverlayPreviewState,
    OverlaySuggestion, overlay_fixture_specs, render_overlay_preview,
};
pub use storybook::{
    HostEventEntry, MAX_EVENT_LOG, StorybookState, StorybookView, format_event_payload,
};

/// Host-to-NSH event instructing [`VisualHarness`] which view to mount.
pub const HARNESS_EVENT_SHOW: &str = "harness.show";

/// Views exposed by [`VisualHarness`] for Tier 2 off-screen macOS testing and interactive walkthroughs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum HarnessView {
    /// Interactive Storybook visual walkthrough shell (`StorybookView`).
    #[default]
    Storybook,
    /// Standalone editor window root (`slacker_ui::EditorView`).
    Editor,
    /// Non-activating floating fix panel (`slacker_ui::FixPanelView`).
    FixPanel,
    /// Settings window shell (`slacker_ui::SettingsView`).
    Settings,
}

impl HarnessView {
    /// Parses a view identifier from a `harness.show` event payload.
    ///
    /// Expects a JSON object `{ "view": "storybook" | "editor" | "fix_panel" | "settings" }`.
    pub fn from_json(payload: &JsonValue) -> Option<Self> {
        match payload.get("view").and_then(JsonValue::as_str)? {
            "storybook" => Some(Self::Storybook),
            "editor" => Some(Self::Editor),
            "fix_panel" => Some(Self::FixPanel),
            "settings" => Some(Self::Settings),
            _ => None,
        }
    }
}

/// Builds least-privilege NSH host capabilities for [`VisualHarness`].
///
/// Grants only the host post names emitted by [`FixPanelView`] and [`SettingsView`].
///
/// # Panics
///
/// Panics if the static capability grant JSON is rejected by `nsh_core`.
pub fn harness_capabilities() -> Capabilities {
    let grants = json!({
        "windows": { "max": 1 },
        "host": [
            FIX_PANEL_POST_APPLY,
            FIX_PANEL_POST_COPY,
            FIX_PANEL_POST_DISMISS,
            SETTINGS_POST_SECTION_CHANGED,
        ]
    });
    Capabilities::from_json(&grants)
        .expect("static visual-harness host capability grant JSON must be valid")
}

/// Registers [`VisualHarness`] as this crate's NSH UI set for `nsh test`.
#[native_module("slacker-test/native")]
fn native(registry: &mut Registry) {
    registry.register::<VisualHarness>();
}

/// Root NSH component for interactive Storybook walkthroughs (`nsh run --target macos`)
/// and Tier 2 off-screen macOS visual tests (`nsh test --target macos --headless`).
///
/// Defaults to [`StorybookView`] when launched interactively. Automated Tier 2 tests switch
/// to bare [`EditorView`], [`FixPanelView`], or [`SettingsView`] by sending
/// [`HARNESS_EVENT_SHOW`] with `{ "view": "storybook" | "editor" | "fix_panel" | "settings" }`.
#[component]
pub fn VisualHarness() -> impl IntoElement {
    let active = signal(HarnessView::default());
    on_host_event(HARNESS_EVENT_SHOW, move |payload| {
        if let Some(next) = HarnessView::from_json(payload) {
            active.set(next);
        }
    });

    let content = move || {
        view()
            .test_id("visual-harness-root")
            .flex_1()
            .w_full()
            .h_full()
            .child(dynamic(move || match active.get() {
                HarnessView::Storybook => StorybookView::element(()).into_element(),
                HarnessView::Editor => EditorView::element(()).into_element(),
                HarnessView::FixPanel => FixPanelView::element(()).into_element(),
                HarnessView::Settings => SettingsView::element(()).into_element(),
            }))
            .into_element()
    };

    if os().is_desktop() && idiom() != Idiom::Terminal {
        window()
            .id("main")
            .title("Slacker Storybook")
            .default_size(viewport(1080.0, 760.0))
            .content(content)
            .into_element()
    } else {
        content()
    }
}

/// Subpixel rounding tolerance in points for CoreText layout checks.
pub const LAYOUT_TOLERANCE: f32 = 0.5;
/// WCAG 2.1 AA minimum contrast ratio for normal body text.
pub const WCAG_AA_NORMAL: f64 = 4.5;
/// WCAG 2.1 AA minimum contrast ratio for large text (`>= 18pt` or bold `>= 14pt`).
pub const WCAG_AA_LARGE: f64 = 3.0;

/// Constructs a point-sized viewport [`Size`].
pub const fn viewport(width: f32, height: f32) -> Size<Points> {
    Size::new(Points(width), Points(height))
}

/// Starts a headless NSH engine backed by [`CoreTextEngine`] and `nsh_base::registry()`.
///
/// # Panics
///
/// Panics if the headless engine fails to start, resize to `size`, or finish its initial render.
pub fn start_core_text(
    root: Root,
    size: Size<Points>,
    color_scheme: ColorScheme,
    host: HostChannel,
) -> Headless {
    let mut config = EngineConfig::new(root);
    config.host = host;
    config.ui_sets = vec![nsh_base::registry()];
    config.viewport = size;
    config.environment.color_scheme = color_scheme;
    let mut app = Headless::start_with_text_engine(config, CoreTextEngine::default)
        .expect("headless NSH engine with CoreTextEngine should start");
    app.set_viewport(size)
        .expect("viewport should update to requested size");
    app.first_render()
        .expect("initial CoreText render should complete");
    app
}

/// Starts a macOS desktop headless engine using [`windowed_root`] and [`CoreTextEngine`].
///
/// Needed for desktop-only behaviors such as window-scoped keyboard navigation.
///
/// # Panics
///
/// Panics if the headless engine fails to start or finish its initial render.
pub fn start_core_text_macos_windowed<C>(
    size: Size<Points>,
    color_scheme: ColorScheme,
    host: HostChannel,
) -> Headless
where
    C: Component,
    C::Props: Default,
{
    let mut config = EngineConfig::new(windowed_root::<C>());
    config.host = host;
    config.ui_sets = vec![nsh_base::registry()];
    config.viewport = size;
    config.environment.os = Os::MacOs;
    config.environment.color_scheme = color_scheme;
    let mut app = Headless::start_with_text_engine(config, CoreTextEngine::default)
        .expect("headless macOS CoreTextEngine should start");
    app.first_render()
        .expect("initial macOS CoreText render should complete");
    app
}

/// Updates the headless surface's [`ColorScheme`] (`Light` or `Dark`).
///
/// # Panics
///
/// Panics if updating the environment fails.
pub fn set_color_scheme(app: &mut Headless, color_scheme: ColorScheme) {
    let label = match color_scheme {
        ColorScheme::Light => "setColorScheme(light)",
        ColorScheme::Dark => "setColorScheme(dark)",
    };
    app.set_environment(label, |env| {
        env.color_scheme = color_scheme;
    })
    .expect("color scheme environment update should succeed");
}

/// Returns the first visible [`LayoutNode`] matching `test_id`.
///
/// # Panics
///
/// Panics if no node in `nodes` carries `test_id`.
pub fn find_layout_node<'a>(nodes: &'a [LayoutNode], test_id: &str) -> &'a LayoutNode {
    nodes
        .iter()
        .find(|node| node.test_id.as_deref() == Some(test_id))
        .unwrap_or_else(|| {
            let ids: Vec<&str> = nodes
                .iter()
                .filter_map(|node| node.test_id.as_deref())
                .collect();
            panic!("expected layout node with test_id {test_id:?}; available: {ids:?}");
        })
}

/// Options controlling [`assert_clean_layout`] checks.
#[derive(Debug, Clone)]
pub struct LayoutLintOptions {
    /// Subpixel tolerance in points.
    pub tolerance: f32,
    /// `test_id` values excluded from zero-size, clipping, and overlap assertions.
    pub ignored_test_ids: Vec<&'static str>,
}

impl Default for LayoutLintOptions {
    fn default() -> Self {
        Self {
            tolerance: LAYOUT_TOLERANCE,
            ignored_test_ids: Vec::new(),
        }
    }
}

/// Asserts that `screen`'s laid-out tree satisfies core visual invariants:
///
/// - No zero-size visible nodes.
/// - No unintended viewport overflow or clipping outside non-scrolling parents.
/// - No overlapping visible sibling nodes.
///
/// # Panics
///
/// Panics with a detailed diagnostic message naming the offending node(s) and bounds.
pub fn assert_clean_layout(screen: &Screen, size: Size<Points>, options: &LayoutLintOptions) {
    let nodes = screen.layout_nodes();
    let by_id: HashMap<NodeId, &LayoutNode> = nodes.iter().map(|node| (node.id, node)).collect();
    let viewport_bounds = Bounds::new(
        nsh_core::geometry::Point::new(Points(0.0), Points(0.0)),
        size,
    );
    let tol = options.tolerance;

    let is_ignored = |node: &LayoutNode| {
        node.test_id
            .as_deref()
            .is_some_and(|id| options.ignored_test_ids.contains(&id))
    };

    let has_scroll_ancestor = |mut parent_id: NodeId| -> bool {
        while let Some(parent) = by_id.get(&parent_id) {
            if parent.scroll.is_some() {
                return true;
            }
            parent_id = parent.parent;
        }
        false
    };

    let mut visible_by_parent: HashMap<NodeId, Vec<&LayoutNode>> = HashMap::new();
    for node in &nodes {
        if node.hidden || is_ignored(node) {
            continue;
        }
        let desc = describe_node(node);
        assert!(
            node.bounds.size.width.0 > 0.0 && node.bounds.size.height.0 > 0.0,
            "zero-size visible node {desc} at bounds {:?}",
            node.bounds
        );

        let inside_scroll = has_scroll_ancestor(node.parent);
        if !inside_scroll {
            assert_within_bounds(
                node.bounds,
                viewport_bounds,
                tol,
                &format!("node {desc} overflows viewport {size:?}"),
            );
        }

        if let Some(parent) = by_id.get(&node.parent)
            && parent.scroll.is_none()
        {
            assert_within_bounds(
                node.bounds,
                parent.bounds,
                tol,
                &format!(
                    "node {desc} overflows parent {} (clips={})",
                    describe_node(parent),
                    parent.clips
                ),
            );
        }

        if !inside_scroll {
            visible_by_parent.entry(node.parent).or_default().push(node);
        }
    }

    for siblings in visible_by_parent.values() {
        for (idx, a) in siblings.iter().enumerate() {
            for b in &siblings[idx + 1..] {
                let overlap = a.bounds.intersect(&b.bounds);
                assert!(
                    overlap.size.width.0 <= tol || overlap.size.height.0 <= tol,
                    "overlapping siblings {} ({:?}) and {} ({:?}), overlap {:?}",
                    describe_node(a),
                    a.bounds,
                    describe_node(b),
                    b.bounds,
                    overlap
                );
            }
        }
    }
}

fn assert_within_bounds(inner: Bounds<Points>, outer: Bounds<Points>, tol: f32, context: &str) {
    let within = inner.left() >= outer.left() - Points(tol)
        && inner.top() >= outer.top() - Points(tol)
        && inner.right() <= outer.right() + Points(tol)
        && inner.bottom() <= outer.bottom() + Points(tol);
    assert!(
        within,
        "{context}: inner {inner:?} outside outer {outer:?} (tolerance {tol}pt)"
    );
}

fn describe_node(node: &LayoutNode) -> String {
    match node.test_id.as_deref() {
        Some(test_id) => format!("{:?}#{}[test_id={test_id}]", node.kind, node.id),
        None => format!("{:?}#{}", node.kind, node.id),
    }
}

/// Computes WCAG 2.1 relative luminance for a packed `0xRRGGBBAA` sRGB color.
pub fn relative_luminance(rgba: u32) -> f64 {
    let r = channel_to_linear((rgba >> 24) & 0xff);
    let g = channel_to_linear((rgba >> 16) & 0xff);
    let b = channel_to_linear((rgba >> 8) & 0xff);
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn channel_to_linear(channel: u32) -> f64 {
    let srgb = f64::from(channel) / 255.0;
    if srgb <= 0.04045 {
        srgb / 12.92
    } else {
        ((srgb + 0.055) / 1.055).powf(2.4)
    }
}

/// Computes WCAG 2.1 contrast ratio (`1.0..=21.0`) between two `0xRRGGBBAA` colors.
pub fn contrast_ratio(fg_rgba: u32, bg_rgba: u32) -> f64 {
    let fg = relative_luminance(fg_rgba);
    let bg = relative_luminance(bg_rgba);
    let (lighter, darker) = if fg >= bg { (fg, bg) } else { (bg, fg) };
    (lighter + 0.05) / (darker + 0.05)
}

/// Resolves foreground text color and background view color, asserting WCAG contrast.
///
/// Returns `(fg_rgba, bg_rgba)` so callers can compare resolved Light vs. Dark tokens.
///
/// # Panics
///
/// Panics if either selector cannot be resolved, if the background is transparent,
/// or if the contrast ratio falls below `min_ratio`.
pub fn assert_text_contrast(
    screen: &Screen,
    text_selector: &str,
    bg_selector: &str,
    min_ratio: f64,
    context: &str,
) -> (u32, u32) {
    let fg = screen
        .span_style(text_selector)
        .unwrap_or_else(|err| {
            panic!("{context}: failed to read span_style({text_selector:?}): {err}")
        })
        .color
        .0;
    let bg = screen
        .view_style(bg_selector)
        .unwrap_or_else(|err| {
            panic!("{context}: failed to read view_style({bg_selector:?}): {err}")
        })
        .and_then(|style| style.background_color)
        .unwrap_or_else(|| {
            panic!("{context}: view {bg_selector:?} is missing or has transparent background")
        });
    let ratio = contrast_ratio(fg, bg);
    assert!(
        ratio >= min_ratio,
        "{context}: contrast ratio {ratio:.2}:1 below {min_ratio:.2}:1 for {text_selector:?} (#{fg:08x}) on {bg_selector:?} (#{bg:08x})"
    );
    (fg, bg)
}

/// Asserts that a resolved color token changed between Light and Dark appearances.
///
/// # Panics
///
/// Panics if `light_rgba == dark_rgba`.
pub fn assert_theme_differs(light_rgba: u32, dark_rgba: u32, label: &str) {
    assert_ne!(
        light_rgba, dark_rgba,
        "{label}: expected distinct Light (#{light_rgba:08x}) and Dark (#{dark_rgba:08x}) colors"
    );
}

/// Owned snapshot of an accessibility node returned by [`Screen::accessibility`].
///
/// `nsh-testing` 0.11 does not re-export its internal `AccessibilityNode` type at
/// the crate root, so this snapshot gives callers a nameable, `Debug`-printable tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct A11yNode {
    /// Accessibility role, if assigned.
    pub role: Option<AccessibilityRole>,
    /// Explicit accessibility label, if set.
    pub label: Option<String>,
    /// Computed accessible name (label, or descendant text).
    pub name: String,
    /// Whether the control is disabled.
    pub disabled: bool,
    /// Whether the control is selected.
    pub selected: bool,
    /// Accessibility description, if set.
    pub description: Option<String>,
    /// Heading or outline level, if set.
    pub level: Option<u32>,
    /// Child accessibility nodes in tree order.
    pub children: Vec<Self>,
}

/// Captures an owned [`A11yNode`] tree from [`Screen::accessibility`].
///
/// # Panics
///
/// Panics if querying the accessibility tree fails.
pub fn accessibility_tree(screen: &Screen, selector: Option<&str>) -> Option<A11yNode> {
    let root = screen
        .accessibility(selector)
        .expect("accessibility tree query should succeed")?;
    // Iterative conversion avoids naming `nsh_testing`'s unexported `AccessibilityNode` type.
    let mut nodes: Vec<A11yNode> = Vec::new();
    let mut parent_indices: Vec<Option<usize>> = Vec::new();
    let mut stack = vec![(root, None)];
    while let Some((node, parent_idx)) = stack.pop() {
        let idx = nodes.len();
        parent_indices.push(parent_idx);
        let children = node.children;
        nodes.push(A11yNode {
            role: node.role,
            label: node.label,
            name: node.name,
            disabled: node.disabled,
            selected: node.selected,
            description: node.description,
            level: node.level,
            children: Vec::new(),
        });
        for child in children.into_iter().rev() {
            stack.push((child, Some(idx)));
        }
    }
    while let Some(mut node) = nodes.pop() {
        node.children.reverse();
        let idx = nodes.len();
        if let Some(parent_idx) = parent_indices[idx] {
            nodes[parent_idx].children.push(node);
        } else {
            return Some(node);
        }
    }
    None
}

/// Flattens an accessibility tree in pre-order traversal.
pub fn collect_accessibility_nodes(root: &A11yNode) -> Vec<&A11yNode> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        out.push(node);
        stack.extend(node.children.iter().rev());
    }
    out
}

/// Finds the first accessibility node matching `role` and exact accessible `name`.
pub fn find_accessibility_node<'a>(
    root: &'a A11yNode,
    role: AccessibilityRole,
    name: &str,
) -> Option<&'a A11yNode> {
    collect_accessibility_nodes(root)
        .into_iter()
        .find(|node| node.role == Some(role) && node.name == name)
}

/// Asserts that interactive accessibility controls expose non-empty accessible names.
///
/// # Panics
///
/// Panics if any interactive control has an empty accessible name.
pub fn assert_labeled_controls(root: &A11yNode) {
    for node in collect_accessibility_nodes(root) {
        let interactive = matches!(
            node.role,
            Some(
                AccessibilityRole::Button
                    | AccessibilityRole::Link
                    | AccessibilityRole::Checkbox
                    | AccessibilityRole::Switch
                    | AccessibilityRole::Tab
                    | AccessibilityRole::Tablist
                    | AccessibilityRole::Textbox
                    | AccessibilityRole::Search
                    | AccessibilityRole::Combobox
                    | AccessibilityRole::Radio
            )
        );
        if interactive {
            assert!(
                !node.name.trim().is_empty(),
                "interactive accessibility node {:?} is missing an accessible name",
                node.role
            );
        }
    }
}

/// Difference between two [`WorkCounts`] snapshots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkDelta {
    /// Ops applied.
    pub ops: u64,
    /// Commits that changed something.
    pub commits: u64,
    /// Mount items emitted across commits.
    pub mount_items: u64,
    /// Non-cached node layouts computed.
    pub layouts: u64,
    /// Non-cached text measurements performed.
    pub text_measures: u64,
    /// Cached node layouts reused.
    pub layout_cache_hits: u64,
    /// Cached text measurements reused.
    pub text_cache_hits: u64,
    /// Resolved class styles taken from cache.
    pub style_cache_hits: u64,
    /// Class styles resolved without cache hit.
    pub style_cache_misses: u64,
    /// List cells bound.
    pub list_binds: u64,
    /// Texts prepared by the text engine.
    pub text_prepares: u64,
    /// Final text layouts shared from the measure cache.
    pub text_layout_shared: u64,
}

/// Computes the saturating delta `after - before` across all [`WorkCounts`] fields.
pub const fn work_delta(before: WorkCounts, after: WorkCounts) -> WorkDelta {
    WorkDelta {
        ops: after.ops.saturating_sub(before.ops),
        commits: after.commits.saturating_sub(before.commits),
        mount_items: after.mount_items.saturating_sub(before.mount_items),
        layouts: after.layouts.saturating_sub(before.layouts),
        text_measures: after.text_measures.saturating_sub(before.text_measures),
        layout_cache_hits: after
            .layout_cache_hits
            .saturating_sub(before.layout_cache_hits),
        text_cache_hits: after.text_cache_hits.saturating_sub(before.text_cache_hits),
        style_cache_hits: after
            .style_cache_hits
            .saturating_sub(before.style_cache_hits),
        style_cache_misses: after
            .style_cache_misses
            .saturating_sub(before.style_cache_misses),
        list_binds: after.list_binds.saturating_sub(before.list_binds),
        text_prepares: after.text_prepares.saturating_sub(before.text_prepares),
        text_layout_shared: after
            .text_layout_shared
            .saturating_sub(before.text_layout_shared),
    }
}

/// Runs `action` on `app` and returns its result alongside the [`WorkDelta`] incurred.
///
/// # Panics
///
/// Panics if reading `work_counts()` fails before or after `action`.
pub fn measure_work<T>(
    app: &mut Headless,
    action: impl FnOnce(&mut Headless) -> T,
) -> (T, WorkDelta) {
    let before = app
        .work_counts()
        .expect("reading initial work_counts should succeed");
    let result = action(app);
    let after = app
        .work_counts()
        .expect("reading updated work_counts should succeed");
    (result, work_delta(before, after))
}

/// Formats a single [`MountBatch`] using [`nsh_testing::print_batch`] for layout debugging.
pub fn format_batch_trace(batch: &MountBatch, step: &str) -> String {
    let mut buf = Vec::new();
    print_batch(&mut buf, step, batch);
    String::from_utf8_lossy(&buf).into_owned()
}

/// Drains available mount batches from `app` and prints them via [`nsh_testing::print_batch`].
///
/// Returns the number of batches traced.
pub fn trace_batches(
    app: &mut Headless,
    step: &str,
    out: &mut dyn Write,
    timeout: Duration,
) -> usize {
    let mut count = 0;
    while let Some(batch) = app.next_batch(timeout) {
        print_batch(out, step, &batch);
        count += 1;
    }
    count
}

#[cfg(test)]
mod tests {
    use nsh_core::platform::ColorScheme;
    use nsh_engine::{HostChannel, Root};
    use serde_json::json;
    use slacker_ui::{
        FIX_PANEL_EVENT_SHOW, FallbackReason, FixPanelContent, SETTINGS_EVENT_SELECT_SECTION,
        SettingsSection,
    };

    use super::{
        HARNESS_EVENT_SHOW, HarnessView, VisualHarness, harness_capabilities, start_core_text,
        viewport,
    };

    #[test]
    fn harness_view_parses_known_names_and_rejects_unknown() {
        assert_eq!(
            HarnessView::from_json(&json!({ "view": "storybook" })),
            Some(HarnessView::Storybook),
            "expected storybook view payload to parse"
        );
        assert_eq!(
            HarnessView::from_json(&json!({ "view": "editor" })),
            Some(HarnessView::Editor),
            "expected editor view payload to parse"
        );
        assert_eq!(
            HarnessView::from_json(&json!({ "view": "fix_panel" })),
            Some(HarnessView::FixPanel),
            "expected fix_panel view payload to parse"
        );
        assert_eq!(
            HarnessView::from_json(&json!({ "view": "settings" })),
            Some(HarnessView::Settings),
            "expected settings view payload to parse"
        );
        assert_eq!(
            HarnessView::from_json(&json!({ "view": "unknown" })),
            None,
            "expected unknown view name to be ignored"
        );
        assert_eq!(
            HarnessView::from_json(&json!({})),
            None,
            "expected missing view field to be ignored"
        );
    }

    #[test]
    fn visual_harness_switches_between_views_via_host_event() {
        let root = Root::of::<VisualHarness>().capabilities(harness_capabilities());
        let mut app = start_core_text(
            root,
            viewport(1080.0, 760.0),
            ColorScheme::Light,
            HostChannel::new(),
        );

        assert!(
            app.shows("Slacker Storybook"),
            "expected VisualHarness to default to StorybookView"
        );
        assert!(
            app.shows("Ready — press ⌃⌥G in an enabled app"),
            "expected Storybook initial fixture to preview EditorView"
        );

        app.send_host_event(HARNESS_EVENT_SHOW, json!({ "view": "fix_panel" }))
            .expect("send harness.show for fix_panel");
        let payload = FixPanelContent {
            reason: FallbackReason::LargeRewrite {
                distance_percent: Some(42),
            },
            suggested_text: String::from("Updated fix text."),
            detail: None,
        };
        app.send_host_event(FIX_PANEL_EVENT_SHOW, payload.to_json())
            .expect("send fix_panel.show payload");
        app.wait_for("Large rewrite")
            .expect("expected FixPanelView heading after switching via harness.show");
        assert!(
            app.shows("Updated fix text."),
            "expected FixPanelView body text after switching"
        );

        app.send_host_event(HARNESS_EVENT_SHOW, json!({ "view": "settings" }))
            .expect("send harness.show for settings");
        app.send_host_event(
            SETTINGS_EVENT_SELECT_SECTION,
            SettingsSection::ModelBackend.to_json(),
        )
        .expect("send settings.select_section payload");
        app.wait_for(SettingsSection::ModelBackend.placeholder_heading())
            .expect("expected SettingsView pane after switching via harness.show");

        app.send_host_event(HARNESS_EVENT_SHOW, json!({ "view": "nonexistent" }))
            .expect("send ignored harness.show event");
        assert!(
            app.shows(SettingsSection::ModelBackend.placeholder_heading()),
            "expected unknown harness.show view to leave current view mounted"
        );

        app.send_host_event(HARNESS_EVENT_SHOW, json!({ "view": "editor" }))
            .expect("send harness.show back to editor");
        app.wait_for("Ready — press ⌃⌥G in an enabled app")
            .expect("expected EditorView after switching back");
        assert!(
            !app.shows("Slacker Storybook"),
            "expected bare EditorView without Storybook chrome"
        );

        app.send_host_event(HARNESS_EVENT_SHOW, json!({ "view": "storybook" }))
            .expect("send harness.show back to storybook");
        app.wait_for("Slacker Storybook")
            .expect("expected StorybookView after switching back");
    }
}
