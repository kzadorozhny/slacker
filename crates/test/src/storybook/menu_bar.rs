//! Storybook preview component for Slacker's macOS menu bar status item,
//! dropdown menu, and expanded Apps submenu.
//!
//! Driven directly by the shared view-model types in `slacker_ui` (`AppState`,
//! `FlashStyle`, `IconAppearance`, `MenuSnapshot`, `AppMenuEntry`, `AppRunning`,
//! `AppEnabled`) so previews stay aligned with `crates/app/src/menu.rs` without
//! depending on `crates/app` (ADR 0011).

use nsh_base::theme;
use nsh_core::{
    element::Signal,
    prelude::{
        AccessibilityRole, Accessible, FontWeight, Interactive, IntoElement, ParentElement, Styled,
        dynamic, px, text, view,
    },
};
use slacker_ui::{
    AppEnabled, AppMenuEntry, AppRunning, AppState, FlashStyle, IconAppearance, MenuSnapshot,
};

/// Width of the simulated main dropdown menu card in points.
pub const MENU_DROPDOWN_WIDTH: f32 = 268.0;
/// Width of the simulated expanded Apps submenu card in points.
pub const APPS_SUBMENU_WIDTH: f32 = 248.0;
/// Height of the simulated macOS menu bar strip in points.
pub const MENU_BAR_STRIP_HEIGHT: f32 = 28.0;
/// Vertical offset aligning the expanded Apps submenu with the `"Apps"` row.
const APPS_SUBMENU_TOP_OFFSET_NO_FAILURE: f32 = 76.0;
const APPS_SUBMENU_TOP_OFFSET_WITH_FAILURE: f32 = 100.0;

/// One status-bar icon state rendered in the menu bar icon strip fixture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusIconPreview {
    /// Underlying application menu state.
    pub state: AppState,
    /// Active temporary flash override, if any.
    pub flash: Option<FlashStyle>,
    /// Short heading shown beneath the icon badge in the strip card grid.
    pub badge_label: &'static str,
}

impl StatusIconPreview {
    /// Returns the shared [`IconAppearance`] used by the real `NSStatusItem`.
    pub const fn icon(self) -> IconAppearance {
        match self.flash {
            Some(flash) => flash.appearance(),
            None => self.state.icon_appearance(),
        }
    }

    /// Returns a compact monochrome glyph approximating the status icon in NSH.
    pub const fn glyph(self) -> &'static str {
        if let Some(flash) = self.flash {
            return match flash {
                FlashStyle::Copied => "⎘",
                FlashStyle::Fallback => "💬",
                FlashStyle::Warning => "⚠",
            };
        }
        match self.state {
            AppState::Ready => "✓",
            AppState::Preparing => "…",
            AppState::AccessibilityNeeded => "!",
            AppState::ClaudeNotConfigured => "○",
            AppState::HotkeyUnavailable => "⊘",
            AppState::HighlightsUnavailable => "✕",
            AppState::Waiting => "◷",
        }
    }

    /// Short caption distinguishing `AppState` items from `FlashStyle` items.
    pub const fn detail(self) -> &'static str {
        if let Some(flash) = self.flash {
            return flash.appearance().accessibility_description;
        }
        self.state.label()
    }
}

/// Preview payload rendered by [`render_menu_bar_preview`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuBarPreviewPayload {
    /// Menu bar strip showing every [`AppState`] and [`FlashStyle`] icon state.
    StatusStrip {
        /// Ordered status-icon states displayed in the strip and breakdown cards.
        icons: Vec<StatusIconPreview>,
    },
    /// Open dropdown menu anchored under the status icon in the menu bar strip.
    Dropdown {
        /// Effective high-level state reflected by the status icon.
        state: AppState,
        /// Optional temporary flash override on the status icon.
        flash: Option<FlashStyle>,
        /// Pure snapshot produced by [`slacker_ui::build_snapshot`].
        snapshot: MenuSnapshot,
        /// Whether the Apps submenu is displayed open beside the main dropdown.
        apps_submenu_open: bool,
    },
}

