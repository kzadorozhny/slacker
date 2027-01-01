//! Pure view-model types and snapshot builders for Slacker's menu bar status item
//! and flat dropdown menu.
//!
//! Kept free of `AppKit` and Accessibility dependencies so both the macOS
//! `NSStatusItem` host (`crates/app`) and Storybook visual previews (`crates/test`)
//! render from a single source of truth.

use std::collections::BTreeSet;

/// Default custom template icon identifier shown in Slacker's menu bar status item.
pub const DEFAULT_SYMBOL_NAME: &str = "slacker.caret.badge.checkmark";

/// Default fallback button title when the status-bar icon cannot be rendered.
pub const DEFAULT_FALLBACK_TITLE: &str = "S";

/// Default accessibility description for Slacker's status-bar icon.
pub const DEFAULT_ACCESSIBILITY_DESC: &str = "Slacker";

/// Resting tooltip shown on Slacker's status-bar button across all persistent states.
pub const STATUS_ITEM_RESTING_TOOLTIP: &str = "Slacker";

/// Non-clickable placeholder shown in the `Checking` section when no external app is frontmost.
pub const NO_ACTIVE_APP_LABEL: &str = "No active app";

/// Disabled browser-host row label shown on known non-host pages (`about:`, `chrome://`, `file://`).
pub const NON_HOST_PAGE_LABEL: &str = "No website on this page";

/// Default template appearance of Slacker's status-bar button.
pub const DEFAULT_ICON: IconAppearance = IconAppearance {
    symbol_name: DEFAULT_SYMBOL_NAME,
    fallback_title: DEFAULT_FALLBACK_TITLE,
    accessibility_description: DEFAULT_ACCESSIBILITY_DESC,
    is_template: true,
};

/// Template appearance shown when the focused opted-in field exposes no character bounds.
pub const HIGHLIGHTS_UNAVAILABLE_ICON: IconAppearance = IconAppearance {
    symbol_name: "slacker.caret.badge.xmark",
    fallback_title: "!",
    accessibility_description: "Slacker — highlights unavailable",
    is_template: true,
};

/// Template appearance shown when user action is required (missing trust or active backend notice).
pub const NEEDS_ATTENTION_ICON: IconAppearance = IconAppearance {
    symbol_name: "slacker.caret.badge.warning",
    fallback_title: "!",
    accessibility_description: "Slacker — attention needed",
    is_template: true,
};

/// Known non-host URL schemes for which browser host exclusion does not apply.
const NON_HOST_SCHEMES: &[&str] = &[
    "about:",
    "chrome:",
    "chrome-extension:",
    "edge:",
    "brave:",
    "arc:",
    "vivaldi:",
    "opera:",
    "helium:",
    "file:",
    "data:",
    "blob:",
    "javascript:",
    "view-source:",
    "safari-resource:",
    "safari-extension:",
    "favorites:",
    "bookmarks:",
    "history:",
    "downloads:",
];

/// Whether the focused opted-in prose field currently exposes usable character screen bounds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum HighlightsAvailability {
    /// Character bounds resolved (or no field with suggestions is focused).
    #[default]
    Available,
    /// Opted-in prose field has suggestions whose character screen bounds are unavailable.
    Unavailable,
}

/// Identifies Slacker's custom proofreader-caret+badge monochrome template icons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StatusIconKind {
    /// Caret + round checkmark badge (`slacker.caret.badge.checkmark`).
    Checkmark,
    /// Caret + round xmark badge (`slacker.caret.badge.xmark`).
    Xmark,
    /// Caret + round exclamation badge (`slacker.caret.badge.warning`).
    Warning,
    /// Caret + round clipboard badge with confirmation flash rays (`slacker.caret.badge.clipboard`).
    Clipboard,
}

/// Visual representation applied to the menu bar status item button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IconAppearance {
    /// Custom template icon identifier (or SF Symbol fallback name).
    pub symbol_name: &'static str,
    /// Short fallback title rendered when the icon cannot be loaded.
    pub fallback_title: &'static str,
    /// Accessibility label/description attached to the status button.
    pub accessibility_description: &'static str,
    /// Whether `AppKit` renders the icon as a monochrome template image.
    pub is_template: bool,
}

