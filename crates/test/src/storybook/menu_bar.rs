//! Storybook preview component for Slacker's macOS menu bar status item
//! and flat native dropdown menu.
//!
//! Driven directly by the shared view-model types in `slacker_ui` (`AppState`,
//! `FlashStyle`, `IconAppearance`, `MenuSnapshot`, `BrowserHostRow`, `AppEnabled`,
//! `UiTypeScale`) so previews stay aligned with `crates/app/src/menu.rs` without
//! depending on `crates/app` (ADR 0011).

use nsh_base::theme;
use nsh_core::{
    canvas::{LineCap, LineJoin},
    element::Signal,
    prelude::{
        AccessibilityRole, Accessible, FontWeight, Hsla, Interactive, IntoElement, Painter,
        ParentElement, Styled, bounds, canvas, color, dynamic, point, px, signal, size, text, view,
    },
};
use slacker_ui::{
    AppEnabled, AppState, BrowserHostRow, DEFAULT_UI_FONT_SIZE, FlashStyle, IconAppearance,
    MenuSnapshot, NO_ACTIVE_APP_LABEL, StatusIconKind, UiTypeScale,
};

/// Width of the simulated main dropdown menu card in points.
pub const MENU_DROPDOWN_WIDTH: f32 = 268.0;
/// Height of the simulated macOS menu bar strip in points.
pub const MENU_BAR_STRIP_HEIGHT: f32 = 36.0;

