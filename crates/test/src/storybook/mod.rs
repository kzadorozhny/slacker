//! Interactive Storybook-like visual walkthrough shell for Slacker UI fixtures.
//!
//! Renders a grouped fixture picker sidebar, a viewport-framed preview stage using
//! the real `slacker_ui` components, a Light/Dark theme toggle, keyboard prev/next
//! stepping, and an inline host-action event log.

use std::collections::HashSet;

use nsh_base::{button, theme};
use nsh_core::{
    element::Signal,
    platform::Appearance,
    prelude::{
        AccessibilityRole, Accessible, ComponentBuilder, FontWeight, Interactive, IntoElement,
        Length, ParentElement, SharedString, Styled, component, dark, dynamic, on_key, px, scroll,
        set_color_scheme, signal, text, view, when,
    },
};
use serde_json::Value as JsonValue;
use slacker_ui::{
    DEFAULT_UI_FONT_SIZE, FixPanelPayload, MAX_UI_FONT_SIZE, MIN_UI_FONT_SIZE, PanelPlacement,
    SETTINGS_POST_SECTION_CHANGED, SettingsSection, UI_FONT_SIZE_STEP,
    render_fix_panel_with_placement, render_settings_with_font_size,
};

pub(crate) mod menu_bar;
pub(crate) mod overlay;

use crate::fixtures::{Fixture, FixtureContent, FixtureSurface, all_fixtures};
use menu_bar::{MenuBarPreviewPayload, render_menu_bar_preview};
use overlay::{OverlayPreviewState, overlay_fixture_specs, render_overlay_preview};

/// Fixed sidebar width in points for the grouped fixture picker.
const SIDEBAR_WIDTH: f32 = 256.0;
/// Fixed height in points for the inline host-action event log panel.
const EVENT_LOG_HEIGHT: f32 = 140.0;
/// Maximum number of host-action entries retained in the inline event log.
pub const MAX_EVENT_LOG: usize = 50;

const DEFAULT_FONT_SIZE_PT: u8 = 16;
const MIN_FONT_SIZE_PT: u8 = 12;
const MAX_FONT_SIZE_PT: u8 = 24;
const FONT_SIZE_STEP_PT: u8 = 2;

/// Proportional font-size hierarchy for Storybook shell chrome, derived from a
/// single GPUI-style base `ui_font_size` (16pt default, matching Zed / quiet-md).
///
/// Ratios follow GPUI's `rems` UI scale (`1.0`, `0.875`, `0.75`, `0.625`).
#[derive(Debug, Clone, Copy, PartialEq)]
struct ChromeTypeScale {
    base: f32,
}

impl ChromeTypeScale {
    const fn new(base: f32) -> Self {
        Self { base }
    }

    /// Sidebar header title and toolbar fixture title (`1.0 rem` = 16pt at default).
    fn heading(self) -> f32 {
        self.base
    }

    /// Primary interactive controls, fixture labels, and section headings (`0.875 rem` = 14pt at default).
    fn body(self) -> f32 {
        self.base * 0.875
    }

    /// Group headings, subtitles, toolbar position, and event log entries (`0.75 rem` = 12pt at default).
    fn secondary(self) -> f32 {
        self.base * 0.75
    }

    /// Pill badges and fixture viewport dimensions (`0.625 rem` = 10pt at default).
    fn meta(self) -> f32 {
        self.base * 0.625
    }

    /// Toolbar button height scaled so text never clips at large font sizes.
    fn control_height(self) -> f32 {
        (self.body() * 2.0).max(28.0)
    }
}

/// Fixed proportional scale for Storybook shell chrome (always 16pt base).
const CHROME_SCALE: ChromeTypeScale = ChromeTypeScale::new(DEFAULT_UI_FONT_SIZE);

/// Single logged host action emitted by a previewed `slacker-ui` view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostEventEntry {
    /// Monotonic 1-based sequence number within this walkthrough session.
    pub seq: u64,
    /// Host post name (for example `fix_panel.apply` or `settings.section_changed`).
    pub name: &'static str,
    /// Compact JSON payload emitted with the action.
    pub payload: String,
}

/// Pure navigation, theme, sidebar-group, preview UI font-size, and event-log state for [`StorybookView`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorybookState {
    fixtures: Vec<Fixture>,
    selected_index: usize,
    appearance: Appearance,
    font_size_pt: u8,
    collapsed_surfaces: HashSet<FixtureSurface>,
    next_event_seq: u64,
    events: Vec<HostEventEntry>,
}

impl StorybookState {
    /// Default native `slacker-ui` base font size in points.
    pub const DEFAULT_FONT_SIZE: f32 = DEFAULT_UI_FONT_SIZE;
    /// Minimum allowed native `slacker-ui` base font size in points.
    pub const MIN_FONT_SIZE: f32 = MIN_UI_FONT_SIZE;
    /// Maximum allowed native `slacker-ui` base font size in points.
    pub const MAX_FONT_SIZE: f32 = MAX_UI_FONT_SIZE;
    /// Increment in points for the Storybook UI font size `-` / `+` controls.
    pub const FONT_SIZE_STEP: f32 = UI_FONT_SIZE_STEP;