impl Default for MenuBarPreviewPayload {
    fn default() -> Self {
        Self::StatusStrip {
            icons: default_status_icon_previews(),
        }
    }
}

/// Returns the default ordered list of all [`AppState`] and [`FlashStyle`] previews.
pub fn default_status_icon_previews() -> Vec<StatusIconPreview> {
    let mut items = Vec::with_capacity(AppState::ALL.len() + FlashStyle::ALL.len());
    for state in AppState::ALL {
        items.push(StatusIconPreview {
            state,
            flash: None,
            badge_label: state_short_label(state),
        });
    }
    for flash in FlashStyle::ALL {
        items.push(StatusIconPreview {
            state: AppState::Ready,
            flash: Some(flash),
            badge_label: flash.label(),
        });
    }
    items
}

const fn state_short_label(state: AppState) -> &'static str {
    match state {
        AppState::Ready => "Ready",
        AppState::Preparing => "Preparing",
        AppState::AccessibilityNeeded => "Accessibility",
        AppState::ClaudeNotConfigured => "No Claude",
        AppState::HotkeyUnavailable => "No Hotkey",
        AppState::HighlightsUnavailable => "No Highlights",
        AppState::Waiting => "Waiting",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SubmenuState {
    Closed,
    Open,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChipState {
    Inactive,
    Active,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowEmphasis {
    Normal,
    Primary,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowCheck {
    Unchecked,
    Checked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowHighlight {
    Normal,
    Selected,
}

/// Renders the controlled Menu Bar Storybook preview backed by `payload`.
pub fn render_menu_bar_preview(payload: Signal<MenuBarPreviewPayload>) -> impl IntoElement {
    view()
        .test_id("menu-bar-preview-root")
        .flex_1()
        .w_full()
        .h_full()
        .flex_col()
        .bg(move || theme().muted)
        .overflow_hidden()
        .child(dynamic(move || match payload.get() {
            MenuBarPreviewPayload::StatusStrip { icons } => {
                render_status_strip_scene(&icons).into_element()
            }
            MenuBarPreviewPayload::Dropdown {
                state,
                flash,
                snapshot,
                apps_submenu_open,
            } => {
                let submenu = if apps_submenu_open {
                    SubmenuState::Open
                } else {
                    SubmenuState::Closed
                };
                render_dropdown_scene(state, flash, &snapshot, submenu).into_element()
            }
        }))
}

fn render_status_strip_scene(icons: &[StatusIconPreview]) -> impl IntoElement {
    let state_icons: Vec<StatusIconPreview> = icons
        .iter()
        .copied()
        .filter(|entry| entry.flash.is_none())
        .collect();
    let flash_icons: Vec<StatusIconPreview> = icons
        .iter()
        .copied()
        .filter(|entry| entry.flash.is_some())
        .collect();

    let mut strip_icons = view().flex_row().items_center().gap(px(4.0));
    for entry in icons {
        strip_icons = strip_icons.child(status_bar_icon_chip(*entry, ChipState::Inactive));
    }

    let mut state_grid = view().flex_col().gap(px(8.0));
    for chunk in state_icons.chunks(3) {
        let mut row = view().flex_row().gap(px(8.0));
        for &entry in chunk {
            row = row.child(icon_state_card(entry));
        }
        for _ in chunk.len()..3 {
            row = row.child(view().flex_1());
        }
        state_grid = state_grid.child(row);
    }

    let mut flash_row = view().flex_row().gap(px(8.0));
    for entry in flash_icons {
        flash_row = flash_row.child(icon_state_card(entry));
    }

    view()
        .flex_1()
        .w_full()
        .flex_col()
        .child(menu_bar_strip(strip_icons))
        .child(
            view()
                .flex_1()
                .flex_col()
                .p(px(14.0))
                .gap(px(10.0))
                .child(
                    text("App States (template icon)")
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().foreground),
                )
                .child(state_grid)
                .child(
                    text("Flash Styles (StatusIconFlash)")
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().foreground),
                )
                .child(flash_row),
        )
}

fn icon_state_card(entry: StatusIconPreview) -> impl IntoElement {
    let appearance = entry.icon();
    view()
        .flex_1()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .px(px(10.0))
        .py(px(8.0))
        .rounded(px(8.0))
        .border(px(1.0))
        .border_color(move || theme().border)
        .bg(move || theme().card)
        .child(
            view()
                .w(px(28.0))
                .h(px(28.0))
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .bg(move || theme().secondary)
                .child(
                    text(entry.glyph())
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().secondary_foreground),
                ),
        )
        .child(
            view()
                .flex_1()
                .flex_col()
                .gap(px(1.0))
                .child(
                    text(entry.badge_label)
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().card_foreground),
                )
                .child(
                    text(appearance.symbol_name)
                        .text_size(px(10.0))
                        .text_color(move || theme().muted_foreground),
                )
                .child(
                    text(entry.detail())
                        .text_size(px(10.0))
                        .text_color(move || theme().muted_foreground),
                ),
        )
}

fn render_dropdown_scene(
    state: AppState,
    flash: Option<FlashStyle>,
    snapshot: &MenuSnapshot,
    submenu_state: SubmenuState,
) -> impl IntoElement {
    let preview = StatusIconPreview {
        state,
        flash,
        badge_label: state_short_label(state),
    };
    let status_chip = status_bar_icon_chip(preview, ChipState::Active);

    let mut menu_area = view()
        .flex_1()
        .w_full()
        .flex_row()
        .justify_end()
        .items_start()
        .p(px(12.0))
        .gap(px(4.0));

    if submenu_state == SubmenuState::Open {
        let top_offset = if snapshot.last_failure_line.is_some() {
            APPS_SUBMENU_TOP_OFFSET_WITH_FAILURE
        } else {
            APPS_SUBMENU_TOP_OFFSET_NO_FAILURE
        };
        menu_area = menu_area.child(
            view()
                .flex_col()
                .pt(px(top_offset))
                .child(apps_submenu_card(&snapshot.apps)),
        );
    }

    menu_area = menu_area.child(dropdown_menu_card(snapshot, submenu_state));

    view()
        .flex_1()
        .w_full()
        .flex_col()
        .child(menu_bar_strip(status_chip))
        .child(menu_area)
}

fn menu_bar_strip(trailing_slacker_slot: impl IntoElement) -> impl IntoElement {
    view()
        .test_id("menu-bar-strip")
        .role(AccessibilityRole::Status)
        .label("Simulated macOS menu bar")
        .h(px(MENU_BAR_STRIP_HEIGHT))
        .w_full()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_between()
        .px(px(12.0))
        .bg(move || theme().card)
        .border_b_1()
        .border_b_color(move || theme().border)
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .child(
                    text("Slack")
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().card_foreground),
                )
                .child(
                    text("File")
                        .text_size(px(12.0))
                        .text_color(move || theme().muted_foreground),
                )
                .child(
                    text("Edit")
                        .text_size(px(12.0))
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(trailing_slacker_slot)
                .child(
                    text("Tue 9:41 AM")
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().card_foreground),
                ),
        )
}

