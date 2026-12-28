//! Pure NSH view and navigation section model for the Settings window shell.

use nsh_base::{tab, tabs, theme};
use nsh_core::{
    access::Capabilities,
    element::Signal,
    geometry::Axis,
    prelude::{
        AccessibilityRole, Accessible, ComponentBuilder, FontWeight, Interactive, IntoElement,
        Length, ParentElement, Styled, component, host_post, on_host_event, px, scroll, signal,
        text, view, when,
    },
};
use serde_json::{Value as JsonValue, json};

use crate::typography::{DEFAULT_UI_FONT_SIZE, type_scale};

/// Default Settings window width in points.
pub const SETTINGS_DEFAULT_WIDTH: u16 = 680;
/// Default Settings window height in points.
pub const SETTINGS_DEFAULT_HEIGHT: u16 = 460;
/// Minimum Settings window content width in points.
pub const SETTINGS_MIN_WIDTH: u16 = 560;
/// Minimum Settings window content height in points.
pub const SETTINGS_MIN_HEIGHT: u16 = 380;

/// Fixed navigation sidebar width in points.
const SIDEBAR_WIDTH: f32 = 200.0;

/// Host-to-NSH event instructing the shell to switch the active section.
pub const SETTINGS_EVENT_SELECT_SECTION: &str = "settings.select_section";
/// NSH-to-host post emitted when the user selects a section in the sidebar.
pub const SETTINGS_POST_SECTION_CHANGED: &str = "settings.section_changed";

/// Builds least-privilege NSH host capabilities for [`SettingsView`].
///
/// # Panics
///
/// Panics if the static capability grant JSON is rejected by `nsh_core`.
pub fn settings_capabilities() -> Capabilities {
    let grants = json!({ "host": [SETTINGS_POST_SECTION_CHANGED] });
    Capabilities::from_json(&grants)
        .expect("static settings host capability grant JSON must be valid")
}

/// Top-level navigation sections in the Settings window shell.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum SettingsSection {
    /// Shortcut, launch behavior, and general app preferences.
    #[default]
    General,
    /// Active LLM backend selection and provider configuration.
    ModelBackend,
    /// Per-app opt-in list and macOS Accessibility permission status.
    AppsAndPermissions,
}

impl SettingsSection {
    /// All Settings sections in sidebar display order.
    pub const ALL: [Self; 3] = [Self::General, Self::ModelBackend, Self::AppsAndPermissions];

    /// Stable identifier used in host-channel payloads and automation.
    pub const fn id(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::ModelBackend => "model-backend",
            Self::AppsAndPermissions => "apps-permissions",
        }
    }

    /// Stable `test_id` assigned to this section's sidebar tab.
    pub const fn tab_test_id(self) -> &'static str {
        match self {
            Self::General => "settings-tab-general",
            Self::ModelBackend => "settings-tab-model-backend",
            Self::AppsAndPermissions => "settings-tab-apps-permissions",
        }
    }

    /// Human-readable title displayed in the sidebar and section header.
    pub const fn title(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::ModelBackend => "Model / Backend",
            Self::AppsAndPermissions => "Apps & Permissions",
        }
    }

    /// Concise summary line shown beneath the section heading.
    pub const fn summary(self) -> &'static str {
        match self {
            Self::General => "Shortcuts, launch behavior, and check preferences.",
            Self::ModelBackend => "Choose the model backend used for grammar and typo checks.",
            Self::AppsAndPermissions => {
                "Manage opted-in applications and macOS Accessibility access."
            }
        }
    }

    /// Placeholder card heading until this section's feature pane is plugged in.
    pub const fn placeholder_heading(self) -> &'static str {
        match self {
            Self::General => "General preferences plug in here",
            Self::ModelBackend => "Model backend settings plug in here",
            Self::AppsAndPermissions => "Apps and permissions controls plug in here",
        }
    }

    /// Placeholder card description until this section's feature pane is plugged in.
    const fn placeholder_body(self) -> &'static str {
        match self {
            Self::General => {
                "Global hotkey, launch-at-login, and feedback cues stay decoupled from the window shell."
            }
            Self::ModelBackend => {
                "Switch between Claude and Apple Intelligence and review provider readiness."
            }
            Self::AppsAndPermissions => {
                "Review per-app opt-in toggles and macOS Accessibility permission state."
            }
        }
    }

    /// Parses a section from its stable [`Self::id`].
    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "general" => Some(Self::General),
            "model-backend" => Some(Self::ModelBackend),
            "apps-permissions" => Some(Self::AppsAndPermissions),
            _ => None,
        }
    }

    /// Encodes the section into a JSON payload for the NSH host channel.
    pub fn to_json(self) -> JsonValue {
        json!({ "section": self.id() })
    }

    /// Decodes a section from a JSON payload received over the NSH host channel.
    pub fn from_json(value: &JsonValue) -> Option<Self> {
        value
            .get("section")
            .and_then(JsonValue::as_str)
            .and_then(Self::from_id)
    }
}

