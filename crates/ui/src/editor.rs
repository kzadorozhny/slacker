//! Root NSH view for Slacker's standalone editor window.

use nsh_base::theme;
use nsh_core::prelude::{
    FontWeight, Interactive, IntoElement, ParentElement, Styled, component, px, text, view,
};

/// Default standalone editor window width in points.
pub const EDITOR_DEFAULT_WIDTH: u16 = 420;
/// Default standalone editor window height in points.
pub const EDITOR_DEFAULT_HEIGHT: u16 = 220;

/// Root NSH component rendered inside Slacker's `AppKit` editor window.
#[component]
pub fn EditorView() -> impl IntoElement {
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
                .text_size(px(20.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().foreground),
        )
        .child(
            text("Ready — press ⌃⌥G in an enabled app")
                .text_size(px(13.0))
                .text_color(move || theme().muted_foreground),
        )
}