fn status_bar_icon_chip(entry: StatusIconPreview, chip_state: ChipState) -> impl IntoElement {
    let active = chip_state == ChipState::Active;
    let icon = entry.icon();
    view()
        .test_id(if active {
            "menu-bar-status-item"
        } else {
            "menu-bar-strip-icon"
        })
        .role(AccessibilityRole::Status)
        .label(icon.accessibility_description)
        .flex_row()
        .items_center()
        .justify_center()
        .h(px(20.0))
        .px(px(7.0))
        .gap(px(4.0))
        .rounded(px(4.0))
        .bg(move || {
            if active {
                theme().secondary
            } else {
                theme().card
            }
        })
        .child(
            text(entry.glyph())
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || {
                    if active {
                        theme().secondary_foreground
                    } else {
                        theme().card_foreground
                    }
                }),
        )
        .child(
            text(icon.fallback_title)
                .text_size(px(10.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || {
                    if active {
                        theme().secondary_foreground
                    } else {
                        theme().card_foreground
                    }
                }),
        )
}

fn dropdown_menu_card(snapshot: &MenuSnapshot, submenu_state: SubmenuState) -> impl IntoElement {
    let mut menu = view()
        .test_id("menu-bar-dropdown")
        .w(px(MENU_DROPDOWN_WIDTH))
        .flex_shrink_0()
        .flex_col()
        .py(px(6.0))
        .px(px(6.0))
        .gap(px(2.0))
        .rounded(px(10.0))
        .border(px(1.0))
        .border_color(move || theme().border)
        .bg(move || theme().popover);

    menu = menu.child(disabled_menu_row(
        snapshot.state_line.clone(),
        Some("menu-bar-state-line"),
        RowEmphasis::Primary,
    ));

    if let Some(failure_line) = snapshot.last_failure_line.as_deref() {
        menu = menu.child(disabled_menu_row(
            failure_line.to_owned(),
            Some("menu-bar-last-failure"),
            RowEmphasis::Normal,
        ));
    }

    menu = menu.child(menu_separator());

    if let Some(frontmost) = snapshot.frontmost_toggle.as_ref() {
        let check = if frontmost.enabled == AppEnabled::Enabled {
            RowCheck::Checked
        } else {
            RowCheck::Unchecked
        };
        menu = menu.child(enabled_menu_row(
            frontmost.title.clone(),
            check,
            None,
            RowHighlight::Normal,
            Some("menu-bar-frontmost-toggle"),
        ));
    } else {
        menu = menu.child(disabled_menu_row(
            String::from("Enable for current app"),
            Some("menu-bar-frontmost-toggle"),
            RowEmphasis::Normal,
        ));
    }

    let apps_highlight = if submenu_state == SubmenuState::Open {
        RowHighlight::Selected
    } else {
        RowHighlight::Normal
    };
    menu = menu
        .child(enabled_menu_row(
            String::from("Apps"),
            RowCheck::Unchecked,
            Some("›"),
            apps_highlight,
            Some("menu-bar-apps-row"),
        ))
        .child(menu_separator())
        .child(enabled_menu_row(
            String::from("Open Editor"),
            RowCheck::Unchecked,
            None,
            RowHighlight::Normal,
            None,
        ))
        .child(enabled_menu_row(
            String::from("Settings…"),
            RowCheck::Unchecked,
            Some("⌘,"),
            RowHighlight::Normal,
            None,
        ))
        .child(menu_separator())
        .child(enabled_menu_row(
            String::from("Quit Slacker"),
            RowCheck::Unchecked,
            Some("⌘Q"),
            RowHighlight::Normal,
            None,
        ));

    menu
}

