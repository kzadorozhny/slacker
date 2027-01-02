//! `NSWorkspace` frontmost app lookup, `VoiceOver` status, primary display geometry,
//! and Electron/Chromium app detection.

use std::path::{Path, PathBuf};

use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplicationActivationPolicy, NSRunningApplication, NSScreen, NSWorkspace};
use objc2_foundation::NSString;

/// Bundle IDs of Chromium-based browsers that need `AXEnhancedUserInterface = true`
/// when enabled in Slacker.
const CHROMIUM_BROWSER_BUNDLE_IDS: &[&str] = &[
    "com.google.Chrome",
    "com.google.Chrome.beta",
    "com.google.Chrome.canary",
    "com.google.Chrome.dev",
    "company.thebrowser.Browser",
    "company.thebrowser.dia",
    "com.brave.Browser",
    "com.brave.Browser.beta",
    "com.brave.Browser.nightly",
    "com.microsoft.edgemac",
    "com.microsoft.edgemac.Beta",
    "com.microsoft.edgemac.Dev",
    "com.microsoft.edgemac.Canary",
    "com.vivaldi.Vivaldi",
    "com.operasoftware.Opera",
    "net.imput.helium",
    "org.chromium.Chromium",
];

/// Bundle IDs of `WebKit` browsers that expose web placeholder and text-marker semantics.
const WEBKIT_BROWSER_BUNDLE_IDS: &[&str] =
    &["com.apple.Safari", "com.apple.SafariTechnologyPreview"];

/// Returns `true` when `bundle_id` is a supported Safari or Chromium-based browser.
pub(crate) fn is_supported_browser_bundle(bundle_id: &str) -> bool {
    let trimmed = bundle_id.trim();
    CHROMIUM_BROWSER_BUNDLE_IDS.contains(&trimmed) || WEBKIT_BROWSER_BUNDLE_IDS.contains(&trimmed)
}

/// Snapshot of a running macOS application from `NSWorkspace`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RunningApp {
    pub(crate) pid: i32,
    pub(crate) bundle_id: String,
    pub(crate) localized_name: Option<String>,
    pub(crate) bundle_path: Option<PathBuf>,
}

/// Whether macOS `VoiceOver` is currently enabled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VoiceOverState {
    Active,
    Inactive,
}

/// Reads the current frontmost application via `NSWorkspace`.
///
/// System-wide `AXFocusedApplication` returned nothing in testing on Slack, so
/// frontmost lookup always goes through `NSWorkspace`.
pub(crate) fn frontmost_app() -> Option<RunningApp> {
    let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
    running_app_from_ns(&app)
}

/// Returns `true` when `bundle_id` is currently the frontmost application.
pub(crate) fn is_frontmost_bundle(bundle_id: &str) -> bool {
    frontmost_app().is_some_and(|app| app.bundle_id == bundle_id)
}

/// Lists all currently running regular macOS applications, excluding `exclude_bundle_id`,
/// deduplicated by bundle ID and sorted alphabetically by display name (case-insensitive).
pub(crate) fn running_regular_apps(exclude_bundle_id: Option<&str>) -> Vec<RunningApp> {
    let raw: Vec<RunningApp> = NSWorkspace::sharedWorkspace()
        .runningApplications()
        .iter()
        .filter(|app| app.activationPolicy() == NSApplicationActivationPolicy::Regular)
        .filter_map(|app| running_app_from_ns(&app))
        .collect();
    sort_and_dedup_regular_apps(raw, exclude_bundle_id)
}

fn sort_and_dedup_regular_apps(
    apps: Vec<RunningApp>,
    exclude_bundle_id: Option<&str>,
) -> Vec<RunningApp> {
    let excluded = exclude_bundle_id.map(str::trim).filter(|id| !id.is_empty());
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<RunningApp> = apps
        .into_iter()
        .filter(|app| {
            let id = app.bundle_id.trim();
            !id.is_empty() && excluded != Some(id) && seen.insert(id.to_owned())
        })
        .collect();
    out.sort_by(|a, b| {
        let name_a = app_sort_name(a);
        let name_b = app_sort_name(b);
        name_a
            .to_ascii_lowercase()
            .cmp(&name_b.to_ascii_lowercase())
            .then_with(|| a.bundle_id.cmp(&b.bundle_id))
    });
    out
}

fn app_sort_name(app: &RunningApp) -> &str {
    app.localized_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(&app.bundle_id)
}

/// Lists all currently running instances matching `bundle_id`.
#[expect(dead_code, reason = "kept for multi-instance workspace callers")]
pub(crate) fn running_apps_with_bundle_id(bundle_id: &str) -> Vec<RunningApp> {
    let id = NSString::from_str(bundle_id);
    NSRunningApplication::runningApplicationsWithBundleIdentifier(&id)
        .iter()
        .filter_map(|app| running_app_from_ns(&app))
        .collect()
}

fn running_app_from_ns(app: &NSRunningApplication) -> Option<RunningApp> {
    let bundle_id = app.bundleIdentifier()?.to_string();
    let localized_name = app.localizedName().map(|name| name.to_string());
    let bundle_path = app.bundleURL().and_then(|url| url.to_file_path());
    Some(RunningApp {
        pid: app.processIdentifier(),
        bundle_id,
        localized_name,
        bundle_path,
    })
}

/// Returns whether macOS `VoiceOver` is currently enabled.
pub(crate) fn is_voice_over_enabled() -> bool {
    NSWorkspace::sharedWorkspace().isVoiceOverEnabled()
}