    /// Creates a new walkthrough state positioned at the first fixture with all groups expanded.
    ///
    /// # Panics
    ///
    /// Panics if `fixtures` is empty.
    pub fn new(fixtures: Vec<Fixture>, appearance: Appearance) -> Self {
        assert!(
            !fixtures.is_empty(),
            "StorybookState requires at least one fixture"
        );
        Self {
            fixtures,
            selected_index: 0,
            appearance,
            font_size_pt: DEFAULT_FONT_SIZE_PT,
            collapsed_surfaces: HashSet::new(),
            next_event_seq: 1,
            events: Vec::new(),
        }
    }

    /// Returns all fixtures in display order.
    pub fn fixtures(&self) -> &[Fixture] {
        &self.fixtures
    }

    /// Returns the index of the currently selected fixture.
    pub const fn selected_index(&self) -> usize {
        self.selected_index
    }

    /// Returns the currently selected fixture.
    pub fn selected(&self) -> &Fixture {
        &self.fixtures[self.selected_index]
    }

    /// Returns the active walkthrough color appearance.
    pub const fn appearance(&self) -> Appearance {
        self.appearance
    }

    /// Returns the current previewed `slacker-ui` base font size in points.
    pub fn font_size(&self) -> f32 {
        f32::from(self.font_size_pt)
    }

    /// Returns whether the previewed `slacker-ui` font size can increase further.
    pub const fn can_increase_font_size(&self) -> bool {
        self.font_size_pt < MAX_FONT_SIZE_PT
    }

    /// Returns whether the previewed `slacker-ui` font size can decrease further.
    pub const fn can_decrease_font_size(&self) -> bool {
        self.font_size_pt > MIN_FONT_SIZE_PT
    }

    /// Increases the previewed `slacker-ui` base font size by one step, clamped to
    /// [`Self::MAX_FONT_SIZE`], and returns the updated size.
    pub fn increase_font_size(&mut self) -> f32 {
        self.font_size_pt = self
            .font_size_pt
            .saturating_add(FONT_SIZE_STEP_PT)
            .min(MAX_FONT_SIZE_PT);
        self.font_size()
    }

    /// Decreases the previewed `slacker-ui` base font size by one step, clamped to
    /// [`Self::MIN_FONT_SIZE`], and returns the updated size.
    pub fn decrease_font_size(&mut self) -> f32 {
        self.font_size_pt = self
            .font_size_pt
            .saturating_sub(FONT_SIZE_STEP_PT)
            .max(MIN_FONT_SIZE_PT);
        self.font_size()
    }

    /// Returns `true` if `surface`'s sidebar section is currently collapsed.
    pub fn is_surface_collapsed(&self, surface: FixtureSurface) -> bool {
        self.collapsed_surfaces.contains(&surface)
    }

    /// Toggles `surface`'s sidebar section between expanded and collapsed.
    ///
    /// Returns `true` if the section is now collapsed, or `false` if it is now expanded.
    pub fn toggle_surface_collapsed(&mut self, surface: FixtureSurface) -> bool {
        if self.collapsed_surfaces.remove(&surface) {
            false
        } else {
            self.collapsed_surfaces.insert(surface);
            true
        }
    }

    /// Expands `surface`'s sidebar section if it is currently collapsed.
    pub fn expand_surface(&mut self, surface: FixtureSurface) {
        self.collapsed_surfaces.remove(&surface);
    }

    /// Returns logged host actions, newest first.
    pub fn events(&self) -> &[HostEventEntry] {
        &self.events
    }

    /// Selects the fixture at `index` if in bounds, expanding its surface section if collapsed.
    ///
    /// Returns `true` when the selection or collapsed state changed.
    pub fn select_index(&mut self, index: usize) -> bool {
        let Some(fixture) = self.fixtures.get(index) else {
            return false;
        };
        let expanded = self.collapsed_surfaces.remove(&fixture.group);
        if self.selected_index == index {
            expanded
        } else {
            self.selected_index = index;
            true
        }
    }

    /// Selects the fixture matching `id`, expanding its surface section if collapsed.
    ///
    /// Returns `true` if found and the selection or collapsed state changed.
    pub fn select_id(&mut self, id: &str) -> bool {
        let Some(index) = self.fixtures.iter().position(|fixture| fixture.id == id) else {
            return false;
        };
        self.select_index(index)
    }

    /// Steps backward to the previous fixture, wrapping from the first to the last,
    /// and expands its surface section if collapsed.
    pub fn step_prev(&mut self) -> usize {
        let len = self.fixtures.len();
        self.selected_index = (self.selected_index + len - 1) % len;
        self.expand_surface(self.fixtures[self.selected_index].group);
        self.selected_index
    }

    /// Steps forward to the next fixture, wrapping from the last to the first,
    /// and expands its surface section if collapsed.
    pub fn step_next(&mut self) -> usize {
        self.selected_index = (self.selected_index + 1) % self.fixtures.len();
        self.expand_surface(self.fixtures[self.selected_index].group);
        self.selected_index
    }

    /// Toggles between [`Appearance::Light`] and [`Appearance::Dark`], returning the new value.
    pub fn toggle_appearance(&mut self) -> Appearance {
        self.appearance = match self.appearance {
            Appearance::Light => Appearance::Dark,
            Appearance::Dark | Appearance::System => Appearance::Light,
        };
        self.appearance
    }

    /// Records a host action at the front of the bounded event log.
    pub fn record_event(&mut self, name: &'static str, payload: &JsonValue) {
        let entry = HostEventEntry {
            seq: self.next_event_seq,
            name,
            payload: format_event_payload(payload),
        };
        self.next_event_seq += 1;
        self.events.insert(0, entry);
        self.events.truncate(MAX_EVENT_LOG);
    }

