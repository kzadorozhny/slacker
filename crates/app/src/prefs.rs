//! Persistence for Slacker's per-app opt-in list in `NSUserDefaults`.

use std::{collections::BTreeSet, fmt};

use objc2::rc::Retained;
use objc2_foundation::{NSArray, NSString, NSUserDefaults};

use crate::backend::BackendKind;

pub(crate) use slacker_ui::{AppEnabled, normalize_browser_host};

/// `NSUserDefaults` key storing the opted-in application bundle identifiers.
pub(crate) const ENABLED_APPS_KEY: &str = "enabledBundleIds";
/// `NSUserDefaults` key storing globally excluded exact browser hostnames.
pub(crate) const EXCLUDED_BROWSER_HOSTS_KEY: &str = "excludedBrowserHosts";
/// `NSUserDefaults` key storing the configured fix-panel trigger/dismissal mode.
pub(crate) const FIX_PANEL_TRIGGER_MODE_KEY: &str = "fixPanelTriggerMode";
/// `NSUserDefaults` key storing the 3-state AI backend selection (ADR 0012).
pub(crate) const AI_BACKEND_KEY: &str = "aiBackend";
/// `NSUserDefaults` key storing whether quiet automatic update checks are enabled.
pub(crate) const AUTO_UPDATES_KEY: &str = "autoCheckForUpdates";

/// How the user opens and dismisses underline-triggered fix panel popups.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FixPanelTriggerMode {
    /// Moving the pointer over an underline opens the panel; moving away from
    /// both the highlight and the panel dismisses it automatically.
    #[default]
    Hover,
    /// Right-clicking an underline opens the panel without moving the editor
    /// caret; the panel stays open on pointer exit and dismisses on outside
    /// click, Escape, `[×]`, apply, copy, or ignore.
    RightClick,
}

impl FixPanelTriggerMode {
    /// Human-readable label shown in Settings.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "wired into Settings trigger mode picker")
    )]
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Hover => "Show on mouse over",
            Self::RightClick => "Show on right click (does not move editor cursor)",
        }
    }

    pub(crate) const fn storage_key(self) -> &'static str {
        match self {
            Self::Hover => "hover",
            Self::RightClick => "right_click",
        }
    }

    pub(crate) fn from_storage_key(raw: &str) -> Option<Self> {
        match raw.trim() {
            "hover" => Some(Self::Hover),
            "right_click" => Some(Self::RightClick),
            _ => None,
        }
    }
}

/// Manages Slacker's persisted preferences backed by `NSUserDefaults`.
pub(crate) struct AppPrefs {
    defaults: Retained<NSUserDefaults>,
    enabled: BTreeSet<String>,
    excluded_browser_hosts: BTreeSet<String>,
    fix_panel_trigger_mode: FixPanelTriggerMode,
    ai_backend: Option<BackendKind>,
    auto_updates: bool,
}

impl fmt::Debug for AppPrefs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AppPrefs")
            .field("enabled", &self.enabled)
            .field("excluded_browser_hosts", &self.excluded_browser_hosts)
            .field("fix_panel_trigger_mode", &self.fix_panel_trigger_mode)
            .field("ai_backend", &self.ai_backend)
            .field("auto_updates", &self.auto_updates)
            .finish_non_exhaustive()
    }
}

impl AppPrefs {
    /// Opens preferences backed by the process's standard `NSUserDefaults`.
    pub(crate) fn standard() -> Self {
        Self::for_defaults(NSUserDefaults::standardUserDefaults())
    }

    /// Opens preferences backed by the provided `NSUserDefaults` instance.
    pub(crate) fn for_defaults(defaults: Retained<NSUserDefaults>) -> Self {
        let enabled = load_from_defaults(&defaults, ENABLED_APPS_KEY);
        let excluded_browser_hosts =
            load_hosts_from_defaults(&defaults, EXCLUDED_BROWSER_HOSTS_KEY);
        let fix_panel_trigger_mode = load_trigger_mode(&defaults, FIX_PANEL_TRIGGER_MODE_KEY);
        let ai_backend = load_ai_backend(&defaults, AI_BACKEND_KEY);
        let auto_updates = load_auto_updates(&defaults, AUTO_UPDATES_KEY);
        Self {
            defaults,
            enabled,
            excluded_browser_hosts,
            fix_panel_trigger_mode,
            ai_backend,
            auto_updates,
        }
    }

