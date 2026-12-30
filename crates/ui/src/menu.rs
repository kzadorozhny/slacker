//! Pure view-model types and snapshot builders for Slacker's menu bar status item
//! and dropdown menu.
//!
//! Kept free of `AppKit` and Accessibility dependencies so both the macOS
//! `NSStatusItem` host (`crates/app`) and Storybook visual previews (`crates/test`)
//! render from a single source of truth.

use std::collections::{BTreeMap, BTreeSet};

/// Default SF Symbol shown in Slacker's menu bar status item.
pub const DEFAULT_SYMBOL_NAME: &str = "text.badge.checkmark";

/// Default fallback button title when the SF Symbol cannot be loaded.
pub const DEFAULT_FALLBACK_TITLE: &str = "S";

/// Default accessibility description for Slacker's status-bar icon.
pub const DEFAULT_ACCESSIBILITY_DESC: &str = "Slacker";

/// Default template appearance of Slacker's status-bar button.
pub const DEFAULT_ICON: IconAppearance = IconAppearance {
    symbol_name: DEFAULT_SYMBOL_NAME,
    fallback_title: DEFAULT_FALLBACK_TITLE,
    accessibility_description: DEFAULT_ACCESSIBILITY_DESC,
    is_template: true,
};

/// Template appearance shown when the focused opted-in field exposes no character bounds.
pub const HIGHLIGHTS_UNAVAILABLE_ICON: IconAppearance = IconAppearance {
    symbol_name: "text.badge.xmark",
    fallback_title: "!",
    accessibility_description: "Slacker — highlights unavailable",
    is_template: true,
};

/// Whether the focused opted-in prose field currently exposes usable character screen bounds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum HighlightsAvailability {
    /// Character bounds resolved (or no field with suggestions is focused).
    #[default]
    Available,
    /// Opted-in prose field has suggestions whose character screen bounds are unavailable.
    Unavailable,
}

/// Visual representation applied to the menu bar status item button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IconAppearance {
    /// SF Symbol name requested from `AppKit`.
    pub symbol_name: &'static str,
    /// Short fallback title rendered when the SF Symbol is unavailable.
    pub fallback_title: &'static str,
    /// Accessibility label/description attached to the status button.
    pub accessibility_description: &'static str,
    /// Whether `AppKit` renders the icon as a monochrome template image.
    pub is_template: bool,
}

/// Visual style for a temporary status-bar icon flash.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FlashStyle {
    /// Confirms text was copied to the pasteboard.
    Copied,
    /// Signals a fallback or review panel item is ready.
    Fallback,
    /// Signals an edit was skipped or encountered an error.
    Warning,
}

impl FlashStyle {
    /// All flash styles in display order.
    pub const ALL: [Self; 3] = [Self::Copied, Self::Fallback, Self::Warning];

    /// Short human-readable label for preview badges.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Copied => "Copied",
            Self::Fallback => "Fallback",
            Self::Warning => "Warning",
        }
    }

    /// Returns the template icon appearance used while this flash is active.
    pub const fn appearance(self) -> IconAppearance {
        match self {
            Self::Copied => IconAppearance {
                symbol_name: "doc.on.clipboard.fill",
                fallback_title: "C",
                accessibility_description: "Slacker — copied to clipboard",
                is_template: true,
            },
            Self::Fallback => IconAppearance {
                symbol_name: "text.bubble.fill",
                fallback_title: "!",
                accessibility_description: "Slacker — review available",
                is_template: true,
            },
            Self::Warning => IconAppearance {
                symbol_name: "exclamationmark.triangle",
                fallback_title: "!",
                accessibility_description: "Slacker — attention needed",
                is_template: true,
            },
        }
    }
}

/// Whether an application is opted in for Slacker checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AppEnabled {
    /// Application is opted in.
    Enabled,
    /// Application is opted out.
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

    /// Returns `true` when the application is opted in.
    pub const fn is_enabled(self) -> bool {
        matches!(self, Self::Enabled)
    }
}

