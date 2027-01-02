//! Pure NSH view, state model, and host-channel protocol for the Settings window.

use nsh_base::{button, checkbox, input, radio, radio_group, switch, tab, tabs, theme};
use nsh_core::{
    LiveRegion,
    access::Capabilities,
    element::{AdaptiveColor, SharedString, Signal},
    geometry::Axis,
    prelude::{
        AccessibilityRole, Accessible, ComponentBuilder, FontWeight, Interactive, IntoElement,
        Length, ParentElement, Styled, component, computed, dynamic, host_post, on_host_event, px,
        scroll, signal, text, view, when,
    },
};
use serde_json::{Value as JsonValue, json};

use crate::typography::{DEFAULT_UI_FONT_SIZE, type_scale};

/// Default Settings window width in points.
pub const SETTINGS_DEFAULT_WIDTH: u16 = 680;
/// Default Settings window height in points.
pub const SETTINGS_DEFAULT_HEIGHT: u16 = 460;
/// Minimum Settings window content width in points.
pub const SETTINGS_MIN_WIDTH: u16 = 560;
/// Minimum Settings window content height in points.
pub const SETTINGS_MIN_HEIGHT: u16 = 380;

/// Fixed navigation sidebar width in points.
const SIDEBAR_WIDTH: f32 = 200.0;
/// Default read-only global hotkey label.
pub const DEFAULT_HOTKEY_SHORTCUT: &str = "⇧⌘;";

/// Accessible status colors matching `fix_panel.rs` contrast ratios (`>= 4.5:1` Light & Dark).
const STATUS_OK_FG: AdaptiveColor = AdaptiveColor::rgb(0x16_65_34, 0x86_EF_AC);
const STATUS_OK_BG: AdaptiveColor = AdaptiveColor::rgb(0xDC_FC_E7, 0x14_33_22);
const STATUS_WARN_FG: AdaptiveColor = AdaptiveColor::rgb(0x92_40_0E, 0xFC_D3_4D);
const STATUS_WARN_BG: AdaptiveColor = AdaptiveColor::rgb(0xFE_F3_C7, 0x3D_28_09);
const STATUS_ERROR_FG: AdaptiveColor = AdaptiveColor::rgb(0x99_1B_1B, 0xFC_A5_A5);
const STATUS_ERROR_BG: AdaptiveColor = AdaptiveColor::rgb(0xFE_E2_E2, 0x45_1A_1A);

/// Host-to-NSH event instructing the shell to switch the active section.
pub const SETTINGS_EVENT_SELECT_SECTION: &str = "settings.select_section";
/// Host-to-NSH event syncing live state across all Settings panes.
pub const SETTINGS_EVENT_SYNC_STATE: &str = "settings.sync_state";

/// NSH-to-host post emitted when the user selects a section in the sidebar.
pub const SETTINGS_POST_SECTION_CHANGED: &str = "settings.section_changed";
/// NSH-to-host post emitted when the user toggles Launch at Login.
pub const SETTINGS_POST_SET_LAUNCH_AT_LOGIN: &str = "settings.set_launch_at_login";
/// NSH-to-host post emitted when the user opens Login Items settings.
pub const SETTINGS_POST_OPEN_LOGIN_ITEMS: &str = "settings.open_login_items";
/// NSH-to-host post emitted when the user selects a suggestion popup trigger mode.
pub const SETTINGS_POST_SET_TRIGGER_MODE: &str = "settings.set_trigger_mode";
/// NSH-to-host post emitted when the user toggles automatic quiet update checks.
pub const SETTINGS_POST_SET_AUTO_UPDATES: &str = "settings.set_auto_updates";
/// NSH-to-host post emitted when the user clicks Check for Updates….
pub const SETTINGS_POST_CHECK_UPDATES: &str = "settings.check_updates";
/// NSH-to-host post emitted when the user selects an AI backend option.
pub const SETTINGS_POST_SET_AI_BACKEND: &str = "settings.set_ai_backend";
/// NSH-to-host post emitted when the user clicks the Apple Intelligence & Siri button.
pub const SETTINGS_POST_OPEN_APPLE_INTELLIGENCE_SETTINGS: &str =
    "settings.open_apple_intelligence_settings";
/// NSH-to-host post emitted when the user clicks Re-check in the Claude card.
pub const SETTINGS_POST_RECHECK_CLAUDE: &str = "settings.recheck_claude";
/// NSH-to-host post emitted when the user enables, disables, or removes an app opt-in.
pub const SETTINGS_POST_SET_APP_ENABLED: &str = "settings.set_app_enabled";
/// NSH-to-host post emitted when the user manually adds an excluded website hostname.
pub const SETTINGS_POST_ADD_EXCLUDED_HOST: &str = "settings.add_excluded_host";
/// NSH-to-host post emitted when the user removes an excluded website hostname.
pub const SETTINGS_POST_REMOVE_EXCLUDED_HOST: &str = "settings.remove_excluded_host";
/// NSH-to-host post emitted when the user opens macOS Accessibility settings.
pub const SETTINGS_POST_OPEN_ACCESSIBILITY_SETTINGS: &str = "settings.open_accessibility_settings";
/// NSH-to-host post emitted when the user confirms resetting Accessibility permission.
pub const SETTINGS_POST_RESET_ACCESSIBILITY: &str = "settings.reset_accessibility";

/// Builds least-privilege NSH host capabilities for [`SettingsView`].
///
/// # Panics
///
/// Panics if the static capability grant JSON is rejected by `nsh_core`.
pub fn settings_capabilities() -> Capabilities {
    let grants = json!({
        "host": [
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
        .expect("static settings host capability grant JSON must be valid")
}

/// Top-level navigation sections in the Settings window shell.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum SettingsSection {
    /// Shortcut, launch behavior, and general app preferences.
    #[default]
    General,
    /// Active LLM backend selection and provider configuration.
    ModelBackend,
    /// Per-app opt-in list and macOS Accessibility permission status.
    AppsAndPermissions,
}

impl SettingsSection {
    /// All Settings sections in sidebar display order.
    pub const ALL: [Self; 3] = [Self::General, Self::ModelBackend, Self::AppsAndPermissions];

    /// Stable identifier used in host-channel payloads and automation.
    pub const fn id(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::ModelBackend => "model-backend",
            Self::AppsAndPermissions => "apps-permissions",
        }
    }

    /// Stable `test_id` assigned to this section's sidebar tab.
    pub const fn tab_test_id(self) -> &'static str {
        match self {
            Self::General => "settings-tab-general",
            Self::ModelBackend => "settings-tab-model-backend",
            Self::AppsAndPermissions => "settings-tab-apps-permissions",
        }
    }

    /// Human-readable title displayed in the sidebar and section header.
    pub const fn title(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::ModelBackend => "Model / Backend",
            Self::AppsAndPermissions => "Apps & Permissions",
        }
    }

    /// Concise summary line shown beneath the section heading.
    pub const fn summary(self) -> &'static str {
        match self {
            Self::General => "Shortcuts, launch behavior, and check preferences.",
            Self::ModelBackend => "Choose the optional AI backend used for on-demand rewrites.",
            Self::AppsAndPermissions => {
                "Manage opted-in applications and macOS Accessibility access."
            }
        }
    }

    /// Placeholder card heading until this section's feature pane is plugged in.
    pub const fn placeholder_heading(self) -> &'static str {
        match self {
            Self::General => "General preferences plug in here",
            Self::ModelBackend => "Model backend settings plug in here",
            Self::AppsAndPermissions => "Apps and permissions controls plug in here",
        }
    }

    /// Parses a section from its stable [`Self::id`].
    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "general" => Some(Self::General),
            "model-backend" => Some(Self::ModelBackend),
            "apps-permissions" => Some(Self::AppsAndPermissions),
            _ => None,
        }
    }

    /// Encodes the section into a JSON payload for the NSH host channel.
    pub fn to_json(self) -> JsonValue {
        json!({ "section": self.id() })
    }

    /// Decodes a section from a JSON payload received over the NSH host channel.
    pub fn from_json(value: &JsonValue) -> Option<Self> {
        value
            .get("section")
            .and_then(JsonValue::as_str)
            .and_then(Self::from_id)
    }
}

/// 3-state AI backend choice matching ADR 0012 (`aiBackend` in `NSUserDefaults`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum AiBackendChoice {
    /// Local-only `harper-core` live underlines; no AI requests or prewarming (default).
    #[default]
    None,
    /// User-configured Claude Code gateway (`~/.claude/settings.json`).
    Claude,
    /// On-device Apple Intelligence (`FoundationModels`, macOS 26+).
    AppleIntelligence,
}

impl AiBackendChoice {
    /// All choices in radio-group display order.
    pub const ALL: [Self; 3] = [Self::None, Self::Claude, Self::AppleIntelligence];