    /// Opens preferences backed by a named `NSUserDefaults` suite.
    #[cfg(test)]
    pub(crate) fn for_suite(suite_name: &str) -> Option<Self> {
        use objc2::AnyThread as _;

        let name = NSString::from_str(suite_name);
        let defaults = NSUserDefaults::initWithSuiteName(NSUserDefaults::alloc(), Some(&name))?;
        Some(Self::for_defaults(defaults))
    }

    /// Returns whether `bundle_id` is currently enabled.
    pub(crate) fn is_enabled(&self, bundle_id: &str) -> bool {
        normalize_bundle_id(bundle_id).is_some_and(|id| self.enabled.contains(id))
    }

    /// Returns the opt-in state for `bundle_id`.
    pub(crate) fn enabled_state(&self, bundle_id: &str) -> AppEnabled {
        if self.is_enabled(bundle_id) {
            AppEnabled::Enabled
        } else {
            AppEnabled::Disabled
        }
    }

    /// Returns the sorted set of enabled bundle IDs.
    pub(crate) const fn enabled_ids(&self) -> &BTreeSet<String> {
        &self.enabled
    }

    /// Updates the opt-in state for `bundle_id`, persisting changes immediately.
    ///
    /// Returns `true` if the persisted set changed.
    pub(crate) fn set_enabled(&mut self, bundle_id: &str, state: AppEnabled) -> bool {
        let Some(id) = normalize_bundle_id(bundle_id) else {
            return false;
        };
        let changed = match state {
            AppEnabled::Enabled => self.enabled.insert(id.to_owned()),
            AppEnabled::Disabled => self.enabled.remove(id),
        };
        if changed {
            save_to_defaults(&self.defaults, ENABLED_APPS_KEY, &self.enabled);
        }
        changed
    }

    /// Toggles `bundle_id` and persists the updated set.
    ///
    /// Returns `None` if `bundle_id` is empty or whitespace-only.
    pub(crate) fn toggle(&mut self, bundle_id: &str) -> Option<AppEnabled> {
        let id = normalize_bundle_id(bundle_id)?;
        let next = self.enabled_state(id).toggled();
        let _changed = self.set_enabled(id, next);
        Some(next)
    }

    /// Returns whether `host` is globally excluded across opted-in browsers.
    pub(crate) fn is_host_excluded(&self, host: &str) -> bool {
        normalize_browser_host(host).is_some_and(|norm| self.excluded_browser_hosts.contains(&norm))
    }

    /// Returns the sorted set of globally excluded normalized browser hostnames.
    pub(crate) const fn excluded_browser_hosts(&self) -> &BTreeSet<String> {
        &self.excluded_browser_hosts
    }

    /// Updates whether `host` is enabled (`Enabled`) or globally excluded (`Disabled`),
    /// persisting changes immediately.
    ///
    /// Returns `true` if the persisted set changed.
    pub(crate) fn set_host_enabled(&mut self, host: &str, state: AppEnabled) -> bool {
        let Some(norm) = normalize_browser_host(host) else {
            return false;
        };
        let changed = match state {
            AppEnabled::Enabled => self.excluded_browser_hosts.remove(&norm),
            AppEnabled::Disabled => self.excluded_browser_hosts.insert(norm),
        };
        if changed {
            save_to_defaults(
                &self.defaults,
                EXCLUDED_BROWSER_HOSTS_KEY,
                &self.excluded_browser_hosts,
            );
        }
        changed
    }

