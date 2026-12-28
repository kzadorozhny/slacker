//! Root NSH view for Slacker's standalone editor window.

use nsh_base::theme;
use nsh_core::{
    element::Signal,
    prelude::{
        FontWeight, Interactive, IntoElement, ParentElement, Styled, component, px, signal, text,
        view,
    },
};

use crate::typography::{DEFAULT_UI_FONT_SIZE, type_scale};

/// Default standalone editor window width in points.
pub const EDITOR_DEFAULT_WIDTH: u16 = 420;
/// Default standalone editor window height in points.
pub const EDITOR_DEFAULT_HEIGHT: u16 = 220;

/// Root NSH component rendered inside Slacker's `AppKit` editor window.
#[component]
pub fn EditorView() -> impl IntoElement {
    let font_size = signal(DEFAULT_UI_FONT_SIZE);
    render_editor(font_size)
}

/// Renders the controlled [`EditorView`] with typography derived from `font_size`.
pub fn render_editor(font_size: Signal<f32>) -> impl IntoElement {
    view()
        .test_id("app-root")
        .flex_1()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .p(px(24.0))
        .bg(move || theme().background)
        .child(
            text("Slacker")
                .text_size(move || px(type_scale(font_size).title()))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().foreground),
        )
        .child(
            text("Ready — press ⌃⌥G in an enabled app")
                .text_size(move || px(type_scale(font_size).body()))
                .text_color(move || theme().muted_foreground),
        )
}