    /// Stable wire/storage key.
    pub const fn id(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Claude => "claude",
            Self::AppleIntelligence => "apple_intelligence",
        }
    }

    /// Stable `test_id` for the radio control.
    pub const fn test_id(self) -> &'static str {
        match self {
            Self::None => "settings-backend-none",
            Self::Claude => "settings-backend-claude",
            Self::AppleIntelligence => "settings-backend-apple-intelligence",
        }
    }

    /// Human-readable radio label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Claude => "Claude",
            Self::AppleIntelligence => "Apple Intelligence (On-Device)",
        }
    }

    /// Short description shown inside each radio option.
    pub const fn description(self) -> &'static str {
        match self {
            Self::None => {
                "Local spell and grammar checking continues with harper-core. On-demand AI rewrites stay off."
            }
            Self::Claude => {
                "Uses your user-level ~/.claude/settings.json configuration for on-demand AI rewrites."
            }
            Self::AppleIntelligence => {
                "Runs on-demand AI rewrites on this Mac using Apple's Foundation Models."
            }
        }
    }

    /// Parses a choice from its stable wire/storage key.
    pub fn from_id(raw: &str) -> Option<Self> {
        match raw.trim() {
            "none" => Some(Self::None),
            "claude" => Some(Self::Claude),
            "apple_intelligence" => Some(Self::AppleIntelligence),
            _ => None,
        }
    }

    /// Encodes the choice into the `settings.set_ai_backend` payload.
    pub fn to_json(self) -> JsonValue {
        json!({ "backend": self.id() })
    }

    /// Decodes a choice from a `settings.set_ai_backend` payload.
    pub fn from_json(value: &JsonValue) -> Option<Self> {
        value
            .get("backend")
            .and_then(JsonValue::as_str)
            .and_then(Self::from_id)
    }
}

/// Live status of Apple Intelligence on-device availability.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppleIntelligenceStatusState {
    /// Whether the on-device model is currently available.
    pub available: bool,
    /// Short status label (`"Available"` or `"Unavailable"`).
    pub status: String,
    /// Optional explanation when unavailable.
    pub detail: Option<String>,
}

impl Default for AppleIntelligenceStatusState {
    fn default() -> Self {
        Self {
            available: false,
            status: String::from("Unavailable"),
            detail: None,
        }
    }
}

impl AppleIntelligenceStatusState {
    /// Encodes this status for `settings.sync_state`.
    pub fn to_json(&self) -> JsonValue {
        json!({
            "available": self.available,
            "status": self.status,
            "detail": self.detail,
        })
    }

    /// Leniently merges fields from a JSON object over `self`.
    pub fn merge_from_json(&mut self, value: &JsonValue) {
        if let Some(available) = value.get("available").and_then(JsonValue::as_bool) {
            self.available = available;
            self.status = if available {
                String::from("Available")
            } else {
                String::from("Unavailable")
            };
        }
        if let Some(status) = value.get("status").and_then(JsonValue::as_str) {
            status.clone_into(&mut self.status);
        }
        if let Some(detail) = value.get("detail") {
            self.detail = detail.as_str().map(str::to_owned);
        }
    }
}

/// Live status of user-level Claude configuration (`~/.claude/settings.json`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeStatusState {
    /// Whether `~/.claude/settings.json` parsed with valid endpoint and credentials.
    pub configured: bool,
    /// Short status label (`"Ready"` or `"Not configured"`).
    pub status: String,
    /// Non-secret model name or setup error detail.
    pub detail: Option<String>,
}

impl Default for ClaudeStatusState {
    fn default() -> Self {
        Self {
            configured: false,
            status: String::from("Not configured"),
            detail: None,
        }
    }
}

impl ClaudeStatusState {
    /// Encodes this status for `settings.sync_state`.
    pub fn to_json(&self) -> JsonValue {
        json!({
            "configured": self.configured,
            "status": self.status,
            "detail": self.detail,
        })
    }

    /// Leniently merges fields from a JSON object over `self`.
    pub fn merge_from_json(&mut self, value: &JsonValue) {
        if let Some(configured) = value.get("configured").and_then(JsonValue::as_bool) {
            self.configured = configured;
            self.status = if configured {
                String::from("Ready")
            } else {
                String::from("Not configured")
            };
        }
        if let Some(status) = value.get("status").and_then(JsonValue::as_str) {
            status.clone_into(&mut self.status);
        }
        if let Some(detail) = value.get("detail") {
            self.detail = detail.as_str().map(str::to_owned);
        }
    }
}

/// State model for the `Model / Backend` pane.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelBackendSettingsState {
    /// Currently selected 3-state AI backend choice.
    pub selected: AiBackendChoice,
    /// Live on-device Apple Intelligence availability.
    pub apple_intelligence: AppleIntelligenceStatusState,
    /// Live user-level `~/.claude/settings.json` configuration status.
    pub claude: ClaudeStatusState,
}

impl ModelBackendSettingsState {
    /// Encodes this pane state for `settings.sync_state`.
    pub fn to_json(&self) -> JsonValue {
        json!({
            "selected": self.selected.id(),
            "appleIntelligence": self.apple_intelligence.to_json(),
            "claude": self.claude.to_json(),
        })
    }

    /// Leniently merges fields from a JSON object over `self`.
    pub fn merge_from_json(&mut self, value: &JsonValue) {
        if let Some(selected) = value
            .get("selected")
            .and_then(JsonValue::as_str)
            .and_then(AiBackendChoice::from_id)
        {
            self.selected = selected;
        }
        if let Some(ai) = value.get("appleIntelligence") {
            self.apple_intelligence.merge_from_json(ai);
        }
        if let Some(claude) = value.get("claude") {
            self.claude.merge_from_json(claude);
        }
    }
}

/// Live Launch at Login registration state for the `General` pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchAtLoginState {
    /// Whether the toggle is enabled (`status == "enabled"`).
    pub enabled: bool,
    /// Whether macOS requires approval in System Settings → Login Items.
    pub requires_approval: bool,
    /// Human-readable status (`"Off"`, `"Enabled"`, `"Requires approval in System Settings"`, etc.).
    pub status: String,
    /// Optional error message from the last register/unregister attempt.
    pub error: Option<String>,
}

impl Default for LaunchAtLoginState {
    fn default() -> Self {
        Self {
            enabled: false,
            requires_approval: false,
            status: String::from("Off"),
            error: None,
        }
    }
}

impl LaunchAtLoginState {
    /// Encodes this state for `settings.sync_state`.
    pub fn to_json(&self) -> JsonValue {
        json!({
            "enabled": self.enabled,
            "requiresApproval": self.requires_approval,
            "status": self.status,
            "error": self.error,
        })
    }

    /// Leniently merges fields from a JSON object over `self`.
    pub fn merge_from_json(&mut self, value: &JsonValue) {
        if let Some(enabled) = value.get("enabled").and_then(JsonValue::as_bool) {
            self.enabled = enabled;
        }
        if let Some(req) = value.get("requiresApproval").and_then(JsonValue::as_bool) {
            self.requires_approval = req;
        }
        if let Some(status) = value.get("status").and_then(JsonValue::as_str) {
            status.clone_into(&mut self.status);
        }
        if let Some(error) = value.get("error") {
            self.error = error.as_str().map(str::to_owned);
        }
    }
}

/// Live global hotkey status for the `General` pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotkeyStatusState {
    /// Read-only shortcut glyph string (e.g. `"⇧⌘;"`).
    pub shortcut: String,
    /// Whether the global hotkey registered cleanly.
    pub ok: bool,
    /// Status text (`"OK"` or error such as `"Hotkey unavailable"`).
    pub status: String,
}

impl Default for HotkeyStatusState {
    fn default() -> Self {
        Self {
            shortcut: String::from(DEFAULT_HOTKEY_SHORTCUT),
            ok: true,
            status: String::from("OK"),
        }
    }
}

impl HotkeyStatusState {
    /// Encodes this state for `settings.sync_state`.
    pub fn to_json(&self) -> JsonValue {
        json!({
            "shortcut": self.shortcut,
            "ok": self.ok,
            "status": self.status,
        })
    }

    /// Leniently merges fields from a JSON object over `self`.
    pub fn merge_from_json(&mut self, value: &JsonValue) {
        if let Some(shortcut) = value.get("shortcut").and_then(JsonValue::as_str) {
            shortcut.clone_into(&mut self.shortcut);
        }
        if let Some(ok) = value.get("ok").and_then(JsonValue::as_bool) {
            self.ok = ok;
        }
        if let Some(status) = value.get("status").and_then(JsonValue::as_str) {
            status.clone_into(&mut self.status);
        }
    }
}

/// Suggestion popup trigger mode choice (`fixPanelTriggerMode`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum TriggerModeChoice {
    /// Open on mouse over; dismiss on exit.
    #[default]
    Hover,
    /// Open on right click without moving the editor caret.
    RightClick,
}

impl TriggerModeChoice {
    /// Stable storage key.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Hover => "hover",
            Self::RightClick => "right_click",
        }
    }

    /// Parses a trigger mode from its storage key.
    pub fn from_id(raw: &str) -> Option<Self> {
        match raw.trim() {
            "hover" => Some(Self::Hover),
            "right_click" => Some(Self::RightClick),
            _ => None,
        }
    }
}

/// Inline update check status for the `General` pane.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum UpdateCheckKind {
    /// No check has run in this session.
    #[default]
    Idle,
    /// Check is currently running.
    Checking,
    /// Installed version matches the latest release.
    UpToDate,
    /// A newer version is available.
    UpdateAvailable,
    /// Update check failed.
    Error,
}