    /// Toggles whether `host` is checked across opted-in browsers and persists the change.
    ///
    /// Returns `AppEnabled::Enabled` when the host is now active (removed from exclusions),
    /// `AppEnabled::Disabled` when now excluded, or `None` if `host` is invalid.
    pub(crate) fn toggle_host_excluded(&mut self, host: &str) -> Option<AppEnabled> {
        let norm = normalize_browser_host(host)?;
        let next = if self.excluded_browser_hosts.contains(&norm) {
            AppEnabled::Enabled
        } else {
            AppEnabled::Disabled
        };
        let _changed = self.set_host_enabled(&norm, next);
        Some(next)
    }

    /// Returns the configured fix-panel trigger/dismissal mode.
    pub(crate) const fn fix_panel_trigger_mode(&self) -> FixPanelTriggerMode {
        self.fix_panel_trigger_mode
    }

    /// Updates and persists the fix-panel trigger/dismissal mode.
    ///
    /// Returns `true` if the persisted mode changed.
    pub(crate) fn set_fix_panel_trigger_mode(&mut self, mode: FixPanelTriggerMode) -> bool {
        if self.fix_panel_trigger_mode == mode {
            return false;
        }
        self.fix_panel_trigger_mode = mode;
        save_string_to_defaults(
            &self.defaults,
            FIX_PANEL_TRIGGER_MODE_KEY,
            mode.storage_key(),
        );
        true
    }

    /// Returns the persisted 3-state AI backend selection (defaults to `None` per ADR 0012).
    pub(crate) const fn ai_backend(&self) -> Option<BackendKind> {
        self.ai_backend
    }

    /// Updates and persists the 3-state AI backend selection.
    ///
    /// Returns `true` if the persisted backend changed.
    pub(crate) fn set_ai_backend(&mut self, backend: Option<BackendKind>) -> bool {
        if self.ai_backend == backend {
            return false;
        }
        self.ai_backend = backend;
        save_string_to_defaults(&self.defaults, AI_BACKEND_KEY, encode_ai_backend(backend));
        true
    }

    /// Returns whether automatic quiet update checks are enabled (default `true`).
    pub(crate) const fn auto_updates(&self) -> bool {
        self.auto_updates
    }

    /// Updates and persists the automatic update-check preference.
    ///
    /// Returns `true` if the persisted value changed.
    pub(crate) fn set_auto_updates(&mut self, state: AppEnabled) -> bool {
        let enabled = state == AppEnabled::Enabled;
        if self.auto_updates == enabled {
            return false;
        }
        self.auto_updates = enabled;
        let ns_key = NSString::from_str(AUTO_UPDATES_KEY);
        self.defaults.setBool_forKey(enabled, &ns_key);
        true
    }

    /// Re-reads persisted preferences from `NSUserDefaults`.
    pub(crate) fn reload(&mut self) {
        self.enabled = load_from_defaults(&self.defaults, ENABLED_APPS_KEY);
        self.excluded_browser_hosts =
            load_hosts_from_defaults(&self.defaults, EXCLUDED_BROWSER_HOSTS_KEY);
        self.fix_panel_trigger_mode = load_trigger_mode(&self.defaults, FIX_PANEL_TRIGGER_MODE_KEY);
        self.ai_backend = load_ai_backend(&self.defaults, AI_BACKEND_KEY);
        self.auto_updates = load_auto_updates(&self.defaults, AUTO_UPDATES_KEY);
    }
}

pub(crate) fn decode_trigger_mode(raw: Option<&str>) -> FixPanelTriggerMode {
    raw.and_then(FixPanelTriggerMode::from_storage_key)
        .unwrap_or_default()
}

pub(crate) const fn encode_ai_backend(backend: Option<BackendKind>) -> &'static str {
    match backend {
        None => "none",
        Some(BackendKind::Claude) => "claude",
        Some(BackendKind::AppleIntelligence) => "apple_intelligence",
    }
}

pub(crate) fn decode_ai_backend(raw: Option<&str>) -> Option<BackendKind> {
    match raw.map(str::trim) {
        Some("claude") => Some(BackendKind::Claude),
        Some("apple_intelligence") => Some(BackendKind::AppleIntelligence),
        _ => None,
    }
}