/// High-level status shown as the first item in Slacker's menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AppState {
    /// Ready to check text in opted-in apps.
    Ready,
    /// Missing macOS Accessibility permission.
    AccessibilityNeeded,
    /// Claude backend is not configured.
    ClaudeNotConfigured,
    /// Enabling Accessibility for the target app.
    Preparing,
    /// Global hotkey could not be registered.
    HotkeyUnavailable,
    /// Focused opted-in prose field does not expose character screen bounds.
    HighlightsUnavailable,
    /// Idle wait state reserved for transitional status updates.
    Waiting,
}

impl AppState {
    /// All application menu states in display order.
    pub const ALL: [Self; 7] = [
        Self::Ready,
        Self::Preparing,
        Self::AccessibilityNeeded,
        Self::ClaudeNotConfigured,
        Self::HotkeyUnavailable,
        Self::HighlightsUnavailable,
        Self::Waiting,
    ];

    /// Human-readable menu label for this state.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Ready => "Ready",
            Self::AccessibilityNeeded => "Accessibility permission needed",
            Self::ClaudeNotConfigured => "Claude not configured",
            Self::Preparing => "Preparing",
            Self::HotkeyUnavailable => "Hotkey unavailable",
            Self::HighlightsUnavailable => "Highlights unavailable",
            Self::Waiting => "Waiting",
        }
    }

    /// Persistent status-bar template icon appearance for this state.
    pub const fn icon_appearance(self) -> IconAppearance {
        match self {
            Self::HighlightsUnavailable => HIGHLIGHTS_UNAVAILABLE_ICON,
            Self::Ready
            | Self::AccessibilityNeeded
            | Self::ClaudeNotConfigured
            | Self::Preparing
            | Self::HotkeyUnavailable
            | Self::Waiting => DEFAULT_ICON,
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

/// Whether an app shown in the Apps submenu is currently running.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AppRunning {
    /// Application is currently running.
    Running,
    /// Application is opted in but not currently running.
    NotRunning,
}

/// Minimal identity information for an application.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AppInfo {
    /// Reverse-DNS bundle identifier.
    pub bundle_id: String,
    /// Localized display name (or bundle ID fallback).
    pub name: String,
}

/// One row in the Apps submenu.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AppMenuEntry {
    /// Reverse-DNS bundle identifier represented by the row.
    pub bundle_id: String,
    /// Visible menu item title.
    pub title: String,
    /// Current opt-in toggle state.
    pub enabled: AppEnabled,
    /// Whether the application is currently running.
    pub running: AppRunning,
}

/// Frontmost-app toggle item shown above the Apps submenu.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FrontmostToggle {
    /// Reverse-DNS bundle identifier of the frontmost application.
    pub bundle_id: String,
    /// Visible menu item title (`Enable for <app>`).
    pub title: String,
    /// Current opt-in toggle state.
    pub enabled: AppEnabled,
}

/// Pure representation of the menu contents at the moment it opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuSnapshot {
    /// Disabled status line at the top of the menu.
    pub state_line: String,
    /// Optional disabled last-failure summary beneath the state line.
    pub last_failure_line: Option<String>,
    /// Frontmost-app toggle item, or `None` when Slacker or no app is frontmost.
    pub frontmost_toggle: Option<FrontmostToggle>,
    /// Apps submenu entries, ordered running first then enabled non-running.
    pub apps: Vec<AppMenuEntry>,
}

/// Inputs used to build a [`MenuSnapshot`].
#[derive(Debug)]
pub struct SnapshotInput<'a> {
    /// Requested high-level state prior to applying Accessibility trust.
    pub requested_state: AppState,
    /// Current Accessibility permission state.
    pub trust: TrustStatus,
    /// Optional raw failure label to format beneath the status line.
    pub last_failure: Option<&'a str>,
    /// Currently frontmost application, if known.
    pub frontmost: Option<&'a AppInfo>,
    /// Currently running regular applications.
    pub running_apps: &'a [AppInfo],
    /// Set of opted-in application bundle identifiers.
    pub enabled_ids: &'a BTreeSet<String>,
    /// Slacker's own bundle identifier, excluded from toggles and the submenu.
    pub own_bundle_id: Option<&'a str>,
}