impl UpdateCheckKind {
    /// Stable wire identifier.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Checking => "checking",
            Self::UpToDate => "up_to_date",
            Self::UpdateAvailable => "update_available",
            Self::Error => "error",
        }
    }

    /// Parses a kind from its wire identifier.
    pub fn from_id(raw: &str) -> Option<Self> {
        match raw.trim() {
            "idle" => Some(Self::Idle),
            "checking" => Some(Self::Checking),
            "up_to_date" => Some(Self::UpToDate),
            "update_available" => Some(Self::UpdateAvailable),
            "error" => Some(Self::Error),
            _ => None,
        }
    }
}

/// Inline update check state displayed inside the `Updates` card.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpdateStatusState {
    /// Semantic state of the update check.
    pub state: UpdateCheckKind,
    /// Human-readable status message (`"Up to date"`, `"Update available"`, error, etc.).
    pub message: String,
}

impl UpdateStatusState {
    /// Encodes this state for `settings.sync_state`.
    pub fn to_json(&self) -> JsonValue {
        json!({
            "state": self.state.id(),
            "message": self.message,
        })
    }

    /// Leniently merges fields from a JSON object over `self`.
    pub fn merge_from_json(&mut self, value: &JsonValue) {
        if let Some(kind) = value
            .get("state")
            .and_then(JsonValue::as_str)
            .and_then(UpdateCheckKind::from_id)
        {
            self.state = kind;
        }
        if let Some(message) = value.get("message").and_then(JsonValue::as_str) {
            message.clone_into(&mut self.message);
        }
    }
}

/// State model for the `General` pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneralSettingsState {
    /// Launch at Login status and error message.
    pub launch_at_login: LaunchAtLoginState,
    /// Global hotkey registration state.
    pub hotkey: HotkeyStatusState,
    /// Suggestion popup trigger mode.
    pub trigger_mode: TriggerModeChoice,
    /// Installed app version string.
    pub app_version: String,
    /// Whether quiet automatic update checks are enabled (default `true`).
    pub auto_updates: bool,
    /// Inline update check status.
    pub update_status: UpdateStatusState,
}

impl Default for GeneralSettingsState {
    fn default() -> Self {
        Self {
            launch_at_login: LaunchAtLoginState::default(),
            hotkey: HotkeyStatusState::default(),
            trigger_mode: TriggerModeChoice::default(),
            app_version: String::from("0.1.0"),
            auto_updates: true,
            update_status: UpdateStatusState::default(),
        }
    }
}

impl GeneralSettingsState {
    /// Encodes this pane state for `settings.sync_state`.
    pub fn to_json(&self) -> JsonValue {
        json!({
            "launchAtLogin": self.launch_at_login.to_json(),
            "hotkey": self.hotkey.to_json(),
            "triggerMode": self.trigger_mode.id(),
            "appVersion": self.app_version,
            "autoUpdates": self.auto_updates,
            "updateStatus": self.update_status.to_json(),
        })
    }

    /// Leniently merges fields from a JSON object over `self`.
    pub fn merge_from_json(&mut self, value: &JsonValue) {
        if let Some(launch) = value.get("launchAtLogin") {
            self.launch_at_login.merge_from_json(launch);
        }
        if let Some(hotkey) = value.get("hotkey") {
            self.hotkey.merge_from_json(hotkey);
        }
        if let Some(mode) = value
            .get("triggerMode")
            .and_then(JsonValue::as_str)
            .and_then(TriggerModeChoice::from_id)
        {
            self.trigger_mode = mode;
        }
        if let Some(version) = value.get("appVersion").and_then(JsonValue::as_str) {
            version.clone_into(&mut self.app_version);
        }
        if let Some(auto) = value.get("autoUpdates").and_then(JsonValue::as_bool) {
            self.auto_updates = auto;
        }
        if let Some(update) = value.get("updateStatus") {
            self.update_status.merge_from_json(update);
        }
    }
}

/// Live Accessibility permission state for the `Apps & Permissions` pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessibilitySettingsState {
    /// Whether macOS Accessibility permission is currently trusted.
    pub trusted: bool,
    /// Human-readable status text.
    pub status: String,
    /// Optional error message from the last permission reset attempt.
    pub reset_error: Option<String>,
    /// Whether the inline reset confirmation prompt is currently expanded.
    pub reset_confirm_open: bool,
}

impl Default for AccessibilitySettingsState {
    fn default() -> Self {
        Self {
            trusted: false,
            status: String::from("Permission needed"),
            reset_error: None,
            reset_confirm_open: false,
        }
    }
}

impl AccessibilitySettingsState {
    /// Encodes this state for `settings.sync_state`.
    pub fn to_json(&self) -> JsonValue {
        json!({
            "trusted": self.trusted,
            "status": self.status,
            "resetError": self.reset_error,
            "resetConfirmOpen": self.reset_confirm_open,
        })
    }

    /// Leniently merges fields from a JSON object over `self`.
    pub fn merge_from_json(&mut self, value: &JsonValue) {
        if let Some(trusted) = value.get("trusted").and_then(JsonValue::as_bool) {
            self.trusted = trusted;
            self.status = if trusted {
                String::from("Trusted")
            } else {
                String::from("Permission needed")
            };
        }
        if let Some(status) = value.get("status").and_then(JsonValue::as_str) {
            status.clone_into(&mut self.status);
        }
        if let Some(err) = value.get("resetError") {
            self.reset_error = err.as_str().map(str::to_owned);
        }
        if let Some(open) = value.get("resetConfirmOpen").and_then(JsonValue::as_bool) {
            self.reset_confirm_open = open;
        }
    }
}

/// Row representing a running regular macOS application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningAppEntry {
    /// Application bundle identifier.
    pub bundle_id: String,
    /// Localized display name.
    pub name: String,
    /// Whether active checking is opted in for this app.
    pub enabled: bool,
}

impl RunningAppEntry {
    /// Encodes this entry for `settings.sync_state`.
    pub fn to_json(&self) -> JsonValue {
        json!({
            "bundleId": self.bundle_id,
            "name": self.name,
            "enabled": self.enabled,
        })
    }

    /// Decodes an entry from JSON.
    pub fn from_json(value: &JsonValue) -> Option<Self> {
        let bundle_id = value.get("bundleId")?.as_str()?.to_owned();
        let name = value
            .get("name")
            .and_then(JsonValue::as_str)
            .unwrap_or(&bundle_id)
            .to_owned();
        let enabled = value
            .get("enabled")
            .and_then(JsonValue::as_bool)
            .unwrap_or(false);
        Some(Self {
            bundle_id,
            name,
            enabled,
        })
    }
}

/// Row representing a previously opted-in application that is not currently running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfflineAppEntry {
    /// Application bundle identifier.
    pub bundle_id: String,
    /// Display name (typically bundle ID when offline).
    pub name: String,
}

impl OfflineAppEntry {
    /// Encodes this entry for `settings.sync_state`.
    pub fn to_json(&self) -> JsonValue {
        json!({
            "bundleId": self.bundle_id,
            "name": self.name,
        })
    }

    /// Decodes an entry from JSON.
    pub fn from_json(value: &JsonValue) -> Option<Self> {
        let bundle_id = value.get("bundleId")?.as_str()?.to_owned();
        let name = value
            .get("name")
            .and_then(JsonValue::as_str)
            .unwrap_or(&bundle_id)
            .to_owned();
        Some(Self { bundle_id, name })
    }
}

/// State model for the `Apps & Permissions` pane.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppsPermissionsSettingsState {
    /// Live Accessibility trust status and reset error.
    pub accessibility: AccessibilitySettingsState,
    /// Alphabetically sorted running regular macOS applications (excluding Slacker).
    pub running_apps: Vec<RunningAppEntry>,
    /// Previously opted-in apps not currently running.
    pub offline_apps: Vec<OfflineAppEntry>,
    /// Globally excluded normalized exact website hostnames.
    pub excluded_hosts: Vec<String>,
}

impl AppsPermissionsSettingsState {
    /// Encodes this pane state for `settings.sync_state`.
    pub fn to_json(&self) -> JsonValue {
        let running: Vec<JsonValue> = self
            .running_apps
            .iter()
            .map(RunningAppEntry::to_json)
            .collect();
        let offline: Vec<JsonValue> = self
            .offline_apps
            .iter()
            .map(OfflineAppEntry::to_json)
            .collect();
        json!({
            "accessibility": self.accessibility.to_json(),
            "runningApps": running,
            "offlineApps": offline,
            "excludedHosts": self.excluded_hosts,
        })
    }

    /// Leniently merges fields from a JSON object over `self`.
    pub fn merge_from_json(&mut self, value: &JsonValue) {
        if let Some(ax) = value.get("accessibility") {
            self.accessibility.merge_from_json(ax);
        }
        if let Some(running) = value.get("runningApps").and_then(JsonValue::as_array) {
            self.running_apps = running
                .iter()
                .filter_map(RunningAppEntry::from_json)
                .collect();
        }
        if let Some(offline) = value.get("offlineApps").and_then(JsonValue::as_array) {
            self.offline_apps = offline
                .iter()
                .filter_map(OfflineAppEntry::from_json)
                .collect();
        }
        if let Some(hosts) = value.get("excludedHosts").and_then(JsonValue::as_array) {
            self.excluded_hosts = hosts
                .iter()
                .filter_map(JsonValue::as_str)
                .map(str::to_owned)
                .collect();
        }
    }
}

