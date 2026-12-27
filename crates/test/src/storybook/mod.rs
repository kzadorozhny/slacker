//! Interactive Storybook-like visual walkthrough shell for Slacker UI fixtures.
//!
//! Renders a grouped fixture picker sidebar, a viewport-framed preview stage using
//! the real `slacker_ui` components, a Light/Dark theme toggle, keyboard prev/next
//! stepping, and an inline host-action event log.

use nsh_base::{button, theme};
use nsh_core::{
    element::{Component, Signal},
    platform::Appearance,
    prelude::{
        AccessibilityRole, Accessible, ComponentBuilder, FontWeight, Interactive, IntoElement,
        Length, ParentElement, SharedString, Styled, component, dark, dynamic, on_key, px, scroll,
        set_color_scheme, signal, text, view, when,
    },
};
use serde_json::Value as JsonValue;
use slacker_ui::{
    EditorView, FixPanelPayload, SETTINGS_POST_SECTION_CHANGED, SettingsSection, render_fix_panel,
    render_settings,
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

/// Pure navigation, theme, and event-log state for [`StorybookView`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorybookState {
    fixtures: Vec<Fixture>,
    selected_index: usize,
    appearance: Appearance,
    next_event_seq: u64,
    events: Vec<HostEventEntry>,
}

impl StorybookState {
    /// Creates a new walkthrough state positioned at the first fixture.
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

    /// Returns logged host actions, newest first.
    pub fn events(&self) -> &[HostEventEntry] {
        &self.events
    }

    /// Selects the fixture at `index` if in bounds, returning `true` when it changed.
    pub fn select_index(&mut self, index: usize) -> bool {
        if index < self.fixtures.len() && self.selected_index != index {
            self.selected_index = index;
            true
        } else {
            false
        }
    }

    /// Selects the fixture matching `id`, returning `true` if found and changed.
    pub fn select_id(&mut self, id: &str) -> bool {
        let Some(index) = self.fixtures.iter().position(|fixture| fixture.id == id) else {
            return false;
        };
        self.select_index(index)
    }

    /// Steps backward to the previous fixture, wrapping from the first to the last.
    pub fn step_prev(&mut self) -> usize {
        let len = self.fixtures.len();
        self.selected_index = (self.selected_index + len - 1) % len;
        self.selected_index
    }