fn menu_bar_strip_height(scale: UiTypeScale) -> f32 {
    (scale.body() + 22.0).max(MENU_BAR_STRIP_HEIGHT)
}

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
            };
        }
        match self.state {
            AppState::Ready => "✓",
            AppState::HighlightsUnavailable => "✕",
            AppState::AccessibilityNeeded
            | AppState::ClaudeNotConfigured
            | AppState::AppleIntelligenceUnavailable => "⚠",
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

/// Preview payload rendered by [`render_menu_bar_preview_with_font_size`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuBarPreviewPayload {
    /// Menu bar strip showing every [`AppState`] and [`FlashStyle`] icon state.
    StatusStrip {
        /// Ordered status-icon states displayed in the strip and breakdown cards.
        icons: Vec<StatusIconPreview>,
    },
    /// Open flat dropdown menu anchored under the status icon in the menu bar strip.
    Dropdown {
        /// Effective high-level state reflected by the status icon.
        state: AppState,
        /// Optional temporary flash override on the status icon.
        flash: Option<FlashStyle>,
        /// Pure snapshot produced by [`slacker_ui::build_snapshot`].
        snapshot: MenuSnapshot,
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
        AppState::HighlightsUnavailable => "No Highlights",
        AppState::AccessibilityNeeded => "Accessibility",
        AppState::ClaudeNotConfigured => "No Claude",
        AppState::AppleIntelligenceUnavailable => "No Apple AI",
    }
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

/// Renders the controlled Menu Bar Storybook preview using [`DEFAULT_UI_FONT_SIZE`].
pub fn render_menu_bar_preview(payload: Signal<MenuBarPreviewPayload>) -> impl IntoElement {
    let font_size = signal(DEFAULT_UI_FONT_SIZE);
    render_menu_bar_preview_with_font_size(payload, font_size)
}

/// Renders the controlled Menu Bar Storybook preview scaled by `font_size`.
pub fn render_menu_bar_preview_with_font_size(
    payload: Signal<MenuBarPreviewPayload>,
    font_size: Signal<f32>,
) -> impl IntoElement {
    view()
        .test_id("menu-bar-preview-root")
        .flex_1()
        .w_full()
        .h_full()
        .flex_col()
        .bg(move || theme().muted)
        .overflow_hidden()
        .child(dynamic(move || {
            let scale = UiTypeScale::new(font_size.get());
            match payload.get() {
                MenuBarPreviewPayload::StatusStrip { icons } => {
                    render_status_strip_scene(&icons, scale).into_element()
                }
                MenuBarPreviewPayload::Dropdown {
                    state,
                    flash,
                    snapshot,
                } => render_dropdown_scene(state, flash, &snapshot, scale).into_element(),
            }
        }))
}

fn render_status_strip_scene(icons: &[StatusIconPreview], scale: UiTypeScale) -> impl IntoElement {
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
        strip_icons = strip_icons.child(status_bar_icon_chip(*entry, ChipState::Inactive, scale));
    }

    let mut state_grid = view().flex_col().gap(px(6.0));
    for chunk in state_icons.chunks(3) {
        let mut row = view().flex_row().gap(px(6.0));
        for &entry in chunk {
            row = row.child(icon_state_card(entry, scale));
        }
        for _ in chunk.len()..3 {
            row = row.child(view().flex_1());
        }
        state_grid = state_grid.child(row);
    }

    let mut flash_row = view().flex_row().gap(px(6.0));
    for entry in flash_icons {
        flash_row = flash_row.child(icon_state_card(entry, scale));
    }
    flash_row = flash_row.child(view().flex_1()).child(view().flex_1());

    view()
        .flex_1()
        .w_full()
        .flex_col()
        .overflow_hidden()
        .child(menu_bar_strip(strip_icons, scale))
        .child(
            view()
                .flex_1()
                .flex_col()
                .px(px(12.0))
                .py(px(8.0))
                .gap(px(6.0))
                .overflow_hidden()
                .child(
                    text("App States (3 template icons)")
                        .text_size(px(scale.secondary()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().foreground)
                        .truncate(),
                )
                .child(state_grid)
                .child(
                    text("Flash Style (StatusIconFlash)")
                        .text_size(px(scale.secondary()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().foreground)
                        .truncate(),
                )
                .child(flash_row),
        )
}

fn icon_state_card(entry: StatusIconPreview, scale: UiTypeScale) -> impl IntoElement {
    let appearance = entry.icon();
    view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(8.0))
        .border(px(1.0))
        .border_color(move || theme().border)
        .bg(move || theme().card)
        .overflow_hidden()
        .child(
            view()
                .w(px(26.0))
                .h(px(26.0))
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .bg(move || theme().secondary)
                .child(status_icon_canvas(entry, 18.0, IconSurface::CardBadge)),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(1.0))
                .overflow_hidden()
                .child(
                    text(entry.badge_label)
                        .text_size(px(scale.secondary()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().card_foreground)
                        .truncate(),
                )
                .child(
                    text(appearance.symbol_name)
                        .text_size(px(scale.meta()))
                        .text_color(move || theme().muted_foreground)
                        .truncate(),
                )
                .child(
                    text(entry.detail())
                        .text_size(px(scale.meta()))
                        .text_color(move || theme().muted_foreground)
                        .truncate(),
                ),
        )
}

fn render_dropdown_scene(
    state: AppState,
    flash: Option<FlashStyle>,
    snapshot: &MenuSnapshot,
    scale: UiTypeScale,
) -> impl IntoElement {
    let preview = StatusIconPreview {
        state,
        flash,
        badge_label: state_short_label(state),
    };
    let status_chip = status_bar_icon_chip(preview, ChipState::Active, scale);

    let menu_area = view()
        .flex_1()
        .w_full()
        .flex_row()
        .justify_end()
        .items_start()
        .p(px(12.0))
        .overflow_hidden()
        .child(dropdown_menu_card(snapshot, scale));

    view()
        .flex_1()
        .w_full()
        .flex_col()
        .overflow_hidden()
        .child(menu_bar_strip(status_chip, scale))
        .child(menu_area)
}

fn menu_bar_strip(trailing_slacker_slot: impl IntoElement, scale: UiTypeScale) -> impl IntoElement {
    view()
        .test_id("menu-bar-strip")
        .role(AccessibilityRole::Status)
        .label("Simulated macOS menu bar")
        .h(px(menu_bar_strip_height(scale)))
        .w_full()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_between()
        .px(px(14.0))
        .bg(move || theme().card)
        .border_b_1()
        .border_b_color(move || theme().border)
        .overflow_hidden()
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(16.0))
                .overflow_hidden()
                .child(
                    text("Slack")
                        .text_size(px(scale.body()))
                        .font_weight(FontWeight::BOLD)
                        .text_color(move || theme().card_foreground)
                        .truncate(),
                )
                .child(
                    text("File")
                        .text_size(px(scale.body()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().card_foreground)
                        .truncate(),
                )
                .child(
                    text("Edit")
                        .text_size(px(scale.body()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().card_foreground)
                        .truncate(),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .flex_shrink_0()
                .child(trailing_slacker_slot)
                .child(
                    text("Tue 9:41 AM")
                        .text_size(px(scale.body()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().card_foreground)
                        .truncate(),
                ),
        )
}

fn status_bar_icon_chip(
    entry: StatusIconPreview,
    chip_state: ChipState,
    scale: UiTypeScale,
) -> impl IntoElement {
    let active = chip_state == ChipState::Active;
    let icon = entry.icon();
    let chip_height = (scale.body() + 12.0).max(26.0);
    let icon_size = (scale.body() + 4.0).max(18.0);
    let surface = if active {
        IconSurface::ActiveChip
    } else {
        IconSurface::InactiveChip
    };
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
        .h(px(chip_height))
        .px(px(7.0))
        .rounded(px(5.0))
        .flex_shrink_0()
        .bg(move || {
            if active {
                theme().secondary
            } else {
                theme().card
            }
        })
        .child(status_icon_canvas(entry, icon_size, surface))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IconSurface {
    ActiveChip,
    InactiveChip,
    CardBadge,
}

fn status_icon_canvas(
    entry: StatusIconPreview,
    icon_size: f32,
    surface: IconSurface,
) -> impl IntoElement {
    let icon_kind = entry.icon().kind().unwrap_or(StatusIconKind::Checkmark);
    canvas(move || {
        let palette = theme();
        let (fg, bg) = match surface {
            IconSurface::ActiveChip | IconSurface::CardBadge => (
                color(palette.secondary_foreground),
                color(palette.secondary),
            ),
            IconSurface::InactiveChip => (color(palette.card_foreground), color(palette.card)),
        };
        let k = icon_size / 20.0;
        let painter = draw_caret_base(Painter::new(), k, fg);
        let painter = draw_badge_circle(painter, k, fg);
        let painter = draw_badge_cutout(painter, k, bg, icon_kind);
        if icon_kind == StatusIconKind::Clipboard {
            draw_clipboard_details_and_rays(painter, k, fg)
        } else {
            painter
        }
    })
    .size(px(icon_size))
    .flex_shrink_0()
}

fn draw_caret_base(painter: Painter, k: f32, fg: Hsla) -> Painter {
    painter
        .stroke_color(fg)
        .line_width(1.85 * k)
        .line_cap(LineCap::Round)
        .line_join(LineJoin::Round)
        .begin_path()
        .move_to(1.6 * k, 14.3 * k)
        .line_to(3.4 * k, 16.4 * k)
        .line_to(8.2 * k, 3.6 * k)
        .line_to(13.2 * k, 16.6 * k)
        .bezier_curve_to(
            point(px(15.8 * k), px(15.9 * k)),
            point(px(16.0 * k), px(12.8 * k)),
            point(px(12.6 * k), px(12.8 * k)),
        )
        .bezier_curve_to(
            point(px(10.8 * k), px(12.8 * k)),
            point(px(9.4 * k), px(13.8 * k)),
            point(px(8.2 * k), px(14.6 * k)),
        )
        .stroke()
}

fn draw_badge_circle(painter: Painter, k: f32, fg: Hsla) -> Painter {
    painter
        .fill_color(fg)
        .begin_path()
        .arc(14.2 * k, 5.8 * k, 4.4 * k, 0.0, std::f32::consts::TAU)
        .fill()
}

fn draw_badge_cutout(painter: Painter, k: f32, bg: Hsla, kind: StatusIconKind) -> Painter {
    match kind {
        StatusIconKind::Checkmark => painter
            .stroke_color(bg)
            .line_width(1.55 * k)
            .line_cap(LineCap::Round)
            .line_join(LineJoin::Round)
            .begin_path()
            .move_to(12.2 * k, 5.9 * k)
            .line_to(13.6 * k, 7.4 * k)
            .line_to(16.3 * k, 4.3 * k)
            .stroke(),
        StatusIconKind::Xmark => painter
            .stroke_color(bg)
            .line_width(1.55 * k)
            .line_cap(LineCap::Round)
            .begin_path()
            .move_to(12.5 * k, 4.1 * k)
            .line_to(15.9 * k, 7.5 * k)
            .move_to(15.9 * k, 4.1 * k)
            .line_to(12.5 * k, 7.5 * k)
            .stroke(),
        StatusIconKind::Warning => painter
            .stroke_color(bg)
            .line_width(1.65 * k)
            .line_cap(LineCap::Round)
            .begin_path()
            .move_to(14.2 * k, 3.4 * k)
            .line_to(14.2 * k, 6.2 * k)
            .stroke()
            .fill_color(bg)
            .begin_path()
            .arc(14.2 * k, 8.0 * k, 0.95 * k, 0.0, std::f32::consts::TAU)
            .fill(),
        StatusIconKind::Clipboard => painter
            .fill_color(bg)
            .begin_path()
            .round_rect(
                bounds(
                    point(px(12.2 * k), px(3.9 * k)),
                    size(px(4.0 * k), px(4.4 * k)),
                ),
                px(0.7 * k),
            )
            .fill()
            .begin_path()
            .round_rect(
                bounds(
                    point(px(13.2 * k), px(3.1 * k)),
                    size(px(2.0 * k), px(1.1 * k)),
                ),
                px(0.4 * k),
            )
            .fill(),
    }
}

fn draw_clipboard_details_and_rays(painter: Painter, k: f32, fg: Hsla) -> Painter {
    let mut painter = painter
        .fill_color(fg)
        .begin_path()
        .round_rect(
            bounds(
                point(px(13.0 * k), px(5.4 * k)),
                size(px(2.4 * k), px(0.7 * k)),
            ),
            px(0.35 * k),
        )
        .fill()
        .begin_path()
        .round_rect(
            bounds(
                point(px(13.0 * k), px(6.7 * k)),
                size(px(2.4 * k), px(0.7 * k)),
            ),
            px(0.35 * k),
        )
        .fill()
        .stroke_color(fg)
        .line_width(1.1 * k)
        .line_cap(LineCap::Round)
        .begin_path();
    for (x1, y1, x2, y2) in [
        (10.8, 1.9, 10.1, 1.0),
        (14.2, 0.8, 14.2, 0.2),
        (17.4, 2.2, 18.3, 1.3),
        (18.9, 5.6, 19.6, 5.6),
        (17.8, 8.8, 18.6, 9.5),
    ] {
        painter = painter.move_to(x1 * k, y1 * k).line_to(x2 * k, y2 * k);
    }
    painter.stroke()
}

fn dropdown_menu_card(snapshot: &MenuSnapshot, scale: UiTypeScale) -> impl IntoElement {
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
        .bg(move || theme().popover)
        .overflow_hidden();

    let state_emphasis = if snapshot.state_action.is_some() {
        RowEmphasis::Primary
    } else {
        RowEmphasis::Normal
    };
    menu = menu.child(disabled_menu_row(
        snapshot.state_line.clone(),
        Some("menu-bar-state-line"),
        state_emphasis,
        scale,
    ));

    if let Some(failure_line) = snapshot.last_failure_line.as_deref() {
        menu = menu.child(disabled_menu_row(
            failure_line.to_owned(),
            Some("menu-bar-last-failure"),
            RowEmphasis::Normal,
            scale,
        ));
    }

    menu.child(menu_separator())
        .child(checking_section(snapshot, scale))
        .child(menu_separator())
        .child(enabled_menu_row(
            String::from("Settings…"),
            RowCheck::Unchecked,
            Some("⌘,"),
            Some("menu-bar-settings"),
            scale,
        ))
        .child(menu_separator())
        .child(enabled_menu_row(
            String::from("Quit Slacker"),
            RowCheck::Unchecked,
            Some("⌘Q"),
            Some("menu-bar-quit"),
            scale,
        ))
}

fn check_slot_size(scale: UiTypeScale) -> f32 {
    (scale.meta() * 1.4).max(16.0)
}

fn checking_section(snapshot: &MenuSnapshot, scale: UiTypeScale) -> impl IntoElement {
    let slot = check_slot_size(scale);
    let mut section = view().w_full().flex_col().gap(px(2.0)).child(
        view()
            .test_id("menu-bar-checking-header")
            .w_full()
            .flex_row()
            .items_center()
            .px(px(8.0))
            .pt(px(2.0))
            .pb(px(1.0))
            .gap(px(6.0))
            .overflow_hidden()
            .child(view().w(px(slot)).h(px(1.0)).flex_shrink_0())
            .child(
                text("Checking")
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(scale.meta()))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(move || theme().muted_foreground)
                    .truncate(),
            ),
    );

    if let Some(frontmost) = snapshot.frontmost_toggle.as_ref() {
        let check = if frontmost.enabled == AppEnabled::Enabled {
            RowCheck::Checked
        } else {
            RowCheck::Unchecked
        };
        section = section.child(enabled_menu_row(
            frontmost.title.clone(),
            check,
            None,
            Some("menu-bar-frontmost-toggle"),
            scale,
        ));
    } else {
        section = section.child(disabled_menu_row(
            String::from(NO_ACTIVE_APP_LABEL),
            Some("menu-bar-frontmost-toggle"),
            RowEmphasis::Normal,
            scale,
        ));
    }

    if let Some(host_row) = snapshot.browser_host.as_ref() {
        match host_row {
            BrowserHostRow::Toggle { host, enabled } => {
                let check = if *enabled == AppEnabled::Enabled {
                    RowCheck::Checked
                } else {
                    RowCheck::Unchecked
                };
                section = section.child(enabled_menu_row(
                    host.clone(),
                    check,
                    None,
                    Some("menu-bar-host-toggle"),
                    scale,
                ));
            }
            BrowserHostRow::NonHost { title } => {
                section = section.child(disabled_menu_row(
                    title.clone(),
                    Some("menu-bar-host-toggle"),
                    RowEmphasis::Normal,
                    scale,
                ));
            }
        }
    }

    section.child(enabled_menu_row(
        String::from("Manage Apps…"),
        RowCheck::Unchecked,
        None,
        Some("menu-bar-manage-apps"),
        scale,
    ))
}

fn disabled_menu_row(
    title: String,
    test_id: Option<&'static str>,
    emphasis: RowEmphasis,
    scale: UiTypeScale,
) -> impl IntoElement {
    let emphasize = emphasis == RowEmphasis::Primary;
    let mut row = view()
        .w_full()
        .flex_row()
        .items_center()
        .px(px(8.0))
        .py(px(3.0))
        .gap(px(6.0))
        .overflow_hidden();
    if let Some(id) = test_id {
        row = row.test_id(id);
    }
    let slot = check_slot_size(scale);
    row.child(view().w(px(slot)).h(px(slot)).flex_shrink_0())
        .child(
            text(title)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(scale.secondary()))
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
                })
                .truncate(),
        )
}