/// Complete state payload synced via `settings.sync_state`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SettingsSyncState {
    /// `General` pane state.
    pub general: GeneralSettingsState,
    /// `Model / Backend` pane state.
    pub model_backend: ModelBackendSettingsState,
    /// `Apps & Permissions` pane state.
    pub apps_permissions: AppsPermissionsSettingsState,
}

impl SettingsSyncState {
    /// Encodes the full state into the `settings.sync_state` JSON payload.
    pub fn to_json(&self) -> JsonValue {
        json!({
            "general": self.general.to_json(),
            "modelBackend": self.model_backend.to_json(),
            "appsPermissions": self.apps_permissions.to_json(),
        })
    }

    /// Leniently decodes a `settings.sync_state` JSON payload, preserving defaults for omitted fields.
    pub fn from_json(value: &JsonValue) -> Self {
        let mut state = Self::default();
        state.merge_from_json(value);
        state
    }

    /// Leniently merges fields from a partial or full `settings.sync_state` payload over `self`.
    pub fn merge_from_json(&mut self, value: &JsonValue) {
        if let Some(general) = value.get("general") {
            self.general.merge_from_json(general);
        }
        if let Some(model_backend) = value.get("modelBackend") {
            self.model_backend.merge_from_json(model_backend);
        }
        if let Some(apps_permissions) = value.get("appsPermissions") {
            self.apps_permissions.merge_from_json(apps_permissions);
        }
    }
}

/// Rust-only NSH root component for the Settings window.
///
/// Renders a vertical sidebar navigation (`Tablist` / `Tab`) paired with a
/// scrollable content pane (`TabPanel`) synced with the host via
/// [`SETTINGS_EVENT_SELECT_SECTION`] and [`SETTINGS_EVENT_SYNC_STATE`].
#[component]
pub fn SettingsView() -> impl IntoElement {
    let selected = signal(SettingsSection::default());
    let state = signal(SettingsSyncState::default());

    on_host_event(SETTINGS_EVENT_SELECT_SECTION, move |payload| {
        if let Some(section) = SettingsSection::from_json(payload) {
            selected.set(section);
        }
    });
    on_host_event(SETTINGS_EVENT_SYNC_STATE, move |payload| {
        state.update(|current| current.merge_from_json(payload));
    });

    let font_size = signal(DEFAULT_UI_FONT_SIZE);
    render_settings_with_state(selected, state, font_size, |name, payload| {
        host_post(name, payload);
    })
}

/// Renders the controlled [`SettingsView`] shell backed by `selected` and `on_section_changed`
/// using [`DEFAULT_UI_FONT_SIZE`] and default [`SettingsSyncState`].
pub fn render_settings(
    selected: Signal<SettingsSection>,
    on_section_changed: impl Fn(SettingsSection) + Copy + 'static,
) -> impl IntoElement {
    let font_size = signal(DEFAULT_UI_FONT_SIZE);
    render_settings_with_font_size(selected, font_size, on_section_changed)
}

/// Renders the controlled [`SettingsView`] shell backed by `selected`, `font_size`, and
/// `on_section_changed` using default [`SettingsSyncState`].
pub fn render_settings_with_font_size(
    selected: Signal<SettingsSection>,
    font_size: Signal<f32>,
    on_section_changed: impl Fn(SettingsSection) + Copy + 'static,
) -> impl IntoElement {
    let state = signal(SettingsSyncState::default());
    render_settings_with_state(selected, state, font_size, move |name, payload| {
        if name == SETTINGS_POST_SECTION_CHANGED
            && let Some(section) = SettingsSection::from_json(&payload)
        {
            on_section_changed(section);
        }
    })
}

/// Renders the controlled [`SettingsView`] backed by `selected`, `state`, `font_size`, and
/// a unified host-post callback `on_action(event_name, payload)`.
pub fn render_settings_with_state(
    selected: Signal<SettingsSection>,
    state: Signal<SettingsSyncState>,
    font_size: Signal<f32>,
    on_action: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    let on_select = move |section: SettingsSection| {
        if selected.get_untracked() != section {
            selected.set(section);
            on_action(SETTINGS_POST_SECTION_CHANGED, section.to_json());
        }
    };

    view()
        .test_id("settings-root")
        .flex_1()
        .w_full()
        .h_full()
        .flex_row()
        .bg(move || theme().background)
        .overflow_hidden()
        .child(sidebar(selected, font_size, on_select))
        .child(content_pane(selected, state, font_size, on_action))
}

