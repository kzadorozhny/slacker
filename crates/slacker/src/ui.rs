//! Rust-only NSH root UI for Slacker.
//!
//! Kept independent of Accessibility and text-editing logic so UI and
//! system-integration layers can evolve separately.

use nsh_base::theme;
use nsh_core::prelude::{
    FontWeight, IntoElement, ParentElement, Styled, component, px, text, view,
};

/// Root NSH component rendered inside Slacker's `AppKit` window.
#[component]
pub(crate) fn App() -> impl IntoElement {
    view()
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

#[cfg(test)]
mod tests {
    use nsh_engine::{EngineConfig, Root};
    use nsh_testing::Headless;

    use super::App;

    #[test]
    fn root_renders_title_and_status() {
        let mut app = Headless::start(EngineConfig::new(Root::of::<App>()))
            .expect("headless NSH engine should start");
        app.first_render().expect("initial render should complete");
        let texts = app.screen().texts();
        assert!(
            texts.contains(&"Slacker"),
            "expected heading 'Slacker' in rendered texts: {texts:?}"
        );
        assert!(
            texts.iter().any(|line| line.contains("⌃⌥G")),
            "expected hotkey hint in rendered texts: {texts:?}"
        );
    }
}