fn enabled_menu_row(
    title: String,
    check: RowCheck,
    trailing: Option<&'static str>,
    test_id: Option<&'static str>,
    scale: UiTypeScale,
) -> impl IntoElement {
    let checked = check == RowCheck::Checked;
    let mut row = view()
        .w_full()
        .flex_row()
        .items_center()
        .px(px(8.0))
        .py(px(3.0))
        .gap(px(6.0))
        .rounded(px(5.0))
        .bg(move || theme().popover)
        .overflow_hidden();
    if let Some(id) = test_id {
        row = row.test_id(id);
    }

    let slot = check_slot_size(scale);
    let mut check_slot = view()
        .w(px(slot))
        .h(px(slot))
        .flex_shrink_0()
        .items_center()
        .justify_center();
    if checked {
        check_slot = check_slot.child(
            text("✓")
                .text_size(px(scale.meta()))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().popover_foreground),
        );
    }
    row = row.child(check_slot).child(
        text(title)
            .flex_1()
            .min_w(px(0.0))
            .text_size(px(scale.secondary()))
            .text_color(move || theme().popover_foreground)
            .truncate(),
    );

    if let Some(suffix) = trailing {
        row = row.child(
            text(suffix)
                .flex_shrink_0()
                .text_size(px(scale.meta()))
                .text_color(move || theme().muted_foreground),
        );
    }
    row
}

fn menu_separator() -> impl IntoElement {
    view()
        .w_full()
        .px(px(8.0))
        .py(px(3.0))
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