fn load_auto_updates(defaults: &NSUserDefaults, key: &str) -> bool {
    let ns_key = NSString::from_str(key);
    if defaults.objectForKey(&ns_key).is_none() {
        true
    } else {
        defaults.boolForKey(&ns_key)
    }
}

fn load_string_from_defaults(defaults: &NSUserDefaults, key: &str) -> Option<String> {
    let ns_key = NSString::from_str(key);
    defaults
        .stringForKey(&ns_key)
        .map(|value| value.to_string())
}

fn save_string_to_defaults(defaults: &NSUserDefaults, key: &str, value: &str) {
    let ns_key = NSString::from_str(key);
    let ns_value = NSString::from_str(value);
    // SAFETY: `NSString` is a valid property-list value accepted by `NSUserDefaults`.
    unsafe { defaults.setObject_forKey(Some(&ns_value), &ns_key) };
}

fn load_trigger_mode(defaults: &NSUserDefaults, key: &str) -> FixPanelTriggerMode {
    let raw = load_string_from_defaults(defaults, key);
    decode_trigger_mode(raw.as_deref())
}

fn load_ai_backend(defaults: &NSUserDefaults, key: &str) -> Option<BackendKind> {
    let raw = load_string_from_defaults(defaults, key);
    decode_ai_backend(raw.as_deref())
}

