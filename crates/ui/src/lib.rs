//! Pure Rust NSH UI components for Slacker.
//!
//! Kept free of `AppKit`, Accessibility, Tokio, model-backend, and test-harness
//! dependencies so views can be rendered headlessly and tested across targets.

mod editor;
mod fix_panel;
mod icon_button;
mod menu;
mod overlay;
mod settings;
mod typography;

pub use editor::{EDITOR_DEFAULT_HEIGHT, EDITOR_DEFAULT_WIDTH, EditorView, render_editor};
pub use fix_panel::{
    DictionaryChoicesContent, FIX_PANEL_EVENT_SHOW, FIX_PANEL_EVENT_STEP_CHOICE,
    FIX_PANEL_EVENT_STEP_VARIANT, FIX_PANEL_EVENT_TRIGGER_ACTION, FIX_PANEL_POST_APPLY,
    FIX_PANEL_POST_COPY, FIX_PANEL_POST_DISMISS, FIX_PANEL_POST_IGNORE, FallbackReason,
    FixPanelContent, FixPanelKeyAction, FixPanelPayload, FixPanelSelection, FixPanelView,
    LoadingContent, MAX_DICTIONARY_CHOICES, MAX_PANEL_HEIGHT, MAX_PREVIEW_LINES, MIN_PANEL_HEIGHT,
    MIN_PANEL_WIDTH, PANEL_WIDTH, PanelPlacement, SuggestionBadge, SuggestionContent,
    SuggestionVariantsContent, estimate_panel_height, estimate_payload_height,
    estimate_payload_size, estimate_payload_width, fix_panel_capabilities, render_fix_panel,
    render_fix_panel_with_font_size, render_fix_panel_with_placement,
    render_fix_panel_with_selection,
};
pub use icon_button::{IconButton, IconButtonState};
pub use menu::{
    ActiveBrowserPage, AppEnabled, AppInfo, AppState, BrowserHostRow, DEFAULT_ACCESSIBILITY_DESC,
    DEFAULT_FALLBACK_TITLE, DEFAULT_ICON, DEFAULT_SYMBOL_NAME, FlashStyle, FrontmostToggle,
    HIGHLIGHTS_UNAVAILABLE_ICON, HighlightsAvailability, IconAppearance, MenuSnapshot,
    NEEDS_ATTENTION_ICON, NO_ACTIVE_APP_LABEL, NON_HOST_PAGE_LABEL, STATUS_ITEM_RESTING_TOOLTIP,
    SnapshotInput, StateLineAction, StatusIconKind, TrustStatus, build_browser_host_row,
    build_frontmost_toggle, build_snapshot, classify_browser_url, effective_state,
    effective_state_with_highlights, format_last_failure, normalize_browser_host,
};
pub use overlay::{
    INSERTION_INDICATOR_WIDTH, OverlayRect, POPUP_ANCHOR_GAP, POPUP_SCREEN_MARGIN, PopupPlacement,
    UNDERLINE_CLARITY_RGBA, UNDERLINE_CLARITY_RGBA_HEX, UNDERLINE_CORNER_RADIUS,
    UNDERLINE_GRAMMAR_RGBA, UNDERLINE_GRAMMAR_RGBA_HEX, UNDERLINE_HEIGHT, UNDERLINE_RGBA,
    UNDERLINE_RGBA_HEX, UNDERLINE_SPELLING_RGBA, UNDERLINE_SPELLING_RGBA_HEX, UnderlineCategory,
    UnderlineSegment, UnderlineSpanKind, position_popup_top_down,
};
pub use settings::{
    AccessibilitySettingsState, AiBackendChoice, AppleIntelligenceStatusState, ClaudeStatusState,
    DEFAULT_HOTKEY_SHORTCUT, GeneralSettingsState, HotkeyStatusState, LaunchAtLoginState,
    ModelBackendSettingsState, OfflineAppEntry, RunningAppEntry, SETTINGS_DEFAULT_HEIGHT,
    SETTINGS_DEFAULT_WIDTH, SETTINGS_EVENT_SELECT_SECTION, SETTINGS_EVENT_SYNC_STATE,
    SETTINGS_MIN_HEIGHT, SETTINGS_MIN_WIDTH, SETTINGS_POST_ADD_EXCLUDED_HOST,
    SETTINGS_POST_CHECK_UPDATES, SETTINGS_POST_OPEN_ACCESSIBILITY_SETTINGS,
    SETTINGS_POST_OPEN_APPLE_INTELLIGENCE_SETTINGS, SETTINGS_POST_OPEN_LOGIN_ITEMS,
    SETTINGS_POST_RECHECK_CLAUDE, SETTINGS_POST_REMOVE_EXCLUDED_HOST,
    SETTINGS_POST_RESET_ACCESSIBILITY, SETTINGS_POST_SECTION_CHANGED, SETTINGS_POST_SET_AI_BACKEND,
    SETTINGS_POST_SET_APP_ENABLED, SETTINGS_POST_SET_AUTO_UPDATES,
    SETTINGS_POST_SET_LAUNCH_AT_LOGIN, SETTINGS_POST_SET_TRIGGER_MODE, SettingsSection,
    SettingsSyncState, SettingsView, TriggerModeChoice, UpdateCheckKind, UpdateStatusState,
    render_settings, render_settings_with_font_size, render_settings_with_state,
    settings_capabilities,
};
pub use typography::{
    DEFAULT_UI_FONT_SIZE, MAX_UI_FONT_SIZE, MIN_UI_FONT_SIZE, UI_FONT_SIZE_STEP, UiTypeScale,
};