/// Computes the displayed state after applying Accessibility trust and bounds availability.
pub const fn effective_state_with_highlights(
    requested: AppState,
    trust: TrustStatus,
    highlights: HighlightsAvailability,
) -> AppState {
    match (requested, trust, highlights) {
        (_, TrustStatus::Untrusted, _) => AppState::AccessibilityNeeded,
        (AppState::Preparing, TrustStatus::Trusted, _) => AppState::Preparing,
        (AppState::ClaudeNotConfigured, TrustStatus::Trusted, _) => AppState::ClaudeNotConfigured,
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

/// Builds the frontmost-app toggle entry, excluding Slacker itself and blank IDs.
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
        title: format!("Enable for {display_name}"),
        enabled,
    })
}

/// Builds the Apps submenu entries: running apps first, then enabled non-running apps.
pub fn build_app_menu_entries(
    running_apps: &[AppInfo],
    enabled_ids: &BTreeSet<String>,
    own_bundle_id: Option<&str>,
) -> Vec<AppMenuEntry> {
    let own = own_bundle_id.map(str::trim).filter(|id| !id.is_empty());

    let mut running_by_id: BTreeMap<&str, &str> = BTreeMap::new();
    for app in running_apps {
        let bundle_id = app.bundle_id.trim();
        if bundle_id.is_empty() || own == Some(bundle_id) {
            continue;
        }
        let name = app.name.trim();
        let display_name = if name.is_empty() { bundle_id } else { name };
        running_by_id
            .entry(bundle_id)
            .and_modify(|existing| {
                if *existing == bundle_id && display_name != bundle_id {
                    *existing = display_name;
                }
            })
            .or_insert(display_name);
    }

    let mut running_entries: Vec<AppMenuEntry> = running_by_id
        .iter()
        .map(|(&bundle_id, &title)| AppMenuEntry {
            bundle_id: bundle_id.to_owned(),
            title: title.to_owned(),
            enabled: if enabled_ids.contains(bundle_id) {
                AppEnabled::Enabled
            } else {
                AppEnabled::Disabled
            },
            running: AppRunning::Running,
        })
        .collect();
    running_entries.sort_by(|a, b| {
        a.title
            .to_lowercase()
            .cmp(&b.title.to_lowercase())
            .then_with(|| a.bundle_id.cmp(&b.bundle_id))
    });

    let mut offline_entries: Vec<AppMenuEntry> = enabled_ids
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty() && own != Some(*id) && !running_by_id.contains_key(id))
        .map(|bundle_id| AppMenuEntry {
            bundle_id: bundle_id.to_owned(),
            title: bundle_id.to_owned(),
            enabled: AppEnabled::Enabled,
            running: AppRunning::NotRunning,
        })
        .collect();
    offline_entries.sort_by(|a, b| {
        a.title
            .to_lowercase()
            .cmp(&b.title.to_lowercase())
            .then_with(|| a.bundle_id.cmp(&b.bundle_id))
    });

    running_entries.extend(offline_entries);
    running_entries
}