/// Returns the current [`VoiceOverState`].
pub(crate) fn voice_over_state() -> VoiceOverState {
    if is_voice_over_enabled() {
        VoiceOverState::Active
    } else {
        VoiceOverState::Inactive
    }
}

/// Returns the height of the primary display (the screen anchored at origin `(0, 0)`).
///
/// Both CoreGraphics/AX coordinates and `AppKit` coordinates anchor relative to the
/// primary screen, regardless of which display holds the focused window.
pub(crate) fn primary_screen_height(mtm: MainThreadMarker) -> Option<f64> {
    let screens = NSScreen::screens(mtm);
    screens
        .firstObject()
        .map(|screen| screen.frame().size.height)
}

/// Returns `true` if `bundle_id` belongs to a known Chromium-based browser.
pub(crate) fn is_chromium_browser(bundle_id: &str) -> bool {
    CHROMIUM_BROWSER_BUNDLE_IDS.contains(&bundle_id)
}

/// Returns `true` if `bundle_id` belongs to a known `WebKit`-based browser.
pub(crate) fn is_webkit_browser(bundle_id: &str) -> bool {
    WEBKIT_BROWSER_BUNDLE_IDS.contains(&bundle_id)
}

/// Returns `true` if `app` is a Chromium browser, `WebKit` browser, or Electron app.
pub(crate) fn is_web_or_electron_app(app: &RunningApp) -> bool {
    is_chromium_browser(&app.bundle_id) || is_webkit_browser(&app.bundle_id) || is_electron_app(app)
}

/// Returns `true` if `bundle_path` looks like an Electron app bundle on disk.
pub(crate) fn is_electron_bundle(bundle_path: &Path) -> bool {
    bundle_path
        .join("Contents/Frameworks/Electron Framework.framework")
        .exists()
}

/// Returns `true` if `app` is an Electron application.
pub(crate) fn is_electron_app(app: &RunningApp) -> bool {
    app.bundle_path.as_deref().is_some_and(is_electron_bundle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn recognizes_chromium_browsers_and_rejects_others() {
        assert!(
            is_chromium_browser("com.google.Chrome"),
            "Chrome should match"
        );
        assert!(
            is_chromium_browser("company.thebrowser.Browser"),
            "Arc should match"
        );
        assert!(
            is_chromium_browser("com.brave.Browser"),
            "Brave should match"
        );
        assert!(
            !is_chromium_browser("com.tinyspeck.slackmacgap"),
            "Slack is Electron, not a Chromium browser"
        );
        assert!(
            !is_chromium_browser("com.apple.Safari"),
            "Safari is WebKit, not Chromium"
        );
        assert!(
            is_webkit_browser("com.apple.Safari"),
            "Safari should match WebKit browser list"
        );
        assert!(
            is_webkit_browser("com.apple.SafariTechnologyPreview"),
            "Safari Technology Preview should match WebKit browser list"
        );
        assert!(
            !is_webkit_browser("com.google.Chrome"),
            "Chrome is Chromium, not WebKit"
        );
        assert!(is_web_or_electron_app(&RunningApp {
            pid: 1,
            bundle_id: String::from("com.apple.Safari"),
            localized_name: None,
            bundle_path: None,
        }));
        assert!(is_web_or_electron_app(&RunningApp {
            pid: 2,
            bundle_id: String::from("com.google.Chrome"),
            localized_name: None,
            bundle_path: None,
        }));
        assert!(!is_web_or_electron_app(&RunningApp {
            pid: 3,
            bundle_id: String::from("com.apple.Notes"),
            localized_name: None,
            bundle_path: None,
        }));
    }

    #[test]
    fn detects_electron_framework_inside_app_bundle() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock should be after epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("slacker-electron-test-{nanos}"));
        let framework = root.join("Contents/Frameworks/Electron Framework.framework");
        fs::create_dir_all(&framework).expect("create fake Electron framework dir");

        assert!(
            is_electron_bundle(&root),
            "bundle with Electron Framework should match"
        );
        assert!(
            !is_electron_bundle(&root.join("Contents")),
            "directory without Electron Framework should not match"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn sorts_dedups_and_excludes_regular_apps() {
        let sample = vec![
            RunningApp {
                pid: 1,
                bundle_id: String::from("com.slacker.app"),
                localized_name: Some(String::from("Slacker")),
                bundle_path: None,
            },
            RunningApp {
                pid: 2,
                bundle_id: String::from("com.tinyspeck.slackmacgap"),
                localized_name: Some(String::from("Slack")),
                bundle_path: None,
            },
            RunningApp {
                pid: 3,
                bundle_id: String::from("com.apple.Notes"),
                localized_name: Some(String::from("notes")),
                bundle_path: None,
            },
            RunningApp {
                pid: 4,
                bundle_id: String::from("com.apple.Notes"),
                localized_name: Some(String::from("Notes Duplicate")),
                bundle_path: None,
            },
            RunningApp {
                pid: 5,
                bundle_id: String::from("com.example.Alpha"),
                localized_name: Some(String::from("  ")),
                bundle_path: None,
            },
        ];

        let sorted = sort_and_dedup_regular_apps(sample, Some("com.slacker.app"));
        let ids: Vec<&str> = sorted.iter().map(|a| a.bundle_id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "com.example.Alpha",
                "com.apple.Notes",
                "com.tinyspeck.slackmacgap",
            ]
        );
    }
}