/// Rust-only NSH root component for the Settings window shell.
///
/// Renders a vertical sidebar navigation (`Tablist` / `Tab`) paired with a
/// scrollable content pane (`TabPanel`) whose body switches cleanly between
/// [`SettingsSection`] entries.
#[component]
pub fn SettingsView() -> impl IntoElement {
    let selected = signal(SettingsSection::default());

    on_host_event(SETTINGS_EVENT_SELECT_SECTION, move |payload| {
        if let Some(section) = SettingsSection::from_json(payload) {
            selected.set(section);
        }
    });

    render_settings(selected, |section| {
        host_post(SETTINGS_POST_SECTION_CHANGED, section.to_json());
    })
}

/// Renders the controlled [`SettingsView`] shell backed by `selected` and `on_section_changed`
/// using [`DEFAULT_UI_FONT_SIZE`].
///
/// Updates `selected` and invokes `on_section_changed` only when the user picks a
/// different section, matching [`SettingsView`]'s host-channel deduplication behavior.
pub fn render_settings(
    selected: Signal<SettingsSection>,
    on_section_changed: impl Fn(SettingsSection) + Copy + 'static,
) -> impl IntoElement {
    let font_size = signal(DEFAULT_UI_FONT_SIZE);
    render_settings_with_font_size(selected, font_size, on_section_changed)
}

/// Renders the controlled [`SettingsView`] shell backed by `selected`, `font_size`, and
/// `on_section_changed`.
///
/// Updates `selected` and invokes `on_section_changed` only when the user picks a
/// different section, matching [`SettingsView`]'s host-channel deduplication behavior.
pub fn render_settings_with_font_size(
    selected: Signal<SettingsSection>,
    font_size: Signal<f32>,
    on_section_changed: impl Fn(SettingsSection) + Copy + 'static,
) -> impl IntoElement {
    let on_select = move |section: SettingsSection| {
        if selected.get_untracked() != section {
            selected.set(section);
            on_section_changed(section);
        }
    };

    view()
        .test_id("settings-root")
        .flex_1()
        .w_full()
        .h_full()
        .flex_row()
        .bg(move || theme().background)
        .overflow_hidden()
        .child(sidebar(selected, font_size, on_select))
        .child(content_pane(selected, font_size))
}