    /// Clears all recorded host actions.
    pub fn clear_events(&mut self) {
        self.events.clear();
    }
}

/// Formats a host-action JSON payload as a compact single-line string.
pub fn format_event_payload(payload: &JsonValue) -> String {
    serde_json::to_string(payload).unwrap_or_else(|_| String::from("<unserializable>"))
}

#[derive(Clone, Copy)]
struct FixPanelPreviewSignals {
    payload: Signal<FixPanelPayload>,
    placement: Signal<PanelPlacement>,
}

fn sync_preview_signals(
    fixture: &Fixture,
    overlay_state: Signal<OverlayPreviewState>,
    fix_panel: FixPanelPreviewSignals,
    settings_state: Signal<SettingsSection>,
    menu_bar_state: Signal<MenuBarPreviewPayload>,
) {
    match &fixture.content {
        FixtureContent::ActiveEditorOverlay(overlay) => {
            overlay_state.set(OverlayPreviewState::new(overlay.clone()));
        }
        FixtureContent::FixPanel { payload, placement } => {
            fix_panel.payload.set(payload.clone());
            fix_panel.placement.set(*placement);
        }
        FixtureContent::Settings { section } => settings_state.set(*section),
        FixtureContent::MenuBar(payload) => menu_bar_state.set(payload.clone()),
    }
}

fn appearance_label(appearance: Appearance) -> &'static str {
    match appearance {
        Appearance::Light => "Light",
        Appearance::Dark => "Dark",
        Appearance::System => "System",
    }
}

fn next_appearance_label(appearance: Appearance) -> &'static str {
    match appearance {
        Appearance::Light => "Switch to Dark theme",
        Appearance::Dark | Appearance::System => "Switch to Light theme",
    }
}

fn format_dimensions(fixture: &Fixture) -> String {
    format!(
        "{} × {} pt",
        fixture.viewport_width, fixture.viewport_height
    )
}

fn preview_frame_width(fixture: &Fixture, font_size: f32) -> f32 {
    let base_w = f32::from(fixture.viewport_width);
    if fixture.group == FixtureSurface::FixPanel && font_size > DEFAULT_UI_FONT_SIZE {
        (base_w * (font_size / DEFAULT_UI_FONT_SIZE)).round()
    } else {
        base_w
    }
}

fn preview_frame_height(fixture: &Fixture, font_size: f32) -> f32 {
    let base_h = f32::from(fixture.viewport_height);
    if fixture.group == FixtureSurface::FixPanel && font_size > DEFAULT_UI_FONT_SIZE {
        (base_h * (font_size / DEFAULT_UI_FONT_SIZE)).round()
    } else {
        base_h
    }
}