impl IconAppearance {
    /// Resolves this appearance's custom proofreader-caret icon variant, if recognized.
    pub fn kind(self) -> Option<StatusIconKind> {
        match self.symbol_name {
            "slacker.caret.badge.checkmark" => Some(StatusIconKind::Checkmark),
            "slacker.caret.badge.xmark" => Some(StatusIconKind::Xmark),
            "slacker.caret.badge.warning" => Some(StatusIconKind::Warning),
            "slacker.caret.badge.clipboard" => Some(StatusIconKind::Clipboard),
            _ => None,
        }
    }
}

/// Visual style for a temporary status-bar icon flash.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FlashStyle {
    /// Confirms text was copied to the pasteboard.
    Copied,
}

impl FlashStyle {
    /// All flash styles in display order.
    pub const ALL: [Self; 1] = [Self::Copied];

    /// Short human-readable label for preview badges.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Copied => "Copied",
        }
    }

    /// Returns the template icon appearance used while this flash is active.
    pub const fn appearance(self) -> IconAppearance {
        match self {
            Self::Copied => IconAppearance {
                symbol_name: "slacker.caret.badge.clipboard",
                fallback_title: "C",
                accessibility_description: "Slacker — copied to clipboard",
                is_template: true,
            },
        }
    }
}

/// Whether an application or browser host is opted in for Slacker checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AppEnabled {
    /// Target is opted in.
    Enabled,
    /// Target is opted out / excluded.
    Disabled,
}

impl AppEnabled {
    /// Returns the opposite opt-in state.
    #[must_use]
    pub const fn toggled(self) -> Self {
        match self {
            Self::Enabled => Self::Disabled,
            Self::Disabled => Self::Enabled,
        }
    }

    /// Returns `true` when the target is opted in.
    pub const fn is_enabled(self) -> bool {
        matches!(self, Self::Enabled)
    }
}

/// Navigation action performed when the user clicks an actionable status line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StateLineAction {
    /// Open macOS System Settings → Privacy & Security → Accessibility.
    OpenAccessibilitySettings,
    /// Open Slacker's Settings window directly to `Model / Backend`.
    OpenModelBackendSettings,
}

/// High-level status shown as the first item in Slacker's menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AppState {
    /// Ready to check text in opted-in apps (also used for local-only mode when AI is `None`).
    Ready,
    /// Focused opted-in prose field does not expose character screen bounds.
    HighlightsUnavailable,
    /// Missing macOS Accessibility permission.
    AccessibilityNeeded,
    /// `Claude` is actively selected and not configured.
    ClaudeNotConfigured,
    /// `Apple Intelligence` is actively selected and unavailable on this Mac.
    AppleIntelligenceUnavailable,
}

impl AppState {
    /// All application menu states in display order.
    pub const ALL: [Self; 5] = [
        Self::Ready,
        Self::HighlightsUnavailable,
        Self::AccessibilityNeeded,
        Self::ClaudeNotConfigured,
        Self::AppleIntelligenceUnavailable,
    ];

    /// Human-readable menu label for this state.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Ready => "Ready",
            Self::HighlightsUnavailable => "Highlights unavailable",
            Self::AccessibilityNeeded => "Accessibility permission needed",
            Self::ClaudeNotConfigured => "Claude not configured",
            Self::AppleIntelligenceUnavailable => "Apple Intelligence unavailable",
        }
    }

    /// Persistent status-bar template icon appearance for this state.
    pub const fn icon_appearance(self) -> IconAppearance {
        match self {
            Self::Ready => DEFAULT_ICON,
            Self::HighlightsUnavailable => HIGHLIGHTS_UNAVAILABLE_ICON,
            Self::AccessibilityNeeded
            | Self::ClaudeNotConfigured
            | Self::AppleIntelligenceUnavailable => NEEDS_ATTENTION_ICON,
        }
    }

    /// Action triggered when clicking the top status line, if actionable.
    pub const fn action(self) -> Option<StateLineAction> {
        match self {
            Self::Ready | Self::HighlightsUnavailable => None,
            Self::AccessibilityNeeded => Some(StateLineAction::OpenAccessibilitySettings),
            Self::ClaudeNotConfigured | Self::AppleIntelligenceUnavailable => {
                Some(StateLineAction::OpenModelBackendSettings)
            }
        }
    }
}