    /// Steps forward to the next fixture, wrapping from the last to the first.
    pub fn step_next(&mut self) -> usize {
        self.selected_index = (self.selected_index + 1) % self.fixtures.len();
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

fn sync_preview_signals(
    fixture: &Fixture,
    overlay_state: Signal<OverlayPreviewState>,
    fix_panel_state: Signal<FixPanelPayload>,
    settings_state: Signal<SettingsSection>,
    menu_bar_state: Signal<MenuBarPreviewPayload>,
) {
    match &fixture.content {
        FixtureContent::Editor => {}
        FixtureContent::ActiveEditorOverlay(overlay) => {
            overlay_state.set(OverlayPreviewState::new(overlay.clone()));
        }
        FixtureContent::FixPanel(payload) => fix_panel_state.set(payload.clone()),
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
            FixtureContent::Editor
            | FixtureContent::FixPanel(_)
            | FixtureContent::Settings { .. }
            | FixtureContent::MenuBar(_) => None,
        })
        .unwrap_or_else(|| OverlayPreviewState::new(overlay_fixture_specs().remove(0).fixture));
    let initial_fix_panel = fixtures
        .iter()
        .find_map(|fixture| match &fixture.content {
            FixtureContent::FixPanel(payload) => Some(payload.clone()),
            FixtureContent::Editor
            | FixtureContent::ActiveEditorOverlay(_)
            | FixtureContent::Settings { .. }
            | FixtureContent::MenuBar(_) => None,
        })
        .unwrap_or_default();
    let initial_settings = fixtures
        .iter()
        .find_map(|fixture| match fixture.content {
            FixtureContent::Settings { section } => Some(section),
            FixtureContent::Editor
            | FixtureContent::ActiveEditorOverlay(_)
            | FixtureContent::FixPanel(_)
            | FixtureContent::MenuBar(_) => None,
        })
        .unwrap_or_default();
    let initial_menu_bar = fixtures
        .iter()
        .find_map(|fixture| match &fixture.content {
            FixtureContent::MenuBar(payload) => Some(payload.clone()),
            FixtureContent::Editor
            | FixtureContent::ActiveEditorOverlay(_)
            | FixtureContent::FixPanel(_)
            | FixtureContent::Settings { .. } => None,
        })
        .unwrap_or_default();

    let state = signal(StorybookState::new(fixtures, initial_appearance));
    let overlay_state = signal(initial_overlay);
    let fix_panel_state = signal(initial_fix_panel);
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
                fix_panel_state,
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
                fix_panel_state,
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
                fix_panel_state,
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
                .child(storybook_toolbar(state, step_prev, step_next, toggle_theme))
                .child(preview_stage(
                    state,
                    overlay_state,
                    fix_panel_state,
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
        let mut items_col = view().flex_col().gap(px(2.0));
        for (index, fixture) in fixtures.iter().enumerate() {
            if fixture.group != surface {
                continue;
            }
            items_col = items_col.child(sidebar_fixture_row(index, fixture, state, select_fixture));
        }

        groups_col = groups_col.child(
            view()
                .flex_col()
                .gap(px(4.0))
                .child(
                    text(surface.title())
                        .px(px(10.0))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().muted_foreground),
                )
                .child(items_col),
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
                        .text_size(px(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().sidebar_foreground),
                )
                .child(
                    text("Use ↑/↓ or [ / ] to step")
                        .text_size(px(11.0))
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(scroll().flex_1().p(px(10.0)).child(groups_col))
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
                .h(px(18.0))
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
                        .text_size(px(12.0))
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
                        .text_size(px(10.0))
                        .text_color(move || theme().muted_foreground),
                ),
        )
}

fn storybook_toolbar(
    state: Signal<StorybookState>,
    step_prev: impl Fn() + Copy + 'static,
    step_next: impl Fn() + Copy + 'static,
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
                .flex_col()
                .gap(px(2.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            text(move || state.with(|s| s.selected().label))
                                .text_size(px(14.0))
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
                        .text_size(px(11.0))
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(
            view()
                .flex_row()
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
                    .text_size(px(11.0))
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
                .child(theme_toggle_button(state, toggle_theme)),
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
        .h(px(28.0))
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
            .text_size(px(12.0))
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
                .text_size(px(10.0))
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
        .h(px(28.0))
        .px(px(10.0))
        .rounded(move || Length::from(theme().radius))
        .border(px(1.0))
        .border_color(move || theme().border)
        .bg(move || theme().secondary)
        .hover(|s| s.opacity(0.9))
        .active(|s| s.opacity(0.8))
        .child(
            text(title)
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().secondary_foreground),
        )
}

fn preview_stage(
    state: Signal<StorybookState>,
    overlay_state: Signal<OverlayPreviewState>,
    fix_panel_state: Signal<FixPanelPayload>,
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
                        .w(move || px(f32::from(state.with(|s| s.selected().viewport_width))))
                        .h(move || px(f32::from(state.with(|s| s.selected().viewport_height))))
                        .rounded(px(12.0))
                        .border(px(1.0))
                        .border_color(move || theme().border)
                        .bg(move || theme().background)
                        .overflow_hidden()
                        .child(dynamic(move || {
                            let surface = state.with(|s| s.selected().group);
                            match surface {
                                FixtureSurface::Editor => EditorView::element(()).into_element(),
                                FixtureSurface::ActiveEditorOverlay => {
                                    render_overlay_preview(overlay_state, log_action).into_element()
                                }
                                FixtureSurface::FixPanel => {
                                    render_fix_panel(fix_panel_state, log_action).into_element()
                                }
                                FixtureSurface::Settings => {
                                    render_settings(settings_state, move |section| {
                                        log_action(
                                            SETTINGS_POST_SECTION_CHANGED,
                                            section.to_json(),
                                        );
                                    })
                                    .into_element()
                                }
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
                                .text_size(px(12.0))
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
                    || {
                        text("No host actions yet — press Apply, Copy, Dismiss, or a Settings tab.")
                            .px(px(6.0))
                            .py(px(4.0))
                            .text_size(px(12.0))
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
                                list = list.child(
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
                                                .text_size(px(11.0))
                                                .text_color(move || theme().muted_foreground),
                                        )
                                        .child(
                                            text(entry.name)
                                                .text_size(px(11.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(move || theme().foreground),
                                        )
                                        .child(
                                            text(entry.payload)
                                                .flex_1()
                                                .text_size(px(11.0))
                                                .text_color(move || theme().muted_foreground),
                                        ),
                                );
                            }
                            list
                        })
                    },
                )),
        )
}

#[cfg(test)]
mod tests {
    use nsh_core::platform::Appearance;
    use serde_json::json;

    use crate::fixtures::all_fixtures;

    use super::{MAX_EVENT_LOG, StorybookState, format_event_payload};

    #[test]
    fn storybook_state_steps_with_wraparound_and_selects_by_id() {
        let fixtures = all_fixtures();
        let total = fixtures.len();
        let mut state = StorybookState::new(fixtures, Appearance::Light);

        assert_eq!(state.selected_index(), 0);
        assert_eq!(state.selected().id, "editor-default");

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
}
