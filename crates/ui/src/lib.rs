//! Pure Rust NSH UI components for Slacker.
//!
//! Kept free of `AppKit`, Accessibility, Tokio, model-backend, and test-harness
//! dependencies so views can be rendered headlessly and tested across targets.

mod editor;
mod fix_panel;
mod settings;

pub use editor::{EDITOR_DEFAULT_HEIGHT, EDITOR_DEFAULT_WIDTH, EditorView};
pub use fix_panel::{
    FIX_PANEL_EVENT_SHOW, FIX_PANEL_POST_APPLY, FIX_PANEL_POST_COPY, FIX_PANEL_POST_DISMISS,
    FallbackReason, FixPanelContent, FixPanelPayload, FixPanelView, MAX_PANEL_HEIGHT,
    MIN_PANEL_HEIGHT, PANEL_WIDTH, SuggestionContent, estimate_panel_height,
    estimate_payload_height, fix_panel_capabilities, render_fix_panel,
};
pub use settings::{
    SETTINGS_DEFAULT_HEIGHT, SETTINGS_DEFAULT_WIDTH, SETTINGS_EVENT_SELECT_SECTION,
    SETTINGS_MIN_HEIGHT, SETTINGS_MIN_WIDTH, SETTINGS_POST_SECTION_CHANGED, SettingsSection,
    SettingsView, render_settings, settings_capabilities,
};