fn apps_submenu_card(entries: &[AppMenuEntry]) -> impl IntoElement {
    let mut submenu = view()
        .test_id("menu-bar-apps-submenu")
        .w(px(APPS_SUBMENU_WIDTH))
        .flex_shrink_0()
        .flex_col()
        .py(px(6.0))
        .px(px(6.0))
        .gap(px(2.0))
        .rounded(px(10.0))
        .border(px(1.0))
        .border_color(move || theme().border)
        .bg(move || theme().popover);

    if entries.is_empty() {
        return submenu.child(disabled_menu_row(
            String::from("No apps"),
            Some("menu-bar-apps-empty"),
            RowEmphasis::Normal,
        ));
    }

    let mut saw_running = false;
    let mut added_offline_separator = false;
    for entry in entries {
        if entry.running == AppRunning::Running {
            saw_running = true;
        } else if saw_running && !added_offline_separator {
            submenu = submenu.child(menu_separator());
            added_offline_separator = true;
        }

        let suffix = match entry.running {
            AppRunning::Running => None,
            AppRunning::NotRunning => Some("Not running"),
        };
        let check = if entry.enabled == AppEnabled::Enabled {
            RowCheck::Checked
        } else {
            RowCheck::Unchecked
        };
        submenu = submenu.child(enabled_menu_row(
            entry.title.clone(),
            check,
            suffix,
            RowHighlight::Normal,
            None,
        ));
    }

    submenu
}