fn sidebar(
    selected: Signal<SettingsSection>,
    font_size: Signal<f32>,
    on_select: impl Fn(SettingsSection) + Copy + 'static,
) -> impl IntoElement {
    let mut tab_list = tabs()
        .orientation(Axis::Vertical)
        .accessibility_label("Settings sections")
        .flex_col()
        .gap(px(4.0));
    for section in SettingsSection::ALL {
        tab_list = tab_list.child(sidebar_tab(section, selected, font_size, on_select));
    }

    view()
        .test_id("settings-sidebar")
        .w(px(SIDEBAR_WIDTH))
        .flex_shrink_0()
        .h_full()
        .bg(move || theme().sidebar)
        .border_r_1()
        .border_r_color(move || theme().sidebar_border)
        .p(px(12.0))
        .gap(px(16.0))
        .child(
            view()
                .px(px(10.0))
                .pt(px(6.0))
                .gap(px(2.0))
                .child(
                    text("Slacker")
                        .text_size(move || px(type_scale(font_size).heading()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().sidebar_foreground),
                )
                .child(
                    text("Settings")
                        .text_size(move || px(type_scale(font_size).secondary()))
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(tab_list)
}

fn sidebar_tab(
    section: SettingsSection,
    selected: Signal<SettingsSection>,
    font_size: Signal<f32>,
    on_select: impl Fn(SettingsSection) + 'static,
) -> impl IntoElement {
    tab()
        .test_id(section.tab_test_id())
        .selected(move || selected.get() == section)
        .accessibility_label(section.title())
        .accessibility_description(section.summary())
        .on_press(move || on_select(section))
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .px(px(10.0))
        .py(px(8.0))
        .rounded(move || Length::from(theme().radius))
        .bg(move || {
            if selected.get() == section {
                theme().sidebar_accent
            } else {
                theme().sidebar
            }
        })
        .hover(|s| s.opacity(0.9))
        .active(|s| s.opacity(0.8))
        .child(
            view()
                .w(px(3.0))
                .h(move || px((type_scale(font_size).body() * 1.1).max(14.0)))
                .rounded(px(2.0))
                .bg(move || theme().sidebar_primary)
                .opacity(move || {
                    if selected.get() == section {
                        1.0_f32
                    } else {
                        0.0_f32
                    }
                }),
        )
        .child(
            text(section.title())
                .flex_1()
                .text_size(move || px(type_scale(font_size).body()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    if selected.get() == section {
                        theme().sidebar_accent_foreground
                    } else {
                        theme().sidebar_foreground
                    }
                }),
        )
}

fn content_pane(
    selected: Signal<SettingsSection>,
    state: Signal<SettingsSyncState>,
    font_size: Signal<f32>,
    on_action: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    view()
        .test_id("settings-content")
        .role(AccessibilityRole::TabPanel)
        .label(move || selected.get().title())
        .flex_1()
        .h_full()
        .bg(move || theme().background)
        .overflow_hidden()
        .child(
            scroll()
                .flex_1()
                .p(px(24.0))
                .child(when(
                    move || selected.get() == SettingsSection::General,
                    move || general_pane(state, font_size, on_action),
                ))
                .child(when(
                    move || selected.get() == SettingsSection::ModelBackend,
                    move || model_backend_pane(state, font_size, on_action),
                ))
                .child(when(
                    move || selected.get() == SettingsSection::AppsAndPermissions,
                    move || apps_permissions_pane(state, font_size, on_action),
                )),
        )
}

fn section_header(section: SettingsSection, font_size: Signal<f32>) -> impl IntoElement {
    view()
        .gap(px(4.0))
        .pb(px(12.0))
        .border_b_1()
        .border_b_color(move || theme().border)
        .child(
            text(section.title())
                .text_size(move || px(type_scale(font_size).title()))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().foreground),
        )
        .child(
            text(section.summary())
                .text_size(move || px(type_scale(font_size).body()))
                .text_color(move || theme().muted_foreground),
        )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowEdge {
    First,
    Separated,
}

fn settings_section(
    title: &'static str,
    subtitle: Option<&'static str>,
    font_size: Signal<f32>,
    group: impl IntoElement,
) -> impl IntoElement {
    let mut header = view().flex_col().gap(px(2.0)).px(px(4.0)).child(
        text(title)
            .text_size(move || px(type_scale(font_size).body()))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(move || theme().foreground),
    );
    if let Some(sub) = subtitle {
        header = header.child(
            text(sub)
                .text_size(move || px(type_scale(font_size).secondary()))
                .text_color(move || theme().muted_foreground),
        );
    }
    view().flex_col().gap(px(8.0)).child(header).child(group)
}

fn settings_group(test_id: &'static str) -> impl ParentElement + Styled {
    view()
        .test_id(test_id)
        .flex_col()
        .rounded(px(10.0))
        .border(px(1.0))
        .border_color(move || theme().border)
        .bg(move || theme().card)
        .overflow_hidden()
}

fn grouped_row(edge: RowEdge) -> impl ParentElement + Styled + Interactive {
    let base = view().flex_col().px(px(14.0)).py(px(11.0));
    match edge {
        RowEdge::First => base,
        RowEdge::Separated => base.border_t_1().border_t_color(move || theme().border),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StatusTone {
    Ok,
    Warn,
    Error,
}

fn status_badge(
    test_id: &'static str,
    label: impl Fn() -> String + Copy + 'static,
    tone: impl Fn() -> StatusTone + Copy + 'static,
    font_size: Signal<f32>,
) -> impl IntoElement {
    view()
        .test_id(test_id)
        .px(px(8.0))
        .py(px(3.0))
        .rounded(px(999.0))
        .flex_shrink_0()
        .bg(move || match tone() {
            StatusTone::Ok => STATUS_OK_BG,
            StatusTone::Warn => STATUS_WARN_BG,
            StatusTone::Error => STATUS_ERROR_BG,
        })
        .child(
            text(label)
                .text_size(move || px(type_scale(font_size).meta()))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || match tone() {
                    StatusTone::Ok => STATUS_OK_FG,
                    StatusTone::Warn => STATUS_WARN_FG,
                    StatusTone::Error => STATUS_ERROR_FG,
                }),
        )
}

fn secondary_action_button(
    test_id: &'static str,
    label: &'static str,
    font_size: Signal<f32>,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .test_id(test_id)
        .accessibility_label(label)
        .on_press(on_press)
        .max_w_full()
        .flex_shrink_1()
        .min_h(move || px(type_scale(font_size).control_height()))
        .px(px(12.0))
        .py(px(5.0))
        .flex_row()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .rounded(move || Length::from(theme().radius))
        .border(px(1.0))
        .border_color(move || theme().border)
        .bg(move || theme().secondary)
        .hover(|s| s.opacity(0.9))
        .active(|s| s.opacity(0.8))
        .child(
            text(label)
                .max_w_full()
                .flex_shrink_1()
                .truncate()
                .text_size(move || px(type_scale(font_size).secondary()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().secondary_foreground),
        )
}

fn dynamic_action_button(
    test_id: &str,
    accessibility_label: &str,
    label: &'static str,
    font_size: Signal<f32>,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .test_id(test_id)
        .accessibility_label(accessibility_label.to_owned())
        .on_press(on_press)
        .flex_shrink_0()
        .min_h(move || px(type_scale(font_size).control_height()))
        .px(px(10.0))
        .py(px(4.0))
        .flex_row()
        .items_center()
        .justify_center()
        .rounded(move || Length::from(theme().radius))
        .border(px(1.0))
        .border_color(move || theme().border)
        .bg(move || theme().secondary)
        .hover(|s| s.opacity(0.9))
        .active(|s| s.opacity(0.8))
        .child(
            text(label)
                .text_size(move || px(type_scale(font_size).secondary()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().secondary_foreground),
        )
}

fn toggle_switch(
    test_id: impl Into<String>,
    accessibility_label: impl Into<SharedString>,
    checked: impl Fn() -> bool + Copy + 'static,
    on_change: impl Fn(bool) + 'static,
) -> impl IntoElement {
    let label: SharedString = accessibility_label.into();
    let id = test_id.into();
    switch()
        .test_id(&id)
        .accessibility_label(label)
        .checked(checked)
        .on_change(move |&next: &bool| on_change(next))
        .min_w(px(40.0))
        .min_h(px(28.0))
        .flex_row()
        .items_center()
        .justify_center()
        .track_style(move |s| {
            let bg = if checked() {
                theme().primary
            } else {
                theme().input
            };
            s.w(px(36.0))
                .h(px(20.0))
                .p(px(2.0))
                .rounded(px(999.0))
                .flex_row()
                .items_center()
                .justify_start()
                .bg(bg)
        })
        .thumb_style(move |s| {
            let (bg, offset) = if checked() {
                (theme().primary_foreground, px(16.0))
            } else {
                (theme().background, px(0.0))
            };
            s.w(px(16.0))
                .h(px(16.0))
                .rounded(px(999.0))
                .bg(bg)
                .translate_x(offset)
        })
}

fn radio_indicator(is_selected: impl Fn() -> bool + Copy + 'static) -> impl IntoElement {
    view()
        .w(px(16.0))
        .h(px(16.0))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded(px(999.0))
        .border(px(1.5))
        .border_color(move || {
            if is_selected() {
                theme().primary
            } else {
                theme().muted_foreground
            }
        })
        .child(
            view()
                .w(px(8.0))
                .h(px(8.0))
                .rounded(px(999.0))
                .bg(move || theme().primary)
                .opacity(move || if is_selected() { 1.0_f32 } else { 0.0_f32 }),
        )
}

fn general_pane(
    state: Signal<SettingsSyncState>,
    font_size: Signal<f32>,
    on_action: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    let startup_group = settings_group("settings-group-startup")
        .child(launch_at_login_row(state, font_size, on_action))
        .child(hotkey_row(state, font_size));

    view()
        .test_id("settings-pane-general")
        .flex_col()
        .gap(px(20.0))
        .child(section_header(SettingsSection::General, font_size))
        .child(settings_section(
            "Startup & Shortcut",
            None,
            font_size,
            startup_group,
        ))
        .child(settings_section(
            "Suggestion Popup",
            None,
            font_size,
            trigger_mode_group(state, font_size, on_action),
        ))
        .child(settings_section(
            "Updates",
            None,
            font_size,
            updates_group(state, font_size, on_action),
        ))
}

fn launch_at_login_row(
    state: Signal<SettingsSyncState>,
    font_size: Signal<f32>,
    on_action: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    let enabled = move || state.with(|s| s.general.launch_at_login.enabled);
    let requires_approval = move || state.with(|s| s.general.launch_at_login.requires_approval);
    let status_label = move || state.with(|s| s.general.launch_at_login.status.clone());
    let error_text = move || state.with(|s| s.general.launch_at_login.error.clone());

    grouped_row(RowEdge::First)
        .test_id("settings-card-launch-at-login")
        .gap(px(8.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    view()
                        .flex_1()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            text("Launch at Login")
                                .text_size(move || px(type_scale(font_size).body()))
                                .text_color(move || theme().card_foreground),
                        )
                        .child(
                            text(status_label)
                                .text_size(move || px(type_scale(font_size).secondary()))
                                .text_color(move || {
                                    if requires_approval() {
                                        STATUS_WARN_FG
                                    } else if enabled() {
                                        STATUS_OK_FG
                                    } else {
                                        theme().muted_foreground
                                    }
                                }),
                        ),
                )
                .child(toggle_switch(
                    "settings-launch-at-login-toggle",
                    "Launch at Login",
                    enabled,
                    move |next| {
                        state.update(|s| s.general.launch_at_login.enabled = next);
                        on_action(
                            SETTINGS_POST_SET_LAUNCH_AT_LOGIN,
                            json!({ "enabled": next }),
                        );
                    },
                )),
        )
        .child(when(
            move || error_text().is_some(),
            move || {
                text(move || error_text().unwrap_or_default())
                    .text_size(move || px(type_scale(font_size).secondary()))
                    .text_color(move || STATUS_ERROR_FG)
            },
        ))
        .child(when(requires_approval, move || {
            view()
                .flex_row()
                .items_center()
                .child(secondary_action_button(
                    "settings-open-login-items",
                    "Open Login Items Settings",
                    font_size,
                    move || on_action(SETTINGS_POST_OPEN_LOGIN_ITEMS, json!({})),
                ))
        }))
}

fn hotkey_row(state: Signal<SettingsSyncState>, font_size: Signal<f32>) -> impl IntoElement {
    let shortcut = move || state.with(|s| s.general.hotkey.shortcut.clone());
    let ok = move || state.with(|s| s.general.hotkey.ok);
    let status_label = move || {
        state.with(|s| {
            if s.general.hotkey.ok {
                format!("✓ {}", s.general.hotkey.status)
            } else {
                s.general.hotkey.status.clone()
            }
        })
    };

    grouped_row(RowEdge::Separated)
        .test_id("settings-card-hotkey")
        .gap(px(4.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    text("Global Hotkey")
                        .flex_1()
                        .text_size(move || px(type_scale(font_size).body()))
                        .text_color(move || theme().card_foreground),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .flex_shrink_0()
                        .child(
                            view()
                                .test_id("settings-hotkey-shortcut")
                                .px(px(8.0))
                                .py(px(2.0))
                                .rounded(px(6.0))
                                .border(px(1.0))
                                .border_color(move || theme().border)
                                .bg(move || theme().muted)
                                .child(
                                    text(shortcut)
                                        .text_size(move || px(type_scale(font_size).secondary()))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(move || theme().foreground),
                                ),
                        )
                        .child(status_badge(
                            "settings-hotkey-status",
                            status_label,
                            move || if ok() { StatusTone::Ok } else { StatusTone::Error },
                            font_size,
                        )),
                ),
        )
        .child(
            text("Activates keyboard-driven corrections and inline AI rewrites inside opted-in active text fields.")
                .text_size(move || px(type_scale(font_size).secondary()))
                .text_color(move || theme().muted_foreground),
        )
}

fn trigger_mode_group(
    state: Signal<SettingsSyncState>,
    font_size: Signal<f32>,
    on_action: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    let options = [
        (
            TriggerModeChoice::Hover,
            "settings-trigger-hover",
            "Show on mouse over",
            RowEdge::First,
        ),
        (
            TriggerModeChoice::RightClick,
            "settings-trigger-right-click",
            "Show on right click (does not move editor cursor)",
            RowEdge::Separated,
        ),
    ];

    let mut group = radio_group()
        .axis(Axis::Vertical)
        .accessibility_label("Suggestion popup")
        .flex_col();
    for (mode, test_id, label, edge) in options {
        let is_selected = move || state.with(|s| s.general.trigger_mode == mode);
        let row = radio()
            .test_id(test_id)
            .accessibility_label(label)
            .checked(is_selected)
            .on_change(move |&checked: &bool| {
                if checked && state.with_untracked(|s| s.general.trigger_mode != mode) {
                    state.update(|s| s.general.trigger_mode = mode);
                    on_action(SETTINGS_POST_SET_TRIGGER_MODE, json!({ "mode": mode.id() }));
                }
            })
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .min_h(move || px(type_scale(font_size).control_height()))
            .px(px(14.0))
            .py(px(10.0))
            .hover(|s| s.opacity(0.85))
            .active(|s| s.opacity(0.75))
            .child(radio_indicator(is_selected))
            .child(
                text(label)
                    .flex_1()
                    .text_size(move || px(type_scale(font_size).body()))
                    .text_color(move || theme().card_foreground),
            );
        let row = match edge {
            RowEdge::First => row,
            RowEdge::Separated => row.border_t_1().border_t_color(move || theme().border),
        };
        group = group.child(row);
    }

    settings_group("settings-card-trigger-mode").child(group)
}

fn auto_updates_checkbox(
    state: Signal<SettingsSyncState>,
    font_size: Signal<f32>,
    on_action: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    let auto_updates = move || state.with(|s| s.general.auto_updates);
    checkbox()
        .test_id("settings-auto-updates-checkbox")
        .accessibility_label("Automatically check for updates")
        .checked(auto_updates)
        .on_change(move |&next: &bool| {
            state.update(|s| s.general.auto_updates = next);
            on_action(SETTINGS_POST_SET_AUTO_UPDATES, json!({ "enabled": next }));
        })
        .min_h(move || px(type_scale(font_size).control_height()))
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .indicator_style(move |s| {
            let (border_col, bg) = if auto_updates() {
                (theme().primary, theme().primary)
            } else {
                (theme().muted_foreground, theme().card)
            };
            s.w(px(16.0))
                .h(px(16.0))
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .rounded(px(4.0))
                .border(px(1.5))
                .border_color(border_col)
                .bg(bg)
        })
        .indicator(
            text("✓")
                .text_size(px(11.0))
                .font_weight(FontWeight::BOLD)
                .text_color(move || theme().primary_foreground)
                .opacity(move || if auto_updates() { 1.0_f32 } else { 0.0_f32 }),
        )
        .child(
            text("Check automatically")
                .text_size(move || px(type_scale(font_size).secondary()))
                .text_color(move || theme().card_foreground),
        )
}

fn updates_group(
    state: Signal<SettingsSyncState>,
    font_size: Signal<f32>,
    on_action: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    let version = move || state.with(|s| format!("Version {}", s.general.app_version));
    let status_kind = move || state.with(|s| s.general.update_status.state);
    let status_message = move || {
        state.with(|s| {
            if s.general.update_status.message.is_empty() {
                String::from("Not checked yet")
            } else {
                s.general.update_status.message.clone()
            }
        })
    };

    settings_group("settings-card-updates")
        .child(
            grouped_row(RowEdge::First)
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    view()
                        .flex_1()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            text(version)
                                .test_id("settings-app-version")
                                .text_size(move || px(type_scale(font_size).body()))
                                .text_color(move || theme().card_foreground),
                        )
                        .child(
                            view()
                                .test_id("settings-update-status")
                                .accessibility_live_region(|| LiveRegion::Polite)
                                .child(
                                    text(status_message)
                                        .text_size(move || px(type_scale(font_size).secondary()))
                                        .text_color(move || match status_kind() {
                                            UpdateCheckKind::UpToDate => STATUS_OK_FG,
                                            UpdateCheckKind::UpdateAvailable => STATUS_WARN_FG,
                                            UpdateCheckKind::Error => STATUS_ERROR_FG,
                                            UpdateCheckKind::Idle | UpdateCheckKind::Checking => {
                                                theme().muted_foreground
                                            }
                                        }),
                                ),
                        ),
                )
                .child(secondary_action_button(
                    "settings-check-updates",
                    "Check for Updates…",
                    font_size,
                    move || on_action(SETTINGS_POST_CHECK_UPDATES, json!({})),
                )),
        )
        .child(
            grouped_row(RowEdge::Separated)
                .flex_row()
                .items_center()
                .justify_between()
                .child(auto_updates_checkbox(state, font_size, on_action)),
        )
}

fn model_backend_pane(
    state: Signal<SettingsSyncState>,
    font_size: Signal<f32>,
    on_action: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    let group = radio_group()
        .axis(Axis::Vertical)
        .accessibility_label("AI backend")
        .flex_col()
        .child(provider_none_section(state, font_size, on_action))
        .child(provider_claude_section(state, font_size, on_action))
        .child(provider_apple_intelligence_section(
            state, font_size, on_action,
        ));

    view()
        .test_id("settings-pane-model-backend")
        .flex_col()
        .gap(px(20.0))
        .child(section_header(SettingsSection::ModelBackend, font_size))
        .child(settings_section(
            "AI Provider",
            Some("Local harper-core underlines remain active in all modes."),
            font_size,
            settings_group("settings-card-backend-selector").child(group),
        ))
}

fn provider_radio_header(
    choice: AiBackendChoice,
    state: Signal<SettingsSyncState>,
    font_size: Signal<f32>,
    on_action: impl Fn(&'static str, JsonValue) + Copy + 'static,
    trailing: Option<impl IntoElement + 'static>,
) -> impl IntoElement {
    let is_selected = move || state.with(|s| s.model_backend.selected == choice);
    let mut row = radio()
        .test_id(choice.test_id())
        .accessibility_label(choice.label())
        .checked(is_selected)
        .on_change(move |&checked: &bool| {
            if checked && state.with_untracked(|s| s.model_backend.selected != choice) {
                state.update(|s| s.model_backend.selected = choice);
                on_action(SETTINGS_POST_SET_AI_BACKEND, choice.to_json());
            }
        })
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .min_h(move || px(type_scale(font_size).control_height()))
        .px(px(14.0))
        .py(px(11.0))
        .hover(|s| s.opacity(0.85))
        .active(|s| s.opacity(0.75))
        .child(radio_indicator(is_selected))
        .child(
            text(choice.label())
                .flex_1()
                .min_w(px(0.0))
                .truncate()
                .text_size(move || px(type_scale(font_size).body()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().card_foreground),
        );
    if let Some(badge) = trailing {
        row = row.child(badge);
    }
    row
}

fn provider_none_section(
    state: Signal<SettingsSyncState>,
    font_size: Signal<f32>,
    on_action: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    view()
        .flex_col()
        .child(provider_radio_header(
            AiBackendChoice::None,
            state,
            font_size,
            on_action,
            Option::<nsh_core::prelude::AnyElement>::None,
        ))
        .child(when(
            move || state.with(|s| s.model_backend.selected == AiBackendChoice::None),
            move || {
                view().pl(px(40.0)).pr(px(14.0)).pb(px(12.0)).child(
                    text("Local spell and grammar checking continues with harper-core. On-demand AI rewrites stay off.")
                        .text_size(move || px(type_scale(font_size).secondary()))
                        .text_color(move || theme().muted_foreground),
                )
            },
        ))
}

fn provider_claude_section(
    state: Signal<SettingsSyncState>,
    font_size: Signal<f32>,
    on_action: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    let is_selected = move || state.with(|s| s.model_backend.selected == AiBackendChoice::Claude);
    let configured = move || state.with(|s| s.model_backend.claude.configured);
    let status_label = move || state.with(|s| s.model_backend.claude.status.clone());
    let detail_text = move || {
        state.with(|s| {
            if s.model_backend.claude.configured {
                match s.model_backend.claude.detail.as_deref() {
                    Some(model) if !model.is_empty() => {
                        format!("Configured via ~/.claude/settings.json ({model}).")
                    }
                    _ => String::from("Configured via ~/.claude/settings.json."),
                }
            } else {
                s.model_backend.claude.detail.clone().unwrap_or_else(|| {
                    String::from(
                        "Configure env.ANTHROPIC_BASE_URL and apiKeyHelper (or ANTHROPIC_AUTH_TOKEN / ANTHROPIC_API_KEY) in ~/.claude/settings.json.",
                    )
                })
            }
        })
    };

    view()
        .test_id("settings-card-claude")
        .flex_col()
        .border_t_1()
        .border_t_color(move || theme().border)
        .child(provider_radio_header(
            AiBackendChoice::Claude,
            state,
            font_size,
            on_action,
            Some(status_badge(
                "settings-claude-status",
                status_label,
                move || {
                    if configured() {
                        StatusTone::Ok
                    } else {
                        StatusTone::Warn
                    }
                },
                font_size,
            )),
        ))
        .child(when(is_selected, move || {
            view()
                .flex_col()
                .gap(px(8.0))
                .pl(px(40.0))
                .pr(px(14.0))
                .pb(px(12.0))
                .child(
                    text(detail_text)
                        .text_size(move || px(type_scale(font_size).secondary()))
                        .text_color(move || {
                            if configured() {
                                theme().muted_foreground
                            } else {
                                STATUS_WARN_FG
                            }
                        }),
                )
                .child(
                    text("Slacker reads user-level ~/.claude/settings.json only and never stores credentials.")
                        .text_size(move || px(type_scale(font_size).meta()))
                        .text_color(move || theme().muted_foreground),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .child(secondary_action_button(
                            "settings-claude-recheck",
                            "Re-check",
                            font_size,
                            move || on_action(SETTINGS_POST_RECHECK_CLAUDE, json!({})),
                        )),
                )
        }))
}

fn provider_apple_intelligence_section(
    state: Signal<SettingsSyncState>,
    font_size: Signal<f32>,
    on_action: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    let is_selected =
        move || state.with(|s| s.model_backend.selected == AiBackendChoice::AppleIntelligence);
    let available = move || state.with(|s| s.model_backend.apple_intelligence.available);
    let status_label = move || state.with(|s| s.model_backend.apple_intelligence.status.clone());
    let detail_text = move || {
        state.with(|s| {
            if s.model_backend.apple_intelligence.available {
                String::from("On-device Foundation Models are ready for inline AI rewrites.")
            } else {
                s.model_backend
                    .apple_intelligence
                    .detail
                    .clone()
                    .unwrap_or_else(|| {
                        String::from(
                            "Enable Apple Intelligence in System Settings to use on-device rewrites.",
                        )
                    })
            }
        })
    };

    view()
        .test_id("settings-card-apple-intelligence")
        .flex_col()
        .border_t_1()
        .border_t_color(move || theme().border)
        .child(provider_radio_header(
            AiBackendChoice::AppleIntelligence,
            state,
            font_size,
            on_action,
            Some(status_badge(
                "settings-apple-intelligence-status",
                status_label,
                move || {
                    if available() {
                        StatusTone::Ok
                    } else {
                        StatusTone::Error
                    }
                },
                font_size,
            )),
        ))
        .child(when(is_selected, move || {
            view()
                .flex_col()
                .gap(px(8.0))
                .pl(px(40.0))
                .pr(px(14.0))
                .pb(px(12.0))
                .child(
                    text(detail_text)
                        .text_size(move || px(type_scale(font_size).secondary()))
                        .text_color(move || {
                            if available() {
                                theme().muted_foreground
                            } else {
                                STATUS_ERROR_FG
                            }
                        }),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .child(secondary_action_button(
                            "settings-open-apple-intelligence-settings",
                            "Apple Intelligence & Siri Settings",
                            font_size,
                            move || {
                                on_action(
                                    SETTINGS_POST_OPEN_APPLE_INTELLIGENCE_SETTINGS,
                                    json!({}),
                                );
                            },
                        )),
                )
        }))
}

fn apps_permissions_pane(
    state: Signal<SettingsSyncState>,
    font_size: Signal<f32>,
    on_action: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    view()
        .test_id("settings-pane-apps-permissions")
        .flex_col()
        .gap(px(20.0))
        .child(section_header(
            SettingsSection::AppsAndPermissions,
            font_size,
        ))
        .child(settings_section(
            "Accessibility",
            None,
            font_size,
            accessibility_group(state, font_size, on_action),
        ))
        .child(settings_section(
            "Applications",
            Some("Choose which running apps Slacker checks automatically."),
            font_size,
            apps_group(state, font_size, on_action),
        ))
        .child(settings_section(
            "Excluded Websites",
            Some("Exact hostnames excluded across all opted-in browsers (optional leading www. is stripped)."),
            font_size,
            excluded_hosts_group(state, font_size, on_action),
        ))
}

fn accessibility_group(
    state: Signal<SettingsSyncState>,
    font_size: Signal<f32>,
    on_action: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    let trusted = move || state.with(|s| s.apps_permissions.accessibility.trusted);
    let status_label = move || state.with(|s| s.apps_permissions.accessibility.status.clone());
    let reset_error = move || state.with(|s| s.apps_permissions.accessibility.reset_error.clone());
    let confirm_open = move || state.with(|s| s.apps_permissions.accessibility.reset_confirm_open);

    settings_group("settings-card-accessibility")
        .child(
            grouped_row(RowEdge::First)
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    view()
                        .flex_1()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            text("Accessibility Permission")
                                .text_size(move || px(type_scale(font_size).body()))
                                .text_color(move || theme().card_foreground),
                        )
                        .child(
                            text("Needed to read active text fields and place inline underlines.")
                                .text_size(move || px(type_scale(font_size).secondary()))
                                .text_color(move || theme().muted_foreground),
                        ),
                )
                .child(status_badge(
                    "settings-accessibility-status",
                    status_label,
                    move || {
                        if trusted() {
                            StatusTone::Ok
                        } else {
                            StatusTone::Warn
                        }
                    },
                    font_size,
                )),
        )
        .child(
            grouped_row(RowEdge::Separated)
                .gap(px(8.0))
                .child(when(
                    move || reset_error().is_some(),
                    move || {
                        text(move || reset_error().unwrap_or_default())
                            .text_size(move || px(type_scale(font_size).secondary()))
                            .text_color(move || STATUS_ERROR_FG)
                    },
                ))
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.0))
                        .child(secondary_action_button(
                            "settings-open-accessibility-settings",
                            "Open Accessibility Settings",
                            font_size,
                            move || on_action(SETTINGS_POST_OPEN_ACCESSIBILITY_SETTINGS, json!({})),
                        ))
                        .child(secondary_action_button(
                            "settings-reset-accessibility",
                            "Reset Accessibility Permission",
                            font_size,
                            move || {
                                state.update(|s| {
                                    s.apps_permissions.accessibility.reset_confirm_open = true;
                                });
                            },
                        )),
                ),
        )
        .child(when(confirm_open, move || {
            accessibility_reset_confirm(state, font_size, on_action)
        }))
}