/// Result of checking whether this process holds Accessibility permission.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrustStatus {
    /// Process holds Accessibility permission.
    Trusted,
    /// Process lacks Accessibility permission.
    Untrusted,
}

/// Minimal identity information for an application.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AppInfo {
    /// Reverse-DNS bundle identifier.
    pub bundle_id: String,
    /// Localized display name (or bundle ID fallback).
    pub name: String,
}

/// Frontmost-app toggle item shown in the `Checking` section.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FrontmostToggle {
    /// Reverse-DNS bundle identifier of the frontmost application.
    pub bundle_id: String,
    /// Bare application display name shown beside the native checkmark.
    pub title: String,
    /// Current opt-in toggle state.
    pub enabled: AppEnabled,
}

/// Classification of the active tab URL read from a supported browser via Accessibility.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ActiveBrowserPage {
    /// Readable website host normalized via [`normalize_browser_host`].
    Host(String),
    /// Known non-host internal page (e.g. `about:blank`, `chrome://settings`, `file:///...`).
    NonHost(String),
    /// URL could not be read or parsed into a website host.
    Unreadable,
}

/// Optional browser-host row shown directly beneath the frontmost browser toggle.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum BrowserHostRow {
    /// Bare checkmarked exact-hostname toggle (`Enabled` = active, `Disabled` = excluded).
    Toggle {
        /// Normalized exact hostname displayed as the menu row title.
        host: String,
        /// Current checking state for this host across all opted-in browsers.
        enabled: AppEnabled,
    },
    /// Disabled placeholder row for known non-host browser pages.
    NonHost {
        /// Disabled display text shown beneath the frontmost browser row.
        title: String,
    },
}

/// Pure representation of the flat dropdown menu contents at the moment it opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuSnapshot {
    /// Resolved effective state reflected by the status icon and first line.
    pub state: AppState,
    /// Status line label at the top of the menu.
    pub state_line: String,
    /// Click action for the top status line, if actionable.
    pub state_action: Option<StateLineAction>,
    /// Optional disabled last-failure summary beneath the state line.
    pub last_failure_line: Option<String>,
    /// Bare frontmost-app toggle item, or `None` when Slacker or no external app is frontmost.
    pub frontmost_toggle: Option<FrontmostToggle>,
    /// Optional browser-host row directly beneath an opted-in supported browser.
    pub browser_host: Option<BrowserHostRow>,
}

/// Inputs used to build a [`MenuSnapshot`].
#[derive(Debug)]
pub struct SnapshotInput<'a> {
    /// Requested high-level state prior to applying Accessibility trust and bounds availability.
    pub requested_state: AppState,
    /// Current Accessibility permission state.
    pub trust: TrustStatus,
    /// Whether the focused opted-in prose field currently exposes character screen bounds.
    pub highlights: HighlightsAvailability,
    /// Optional raw failure label to format beneath the status line.
    pub last_failure: Option<&'a str>,
    /// Currently frontmost application, if known.
    pub frontmost: Option<&'a AppInfo>,
    /// Active browser page read via Accessibility for supported browsers.
    pub browser_page: Option<&'a ActiveBrowserPage>,
    /// Set of opted-in application bundle identifiers.
    pub enabled_ids: &'a BTreeSet<String>,
    /// Set of globally excluded normalized browser hostnames.
    pub excluded_hosts: &'a BTreeSet<String>,
    /// Slacker's own bundle identifier, excluded from the frontmost toggle.
    pub own_bundle_id: Option<&'a str>,
}

/// Computes the displayed state after applying Accessibility trust and bounds availability.
///
/// Precedence: `AccessibilityNeeded` > selected backend notice
/// (`ClaudeNotConfigured` / `AppleIntelligenceUnavailable`) > `HighlightsUnavailable` > `Ready`.
pub const fn effective_state_with_highlights(
    requested: AppState,
    trust: TrustStatus,
    highlights: HighlightsAvailability,
) -> AppState {
    match (requested, trust, highlights) {
        (_, TrustStatus::Untrusted, _) => AppState::AccessibilityNeeded,
        (AppState::ClaudeNotConfigured, TrustStatus::Trusted, _) => AppState::ClaudeNotConfigured,
        (AppState::AppleIntelligenceUnavailable, TrustStatus::Trusted, _) => {
            AppState::AppleIntelligenceUnavailable
        }
        (_, TrustStatus::Trusted, HighlightsAvailability::Unavailable) => {
            AppState::HighlightsUnavailable
        }
        (
            AppState::AccessibilityNeeded,
            TrustStatus::Trusted,
            HighlightsAvailability::Available,
        ) => AppState::Ready,
        (state, TrustStatus::Trusted, HighlightsAvailability::Available) => state,
    }
}

