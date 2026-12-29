//! Tier 1 headless `CoreTextEngine` UI-lint helpers for Slacker views.
//!
//! Used by `crates/test/tests/*` to verify layout bounds, clipping/overflow,
//! sibling overlap, Light/Dark WCAG contrast, accessibility trees, render-work
//! budgets, and mount-batch traces with real macOS CoreText metrics.

use std::{
    collections::{HashMap, HashSet},
    io::Write,
    time::{Duration, SystemTime},
};

use nsh_core::{
    AccessibilityRole, MountBatch, NodeId, WorkCounts,
    element::Component,
    geometry::{Bounds, Point, Points, Size},
    platform::{ColorScheme, Idiom, Os},
    time::Clock,
};
use nsh_engine::{EngineConfig, HostChannel, Root};
use nsh_platform_macos::CoreTextEngine;
use nsh_testing::{Headless, LayoutNode, Screen, print_batch, windowed_root};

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

/// Starts a desktop headless engine with a manual [`Clock`] and [`CoreTextEngine`].
///
/// Uses `Os::Web` + `Idiom::Desktop` so any bare `Root::of::<View>()` renders
/// directly into the viewport with a desktop mouse pointer (`hover(...)`) and
/// instant `fast_forward(...)` progression for tooltip and timer invariants
/// without wall-clock sleeps.
///
/// # Panics
///
/// Panics if the headless engine fails to start, resize to `size`, or finish its initial render.
pub fn start_core_text_desktop_manual_clock(
    root: Root,
    size: Size<Points>,
    color_scheme: ColorScheme,
    host: HostChannel,
) -> Headless {
    let mut config = EngineConfig::new(root);
    config.host = host;
    config.ui_sets = vec![nsh_base::registry()];
    config.viewport = size;
    config.environment.os = Os::Web;
    config.environment.idiom = Idiom::Desktop;
    config.environment.color_scheme = color_scheme;
    config.clock = Clock::manual(SystemTime::UNIX_EPOCH).with_frames();
    let mut app = Headless::start_with_text_engine(config, CoreTextEngine::default)
        .expect("headless desktop manual-clock NSH engine with CoreTextEngine should start");
    app.set_viewport(size)
        .expect("viewport should update to requested size");
    app.first_render()
        .expect("initial desktop CoreText render should complete");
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
    let viewport_bounds = Bounds::new(Point::new(Points(0.0), Points(0.0)), size);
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
        let parent_desc = by_id
            .get(&node.parent)
            .map_or_else(|| format!("root#{}", node.parent), |p| describe_node(p));
        assert!(
            node.bounds.size.width.0 > 0.0 && node.bounds.size.height.0 > 0.0,
            "zero-size visible node {desc} (parent {parent_desc}) at bounds {:?}",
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

/// Returns `true` when a button's visible text is icon-only or symbol-only.
///
/// A button whose visible text contains no alphanumeric characters (for example
/// `"×"`, `"⊘"`, `"<"`, `">"`, `"+"`, `"-"`, or empty text for a pure graphic
/// icon) is classified as icon-only. Any button with a word or number label
/// (for example `"Copy"`, `"the"`, `"teh → the"`) returns `false`.
pub fn is_icon_only_label(visible_text: &str) -> bool {
    !visible_text.chars().any(char::is_alphanumeric)
}

/// Verifies Slacker's app-wide UI rule that every visible icon-only button
/// exposes a non-empty popup hint (tooltip) on pointer hover.
///
/// Returns `(selector, tooltip_text)` pairs for all icon-only buttons discovered
/// on screen so callers can also assert exact tooltip copy. Text-labeled buttons
/// (any visible label containing at least one alphanumeric character) are skipped.
///
/// Requires a desktop [`Headless`] session (such as [`start_core_text_desktop_manual_clock`]);
/// when a manual clock is configured, tooltip hover delays advance instantaneously
/// via [`Headless::fast_forward`]. Call after [`assert_clean_layout`] because
/// hovering leaves the final icon button's tooltip overlay mounted.
///
/// # Panics
///
/// Panics if any visible icon-only button fails to hover or does not reveal a
/// non-empty tooltip text after the hover delay.
pub fn assert_icon_button_tooltips(app: &mut Headless) -> Vec<(String, String)> {
    let icon_buttons = collect_icon_only_buttons(app.screen());
    if icon_buttons.is_empty() {
        return Vec::new();
    }

    let baseline_counts = text_counts(app.screen());
    let mut verified = Vec::with_capacity(icon_buttons.len());

    for (selector, visible_text) in icon_buttons {
        app.hover(&selector).unwrap_or_else(|err| {
            panic!(
                "icon-only button {selector} (visible glyph {visible_text:?}) failed to hover: {err}"
            )
        });

        // Past NSH's default 500 ms `HINT_DELAY`; instant under a manual clock.
        if app.fast_forward(Duration::from_millis(600)).is_err() {
            let _ = app.wait_until(
                "icon-only button tooltip should appear on hover",
                Duration::from_millis(900),
                |screen| !added_texts(&baseline_counts, screen).is_empty(),
            );
        }

        let added = added_texts(&baseline_counts, app.screen());
        assert!(
            !added.is_empty(),
            "icon-only button {selector} (visible glyph {visible_text:?}) did not show a popup hint (tooltip) on hover"
        );
        verified.push((selector, added.join(" ")));
    }

    verified
}

fn collect_icon_only_buttons(screen: &Screen) -> Vec<(String, String)> {
    let nodes = screen.layout_nodes();
    let mut children_by_parent: HashMap<NodeId, Vec<&LayoutNode>> = HashMap::new();
    let mut by_id: HashMap<NodeId, &LayoutNode> = HashMap::new();
    for node in &nodes {
        by_id.insert(node.id, node);
        children_by_parent
            .entry(node.parent)
            .or_default()
            .push(node);
    }

    let mut seen_ids = HashSet::new();
    let mut results = Vec::new();

    for node in &nodes {
        if node.hidden {
            continue;
        }
        let Some(test_id) = node.test_id.as_deref() else {
            continue;
        };
        let selector = format!("id:{test_id}");
        let is_button = screen
            .accessibility(Some(&selector))
            .ok()
            .flatten()
            .is_some_and(|a11y| a11y.role == Some(AccessibilityRole::Button));
        if !is_button {
            continue;
        }
        seen_ids.insert(node.id);
        let visible_text = collect_subtree_text(node, &children_by_parent);
        if is_icon_only_label(&visible_text) {
            results.push((selector, visible_text));
        }
    }

    if let Some(root_a11y) = accessibility_tree(screen, None) {
        for a11y in collect_accessibility_nodes(&root_a11y) {
            if a11y.role != Some(AccessibilityRole::Button) || a11y.name.trim().is_empty() {
                continue;
            }
            let selector = format!("role:button[{}]", a11y.name);
            let Ok(node_id) = screen.id(&selector) else {
                continue;
            };
            if !seen_ids.insert(node_id) {
                continue;
            }
            let Some(node) = by_id.get(&node_id) else {
                continue;
            };
            if node.hidden {
                continue;
            }
            let visible_text = collect_subtree_text(node, &children_by_parent);
            if is_icon_only_label(&visible_text) {
                results.push((selector, visible_text));
            }
        }
    }

    results
}

fn collect_subtree_text(
    root: &LayoutNode,
    children_by_parent: &HashMap<NodeId, Vec<&LayoutNode>>,
) -> String {
    let mut out = String::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if node.hidden {
            continue;
        }
        if let Some(layout_text) = &node.text {
            let trimmed = layout_text.text.text.trim();
            if !trimmed.is_empty() {
                if !out.is_empty() {
                    out.push(' ');
                }
                out.push_str(trimmed);
            }
        }
        if let Some(children) = children_by_parent.get(&node.id) {
            stack.extend(children.iter().rev());
        }
    }
    out
}

fn text_counts(screen: &Screen) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    for text in screen.texts() {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            *counts.entry(trimmed.to_owned()).or_insert(0) += 1;
        }
    }
    counts
}