fn disabled_menu_row(
    title: String,
    test_id: Option<&'static str>,
    emphasis: RowEmphasis,
) -> impl IntoElement {
    let emphasize = emphasis == RowEmphasis::Primary;
    let mut row = view()
        .w_full()
        .flex_row()
        .items_center()
        .px(px(8.0))
        .py(px(4.0))
        .gap(px(6.0));
    if let Some(id) = test_id {
        row = row.test_id(id);
    }
    row.child(view().w(px(16.0)).h(px(16.0)).flex_shrink_0())
        .child(
            text(title)
                .flex_1()
                .text_size(px(12.0))
                .font_weight(if emphasize {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(move || {
                    if emphasize {
                        theme().popover_foreground
                    } else {
                        theme().muted_foreground
                    }
                }),
        )
}

fn enabled_menu_row(
    title: String,
    check: RowCheck,
    trailing: Option<&'static str>,
    highlight: RowHighlight,
    test_id: Option<&'static str>,
) -> impl IntoElement {
    let checked = check == RowCheck::Checked;
    let highlighted = highlight == RowHighlight::Selected;
    let mut row = view()
        .w_full()
        .flex_row()
        .items_center()
        .px(px(8.0))
        .py(px(4.0))
        .gap(px(6.0))
        .rounded(px(5.0))
        .bg(move || {
            if highlighted {
                theme().secondary
            } else {
                theme().popover
            }
        });
    if let Some(id) = test_id {
        row = row.test_id(id);
    }

    let mut check_slot = view()
        .w(px(16.0))
        .h(px(16.0))
        .flex_shrink_0()
        .items_center()
        .justify_center();
    if checked {
        check_slot = check_slot.child(
            text("✓")
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || {
                    if highlighted {
                        theme().secondary_foreground
                    } else {
                        theme().popover_foreground
                    }
                }),
        );
    }
    row = row
        .child(check_slot)
        .child(
            text(title)
                .flex_1()
                .text_size(px(12.0))
                .text_color(move || {
                    if highlighted {
                        theme().secondary_foreground
                    } else {
                        theme().popover_foreground
                    }
                }),
        );

    if let Some(suffix) = trailing {
        row = row.child(
            text(suffix)
                .flex_shrink_0()
                .text_size(px(11.0))
                .text_color(move || {
                    if highlighted {
                        theme().secondary_foreground
                    } else {
                        theme().muted_foreground
                    }
                }),
        );
    }
    row
}

fn menu_separator() -> impl IntoElement {
    view()
        .w_full()
        .px(px(8.0))
        .py(px(4.0))
        .child(view().w_full().h(px(1.0)).bg(move || theme().border))
}

#[cfg(test)]
mod tests {
    use slacker_ui::{AppState, FlashStyle};

    use super::default_status_icon_previews;

    #[test]
    fn default_status_icon_previews_cover_all_states_and_flashes() {
        let previews = default_status_icon_previews();
        assert_eq!(previews.len(), AppState::ALL.len() + FlashStyle::ALL.len());

        for state in AppState::ALL {
            let entry = previews
                .iter()
                .find(|entry| entry.flash.is_none() && entry.state == state)
                .expect("expected preview entry for AppState");
            assert_eq!(entry.icon(), state.icon_appearance());
            assert_ne!(entry.glyph(), "");
            assert_eq!(entry.detail(), state.label());
        }

        for flash in FlashStyle::ALL {
            let entry = previews
                .iter()
                .find(|entry| entry.flash == Some(flash))
                .expect("expected preview entry for FlashStyle");
            assert_eq!(entry.icon(), flash.appearance());
            assert_ne!(entry.glyph(), "");
            assert_eq!(entry.badge_label, flash.label());
        }
    }
}
