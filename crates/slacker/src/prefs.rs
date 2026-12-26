//! Persistence for Slacker's per-app opt-in list in `NSUserDefaults`.

use std::{collections::BTreeSet, fmt};

use objc2::rc::Retained;
use objc2_foundation::{NSArray, NSString, NSUserDefaults};

/// `NSUserDefaults` key storing the opted-in application bundle identifiers.
pub(crate) const ENABLED_APPS_KEY: &str = "enabledBundleIds";

/// Whether an application is opted in for Slacker checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AppEnabled {
    Enabled,
    Disabled,
}

impl AppEnabled {
    /// Returns the opposite opt-in state.
    pub(crate) const fn toggled(self) -> Self {
        match self {
            Self::Enabled => Self::Disabled,
            Self::Disabled => Self::Enabled,
        }
    }
}

/// Manages Slacker's opted-in application bundle IDs backed by `NSUserDefaults`.
pub(crate) struct AppPrefs {
    defaults: Retained<NSUserDefaults>,
    enabled: BTreeSet<String>,
}

impl fmt::Debug for AppPrefs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AppPrefs")
            .field("enabled", &self.enabled)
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
        Self { defaults, enabled }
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

    /// Re-reads the enabled bundle IDs from `NSUserDefaults`.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "wired into Settings sync in slacker-3gj")
    )]
    pub(crate) fn reload(&mut self) {
        self.enabled = load_from_defaults(&self.defaults, ENABLED_APPS_KEY);
    }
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

    use super::{AppEnabled, AppPrefs, normalize_bundle_id, normalize_loaded_ids};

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
}
