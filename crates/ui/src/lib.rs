//! Pure Rust NSH UI components for Slacker.
//!
//! Kept free of `AppKit`, Accessibility, Tokio, model-backend, and test-harness
//! dependencies so views can be rendered headlessly and tested across targets.

mod editor;
mod fix_panel;
mod menu;
mod overlay;
mod settings;

pub use editor::{EDITOR_DEFAULT_HEIGHT, EDITOR_DEFAULT_WIDTH, EditorView};
pub use fix_panel::{
    FIX_PANEL_EVENT_SHOW, FIX_PANEL_POST_APPLY, FIX_PANEL_POST_COPY, FIX_PANEL_POST_DISMISS,
    FallbackReason, FixPanelContent, FixPanelPayload, FixPanelView, MAX_PANEL_HEIGHT,
    MIN_PANEL_HEIGHT, PANEL_WIDTH, SuggestionContent, estimate_panel_height,
    estimate_payload_height, fix_panel_capabilities, render_fix_panel,
};
pub use menu::{
    AppEnabled, AppInfo, AppMenuEntry, AppRunning, AppState, DEFAULT_ACCESSIBILITY_DESC,
    DEFAULT_FALLBACK_TITLE, DEFAULT_ICON, DEFAULT_SYMBOL_NAME, FlashStyle, FrontmostToggle,
    IconAppearance, MenuSnapshot, SnapshotInput, TrustStatus, build_app_menu_entries,
    build_frontmost_toggle, build_snapshot, effective_state, format_last_failure,
};
pub use overlay::{
    INSERTION_INDICATOR_WIDTH, OverlayRect, POPUP_ANCHOR_GAP, POPUP_SCREEN_MARGIN, PopupPlacement,
    UNDERLINE_CORNER_RADIUS, UNDERLINE_HEIGHT, UNDERLINE_RGBA, UNDERLINE_RGBA_HEX,
    UnderlineSegment, UnderlineSpanKind, position_popup_top_down,
};
pub use settings::{
    SETTINGS_DEFAULT_HEIGHT, SETTINGS_DEFAULT_WIDTH, SETTINGS_EVENT_SELECT_SECTION,
    SETTINGS_MIN_HEIGHT, SETTINGS_MIN_WIDTH, SETTINGS_POST_SECTION_CHANGED, SettingsSection,
    SettingsView, render_settings, settings_capabilities,
};