/// Interactive Storybook-like root component for browsing all Slacker UI fixtures.
#[component]
pub fn StorybookView() -> impl IntoElement {
    let initial_appearance = if dark() {
        Appearance::Dark
    } else {
        Appearance::Light
    };
    let fixtures = all_fixtures();
    let initial_overlay = fixtures
        .iter()
        .find_map(|fixture| match &fixture.content {
            FixtureContent::ActiveEditorOverlay(overlay) => {
                Some(OverlayPreviewState::new(overlay.clone()))
            }
            FixtureContent::FixPanel { .. }
            | FixtureContent::Settings { .. }
            | FixtureContent::MenuBar(_) => None,
        })
        .unwrap_or_else(|| OverlayPreviewState::new(overlay_fixture_specs().remove(0).fixture));
    let (initial_fix_panel, initial_fix_panel_placement) = fixtures
        .iter()
        .find_map(|fixture| match &fixture.content {
            FixtureContent::FixPanel { payload, placement } => Some((payload.clone(), *placement)),
            FixtureContent::ActiveEditorOverlay(_)
            | FixtureContent::Settings { .. }
            | FixtureContent::MenuBar(_) => None,
        })
        .unwrap_or_else(|| (FixPanelPayload::default(), PanelPlacement::Above));
    let initial_settings = fixtures
        .iter()
        .find_map(|fixture| match fixture.content {
            FixtureContent::Settings { section } => Some(section),
            FixtureContent::ActiveEditorOverlay(_)
            | FixtureContent::FixPanel { .. }
            | FixtureContent::MenuBar(_) => None,
        })
        .unwrap_or_default();
    let initial_menu_bar = fixtures
        .iter()
        .find_map(|fixture| match &fixture.content {
            FixtureContent::MenuBar(payload) => Some(payload.clone()),
            FixtureContent::ActiveEditorOverlay(_)
            | FixtureContent::FixPanel { .. }
            | FixtureContent::Settings { .. } => None,
        })
        .unwrap_or_default();

    let state = signal(StorybookState::new(fixtures, initial_appearance));
    let ui_font_size = signal(state.with_untracked(StorybookState::font_size));
    let overlay_state = signal(initial_overlay);
    let fix_panel = FixPanelPreviewSignals {
        payload: signal(initial_fix_panel),
        placement: signal(initial_fix_panel_placement),
    };
    let settings_state = signal(initial_settings);
    let menu_bar_state = signal(initial_menu_bar);

    let select_fixture = move |index: usize| {
        let mut selected = None;
        state.update(|s| {
            if s.select_index(index) {
                selected = Some(s.selected().clone());
            }
        });
        if let Some(fixture) = selected {
            sync_preview_signals(
                &fixture,
                overlay_state,
                fix_panel,
                settings_state,
                menu_bar_state,
            );
        }
    };

    let step_prev = move || {
        let mut selected = None;
        state.update(|s| {
            s.step_prev();
            selected = Some(s.selected().clone());
        });
        if let Some(fixture) = selected {
            sync_preview_signals(
                &fixture,
                overlay_state,
                fix_panel,
                settings_state,
                menu_bar_state,
            );
        }
    };

    let step_next = move || {
        let mut selected = None;
        state.update(|s| {
            s.step_next();
            selected = Some(s.selected().clone());
        });
        if let Some(fixture) = selected {
            sync_preview_signals(
                &fixture,
                overlay_state,
                fix_panel,
                settings_state,
                menu_bar_state,
            );
        }
    };

    let toggle_theme = move || {
        let mut next = Appearance::Light;
        state.update(|s| {
            next = s.toggle_appearance();
        });
        set_color_scheme(next);
    };

    let decrease_font_size = move || {
        let mut next = DEFAULT_UI_FONT_SIZE;
        state.update(|s| {
            next = s.decrease_font_size();
        });
        ui_font_size.set(next);
    };

    let increase_font_size = move || {
        let mut next = DEFAULT_UI_FONT_SIZE;
        state.update(|s| {
            next = s.increase_font_size();
        });
        ui_font_size.set(next);
    };

    let log_action = move |name: &'static str, payload: JsonValue| {
        state.update(|s| s.record_event(name, &payload));
    };

    // Keyboard stepping across all fixtures. Default `on_key` lets focused controls
    // (such as SettingsView's sidebar tablist) keep their own arrow-key navigation.
    for key in ["[", "alt+up", "up"] {
        on_key(key, move |_| step_prev());
    }
    for key in ["]", "alt+down", "down"] {
        on_key(key, move |_| step_next());
    }

    view()
        .test_id("storybook-root")
        .flex_1()
        .w_full()
        .h_full()
        .flex_row()
        .bg(move || theme().background)
        .overflow_hidden()
        .child(storybook_sidebar(state, select_fixture))
        .child(
            view()
                .flex_1()
                .h_full()
                .flex_col()
                .overflow_hidden()
                .child(storybook_toolbar(
                    state,
                    step_prev,
                    step_next,
                    decrease_font_size,
                    increase_font_size,
                    toggle_theme,
                ))
                .child(preview_stage(
                    state,
                    ui_font_size,
                    overlay_state,
                    fix_panel,
                    settings_state,
                    menu_bar_state,
                    log_action,
                ))
                .child(event_log_panel(state)),
        )
}