fn accessibility_reset_confirm(
    state: Signal<SettingsSyncState>,
    font_size: Signal<f32>,
    on_action: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    grouped_row(RowEdge::Separated)
        .gap(px(8.0))
        .bg(move || STATUS_WARN_BG)
        .child(
            text("This revokes Slacker's Accessibility trust, opens System Settings → Accessibility, and you will need to re-enable and relaunch Slacker.")
                .text_size(move || px(type_scale(font_size).secondary()))
                .text_color(move || STATUS_WARN_FG),
        )
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child(secondary_action_button(
                    "settings-reset-accessibility-confirm",
                    "Confirm Reset",
                    font_size,
                    move || {
                        state.update(|s| {
                            s.apps_permissions.accessibility.reset_confirm_open = false;
                        });
                        on_action(SETTINGS_POST_RESET_ACCESSIBILITY, json!({}));
                    },
                ))
                .child(secondary_action_button(
                    "settings-reset-accessibility-cancel",
                    "Cancel",
                    font_size,
                    move || {
                        state.update(|s| {
                            s.apps_permissions.accessibility.reset_confirm_open = false;
                        });
                    },
                )),
        )
}

fn apps_group(
    state: Signal<SettingsSyncState>,
    font_size: Signal<f32>,
    on_action: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    settings_group("settings-card-apps")
        .child(dynamic(move || {
            let apps = state.with(|s| s.apps_permissions.running_apps.clone());
            if apps.is_empty() {
                return grouped_row(RowEdge::First)
                    .test_id("settings-running-apps-empty")
                    .child(
                        text("No other regular apps are currently running.")
                            .text_size(move || px(type_scale(font_size).secondary()))
                            .text_color(move || theme().muted_foreground),
                    )
                    .into_element();
            }
            let mut list = view().test_id("settings-running-apps").flex_col();
            for (idx, entry) in apps.into_iter().enumerate() {
                let edge = if idx == 0 {
                    RowEdge::First
                } else {
                    RowEdge::Separated
                };
                list = list.child(running_app_row(entry, edge, state, font_size, on_action));
            }
            list.into_element()
        }))
        .child(when(
            move || state.with(|s| !s.apps_permissions.offline_apps.is_empty()),
            move || {
                dynamic(move || {
                    let offline = state.with(|s| s.apps_permissions.offline_apps.clone());
                    let mut list = view()
                        .test_id("settings-offline-apps")
                        .flex_col()
                        .border_t_1()
                        .border_t_color(move || theme().border)
                        .child(
                            view().px(px(14.0)).pt(px(10.0)).pb(px(4.0)).child(
                                text("Not running")
                                    .text_size(move || px(type_scale(font_size).meta()))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(move || theme().muted_foreground),
                            ),
                        );
                    for (idx, entry) in offline.into_iter().enumerate() {
                        let edge = if idx == 0 {
                            RowEdge::First
                        } else {
                            RowEdge::Separated
                        };
                        list = list.child(offline_app_row(entry, edge, font_size, on_action));
                    }
                    list.into_element()
                })
            },
        ))
}