/// Computes the displayed state after applying current Accessibility trust.
pub const fn effective_state(requested: AppState, trust: TrustStatus) -> AppState {
    effective_state_with_highlights(requested, trust, HighlightsAvailability::Available)
}

/// Formats a decoupled last-failure label (e.g. from `FixError::label()` / `ClaudeError::label()`).
pub fn format_last_failure(last_failure: Option<&str>) -> Option<String> {
    let trimmed = last_failure?.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(format!("Last failure: {trimmed}"))
    }
}

/// Normalizes an exact browser hostname (lowercased, trailing dot and optional leading `www.` stripped).
///
/// Returns `None` if the input is empty or contains non-host characters.
pub fn normalize_browser_host(raw: &str) -> Option<String> {
    let trimmed = raw.trim().to_ascii_lowercase();
    let normalized = trimmed
        .strip_prefix("www.")
        .unwrap_or(&trimmed)
        .trim_end_matches('.');
    if normalized.is_empty() {
        return None;
    }
    let has_invalid = normalized
        .chars()
        .any(|ch| ch.is_whitespace() || matches!(ch, '/' | '?' | '#' | '@' | ':'));
    if has_invalid {
        return None;
    }
    Some(normalized.to_owned())
}

/// Classifies an Accessibility-read browser URL string into a website host, non-host page, or unreadable.
pub fn classify_browser_url(raw_url: &str) -> ActiveBrowserPage {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return ActiveBrowserPage::Unreadable;
    }
    let lower = trimmed.to_ascii_lowercase();
    if NON_HOST_SCHEMES
        .iter()
        .any(|scheme| lower.starts_with(scheme))
    {
        return ActiveBrowserPage::NonHost(trimmed.to_owned());
    }

    let rest = if let Some(after_scheme) = strip_http_scheme(trimmed) {
        after_scheme
    } else if looks_like_scheme_prefixed(&lower) {
        return ActiveBrowserPage::Unreadable;
    } else {
        let authority = extract_authority(trimmed);
        let bare = strip_port_from_authority(authority);
        if bare.contains('.') || bare.eq_ignore_ascii_case("localhost") {
            trimmed
        } else {
            return ActiveBrowserPage::Unreadable;
        }
    };

    let authority = extract_authority(rest);
    let without_userinfo = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host_part = if let Some(bracketed) = without_userinfo.strip_prefix('[') {
        let Some((ipv6, _)) = bracketed.split_once(']') else {
            return ActiveBrowserPage::Unreadable;
        };
        let cleaned = ipv6.trim().to_ascii_lowercase();
        return if cleaned.is_empty() {
            ActiveBrowserPage::Unreadable
        } else {
            ActiveBrowserPage::Host(cleaned)
        };
    } else {
        strip_port_from_authority(without_userinfo)
    };

    normalize_browser_host(host_part).map_or(ActiveBrowserPage::Unreadable, ActiveBrowserPage::Host)
}

fn strip_http_scheme(url: &str) -> Option<&str> {
    if url
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://"))
    {
        url.get(8..)
    } else if url
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("http://"))
    {
        url.get(7..)
    } else {
        None
    }
}

fn looks_like_scheme_prefixed(lower: &str) -> bool {
    let Some((prefix, rest)) = lower.split_once(':') else {
        return false;
    };
    !prefix.is_empty()
        && prefix
            .bytes()
            .all(|byte| byte.is_ascii_alphabetic() || matches!(byte, b'+' | b'-' | b'.'))
        && rest.starts_with("//")
}

fn extract_authority(after_scheme: &str) -> &str {
    after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(after_scheme)
}