fn normalize_bundle_id(bundle_id: &str) -> Option<&str> {
    let trimmed = bundle_id.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn load_from_defaults(defaults: &NSUserDefaults, key: &str) -> BTreeSet<String> {
    let ns_key = NSString::from_str(key);
    let Some(array) = defaults.stringArrayForKey(&ns_key) else {
        return BTreeSet::new();
    };
    normalize_loaded_ids(array.iter().map(|entry| entry.to_string()))
}

fn load_hosts_from_defaults(defaults: &NSUserDefaults, key: &str) -> BTreeSet<String> {
    let ns_key = NSString::from_str(key);
    let Some(array) = defaults.stringArrayForKey(&ns_key) else {
        return BTreeSet::new();
    };
    normalize_loaded_hosts(array.iter().map(|entry| entry.to_string()))
}

fn normalize_loaded_hosts(hosts: impl IntoIterator<Item = String>) -> BTreeSet<String> {
    hosts
        .into_iter()
        .filter_map(|host| normalize_browser_host(&host))
        .collect()
}

fn normalize_loaded_ids(ids: impl IntoIterator<Item = String>) -> BTreeSet<String> {
    ids.into_iter()
        .filter_map(|id| normalize_bundle_id(&id).map(str::to_owned))
        .collect()
}

fn save_to_defaults(defaults: &NSUserDefaults, key: &str, ids: &BTreeSet<String>) {
    let strings: Vec<Retained<NSString>> = ids.iter().map(|id| NSString::from_str(id)).collect();
    let refs: Vec<&NSString> = strings.iter().map(Retained::as_ref).collect();
    let array = NSArray::from_slice(&refs);
    let ns_key = NSString::from_str(key);
    // SAFETY: `NSArray<NSString>` is a valid property-list value accepted by `NSUserDefaults`.
    unsafe { defaults.setObject_forKey(Some(&array), &ns_key) };
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use objc2_foundation::{NSString, NSUserDefaults};

    use super::{
        AppEnabled, AppPrefs, FixPanelTriggerMode, decode_ai_backend, decode_trigger_mode,
        encode_ai_backend, normalize_bundle_id, normalize_loaded_ids,
    };
    use crate::backend::BackendKind;

    static SUITE_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TestSuite {
        name: String,
    }

    impl TestSuite {
        fn new() -> Self {
            let seq = SUITE_COUNTER.fetch_add(1, Ordering::Relaxed);
            let pid = std::process::id();
            Self {
                name: format!("com.slacker.tests.prefs.{pid}.{seq}"),
            }
        }

        fn open(&self) -> AppPrefs {
            AppPrefs::for_suite(&self.name).expect("suite NSUserDefaults should initialize")
        }
    }

    impl Drop for TestSuite {
        fn drop(&mut self) {
            let defaults = NSUserDefaults::standardUserDefaults();
            let name = NSString::from_str(&self.name);
            defaults.removePersistentDomainForName(&name);
        }
    }

    #[test]
    fn normalize_bundle_id_trims_and_rejects_blank() {
        assert_eq!(normalize_bundle_id(""), None);
        assert_eq!(normalize_bundle_id("   \t\n "), None);
        assert_eq!(
            normalize_bundle_id("  com.tinyspeck.slackmacgap "),
            Some("com.tinyspeck.slackmacgap")
        );
    }

    #[test]
    fn normalize_loaded_ids_deduplicates_and_drops_blanks() {
        let loaded = normalize_loaded_ids([
            String::from("com.b.app"),
            String::from("   "),
            String::from("com.a.app"),
            String::from("com.a.app "),
            String::new(),
        ]);
        let expected: Vec<&str> = loaded.iter().map(String::as_str).collect();
        assert_eq!(expected, vec!["com.a.app", "com.b.app"]);
    }

    #[test]
    fn toggles_and_persists_bundle_ids_in_user_defaults() {
        let suite = TestSuite::new();
        let mut prefs = suite.open();
        assert!(prefs.enabled_ids().is_empty());
        assert!(!prefs.is_enabled("com.tinyspeck.slackmacgap"));

        assert_eq!(
            prefs.toggle("com.tinyspeck.slackmacgap"),
            Some(AppEnabled::Enabled)
        );
        assert_eq!(prefs.toggle("com.apple.Notes"), Some(AppEnabled::Enabled));
        assert_eq!(prefs.toggle("   "), None);
        assert!(prefs.is_enabled("com.tinyspeck.slackmacgap"));

        // Re-open the same suite to confirm persistence across instances.
        let mut reloaded = suite.open();
        assert!(reloaded.is_enabled("com.tinyspeck.slackmacgap"));
        assert!(reloaded.is_enabled("com.apple.Notes"));
        assert_eq!(reloaded.enabled_ids().len(), 2);

        assert_eq!(
            reloaded.toggle("com.tinyspeck.slackmacgap"),
            Some(AppEnabled::Disabled)
        );
        prefs.reload();
        assert!(!prefs.is_enabled("com.tinyspeck.slackmacgap"));
        assert!(prefs.is_enabled("com.apple.Notes"));
    }

    #[test]
    fn set_enabled_reports_whether_state_changed() {
        let suite = TestSuite::new();
        let mut prefs = suite.open();

        assert!(prefs.set_enabled("com.apple.TextEdit", AppEnabled::Enabled));
        assert!(!prefs.set_enabled("com.apple.TextEdit", AppEnabled::Enabled));
        assert!(prefs.set_enabled("com.apple.TextEdit", AppEnabled::Disabled));
        assert!(!prefs.set_enabled("com.apple.TextEdit", AppEnabled::Disabled));
        assert!(!prefs.set_enabled("", AppEnabled::Enabled));
    }

    #[test]
    fn encodes_and_persists_trigger_mode_and_three_state_ai_backend() {
        assert_eq!(decode_trigger_mode(None), FixPanelTriggerMode::Hover);
        assert_eq!(
            decode_trigger_mode(Some("unknown")),
            FixPanelTriggerMode::Hover
        );
        assert_eq!(
            decode_trigger_mode(Some("right_click")),
            FixPanelTriggerMode::RightClick
        );
        assert_eq!(
            FixPanelTriggerMode::Hover.label(),
            "Show on mouse over",
            "hover trigger mode label"
        );
        assert_eq!(
            FixPanelTriggerMode::RightClick.label(),
            "Show on right click (does not move editor cursor)",
            "right-click trigger mode label"
        );

        assert_eq!(decode_ai_backend(None), None, "unset defaults to None");
        assert_eq!(decode_ai_backend(Some("none")), None);
        assert_eq!(decode_ai_backend(Some("bogus")), None);
        assert_eq!(decode_ai_backend(Some("claude")), Some(BackendKind::Claude));
        assert_eq!(
            decode_ai_backend(Some("apple_intelligence")),
            Some(BackendKind::AppleIntelligence)
        );
        assert_eq!(encode_ai_backend(None), "none");
        assert_eq!(encode_ai_backend(Some(BackendKind::Claude)), "claude");
        assert_eq!(
            encode_ai_backend(Some(BackendKind::AppleIntelligence)),
            "apple_intelligence"
        );

        let suite = TestSuite::new();
        let mut prefs = suite.open();
        assert_eq!(prefs.fix_panel_trigger_mode(), FixPanelTriggerMode::Hover);
        assert_eq!(prefs.ai_backend(), None);

        assert!(prefs.set_fix_panel_trigger_mode(FixPanelTriggerMode::RightClick));
        assert!(!prefs.set_fix_panel_trigger_mode(FixPanelTriggerMode::RightClick));
        assert!(prefs.set_ai_backend(Some(BackendKind::Claude)));
        assert!(!prefs.set_ai_backend(Some(BackendKind::Claude)));

        let mut reloaded = suite.open();
        assert_eq!(
            reloaded.fix_panel_trigger_mode(),
            FixPanelTriggerMode::RightClick
        );
        assert_eq!(reloaded.ai_backend(), Some(BackendKind::Claude));

        assert!(reloaded.set_ai_backend(None));
        prefs.reload();
        assert_eq!(prefs.ai_backend(), None);
    }

    #[test]
    fn auto_updates_defaults_to_true_and_persists() {
        let suite = TestSuite::new();
        let mut prefs = suite.open();
        assert!(prefs.auto_updates(), "auto updates should default to true");

        assert!(prefs.set_auto_updates(AppEnabled::Disabled));
        assert!(!prefs.set_auto_updates(AppEnabled::Disabled));

        let mut reloaded = suite.open();
        assert!(!reloaded.auto_updates(), "false preference should persist");
        assert!(reloaded.set_auto_updates(AppEnabled::Enabled));

        prefs.reload();
        assert!(prefs.auto_updates(), "reload should pick up true");
    }

    #[test]
    fn normalizes_deduplicates_and_persists_excluded_browser_hosts() {
        let loaded = super::normalize_loaded_hosts([
            String::from("WWW.Docs.Example.COM."),
            String::from("docs.example.com"),
            String::from("   "),
            String::from("github.com/invalid"),
            String::from("GitHub.com"),
        ]);
        let expected: Vec<&str> = loaded.iter().map(String::as_str).collect();
        assert_eq!(expected, vec!["docs.example.com", "github.com"]);

        let suite = TestSuite::new();
        let mut prefs = suite.open();
        assert!(prefs.excluded_browser_hosts().is_empty());
        assert!(!prefs.is_host_excluded("github.com"));

        assert_eq!(
            prefs.toggle_host_excluded("WWW.GitHub.com"),
            Some(AppEnabled::Disabled)
        );
        assert!(prefs.is_host_excluded("github.com"));
        assert!(prefs.is_host_excluded("www.github.com"));
        assert!(!prefs.is_host_excluded("api.github.com"));
        assert!(!prefs.set_host_enabled("github.com", AppEnabled::Disabled));
        assert_eq!(prefs.toggle_host_excluded("   "), None);
        assert!(!prefs.set_host_enabled("bad/host", AppEnabled::Disabled));

        let mut reloaded = suite.open();
        assert!(reloaded.is_host_excluded("github.com"));
        assert_eq!(reloaded.excluded_browser_hosts().len(), 1);
        assert_eq!(
            reloaded.toggle_host_excluded("github.com"),
            Some(AppEnabled::Enabled)
        );
        assert!(!reloaded.is_host_excluded("github.com"));

        prefs.reload();
        assert!(!prefs.is_host_excluded("github.com"));
        assert!(prefs.excluded_browser_hosts().is_empty());
    }
}