fn storybook_sidebar(
    state: Signal<StorybookState>,
    select_fixture: impl Fn(usize) + Copy + 'static,
) -> impl IntoElement {
    let fixtures = state.with_untracked(|s| s.fixtures().to_vec());

    let mut groups_col = view().flex_col().gap(px(16.0));
    for surface in FixtureSurface::ALL {
        let group_fixtures: Vec<(usize, Fixture)> = fixtures
            .iter()
            .enumerate()
            .filter(|(_, fixture)| fixture.group == surface)
            .map(|(index, fixture)| (index, fixture.clone()))
            .collect();

        groups_col = groups_col.child(
            view()
                .flex_col()
                .gap(px(4.0))
                .child(sidebar_group_header(surface, state))
                .child(when(
                    move || !state.with(|s| s.is_surface_collapsed(surface)),
                    move || {
                        let mut items_col = view().flex_col().gap(px(2.0));
                        for (index, fixture) in &group_fixtures {
                            items_col = items_col.child(sidebar_fixture_row(
                                *index,
                                fixture,
                                state,
                                select_fixture,
                            ));
                        }
                        items_col
                    },
                )),
        );
    }

    view()
        .test_id("storybook-sidebar")
        .w(px(SIDEBAR_WIDTH))
        .flex_shrink_0()
        .h_full()
        .flex_col()
        .bg(move || theme().sidebar)
        .border_r_1()
        .border_r_color(move || theme().sidebar_border)
        .overflow_hidden()
        .child(
            view()
                .px(px(16.0))
                .py(px(14.0))
                .border_b_1()
                .border_b_color(move || theme().sidebar_border)
                .gap(px(2.0))
                .child(
                    text("Slacker Storybook")
                        .text_size(px(CHROME_SCALE.heading()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().sidebar_foreground),
                )
                .child(
                    text("Use ↑/↓ or [ / ] to step")
                        .text_size(px(CHROME_SCALE.secondary()))
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(scroll().flex_1().p(px(10.0)).child(groups_col))
}

fn sidebar_group_header(
    surface: FixtureSurface,
    state: Signal<StorybookState>,
) -> impl IntoElement {
    let title = surface.title();
    let test_id = format!("storybook-group-{}", surface.id());

    button()
        .test_id(&test_id)
        .expanded(move || Some(!state.with(|s| s.is_surface_collapsed(surface))))
        .accessibility_label(move || {
            let status = if state.with(|s| s.is_surface_collapsed(surface)) {
                "collapsed"
            } else {
                "expanded"
            };
            Some(SharedString::from(format!("{title} section, {status}")))
        })
        .accessibility_hint(move || {
            let hint = if state.with(|s| s.is_surface_collapsed(surface)) {
                "Expand section"
            } else {
                "Collapse section"
            };
            Some(SharedString::from(hint))
        })
        .on_press(move || {
            state.update(|s| {
                s.toggle_surface_collapsed(surface);
            });
        })
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .px(px(8.0))
        .py(px(4.0))
        .rounded(move || Length::from(theme().radius))
        .bg(move || theme().sidebar)
        .hover(|s| s.opacity(0.9))
        .active(|s| s.opacity(0.8))
        .child(
            text(move || {
                if state.with(|s| s.is_surface_collapsed(surface)) {
                    "▸"
                } else {
                    "▾"
                }
            })
            .w(px(CHROME_SCALE.secondary()))
            .text_size(px(CHROME_SCALE.secondary()))
            .text_color(move || theme().muted_foreground),
        )
        .child(
            text(title)
                .flex_1()
                .text_size(px(CHROME_SCALE.secondary()))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().muted_foreground),
        )
}

fn sidebar_fixture_row(
    index: usize,
    fixture: &Fixture,
    state: Signal<StorybookState>,
    select_fixture: impl Fn(usize) + Copy + 'static,
) -> impl IntoElement {
    let dims = format_dimensions(fixture);
    let label = fixture.label;
    let id = fixture.id;
    let row_test_id = format!("storybook-fixture-{id}");

    button()
        .test_id(&row_test_id)
        .accessibility_label(format!("{}: {label}", fixture.group.title()))
        .accessibility_hint(fixture.subtitle)
        .on_press(move || select_fixture(index))
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .px(px(8.0))
        .py(px(6.0))
        .rounded(move || Length::from(theme().radius))
        .bg(move || {
            if state.with(StorybookState::selected_index) == index {
                theme().sidebar_accent
            } else {
                theme().sidebar
            }
        })
        .hover(|s| s.opacity(0.9))
        .active(|s| s.opacity(0.8))
        .child(
            view()
                .w(px(3.0))
                .h(px((CHROME_SCALE.body() * 1.3).max(18.0)))
                .rounded(px(2.0))
                .bg(move || theme().sidebar_primary)
                .opacity(move || {
                    if state.with(StorybookState::selected_index) == index {
                        1.0_f32
                    } else {
                        0.0_f32
                    }
                }),
        )
        .child(
            view()
                .flex_1()
                .flex_col()
                .gap(px(1.0))
                .child(
                    text(label)
                        .text_size(px(CHROME_SCALE.body()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || {
                            if state.with(StorybookState::selected_index) == index {
                                theme().sidebar_accent_foreground
                            } else {
                                theme().sidebar_foreground
                            }
                        }),
                )
                .child(
                    text(dims)
                        .text_size(px(CHROME_SCALE.meta()))
                        .text_color(move || theme().muted_foreground),
                ),
        )
}

fn storybook_toolbar(
    state: Signal<StorybookState>,
    step_prev: impl Fn() + Copy + 'static,
    step_next: impl Fn() + Copy + 'static,
    decrease_font_size: impl Fn() + Copy + 'static,
    increase_font_size: impl Fn() + Copy + 'static,
    toggle_theme: impl Fn() + Copy + 'static,
) -> impl IntoElement {
    view()
        .test_id("storybook-toolbar")
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .px(px(16.0))
        .py(px(10.0))
        .bg(move || theme().card)
        .border_b_1()
        .border_b_color(move || theme().border)
        .child(
            view()
                .flex_1()
                .min_w_0()
                .flex_col()
                .gap(px(2.0))
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            text(move || state.with(|s| s.selected().label))
                                .max_w_full()
                                .text_size(px(CHROME_SCALE.heading()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().card_foreground),
                        )
                        .child(pill_badge(move || {
                            state.with(|s| s.selected().group.title().to_owned())
                        }))
                        .child(pill_badge(move || {
                            state.with(|s| format_dimensions(s.selected()))
                        })),
                )
                .child(
                    text(move || state.with(|s| s.selected().subtitle))
                        .text_size(px(CHROME_SCALE.secondary()))
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(
            view()
                .flex_row()
                .flex_shrink_0()
                .items_center()
                .gap(px(6.0))
                .child(
                    text(move || {
                        state.with(|s| {
                            format!("{} / {}", s.selected_index() + 1, s.fixtures().len())
                        })
                    })
                    .test_id("storybook-position")
                    .px(px(4.0))
                    .text_size(px(CHROME_SCALE.secondary()))
                    .text_color(move || theme().muted_foreground),
                )
                .child(toolbar_button(
                    "Prev",
                    "Previous fixture",
                    "storybook-prev",
                    step_prev,
                ))
                .child(toolbar_button(
                    "Next",
                    "Next fixture",
                    "storybook-next",
                    step_next,
                ))
                .child(font_size_button(
                    state,
                    "-",
                    "Decrease UI font size",
                    "storybook-font-decrease",
                    StorybookState::can_decrease_font_size,
                    decrease_font_size,
                ))
                .child(font_size_button(
                    state,
                    "+",
                    "Increase UI font size",
                    "storybook-font-increase",
                    StorybookState::can_increase_font_size,
                    increase_font_size,
                ))
                .child(theme_toggle_button(state, toggle_theme)),
        )
}

fn font_size_button(
    state: Signal<StorybookState>,
    title: &'static str,
    accessibility_label: &'static str,
    test_id: &'static str,
    is_enabled: fn(&StorybookState) -> bool,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .test_id(test_id)
        .accessibility_label(accessibility_label)
        .disabled(move || !state.with(is_enabled))
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .w(px(CHROME_SCALE.control_height()))
        .h(px(CHROME_SCALE.control_height()))
        .rounded(move || Length::from(theme().radius))
        .border(px(1.0))
        .border_color(move || theme().border)
        .bg(move || theme().secondary)
        .hover(|s| s.opacity(0.9))
        .active(|s| s.opacity(0.8))
        .disabled_style(|s| s.opacity(0.45))
        .child(
            text(title)
                .text_size(px(CHROME_SCALE.body()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().secondary_foreground),
        )
}

fn theme_toggle_button(
    state: Signal<StorybookState>,
    toggle_theme: impl Fn() + Copy + 'static,
) -> impl IntoElement {
    button()
        .test_id("storybook-theme-toggle")
        .accessibility_label(move || {
            Some(SharedString::from(next_appearance_label(
                state.with(StorybookState::appearance),
            )))
        })
        .on_press(toggle_theme)
        .flex_row()
        .items_center()
        .justify_center()
        .h(px(CHROME_SCALE.control_height()))
        .px(px(10.0))
        .rounded(move || Length::from(theme().radius))
        .border(px(1.0))
        .border_color(move || theme().border)
        .bg(move || theme().secondary)
        .hover(|s| s.opacity(0.9))
        .active(|s| s.opacity(0.8))
        .child(
            text(move || {
                format!(
                    "Theme: {}",
                    appearance_label(state.with(StorybookState::appearance))
                )
            })
            .text_size(px(CHROME_SCALE.body()))
            .font_weight(FontWeight::MEDIUM)
            .text_color(move || theme().secondary_foreground),
        )
}

fn pill_badge(label: impl Fn() -> String + 'static) -> impl IntoElement {
    view()
        .px(px(7.0))
        .py(px(2.0))
        .rounded(px(6.0))
        .bg(move || theme().secondary)
        .child(
            text(label)
                .text_size(px(CHROME_SCALE.meta()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().secondary_foreground),
        )
}

fn toolbar_button(
    title: &'static str,
    accessibility_label: &'static str,
    test_id: &'static str,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .test_id(test_id)
        .accessibility_label(accessibility_label)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .h(px(CHROME_SCALE.control_height()))
        .px(px(10.0))
        .rounded(move || Length::from(theme().radius))
        .border(px(1.0))
        .border_color(move || theme().border)
        .bg(move || theme().secondary)
        .hover(|s| s.opacity(0.9))
        .active(|s| s.opacity(0.8))
        .child(
            text(title)
                .text_size(px(CHROME_SCALE.body()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().secondary_foreground),
        )
}

fn preview_stage(
    state: Signal<StorybookState>,
    ui_font_size: Signal<f32>,
    overlay_state: Signal<OverlayPreviewState>,
    fix_panel: FixPanelPreviewSignals,
    settings_state: Signal<SettingsSection>,
    menu_bar_state: Signal<MenuBarPreviewPayload>,
    log_action: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    view()
        .test_id("storybook-stage")
        .flex_1()
        .bg(move || theme().muted)
        .overflow_hidden()
        .child(
            scroll().flex_1().p(px(16.0)).child(
                view().w_full().items_center().justify_center().child(
                    view()
                        .test_id("storybook-viewport-frame")
                        .w(move || {
                            let font_size = ui_font_size.get();
                            px(state.with(|s| preview_frame_width(s.selected(), font_size)))
                        })
                        .h(move || {
                            let font_size = ui_font_size.get();
                            px(state.with(|s| preview_frame_height(s.selected(), font_size)))
                        })
                        .rounded(px(12.0))
                        .border(px(1.0))
                        .border_color(move || theme().border)
                        .bg(move || theme().background)
                        .overflow_hidden()
                        .child(dynamic(move || {
                            let surface = state.with(|s| s.selected().group);
                            match surface {
                                FixtureSurface::ActiveEditorOverlay => {
                                    render_overlay_preview(overlay_state, ui_font_size, log_action)
                                        .into_element()
                                }
                                FixtureSurface::FixPanel => render_fix_panel_with_placement(
                                    fix_panel.payload,
                                    fix_panel.placement,
                                    ui_font_size,
                                    log_action,
                                )
                                .into_element(),
                                FixtureSurface::Settings => render_settings_with_font_size(
                                    settings_state,
                                    ui_font_size,
                                    move |section| {
                                        log_action(
                                            SETTINGS_POST_SECTION_CHANGED,
                                            section.to_json(),
                                        );
                                    },
                                )
                                .into_element(),
                                FixtureSurface::MenuBar => {
                                    render_menu_bar_preview(menu_bar_state).into_element()
                                }
                            }
                        })),
                ),
            ),
        )
}

fn event_log_panel(state: Signal<StorybookState>) -> impl IntoElement {
    view()
        .test_id("storybook-event-log")
        .h(px(EVENT_LOG_HEIGHT))
        .flex_shrink_0()
        .flex_col()
        .bg(move || theme().card)
        .border_t_1()
        .border_t_color(move || theme().border)
        .overflow_hidden()
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .px(px(16.0))
                .py(px(8.0))
                .border_b_1()
                .border_b_color(move || theme().border)
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            text("Host Actions")
                                .text_size(px(CHROME_SCALE.body()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().card_foreground),
                        )
                        .child(pill_badge(move || {
                            state.with(|s| s.events().len().to_string())
                        })),
                )
                .child(toolbar_button(
                    "Clear",
                    "Clear host action log",
                    "storybook-clear-log",
                    move || {
                        state.update(StorybookState::clear_events);
                    },
                )),
        )
        .child(
            scroll()
                .flex_1()
                .p(px(10.0))
                .role(AccessibilityRole::Status)
                .label("Host action log")
                .child(when(
                    move || state.with(|s| s.events().is_empty()),
                    move || {
                        text("No host actions yet — press Apply, Copy, Dismiss, or a Settings tab.")
                            .px(px(6.0))
                            .py(px(4.0))
                            .text_size(px(CHROME_SCALE.body()))
                            .text_color(move || theme().muted_foreground)
                    },
                ))
                .child(when(
                    move || state.with(|s| !s.events().is_empty()),
                    move || {
                        dynamic(move || {
                            let entries = state.with(|s| s.events().to_vec());
                            let mut list = view().flex_col().gap(px(4.0));
                            for entry in entries {
                                list = list.child(event_log_row(entry));
                            }
                            list
                        })
                    },
                )),
        )
}

fn event_log_row(entry: HostEventEntry) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(6.0))
        .bg(move || theme().muted)
        .child(
            text(format!("#{}", entry.seq))
                .text_size(px(CHROME_SCALE.secondary()))
                .text_color(move || theme().muted_foreground),
        )
        .child(
            text(entry.name)
                .text_size(px(CHROME_SCALE.secondary()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().foreground),
        )
        .child(
            text(entry.payload)
                .flex_1()
                .text_size(px(CHROME_SCALE.secondary()))
                .text_color(move || theme().muted_foreground),
        )
}

#[cfg(test)]
mod tests {
    use nsh_core::platform::Appearance;
    use serde_json::json;

    use crate::fixtures::{FixtureSurface, all_fixtures};

    use super::{
        ChromeTypeScale, DEFAULT_FONT_SIZE_PT, FONT_SIZE_STEP_PT, MAX_EVENT_LOG, MAX_FONT_SIZE_PT,
        MIN_FONT_SIZE_PT, StorybookState, format_event_payload,
    };

    fn assert_pt(actual: f32, expected: f32, label: &str) {
        assert!(
            (actual - expected).abs() < f32::EPSILON,
            "{label}: expected {expected}pt, got {actual}pt"
        );
    }

    #[test]
    fn storybook_state_toggles_and_auto_expands_collapsed_surfaces() {
        let fixtures = all_fixtures();
        let total = fixtures.len();
        let last_surface = fixtures.last().expect("fixtures non-empty").group;
        let second_surface = fixtures[1].group;
        let settings_idx = fixtures
            .iter()
            .position(|f| f.group == FixtureSurface::Settings)
            .expect("settings fixture should exist");
        let fix_panel_id = fixtures
            .iter()
            .find(|f| f.group == FixtureSurface::FixPanel)
            .expect("fix panel fixture should exist")
            .id;

        let mut state = StorybookState::new(fixtures, Appearance::Light);
        for surface in FixtureSurface::ALL {
            assert!(
                !state.is_surface_collapsed(surface),
                "expected {surface:?} expanded by default"
            );
        }

        assert!(state.toggle_surface_collapsed(FixtureSurface::ActiveEditorOverlay));
        assert!(state.is_surface_collapsed(FixtureSurface::ActiveEditorOverlay));
        assert!(!state.toggle_surface_collapsed(FixtureSurface::ActiveEditorOverlay));
        assert!(!state.is_surface_collapsed(FixtureSurface::ActiveEditorOverlay));

        // expand_surface is idempotent on already-expanded sections.
        state.expand_surface(FixtureSurface::ActiveEditorOverlay);
        assert!(!state.is_surface_collapsed(FixtureSurface::ActiveEditorOverlay));

        // step_next auto-expands the destination surface.
        assert!(state.toggle_surface_collapsed(second_surface));
        assert_eq!(state.step_next(), 1);
        assert!(!state.is_surface_collapsed(second_surface));

        // step_prev wraps to the last fixture and auto-expands its surface.
        assert!(state.select_index(0));
        assert!(state.toggle_surface_collapsed(last_surface));
        assert_eq!(state.step_prev(), total - 1);
        assert!(!state.is_surface_collapsed(last_surface));

        // select_index auto-expands the target surface.
        assert!(state.toggle_surface_collapsed(FixtureSurface::Settings));
        assert!(state.select_index(settings_idx));
        assert!(!state.is_surface_collapsed(FixtureSurface::Settings));

        // select_id auto-expands the target surface.
        assert!(state.toggle_surface_collapsed(FixtureSurface::FixPanel));
        assert!(state.select_id(fix_panel_id));
        assert!(!state.is_surface_collapsed(FixtureSurface::FixPanel));

        // Re-selecting the active fixture expands its section if collapsed.
        assert!(state.toggle_surface_collapsed(FixtureSurface::FixPanel));
        assert!(state.select_id(fix_panel_id));
        assert!(!state.is_surface_collapsed(FixtureSurface::FixPanel));
    }

    #[test]
    fn storybook_state_steps_with_wraparound_and_selects_by_id() {
        let fixtures = all_fixtures();
        let total = fixtures.len();
        let mut state = StorybookState::new(fixtures, Appearance::Light);

        assert_eq!(state.selected_index(), 0);
        assert_eq!(state.selected().id, "overlay-no-issues");

        assert_eq!(state.step_prev(), total - 1, "prev should wrap to last");
        assert_eq!(state.step_next(), 0, "next should wrap back to first");
        assert!(state.select_id("fix-panel-mention-guard"));
        assert_eq!(state.selected().id, "fix-panel-mention-guard");
        assert!(
            !state.select_id("fix-panel-mention-guard"),
            "selecting already-active id should report unchanged"
        );
        assert!(
            !state.select_id("does-not-exist"),
            "selecting unknown id should report unchanged"
        );
        assert!(!state.select_index(total + 5));
    }

    #[test]
    fn storybook_state_toggles_appearance_and_caps_event_log() {
        let mut state = StorybookState::new(all_fixtures(), Appearance::Light);
        assert_eq!(state.toggle_appearance(), Appearance::Dark);
        assert_eq!(state.appearance(), Appearance::Dark);
        assert_eq!(state.toggle_appearance(), Appearance::Light);

        for idx in 0..(MAX_EVENT_LOG + 5) {
            state.record_event("fix_panel.copy", &json!({ "idx": idx }));
        }
        assert_eq!(state.events().len(), MAX_EVENT_LOG);
        assert_eq!(
            state.events()[0].seq,
            u64::try_from(MAX_EVENT_LOG + 5).unwrap_or(u64::MAX)
        );
        assert_eq!(
            state.events()[0].payload,
            format_event_payload(&json!({ "idx": MAX_EVENT_LOG + 4 }))
        );
        state.clear_events();
        assert_eq!(state.events(), [], "expected cleared event log to be empty");
    }

    #[test]
    fn storybook_state_steps_and_clamps_font_size() {
        let mut state = StorybookState::new(all_fixtures(), Appearance::Light);
        assert_pt(
            state.font_size(),
            StorybookState::DEFAULT_FONT_SIZE,
            "initial font size",
        );
        assert_pt(
            StorybookState::DEFAULT_FONT_SIZE,
            16.0,
            "default base font size matches GPUI ui_font_size",
        );
        assert_pt(
            StorybookState::DEFAULT_FONT_SIZE,
            f32::from(DEFAULT_FONT_SIZE_PT),
            "DEFAULT_FONT_SIZE matches internal pt constant",
        );
        assert_pt(
            StorybookState::MIN_FONT_SIZE,
            f32::from(MIN_FONT_SIZE_PT),
            "MIN_FONT_SIZE matches internal pt constant",
        );
        assert_pt(
            StorybookState::MAX_FONT_SIZE,
            f32::from(MAX_FONT_SIZE_PT),
            "MAX_FONT_SIZE matches internal pt constant",
        );
        assert_pt(
            StorybookState::FONT_SIZE_STEP,
            f32::from(FONT_SIZE_STEP_PT),
            "FONT_SIZE_STEP matches internal pt constant",
        );
        assert!(
            state.can_decrease_font_size(),
            "should allow decreasing from default"
        );
        assert!(
            state.can_increase_font_size(),
            "should allow increasing from default"
        );

        let stepped_up = state.increase_font_size();
        assert_pt(
            stepped_up,
            StorybookState::DEFAULT_FONT_SIZE + StorybookState::FONT_SIZE_STEP,
            "single step up",
        );
        let stepped_down = state.decrease_font_size();
        assert_pt(
            stepped_down,
            StorybookState::DEFAULT_FONT_SIZE,
            "single step back down",
        );

        for _ in 0..20 {
            state.decrease_font_size();
        }
        assert_pt(
            state.font_size(),
            StorybookState::MIN_FONT_SIZE,
            "clamped min font size",
        );
        assert!(
            !state.can_decrease_font_size(),
            "cannot decrease below minimum"
        );
        assert!(state.can_increase_font_size(), "can increase from minimum");

        for _ in 0..20 {
            state.increase_font_size();
        }
        assert_pt(
            state.font_size(),
            StorybookState::MAX_FONT_SIZE,
            "clamped max font size",
        );
        assert!(
            !state.can_increase_font_size(),
            "cannot increase above maximum"
        );
        assert!(state.can_decrease_font_size(), "can decrease from maximum");
    }

    #[test]
    fn chrome_type_scale_follows_gpui_proportional_ratios() {
        let default = ChromeTypeScale::new(StorybookState::DEFAULT_FONT_SIZE);
        assert_pt(default.heading(), 16.0, "default heading");
        assert_pt(default.body(), 14.0, "default body");
        assert_pt(default.secondary(), 12.0, "default secondary");
        assert_pt(default.meta(), 10.0, "default meta");

        let min = ChromeTypeScale::new(StorybookState::MIN_FONT_SIZE);
        assert_pt(min.heading(), 12.0, "min heading");
        assert_pt(min.body(), 10.5, "min body");
        assert_pt(min.secondary(), 9.0, "min secondary");
        assert_pt(min.meta(), 7.5, "min meta");

        let max = ChromeTypeScale::new(StorybookState::MAX_FONT_SIZE);
        assert_pt(max.heading(), 24.0, "max heading");
        assert_pt(max.body(), 21.0, "max body");
        assert_pt(max.secondary(), 18.0, "max secondary");
        assert_pt(max.meta(), 15.0, "max meta");
    }
}