fn strip_port_from_authority(authority: &str) -> &str {
    authority
        .split_once(':')
        .map_or(authority, |(host, _)| host)
}

/// Builds the bare frontmost-app toggle entry, excluding Slacker itself and blank IDs.
pub fn build_frontmost_toggle(
    frontmost: Option<&AppInfo>,
    enabled_ids: &BTreeSet<String>,
    own_bundle_id: Option<&str>,
) -> Option<FrontmostToggle> {
    let app = frontmost?;
    let bundle_id = app.bundle_id.trim();
    if bundle_id.is_empty() || own_bundle_id.is_some_and(|own| own.trim() == bundle_id) {
        return None;
    }
    let name = app.name.trim();
    let display_name = if name.is_empty() { bundle_id } else { name };
    let enabled = if enabled_ids.contains(bundle_id) {
        AppEnabled::Enabled
    } else {
        AppEnabled::Disabled
    };
    Some(FrontmostToggle {
        bundle_id: bundle_id.to_owned(),
        title: display_name.to_owned(),
        enabled,
    })
}

/// Builds the optional browser-host row shown directly beneath an opted-in supported browser.
pub fn build_browser_host_row(
    frontmost_toggle: Option<&FrontmostToggle>,
    browser_page: Option<&ActiveBrowserPage>,
    excluded_hosts: &BTreeSet<String>,
) -> Option<BrowserHostRow> {
    let toggle = frontmost_toggle?;
    if !toggle.enabled.is_enabled() {
        return None;
    }
    match browser_page? {
        ActiveBrowserPage::Host(raw_host) => {
            let host = normalize_browser_host(raw_host)?;
            let enabled = if excluded_hosts.contains(&host) {
                AppEnabled::Disabled
            } else {
                AppEnabled::Enabled
            };
            Some(BrowserHostRow::Toggle { host, enabled })
        }
        ActiveBrowserPage::NonHost(_) => Some(BrowserHostRow::NonHost {
            title: String::from(NON_HOST_PAGE_LABEL),
        }),
        ActiveBrowserPage::Unreadable => None,
    }
}