fn running_app_row(
    entry: RunningAppEntry,
    edge: RowEdge,
    state: Signal<SettingsSyncState>,
    font_size: Signal<f32>,
    on_action: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    let bundle_id_for_checked = entry.bundle_id.clone();
    let bundle_id_for_change = entry.bundle_id.clone();
    let toggle_id = format!("settings-app-toggle-{}", entry.bundle_id);
    let label = format!("Enable checking in {}", entry.name);
    let checked = computed(move || {
        state.with(|s| {
            s.apps_permissions
                .running_apps
                .iter()
                .find(|item| item.bundle_id == bundle_id_for_checked)
                .is_some_and(|item| item.enabled)
        })
    });

    grouped_row(edge)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .overflow_hidden()
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(1.0))
                .overflow_hidden()
                .child(
                    text(entry.name)
                        .truncate()
                        .text_size(move || px(type_scale(font_size).body()))
                        .text_color(move || theme().card_foreground),
                )
                .child(
                    text(entry.bundle_id)
                        .truncate()
                        .text_size(move || px(type_scale(font_size).meta()))
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(toggle_switch(
            toggle_id,
            label,
            move || checked.get(),
            move |next| {
                let bundle_id = bundle_id_for_change.clone();
                state.update(|s| {
                    if let Some(item) = s
                        .apps_permissions
                        .running_apps
                        .iter_mut()
                        .find(|item| item.bundle_id == bundle_id)
                    {
                        item.enabled = next;
                    }
                });
                on_action(
                    SETTINGS_POST_SET_APP_ENABLED,
                    json!({ "bundleId": bundle_id, "enabled": next }),
                );
            },
        ))
}

