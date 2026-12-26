//! Pure Rust NSH UI components for Slacker.
//!
//! Kept free of `AppKit`, Accessibility, Tokio, model-backend, and test-harness
//! dependencies so views can be rendered headlessly and tested across targets.

mod app;
mod fix_panel;
mod settings;

pub use app::App;
pub use fix_panel::{
    FIX_PANEL_EVENT_SHOW, FIX_PANEL_POST_COPY, FIX_PANEL_POST_DISMISS, FallbackReason,
    FixPanelContent, FixPanelView,
};
pub use settings::{
    SETTINGS_EVENT_SELECT_SECTION, SETTINGS_POST_SECTION_CHANGED, SettingsSection, SettingsView,
};