fn added_texts(baseline: &HashMap<String, usize>, screen: &Screen) -> Vec<String> {
    let mut current: HashMap<&str, usize> = HashMap::new();
    let mut added = Vec::new();
    for text in screen.texts() {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }
        let seen = current.entry(trimmed).or_insert(0);
        *seen += 1;
        let base = baseline.get(trimmed).copied().unwrap_or(0);
        if *seen > base {
            added.push(trimmed.to_owned());
        }
    }
    added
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
    use nsh_base::{button, theme, tooltip};
    use nsh_core::{
        platform::ColorScheme,
        prelude::{
            ComponentBuilder, IntoElement, ParentElement, Styled, component, px, text, view,
        },
    };
    use nsh_engine::{HostChannel, Root};

    use super::{
        assert_icon_button_tooltips, is_icon_only_label, start_core_text_desktop_manual_clock,
        viewport,
    };

    #[component]
    fn ValidButtonsFixture() -> impl IntoElement {
        view()
            .flex_row()
            .gap(px(8.0))
            .p(px(12.0))
            .bg(move || theme().background)
            .child(
                button()
                    .test_id("text-apply")
                    .accessibility_label("Apply")
                    .h(px(28.0))
                    .px(px(10.0))
                    .child(text("Apply")),
            )
            .child(
                button()
                    .test_id("icon-close")
                    .accessibility_label("Close")
                    .tooltip(tooltip().child(text("Close")))
                    .w(px(28.0))
                    .h(px(28.0))
                    .child(text("×")),
            )
            .child(
                button()
                    .test_id("icon-prev-disabled")
                    .accessibility_label("Previous suggestion variant")
                    .disabled(true)
                    .tooltip(tooltip().child(text("Previous variant")))
                    .w(px(28.0))
                    .h(px(28.0))
                    .child(text("<")),
            )
    }

    #[component]
    fn MissingTooltipIconFixture() -> impl IntoElement {
        view()
            .flex_row()
            .p(px(12.0))
            .bg(move || theme().background)
            .child(
                button()
                    .test_id("icon-no-tooltip")
                    .accessibility_label("Ignore suggestion")
                    .w(px(28.0))
                    .h(px(28.0))
                    .child(text("⊘")),
            )
    }

    #[test]
    fn classifies_icon_only_vs_text_labels_without_false_positives() {
        for glyph in ["⊘", "×", "<", ">", "+", "-", "⋯", "✕", "", "   "] {
            assert!(
                is_icon_only_label(glyph),
                "expected {glyph:?} to be classified as icon-only"
            );
        }
        for label in ["Copy", "the", "teh → the", "Ignore", "General", "1", "16pt"] {
            assert!(
                !is_icon_only_label(label),
                "expected {label:?} to be classified as text-labeled"
            );
        }
    }

    #[test]
    fn icon_button_tooltip_lint_passes_valid_icon_and_text_buttons() {
        let size = viewport(320.0, 120.0);
        let mut app = start_core_text_desktop_manual_clock(
            Root::of::<ValidButtonsFixture>(),
            size,
            ColorScheme::Light,
            HostChannel::new(),
        );
        super::assert_clean_layout(app.screen(), size, &super::LayoutLintOptions::default());
        let tooltips = assert_icon_button_tooltips(&mut app);
        assert_eq!(
            tooltips,
            vec![
                ("id:icon-close".to_owned(), "Close".to_owned()),
                (
                    "id:icon-prev-disabled".to_owned(),
                    "Previous variant".to_owned(),
                ),
            ],
            "expected only icon-only buttons to be checked and both enabled and disabled tooltips to resolve"
        );
    }

    #[test]
    #[should_panic(expected = "did not show a popup hint (tooltip) on hover")]
    fn icon_button_tooltip_lint_flags_icon_button_without_tooltip() {
        let mut app = start_core_text_desktop_manual_clock(
            Root::of::<MissingTooltipIconFixture>(),
            viewport(200.0, 120.0),
            ColorScheme::Light,
            HostChannel::new(),
        );
        let _ = assert_icon_button_tooltips(&mut app);
    }
}