fn offline_app_row(
    entry: OfflineAppEntry,
    edge: RowEdge,
    font_size: Signal<f32>,
    on_action: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    let remove_id = format!("settings-offline-app-remove-{}", entry.bundle_id);
    let remove_label = format!("Remove {}", entry.name);
    let bundle_id = entry.bundle_id.clone();

    grouped_row(edge)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .overflow_hidden()
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(1.0))
                .overflow_hidden()
                .child(
                    text(entry.name)
                        .truncate()
                        .text_size(move || px(type_scale(font_size).secondary()))
                        .text_color(move || theme().card_foreground),
                )
                .child(
                    text(entry.bundle_id)
                        .truncate()
                        .text_size(move || px(type_scale(font_size).meta()))
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(dynamic_action_button(
            &remove_id,
            &remove_label,
            "Remove",
            font_size,
            move || {
                on_action(
                    SETTINGS_POST_SET_APP_ENABLED,
                    json!({ "bundleId": bundle_id, "enabled": false }),
                );
            },
        ))
}

fn excluded_host_row(
    host: String,
    edge: RowEdge,
    font_size: Signal<f32>,
    on_action: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    let remove_id = format!("settings-excluded-host-remove-{host}");
    let remove_label = format!("Remove {host}");
    let host_for_action = host.clone();
    grouped_row(edge)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .overflow_hidden()
        .child(
            text(host)
                .flex_1()
                .min_w(px(0.0))
                .truncate()
                .text_size(move || px(type_scale(font_size).secondary()))
                .text_color(move || theme().card_foreground),
        )
        .child(dynamic_action_button(
            &remove_id,
            &remove_label,
            "Remove",
            font_size,
            move || {
                on_action(
                    SETTINGS_POST_REMOVE_EXCLUDED_HOST,
                    json!({ "host": host_for_action }),
                );
            },
        ))
}

fn excluded_hosts_group(
    state: Signal<SettingsSyncState>,
    font_size: Signal<f32>,
    on_action: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    let host_draft = signal(String::new());
    let submit_host = move || {
        let trimmed = host_draft.with_untracked(|raw| raw.trim().to_owned());
        if trimmed.is_empty() {
            return;
        }
        host_draft.set(String::new());
        on_action(SETTINGS_POST_ADD_EXCLUDED_HOST, json!({ "host": trimmed }));
    };

    settings_group("settings-card-excluded-hosts")
        .child(dynamic(move || {
            let hosts = state.with(|s| s.apps_permissions.excluded_hosts.clone());
            let mut list = view().test_id("settings-excluded-hosts-list").flex_col();
            if hosts.is_empty() {
                list = list.child(
                    grouped_row(RowEdge::First).child(
                        text("No excluded websites.")
                            .text_size(move || px(type_scale(font_size).secondary()))
                            .text_color(move || theme().muted_foreground),
                    ),
                );
            } else {
                for (idx, host) in hosts.into_iter().enumerate() {
                    let edge = if idx == 0 {
                        RowEdge::First
                    } else {
                        RowEdge::Separated
                    };
                    list = list.child(excluded_host_row(host, edge, font_size, on_action));
                }
            }
            list.into_element()
        }))
        .child(
            grouped_row(RowEdge::Separated)
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    input()
                        .test_id("settings-excluded-host-input")
                        .label("Excluded website hostname")
                        .placeholder("example.com")
                        .value(move || host_draft.get())
                        .on_change(move |value: &str| host_draft.set(value.to_owned()))
                        .on_submit(move |value: &str| {
                            let trimmed = value.trim().to_owned();
                            if !trimmed.is_empty() {
                                host_draft.set(String::new());
                                on_action(
                                    SETTINGS_POST_ADD_EXCLUDED_HOST,
                                    json!({ "host": trimmed }),
                                );
                            }
                        })
                        .flex_1()
                        .min_w(px(0.0))
                        .min_h(move || px(type_scale(font_size).control_height()))
                        .px(px(10.0))
                        .py(px(5.0))
                        .rounded(move || Length::from(theme().radius))
                        .border(px(1.0))
                        .border_color(move || theme().input)
                        .bg(move || theme().background)
                        .text_size(move || px(type_scale(font_size).secondary()))
                        .text_color(move || theme().foreground),
                )
                .child(secondary_action_button(
                    "settings-excluded-host-add",
                    "Add",
                    font_size,
                    submit_host,
                )),
        )
}

#[cfg(test)]
mod tests {
    use super::{
        AiBackendChoice, AppleIntelligenceStatusState, ClaudeStatusState, OfflineAppEntry,
        RunningAppEntry, SettingsSection, SettingsSyncState, TriggerModeChoice, UpdateCheckKind,
    };

    #[test]
    fn section_ids_and_json_round_trip() {
        for section in SettingsSection::ALL {
            let id = section.id();
            assert_eq!(
                SettingsSection::from_id(id),
                Some(section),
                "expected id {id:?} to round-trip to {section:?}"
            );
            let encoded = section.to_json();
            assert_eq!(
                SettingsSection::from_json(&encoded),
                Some(section),
                "expected JSON payload {encoded:?} to round-trip to {section:?}"
            );
        }
        assert_eq!(
            SettingsSection::from_id("unknown"),
            None,
            "expected unknown section id to be rejected"
        );
        assert_eq!(
            SettingsSection::from_json(&serde_json::json!({ "section": "missing" })),
            None,
            "expected unknown JSON section payload to be rejected"
        );
    }

    #[test]
    fn ai_backend_choice_and_sync_state_round_trip() {
        for choice in AiBackendChoice::ALL {
            assert_eq!(AiBackendChoice::from_id(choice.id()), Some(choice));
            assert_eq!(AiBackendChoice::from_json(&choice.to_json()), Some(choice));
        }
        assert_eq!(AiBackendChoice::from_id("bogus"), None);

        let mut state = SettingsSyncState::default();
        state.general.launch_at_login.enabled = true;
        state.general.launch_at_login.status = String::from("Enabled");
        state.general.hotkey.ok = false;
        state.general.hotkey.status = String::from("Hotkey unavailable");
        state.general.trigger_mode = TriggerModeChoice::RightClick;
        state.general.app_version = String::from("1.2.3");
        state.general.auto_updates = false;
        state.general.update_status.state = UpdateCheckKind::UpToDate;
        state.general.update_status.message = String::from("Up to date");
        state.model_backend.selected = AiBackendChoice::AppleIntelligence;
        state.model_backend.apple_intelligence = AppleIntelligenceStatusState {
            available: true,
            status: String::from("Available"),
            detail: None,
        };
        state.model_backend.claude = ClaudeStatusState {
            configured: true,
            status: String::from("Ready"),
            detail: Some(String::from("claude-haiku-5-5")),
        };
        state.apps_permissions.accessibility.trusted = true;
        state.apps_permissions.accessibility.status = String::from("Trusted");
        state.apps_permissions.running_apps = vec![RunningAppEntry {
            bundle_id: String::from("com.apple.Notes"),
            name: String::from("Notes"),
            enabled: true,
        }];
        state.apps_permissions.offline_apps = vec![OfflineAppEntry {
            bundle_id: String::from("com.example.Old"),
            name: String::from("com.example.Old"),
        }];
        state.apps_permissions.excluded_hosts = vec![String::from("github.com")];

        let encoded = state.to_json();
        let decoded = SettingsSyncState::from_json(&encoded);
        assert_eq!(decoded, state, "full SettingsSyncState should round-trip");

        let partial = serde_json::json!({
            "modelBackend": { "selected": "claude" }
        });
        let mut merged = state;
        merged.merge_from_json(&partial);
        assert_eq!(merged.model_backend.selected, AiBackendChoice::Claude);
        assert!(merged.model_backend.claude.configured);
        assert_eq!(merged.general.app_version, "1.2.3");
    }
}