fn sidebar(
    selected: Signal<SettingsSection>,
    font_size: Signal<f32>,
    on_select: impl Fn(SettingsSection) + Copy + 'static,
) -> impl IntoElement {
    let mut tab_list = tabs()
        .orientation(Axis::Vertical)
        .accessibility_label("Settings sections")
        .flex_col()
        .gap(px(4.0));
    for section in SettingsSection::ALL {
        tab_list = tab_list.child(sidebar_tab(section, selected, font_size, on_select));
    }

    view()
        .test_id("settings-sidebar")
        .w(px(SIDEBAR_WIDTH))
        .flex_shrink_0()
        .h_full()
        .bg(move || theme().sidebar)
        .border_r_1()
        .border_r_color(move || theme().sidebar_border)
        .p(px(12.0))
        .gap(px(16.0))
        .child(
            view()
                .px(px(10.0))
                .pt(px(6.0))
                .gap(px(2.0))
                .child(
                    text("Slacker")
                        .text_size(move || px(type_scale(font_size).heading()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().sidebar_foreground),
                )
                .child(
                    text("Settings")
                        .text_size(move || px(type_scale(font_size).secondary()))
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(tab_list)
}

fn sidebar_tab(
    section: SettingsSection,
    selected: Signal<SettingsSection>,
    font_size: Signal<f32>,
    on_select: impl Fn(SettingsSection) + 'static,
) -> impl IntoElement {
    tab()
        .test_id(section.tab_test_id())
        .selected(move || selected.get() == section)
        .accessibility_label(section.title())
        .accessibility_description(section.summary())
        .on_press(move || on_select(section))
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .px(px(10.0))
        .py(px(8.0))
        .rounded(move || Length::from(theme().radius))
        .bg(move || {
            if selected.get() == section {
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
                .h(move || px((type_scale(font_size).body() * 1.1).max(14.0)))
                .rounded(px(2.0))
                .bg(move || theme().sidebar_primary)
                .opacity(move || {
                    if selected.get() == section {
                        1.0_f32
                    } else {
                        0.0_f32
                    }
                }),
        )
        .child(
            text(section.title())
                .flex_1()
                .text_size(move || px(type_scale(font_size).body()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    if selected.get() == section {
                        theme().sidebar_accent_foreground
                    } else {
                        theme().sidebar_foreground
                    }
                }),
        )
}

fn content_pane(selected: Signal<SettingsSection>, font_size: Signal<f32>) -> impl IntoElement {
    view()
        .test_id("settings-content")
        .role(AccessibilityRole::TabPanel)
        .label(move || selected.get().title())
        .flex_1()
        .h_full()
        .bg(move || theme().background)
        .overflow_hidden()
        .child(
            scroll()
                .flex_1()
                .p(px(24.0))
                .child(when(
                    move || selected.get() == SettingsSection::General,
                    move || section_pane(SettingsSection::General, font_size),
                ))
                .child(when(
                    move || selected.get() == SettingsSection::ModelBackend,
                    move || section_pane(SettingsSection::ModelBackend, font_size),
                ))
                .child(when(
                    move || selected.get() == SettingsSection::AppsAndPermissions,
                    move || section_pane(SettingsSection::AppsAndPermissions, font_size),
                )),
        )
}

/// Renders the active section header and plug-in pane body.
///
/// Future feature beads replace the placeholder card body per section without
/// modifying window management or sidebar navigation.
fn section_pane(section: SettingsSection, font_size: Signal<f32>) -> impl IntoElement {
    view()
        .flex_col()
        .gap(px(20.0))
        .child(
            view()
                .gap(px(4.0))
                .pb(px(12.0))
                .border_b_1()
                .border_b_color(move || theme().border)
                .child(
                    text(section.title())
                        .text_size(move || px(type_scale(font_size).title()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().foreground),
                )
                .child(
                    text(section.summary())
                        .text_size(move || px(type_scale(font_size).body()))
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(section_placeholder_card(section, font_size))
}

fn section_placeholder_card(section: SettingsSection, font_size: Signal<f32>) -> impl IntoElement {
    view()
        .flex_col()
        .gap(px(6.0))
        .p(px(16.0))
        .rounded(px(10.0))
        .border(px(1.0))
        .border_color(move || theme().border)
        .bg(move || theme().card)
        .child(
            text(section.placeholder_heading())
                .text_size(move || px(type_scale(font_size).body()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().card_foreground),
        )
        .child(
            text(section.placeholder_body())
                .text_size(move || px(type_scale(font_size).secondary()))
                .text_color(move || theme().muted_foreground),
        )
}

#[cfg(test)]
mod tests {
    use super::SettingsSection;

    #[test]
    fn section_ids_and_json_round_trip() {
        for section in SettingsSection::ALL {
            let id = section.id();
            assert_eq!(
                SettingsSection::from_id(id),
                Some(section),
                "expected id {id:?} to round-trip to {section:?}"
            );
            let encoded = section.to_json();
            assert_eq!(
                SettingsSection::from_json(&encoded),
                Some(section),
                "expected JSON payload {encoded:?} to round-trip to {section:?}"
            );
        }
        assert_eq!(
            SettingsSection::from_id("unknown"),
            None,
            "expected unknown section id to be rejected"
        );
        assert_eq!(
            SettingsSection::from_json(&serde_json::json!({ "section": "missing" })),
            None,
            "expected unknown JSON section payload to be rejected"
        );
    }
}
