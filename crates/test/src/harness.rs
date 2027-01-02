//! Root NSH harness component for Tier 2 visual tests and interactive Storybook runs.
//!
//! Defaults to [`StorybookView`] when launched interactively. Automated Tier 2
//! specs switch to bare [`EditorView`], [`FixPanelView`], or [`SettingsView`] by
//! sending [`HARNESS_EVENT_SHOW`] with `{ "view": "storybook" | "editor" | "fix_panel" | "settings" }`.

use nsh_core::{
    access::Capabilities,
    element::desktop::window,
    platform::Idiom,
    prelude::{
        Interactive, IntoElement, ParentElement, Styled, component, dynamic, idiom, on_host_event,
        os, signal, view,
    },
};
use serde_json::{Value as JsonValue, json};
use slacker_ui::{
    EditorView, FIX_PANEL_POST_APPLY, FIX_PANEL_POST_COPY, FIX_PANEL_POST_DISMISS,
    FIX_PANEL_POST_IGNORE, FixPanelView, SETTINGS_POST_ADD_EXCLUDED_HOST,
    SETTINGS_POST_CHECK_UPDATES, SETTINGS_POST_OPEN_ACCESSIBILITY_SETTINGS,
    SETTINGS_POST_OPEN_APPLE_INTELLIGENCE_SETTINGS, SETTINGS_POST_OPEN_LOGIN_ITEMS,
    SETTINGS_POST_RECHECK_CLAUDE, SETTINGS_POST_REMOVE_EXCLUDED_HOST,
    SETTINGS_POST_RESET_ACCESSIBILITY, SETTINGS_POST_SECTION_CHANGED, SETTINGS_POST_SET_AI_BACKEND,
    SETTINGS_POST_SET_APP_ENABLED, SETTINGS_POST_SET_AUTO_UPDATES,
    SETTINGS_POST_SET_LAUNCH_AT_LOGIN, SETTINGS_POST_SET_TRIGGER_MODE, SettingsView,
};

use crate::lint::viewport;
use crate::storybook::StorybookView;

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
/// Grants only clipboard access (for Storybook's Copy ID control) and the host
/// post names emitted by [`FixPanelView`] and [`SettingsView`].
///
/// # Panics
///
/// Panics if the static capability grant JSON is rejected by `nsh_core`.
pub fn harness_capabilities() -> Capabilities {
    let grants = json!({
        "windows": { "max": 1 },
        "clipboard": true,
        "host": [
            FIX_PANEL_POST_APPLY,
            FIX_PANEL_POST_COPY,
            FIX_PANEL_POST_DISMISS,
            FIX_PANEL_POST_IGNORE,
            SETTINGS_POST_SECTION_CHANGED,
            SETTINGS_POST_SET_LAUNCH_AT_LOGIN,
            SETTINGS_POST_OPEN_LOGIN_ITEMS,
            SETTINGS_POST_SET_TRIGGER_MODE,
            SETTINGS_POST_SET_AUTO_UPDATES,
            SETTINGS_POST_CHECK_UPDATES,
            SETTINGS_POST_SET_AI_BACKEND,
            SETTINGS_POST_OPEN_APPLE_INTELLIGENCE_SETTINGS,
            SETTINGS_POST_RECHECK_CLAUDE,
            SETTINGS_POST_SET_APP_ENABLED,
            SETTINGS_POST_ADD_EXCLUDED_HOST,
            SETTINGS_POST_REMOVE_EXCLUDED_HOST,
            SETTINGS_POST_OPEN_ACCESSIBILITY_SETTINGS,
            SETTINGS_POST_RESET_ACCESSIBILITY,
        ]
    });
    Capabilities::from_json(&grants)
        .expect("static visual-harness host capability grant JSON must be valid")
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

#[cfg(test)]
mod tests {
    use nsh_core::platform::ColorScheme;
    use nsh_engine::{HostChannel, Root};
    use serde_json::json;
    use slacker_ui::{
        FIX_PANEL_EVENT_SHOW, FallbackReason, FixPanelContent, SETTINGS_EVENT_SELECT_SECTION,
        SettingsSection,
    };

    use crate::lint::{start_core_text, viewport};

    use super::{HARNESS_EVENT_SHOW, HarnessView, VisualHarness, harness_capabilities};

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
    fn harness_capabilities_grants_clipboard_for_storybook_copy_id() {
        assert!(
            harness_capabilities().clipboard,
            "harness_capabilities must grant clipboard access for Storybook's Copy ID button"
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
            app.shows("Notes — Draft"),
            "expected Storybook initial fixture to preview Active Editor Overlay"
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
        app.wait_for("Large rewrite (42%)")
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
        app.wait_for("AI Provider")
            .expect("expected SettingsView Model / Backend pane after switching via harness.show");

        app.send_host_event(HARNESS_EVENT_SHOW, json!({ "view": "nonexistent" }))
            .expect("send ignored harness.show event");
        assert!(
            app.shows("AI Provider"),
            "expected unknown harness.show view to leave current view mounted"
        );

        app.send_host_event(HARNESS_EVENT_SHOW, json!({ "view": "editor" }))
            .expect("send harness.show back to editor");
        app.wait_for("Ready — press ⇧⌘; in an enabled app")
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