/// Builds a [`MenuSnapshot`] from the current state, trust, bounds availability, and frontmost context.
pub fn build_snapshot(input: &SnapshotInput<'_>) -> MenuSnapshot {
    let state =
        effective_state_with_highlights(input.requested_state, input.trust, input.highlights);
    let frontmost_toggle =
        build_frontmost_toggle(input.frontmost, input.enabled_ids, input.own_bundle_id);
    let browser_host = build_browser_host_row(
        frontmost_toggle.as_ref(),
        input.browser_page,
        input.excluded_hosts,
    );
    MenuSnapshot {
        state,
        state_line: state.label().to_owned(),
        state_action: state.action(),
        last_failure_line: format_last_failure(input.last_failure),
        frontmost_toggle,
        browser_host,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{
        ActiveBrowserPage, AppEnabled, AppInfo, AppState, BrowserHostRow, DEFAULT_ICON, FlashStyle,
        HIGHLIGHTS_UNAVAILABLE_ICON, HighlightsAvailability, NEEDS_ATTENTION_ICON,
        NON_HOST_PAGE_LABEL, STATUS_ITEM_RESTING_TOOLTIP, SnapshotInput, StateLineAction,
        TrustStatus, build_browser_host_row, build_frontmost_toggle, build_snapshot,
        classify_browser_url, effective_state, effective_state_with_highlights,
        format_last_failure, normalize_browser_host,
    };

    fn set(items: &[&str]) -> BTreeSet<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    fn app(bundle_id: &str, name: &str) -> AppInfo {
        AppInfo {
            bundle_id: bundle_id.to_owned(),
            name: name.to_owned(),
        }
    }

    #[test]
    fn app_state_labels_icons_and_actions_match_spec() {
        assert_eq!(AppState::ALL.len(), 5);
        assert_eq!(STATUS_ITEM_RESTING_TOOLTIP, "Slacker");
        const { assert!(DEFAULT_ICON.is_template) };
        const { assert!(HIGHLIGHTS_UNAVAILABLE_ICON.is_template) };
        const { assert!(NEEDS_ATTENTION_ICON.is_template) };
        assert_eq!(DEFAULT_ICON.symbol_name, "slacker.caret.badge.checkmark");
        assert_eq!(DEFAULT_ICON.kind(), Some(super::StatusIconKind::Checkmark));
        assert_eq!(
            HIGHLIGHTS_UNAVAILABLE_ICON.symbol_name,
            "slacker.caret.badge.xmark"
        );
        assert_eq!(
            HIGHLIGHTS_UNAVAILABLE_ICON.kind(),
            Some(super::StatusIconKind::Xmark)
        );
        assert_eq!(
            NEEDS_ATTENTION_ICON.symbol_name,
            "slacker.caret.badge.warning"
        );
        assert_eq!(
            NEEDS_ATTENTION_ICON.kind(),
            Some(super::StatusIconKind::Warning)
        );
        assert_eq!(
            NEEDS_ATTENTION_ICON.accessibility_description,
            "Slacker — attention needed"
        );

        assert_eq!(AppState::Ready.label(), "Ready");
        assert_eq!(AppState::Ready.icon_appearance(), DEFAULT_ICON);
        assert_eq!(AppState::Ready.action(), None);

        assert_eq!(
            AppState::HighlightsUnavailable.label(),
            "Highlights unavailable"
        );
        assert_eq!(
            AppState::HighlightsUnavailable.icon_appearance(),
            HIGHLIGHTS_UNAVAILABLE_ICON
        );
        assert_eq!(AppState::HighlightsUnavailable.action(), None);

        assert_eq!(
            AppState::AccessibilityNeeded.label(),
            "Accessibility permission needed"
        );
        assert_eq!(
            AppState::AccessibilityNeeded.icon_appearance(),
            NEEDS_ATTENTION_ICON
        );
        assert_eq!(
            AppState::AccessibilityNeeded.action(),
            Some(StateLineAction::OpenAccessibilitySettings)
        );

        assert_eq!(
            AppState::ClaudeNotConfigured.label(),
            "Claude not configured"
        );
        assert_eq!(
            AppState::ClaudeNotConfigured.icon_appearance(),
            NEEDS_ATTENTION_ICON
        );
        assert_eq!(
            AppState::ClaudeNotConfigured.action(),
            Some(StateLineAction::OpenModelBackendSettings)
        );

        assert_eq!(
            AppState::AppleIntelligenceUnavailable.label(),
            "Apple Intelligence unavailable"
        );
        assert_eq!(
            AppState::AppleIntelligenceUnavailable.icon_appearance(),
            NEEDS_ATTENTION_ICON
        );
        assert_eq!(
            AppState::AppleIntelligenceUnavailable.action(),
            Some(StateLineAction::OpenModelBackendSettings)
        );
    }

    #[test]
    fn effective_state_precedence_matches_spec_and_adr_0016() {
        assert_eq!(
            effective_state_with_highlights(
                AppState::Ready,
                TrustStatus::Trusted,
                HighlightsAvailability::Available,
            ),
            AppState::Ready
        );
        assert_eq!(
            effective_state_with_highlights(
                AppState::Ready,
                TrustStatus::Trusted,
                HighlightsAvailability::Unavailable,
            ),
            AppState::HighlightsUnavailable
        );
        assert_eq!(
            effective_state_with_highlights(
                AppState::ClaudeNotConfigured,
                TrustStatus::Trusted,
                HighlightsAvailability::Unavailable,
            ),
            AppState::ClaudeNotConfigured
        );
        assert_eq!(
            effective_state_with_highlights(
                AppState::AppleIntelligenceUnavailable,
                TrustStatus::Trusted,
                HighlightsAvailability::Unavailable,
            ),
            AppState::AppleIntelligenceUnavailable
        );
        assert_eq!(
            effective_state_with_highlights(
                AppState::ClaudeNotConfigured,
                TrustStatus::Untrusted,
                HighlightsAvailability::Unavailable,
            ),
            AppState::AccessibilityNeeded
        );
        assert_eq!(
            effective_state_with_highlights(
                AppState::AppleIntelligenceUnavailable,
                TrustStatus::Untrusted,
                HighlightsAvailability::Available,
            ),
            AppState::AccessibilityNeeded
        );
        assert_eq!(
            effective_state(AppState::AccessibilityNeeded, TrustStatus::Trusted),
            AppState::Ready
        );
    }

    #[test]
    fn flash_style_contains_only_copied_template_appearance() {
        assert_eq!(FlashStyle::ALL, [FlashStyle::Copied]);
        let appearance = FlashStyle::Copied.appearance();
        assert!(appearance.is_template);
        assert_eq!(appearance.symbol_name, "slacker.caret.badge.clipboard");
        assert_eq!(appearance.kind(), Some(super::StatusIconKind::Clipboard));
        assert_eq!(appearance.fallback_title, "C");
        assert_eq!(
            appearance.accessibility_description,
            "Slacker — copied to clipboard"
        );
        assert_eq!(FlashStyle::Copied.label(), "Copied");
    }

    #[test]
    fn app_enabled_toggles_and_reports_enabled_state() {
        assert!(AppEnabled::Enabled.is_enabled());
        assert!(!AppEnabled::Disabled.is_enabled());
        assert_eq!(AppEnabled::Enabled.toggled(), AppEnabled::Disabled);
        assert_eq!(AppEnabled::Disabled.toggled(), AppEnabled::Enabled);
    }

    #[test]
    fn format_last_failure_trims_and_ignores_blank() {
        assert_eq!(format_last_failure(None), None);
        assert_eq!(format_last_failure(Some("")), None);
        assert_eq!(format_last_failure(Some("   ")), None);
        assert_eq!(
            format_last_failure(Some(" timed out ")),
            Some(String::from("Last failure: timed out"))
        );
    }

    #[test]
    fn normalize_browser_host_lowercases_and_strips_www() {
        assert_eq!(
            normalize_browser_host("  WWW.GitHub.COM. "),
            Some(String::from("github.com"))
        );
        assert_eq!(
            normalize_browser_host("docs.example.com"),
            Some(String::from("docs.example.com"))
        );
        assert_eq!(normalize_browser_host("www."), None);
        assert_eq!(normalize_browser_host("   "), None);
        assert_eq!(normalize_browser_host("github.com/path"), None);
        assert_eq!(normalize_browser_host("github.com:443"), None);
    }

    #[test]
    fn classify_browser_url_distinguishes_hosts_non_hosts_and_unreadable() {
        assert_eq!(
            classify_browser_url("https://www.github.com/openai/codex?tab=1"),
            ActiveBrowserPage::Host(String::from("github.com"))
        );
        assert_eq!(
            classify_browser_url("http://user:pass@Docs.Example.com:8080/guide#top"),
            ActiveBrowserPage::Host(String::from("docs.example.com"))
        );
        assert_eq!(
            classify_browser_url("github.com/settings"),
            ActiveBrowserPage::Host(String::from("github.com"))
        );
        assert_eq!(
            classify_browser_url("chrome://settings"),
            ActiveBrowserPage::NonHost(String::from("chrome://settings"))
        );
        assert_eq!(
            classify_browser_url("about:blank"),
            ActiveBrowserPage::NonHost(String::from("about:blank"))
        );
        assert_eq!(
            classify_browser_url("file:///Users/test/doc.html"),
            ActiveBrowserPage::NonHost(String::from("file:///Users/test/doc.html"))
        );
        assert_eq!(classify_browser_url("   "), ActiveBrowserPage::Unreadable);
        assert_eq!(
            classify_browser_url("not a url"),
            ActiveBrowserPage::Unreadable
        );
        assert_eq!(
            classify_browser_url("ftp://example.com/file"),
            ActiveBrowserPage::Unreadable
        );
        assert_eq!(
            classify_browser_url("日本語.example.com/page"),
            ActiveBrowserPage::Host(String::from("日本語.example.com"))
        );
        assert_eq!(
            classify_browser_url("héllo🎉"),
            ActiveBrowserPage::Unreadable
        );
    }

    #[test]
    fn frontmost_toggle_is_bare_name_and_excludes_own_bundle() {
        let slack = app("com.tinyspeck.slackmacgap", "Slack");
        let self_app = app("com.example.slacker", "Slacker");
        let enabled_set = set(&["com.tinyspeck.slackmacgap"]);

        let toggle =
            build_frontmost_toggle(Some(&slack), &enabled_set, Some("com.example.slacker"))
                .expect("Slack should produce a frontmost toggle");
        assert_eq!(toggle.title, "Slack");
        assert_eq!(toggle.bundle_id, "com.tinyspeck.slackmacgap");
        assert_eq!(toggle.enabled, AppEnabled::Enabled);

        assert_eq!(
            build_frontmost_toggle(Some(&self_app), &enabled_set, Some("com.example.slacker")),
            None
        );
        assert_eq!(
            build_frontmost_toggle(None, &enabled_set, Some("com.example.slacker")),
            None
        );
    }

    #[test]
    fn browser_host_row_covers_enabled_excluded_non_host_and_hidden() {
        let chrome = app("com.google.Chrome", "Google Chrome");
        let enabled_chrome = set(&["com.google.Chrome"]);
        let empty = set(&[]);
        let excluded_docs = set(&["docs.example.com"]);

        let chrome_on =
            build_frontmost_toggle(Some(&chrome), &enabled_chrome, Some("com.example.slacker"));
        let chrome_off = build_frontmost_toggle(Some(&chrome), &empty, Some("com.example.slacker"));

        let github = ActiveBrowserPage::Host(String::from("github.com"));
        let docs = ActiveBrowserPage::Host(String::from("docs.example.com"));
        let settings = ActiveBrowserPage::NonHost(String::from("chrome://settings"));

        assert_eq!(
            build_browser_host_row(chrome_on.as_ref(), Some(&github), &excluded_docs),
            Some(BrowserHostRow::Toggle {
                host: String::from("github.com"),
                enabled: AppEnabled::Enabled,
            })
        );
        assert_eq!(
            build_browser_host_row(chrome_on.as_ref(), Some(&docs), &excluded_docs),
            Some(BrowserHostRow::Toggle {
                host: String::from("docs.example.com"),
                enabled: AppEnabled::Disabled,
            })
        );
        assert_eq!(
            build_browser_host_row(chrome_on.as_ref(), Some(&settings), &excluded_docs),
            Some(BrowserHostRow::NonHost {
                title: String::from(NON_HOST_PAGE_LABEL),
            })
        );
        assert_eq!(
            build_browser_host_row(
                chrome_on.as_ref(),
                Some(&ActiveBrowserPage::Unreadable),
                &excluded_docs
            ),
            None
        );
        assert_eq!(
            build_browser_host_row(chrome_on.as_ref(), None, &excluded_docs),
            None
        );
        assert_eq!(
            build_browser_host_row(chrome_off.as_ref(), Some(&github), &excluded_docs),
            None
        );
        assert_eq!(
            build_browser_host_row(None, Some(&github), &excluded_docs),
            None
        );
    }

    #[test]
    fn snapshot_reflects_untrusted_state_failure_and_browser_host() {
        let chrome = app("com.google.Chrome", "Google Chrome");
        let enabled_set = set(&["com.google.Chrome"]);
        let excluded_hosts = set(&["docs.example.com"]);
        let page = ActiveBrowserPage::Host(String::from("docs.example.com"));

        let snapshot = build_snapshot(&SnapshotInput {
            requested_state: AppState::ClaudeNotConfigured,
            trust: TrustStatus::Untrusted,
            highlights: HighlightsAvailability::Unavailable,
            last_failure: Some("helper failed"),
            frontmost: Some(&chrome),
            browser_page: Some(&page),
            enabled_ids: &enabled_set,
            excluded_hosts: &excluded_hosts,
            own_bundle_id: Some("com.example.slacker"),
        });

        assert_eq!(snapshot.state, AppState::AccessibilityNeeded);
        assert_eq!(snapshot.state_line, "Accessibility permission needed");
        assert_eq!(
            snapshot.state_action,
            Some(StateLineAction::OpenAccessibilitySettings)
        );
        assert_eq!(
            snapshot.last_failure_line.as_deref(),
            Some("Last failure: helper failed")
        );
        assert_eq!(
            snapshot.frontmost_toggle.as_ref().map(|t| t.title.as_str()),
            Some("Google Chrome")
        );
        assert_eq!(
            snapshot.browser_host,
            Some(BrowserHostRow::Toggle {
                host: String::from("docs.example.com"),
                enabled: AppEnabled::Disabled,
            })
        );
    }
}