/// Builds a [`MenuSnapshot`] from the current state, trust, and app lists.
pub fn build_snapshot(input: &SnapshotInput<'_>) -> MenuSnapshot {
    let state = effective_state(input.requested_state, input.trust);
    MenuSnapshot {
        state_line: state.label().to_owned(),
        last_failure_line: format_last_failure(input.last_failure),
        frontmost_toggle: build_frontmost_toggle(
            input.frontmost,
            input.enabled_ids,
            input.own_bundle_id,
        ),
        apps: build_app_menu_entries(input.running_apps, input.enabled_ids, input.own_bundle_id),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{
        AppEnabled, AppInfo, AppMenuEntry, AppRunning, AppState, DEFAULT_ICON, FlashStyle,
        HIGHLIGHTS_UNAVAILABLE_ICON, HighlightsAvailability, SnapshotInput, TrustStatus,
        build_app_menu_entries, build_frontmost_toggle, build_snapshot, effective_state,
        effective_state_with_highlights, format_last_failure,
    };

    fn enabled(ids: &[&str]) -> BTreeSet<String> {
        ids.iter().map(|id| (*id).to_owned()).collect()
    }

    fn app(bundle_id: &str, name: &str) -> AppInfo {
        AppInfo {
            bundle_id: bundle_id.to_owned(),
            name: name.to_owned(),
        }
    }

    #[test]
    fn app_state_labels_match_design() {
        assert_eq!(AppState::Ready.label(), "Ready");
        assert_eq!(
            AppState::AccessibilityNeeded.label(),
            "Accessibility permission needed"
        );
        assert_eq!(
            AppState::ClaudeNotConfigured.label(),
            "Claude not configured"
        );
        assert_eq!(AppState::Preparing.label(), "Preparing");
        assert_eq!(AppState::HotkeyUnavailable.label(), "Hotkey unavailable");
        assert_eq!(
            AppState::HighlightsUnavailable.label(),
            "Highlights unavailable"
        );
        assert_eq!(AppState::Waiting.label(), "Waiting");
    }

    #[test]
    fn highlights_unavailable_state_precedence_and_icon() {
        const { assert!(HIGHLIGHTS_UNAVAILABLE_ICON.is_template) };
        assert_eq!(
            AppState::HighlightsUnavailable.icon_appearance(),
            HIGHLIGHTS_UNAVAILABLE_ICON
        );
        assert_eq!(AppState::Ready.icon_appearance(), DEFAULT_ICON);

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
                AppState::HotkeyUnavailable,
                TrustStatus::Trusted,
                HighlightsAvailability::Unavailable,
            ),
            AppState::HighlightsUnavailable
        );
        assert_eq!(
            effective_state_with_highlights(
                AppState::HotkeyUnavailable,
                TrustStatus::Trusted,
                HighlightsAvailability::Available,
            ),
            AppState::HotkeyUnavailable
        );
        assert_eq!(
            effective_state_with_highlights(
                AppState::Ready,
                TrustStatus::Untrusted,
                HighlightsAvailability::Unavailable,
            ),
            AppState::AccessibilityNeeded,
            "missing Accessibility trust takes priority over missing bounds"
        );
        assert_eq!(
            effective_state_with_highlights(
                AppState::Preparing,
                TrustStatus::Trusted,
                HighlightsAvailability::Unavailable,
            ),
            AppState::Preparing,
            "Preparing takes priority over missing bounds"
        );
        assert_eq!(
            effective_state_with_highlights(
                AppState::ClaudeNotConfigured,
                TrustStatus::Trusted,
                HighlightsAvailability::Unavailable,
            ),
            AppState::ClaudeNotConfigured,
            "ClaudeNotConfigured takes priority over missing bounds"
        );
    }

    #[test]
    fn flash_styles_expose_template_appearances() {
        const { assert!(DEFAULT_ICON.is_template) };
        for style in FlashStyle::ALL {
            let appearance = style.appearance();
            assert!(appearance.is_template);
            assert_ne!(appearance.symbol_name, "");
            assert_ne!(appearance.fallback_title, "");
            assert_ne!(appearance.accessibility_description, "");
            assert_ne!(style.label(), "");
        }
    }

    #[test]
    fn app_enabled_toggles_and_reports_enabled_state() {
        assert!(AppEnabled::Enabled.is_enabled());
        assert!(!AppEnabled::Disabled.is_enabled());
        assert_eq!(AppEnabled::Enabled.toggled(), AppEnabled::Disabled);
        assert_eq!(AppEnabled::Disabled.toggled(), AppEnabled::Enabled);
    }

    #[test]
    fn effective_state_tracks_accessibility_trust() {
        assert_eq!(
            effective_state(AppState::Ready, TrustStatus::Trusted),
            AppState::Ready
        );
        assert_eq!(
            effective_state(AppState::Ready, TrustStatus::Untrusted),
            AppState::AccessibilityNeeded
        );
        assert_eq!(
            effective_state(AppState::ClaudeNotConfigured, TrustStatus::Untrusted),
            AppState::AccessibilityNeeded
        );
        assert_eq!(
            effective_state(AppState::AccessibilityNeeded, TrustStatus::Trusted),
            AppState::Ready
        );
        assert_eq!(
            effective_state(AppState::Preparing, TrustStatus::Trusted),
            AppState::Preparing
        );
        assert_eq!(
            effective_state(AppState::HotkeyUnavailable, TrustStatus::Trusted),
            AppState::HotkeyUnavailable
        );
        assert_eq!(
            effective_state(AppState::Waiting, TrustStatus::Trusted),
            AppState::Waiting
        );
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
    fn frontmost_toggle_excludes_own_bundle_and_reflects_enabled_state() {
        let slack = app("com.tinyspeck.slackmacgap", "Slack");
        let self_app = app("com.example.slacker", "Slacker");
        let enabled_set = enabled(&["com.tinyspeck.slackmacgap"]);

        let toggle =
            build_frontmost_toggle(Some(&slack), &enabled_set, Some("com.example.slacker"))
                .expect("Slack should produce a frontmost toggle");
        assert_eq!(toggle.title, "Enable for Slack");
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
    fn app_menu_entries_combine_running_and_enabled_non_running_apps() {
        let running = vec![
            app("com.tinyspeck.slackmacgap", "Slack"),
            app("com.apple.Notes", "Notes"),
            app("com.example.slacker", "Slacker"),
            app("com.tinyspeck.slackmacgap", ""), // duplicate with empty name
            app("   ", "Blank"),
        ];
        let enabled_set = enabled(&[
            "com.tinyspeck.slackmacgap",
            "com.apple.mail",
            "com.example.slacker",
        ]);

        let entries = build_app_menu_entries(&running, &enabled_set, Some("com.example.slacker"));
        assert_eq!(
            entries,
            vec![
                AppMenuEntry {
                    bundle_id: String::from("com.apple.Notes"),
                    title: String::from("Notes"),
                    enabled: AppEnabled::Disabled,
                    running: AppRunning::Running,
                },
                AppMenuEntry {
                    bundle_id: String::from("com.tinyspeck.slackmacgap"),
                    title: String::from("Slack"),
                    enabled: AppEnabled::Enabled,
                    running: AppRunning::Running,
                },
                AppMenuEntry {
                    bundle_id: String::from("com.apple.mail"),
                    title: String::from("com.apple.mail"),
                    enabled: AppEnabled::Enabled,
                    running: AppRunning::NotRunning,
                },
            ]
        );
    }

    #[test]
    fn snapshot_reflects_untrusted_state_and_failure_label() {
        let running = vec![app("com.apple.TextEdit", "TextEdit")];
        let enabled_set = enabled(&["com.apple.TextEdit"]);
        let snapshot = build_snapshot(&SnapshotInput {
            requested_state: AppState::ClaudeNotConfigured,
            trust: TrustStatus::Untrusted,
            last_failure: Some("helper failed"),
            frontmost: Some(&running[0]),
            running_apps: &running,
            enabled_ids: &enabled_set,
            own_bundle_id: Some("com.example.slacker"),
        });

        assert_eq!(snapshot.state_line, "Accessibility permission needed");
        assert_eq!(
            snapshot.last_failure_line.as_deref(),
            Some("Last failure: helper failed")
        );
        assert!(snapshot.frontmost_toggle.is_some());
        assert_eq!(snapshot.apps.len(), 1);
    }
}
