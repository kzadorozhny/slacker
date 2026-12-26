//! Per-instance Accessibility activation for Electron apps and Chromium browsers.
//!
//! - Electron apps receive `AXManualAccessibility = true` once per running instance
//!   and report [`ActivationState::Preparing`] until a text area is discovered.
//! - Enabled Chromium browsers receive `AXEnhancedUserInterface = true` only when it
//!   was not already enabled externally, and Slacker clears it on disable or quit
//!   unless `VoiceOver` is active.

use std::collections::{HashMap, HashSet};

use objc2_application_services::AXError as RawAxError;
use objc2_core_foundation::CFBoolean;

use crate::ax::element::{app_element, bool_attr, set_attr};
use crate::ax::workspace::{RunningApp, VoiceOverState, is_chromium_browser, is_electron_app};

/// Identifies a specific running application instance.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct AppInstance {
    pub(crate) pid: i32,
    pub(crate) bundle_id: String,
}

impl From<&RunningApp> for AppInstance {
    fn from(app: &RunningApp) -> Self {
        Self {
            pid: app.pid,
            bundle_id: app.bundle_id.clone(),
        }
    }
}

/// Activation state for an enabled app instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ActivationState {
    /// Ready for Accessibility reads/writes.
    Ready,
    /// `AXManualAccessibility` was set on an Electron instance; waiting for its text area.
    Preparing,
    /// Setting the Accessibility flag failed.
    Failed,
}

/// Whether an app's text area has appeared after Electron activation.
#[cfg_attr(not(test), expect(dead_code, reason = "used by activation unit tests"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TextAreaPresence {
    Present,
    Absent,
}

/// Current state of a boolean Accessibility flag before Slacker touches it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FlagValue {
    Enabled,
    Disabled,
    Absent,
    Unsupported,
}

/// Kind of app requiring special AX activation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AppKind {
    Electron,
    ChromiumBrowser,
    Native,
}

fn classify_app(app: &RunningApp) -> AppKind {
    if is_electron_app(app) {
        AppKind::Electron
    } else if is_chromium_browser(&app.bundle_id) {
        AppKind::ChromiumBrowser
    } else {
        AppKind::Native
    }
}

/// Target value when writing a boolean Accessibility flag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FlagTarget {
    Enabled,
    Disabled,
}

impl FlagTarget {
    fn as_bool(self) -> bool {
        matches!(self, Self::Enabled)
    }
}

/// Backend operations abstracted only for unit testing the state machine in this module.
trait FlagBackend {
    fn read_enhanced_ui(&mut self, instance: &AppInstance) -> FlagValue;
    fn write_enhanced_ui(
        &mut self,
        instance: &AppInstance,
        target: FlagTarget,
    ) -> Result<(), RawAxError>;
    fn write_manual_accessibility(&mut self, instance: &AppInstance) -> Result<(), RawAxError>;
}

struct LiveAxBackend;

impl FlagBackend for LiveAxBackend {
    fn read_enhanced_ui(&mut self, instance: &AppInstance) -> FlagValue {
        let app = app_element(instance.pid);
        match bool_attr(&app, "AXEnhancedUserInterface") {
            Ok(true) => FlagValue::Enabled,
            Ok(false) => FlagValue::Disabled,
            Err(RawAxError::AttributeUnsupported | RawAxError::NotImplemented) => {
                FlagValue::Unsupported
            }
            Err(_) => FlagValue::Absent,
        }
    }

    fn write_enhanced_ui(
        &mut self,
        instance: &AppInstance,
        target: FlagTarget,
    ) -> Result<(), RawAxError> {
        let app = app_element(instance.pid);
        let status = set_attr(
            &app,
            "AXEnhancedUserInterface",
            CFBoolean::new(target.as_bool()),
        );
        if status == RawAxError::Success {
            Ok(())
        } else {
            Err(status)
        }
    }

    fn write_manual_accessibility(&mut self, instance: &AppInstance) -> Result<(), RawAxError> {
        let app = app_element(instance.pid);
        let status = set_attr(&app, "AXManualAccessibility", CFBoolean::new(true));
        if status == RawAxError::Success {
            Ok(())
        } else {
            Err(status)
        }
    }
}

/// Tracks per-instance Electron `AXManualAccessibility` and Slacker-owned Chromium
/// `AXEnhancedUserInterface` flags.
#[derive(Debug, Default)]
pub(crate) struct AppActivation {
    electron_states: HashMap<AppInstance, ActivationState>,
    chromium_owned: HashSet<AppInstance>,
}

impl AppActivation {
    /// Creates an empty activation tracker.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Prepares an enabled running app instance once per process lifetime.
    pub(crate) fn prepare_app(&mut self, app: &RunningApp) -> ActivationState {
        let kind = classify_app(app);
        self.prepare_with(app, kind, &mut LiveAxBackend)
    }

    /// Returns the tracked Electron state for `instance`, if any.
    #[cfg_attr(not(test), expect(dead_code, reason = "used by activation unit tests"))]
    pub(crate) fn electron_state(&self, instance: &AppInstance) -> Option<ActivationState> {
        self.electron_states.get(instance).copied()
    }

    /// Updates an Electron instance's state based on whether its text area is visible.
    #[cfg_attr(not(test), expect(dead_code, reason = "used by activation unit tests"))]
    pub(crate) fn refresh_electron_state(
        &mut self,
        instance: &AppInstance,
        presence: TextAreaPresence,
    ) -> Option<ActivationState> {
        let state = self.electron_states.get_mut(instance)?;
        if presence == TextAreaPresence::Present {
            *state = ActivationState::Ready;
        }
        Some(*state)
    }

    /// Returns `true` if Slacker enabled `AXEnhancedUserInterface` on `instance`.
    #[cfg_attr(not(test), expect(dead_code, reason = "used by activation unit tests"))]
    pub(crate) fn owns_enhanced_ui(&self, instance: &AppInstance) -> bool {
        self.chromium_owned.contains(instance)
    }

    /// Clears tracking (and Chromium `AXEnhancedUserInterface` when Slacker turned it on
    /// and `VoiceOver` is inactive) for all running instances of `bundle_id`.
    pub(crate) fn disable_bundle(&mut self, bundle_id: &str, voice_over: VoiceOverState) {
        self.disable_bundle_with(bundle_id, voice_over, &mut LiveAxBackend);
    }

    /// Clears Chromium `AXEnhancedUserInterface` on every instance Slacker enabled,
    /// unless `VoiceOver` is active. Call before Slacker quits.
    pub(crate) fn cleanup_all(&mut self, voice_over: VoiceOverState) {
        self.cleanup_all_with(voice_over, &mut LiveAxBackend);
    }

    /// Drops records for PIDs that are no longer running.
    #[cfg_attr(not(test), expect(dead_code, reason = "used by activation unit tests"))]
    pub(crate) fn prune_exited(&mut self, live_pids: &HashSet<i32>) {
        self.electron_states
            .retain(|instance, _| live_pids.contains(&instance.pid));
        self.chromium_owned
            .retain(|instance| live_pids.contains(&instance.pid));
    }

    fn prepare_with(
        &mut self,
        app: &RunningApp,
        kind: AppKind,
        backend: &mut dyn FlagBackend,
    ) -> ActivationState {
        let instance = AppInstance::from(app);
        match kind {
            AppKind::Native => ActivationState::Ready,
            AppKind::Electron => {
                if let Some(&state) = self.electron_states.get(&instance) {
                    return state;
                }
                match backend.write_manual_accessibility(&instance) {
                    Ok(()) => {
                        self.electron_states
                            .insert(instance, ActivationState::Preparing);
                        ActivationState::Preparing
                    }
                    Err(_) => ActivationState::Failed,
                }
            }
            AppKind::ChromiumBrowser => {
                if self.chromium_owned.contains(&instance) {
                    return ActivationState::Ready;
                }
                match backend.read_enhanced_ui(&instance) {
                    FlagValue::Enabled => ActivationState::Ready,
                    FlagValue::Unsupported => ActivationState::Failed,
                    FlagValue::Disabled | FlagValue::Absent => {
                        match backend.write_enhanced_ui(&instance, FlagTarget::Enabled) {
                            Ok(()) => {
                                self.chromium_owned.insert(instance);
                                ActivationState::Ready
                            }
                            Err(_) => ActivationState::Failed,
                        }
                    }
                }
            }
        }
    }

    fn disable_bundle_with(
        &mut self,
        bundle_id: &str,
        voice_over: VoiceOverState,
        backend: &mut dyn FlagBackend,
    ) {
        self.electron_states
            .retain(|instance, _| instance.bundle_id != bundle_id);
        let to_release: Vec<AppInstance> = self
            .chromium_owned
            .iter()
            .filter(|instance| instance.bundle_id == bundle_id)
            .cloned()
            .collect();
        for instance in to_release {
            self.chromium_owned.remove(&instance);
            if voice_over == VoiceOverState::Inactive {
                let _ = backend.write_enhanced_ui(&instance, FlagTarget::Disabled);
            }
        }
    }

    fn cleanup_all_with(&mut self, voice_over: VoiceOverState, backend: &mut dyn FlagBackend) {
        self.electron_states.clear();
        let to_release: Vec<AppInstance> = self.chromium_owned.drain().collect();
        if voice_over == VoiceOverState::Active {
            return;
        }
        for instance in to_release {
            let _ = backend.write_enhanced_ui(&instance, FlagTarget::Disabled);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeBackend {
        enhanced_state: HashMap<AppInstance, FlagValue>,
        enhanced_writes: Vec<(AppInstance, FlagTarget)>,
        manual_writes: Vec<AppInstance>,
        fail_writes: bool,
    }

    impl FakeBackend {
        fn new() -> Self {
            Self {
                enhanced_state: HashMap::new(),
                enhanced_writes: Vec::new(),
                manual_writes: Vec::new(),
                fail_writes: false,
            }
        }
    }

    impl FlagBackend for FakeBackend {
        fn read_enhanced_ui(&mut self, instance: &AppInstance) -> FlagValue {
            self.enhanced_state
                .get(instance)
                .copied()
                .unwrap_or(FlagValue::Disabled)
        }

        fn write_enhanced_ui(
            &mut self,
            instance: &AppInstance,
            target: FlagTarget,
        ) -> Result<(), RawAxError> {
            if self.fail_writes {
                return Err(RawAxError::Failure);
            }
            self.enhanced_writes.push((instance.clone(), target));
            self.enhanced_state.insert(
                instance.clone(),
                match target {
                    FlagTarget::Enabled => FlagValue::Enabled,
                    FlagTarget::Disabled => FlagValue::Disabled,
                },
            );
            Ok(())
        }

        fn write_manual_accessibility(&mut self, instance: &AppInstance) -> Result<(), RawAxError> {
            if self.fail_writes {
                return Err(RawAxError::Failure);
            }
            self.manual_writes.push(instance.clone());
            Ok(())
        }
    }

    fn running(pid: i32, bundle_id: &str) -> RunningApp {
        RunningApp {
            pid,
            bundle_id: bundle_id.to_owned(),
            localized_name: None,
            bundle_path: None,
        }
    }

    #[test]
    fn electron_sets_manual_ax_once_and_transitions_preparing_to_ready() {
        let mut tracker = AppActivation::new();
        let mut backend = FakeBackend::new();
        let slack = running(42, "com.tinyspeck.slackmacgap");
        let inst = AppInstance::from(&slack);

        assert_eq!(
            tracker.prepare_with(&slack, AppKind::Electron, &mut backend),
            ActivationState::Preparing
        );
        assert_eq!(backend.manual_writes.len(), 1, "should set once");

        assert_eq!(
            tracker.prepare_with(&slack, AppKind::Electron, &mut backend),
            ActivationState::Preparing
        );
        assert_eq!(
            backend.manual_writes.len(),
            1,
            "should not re-set on repeat"
        );

        assert_eq!(
            tracker.refresh_electron_state(&inst, TextAreaPresence::Absent),
            Some(ActivationState::Preparing)
        );
        assert_eq!(
            tracker.refresh_electron_state(&inst, TextAreaPresence::Present),
            Some(ActivationState::Ready)
        );
        assert_eq!(
            tracker.prepare_with(&slack, AppKind::Electron, &mut backend),
            ActivationState::Ready
        );
    }

    #[test]
    fn chromium_enables_only_when_not_already_enabled_and_clears_on_disable() {
        let mut tracker = AppActivation::new();
        let mut backend = FakeBackend::new();
        let chrome = running(100, "com.google.Chrome");
        let chrome_inst = AppInstance::from(&chrome);

        assert_eq!(
            tracker.prepare_with(&chrome, AppKind::ChromiumBrowser, &mut backend),
            ActivationState::Ready
        );
        assert!(tracker.owns_enhanced_ui(&chrome_inst));
        assert_eq!(
            backend.enhanced_writes,
            vec![(chrome_inst.clone(), FlagTarget::Enabled)]
        );

        tracker.disable_bundle_with("com.google.Chrome", VoiceOverState::Inactive, &mut backend);
        assert!(!tracker.owns_enhanced_ui(&chrome_inst));
        assert_eq!(
            backend.enhanced_writes,
            vec![
                (chrome_inst.clone(), FlagTarget::Enabled),
                (chrome_inst, FlagTarget::Disabled)
            ]
        );
    }

    #[test]
    fn chromium_does_not_own_or_clear_externally_enabled_flag() {
        let mut tracker = AppActivation::new();
        let mut backend = FakeBackend::new();
        let chrome = running(101, "com.google.Chrome");
        let chrome_inst = AppInstance::from(&chrome);
        backend
            .enhanced_state
            .insert(chrome_inst.clone(), FlagValue::Enabled);

        assert_eq!(
            tracker.prepare_with(&chrome, AppKind::ChromiumBrowser, &mut backend),
            ActivationState::Ready
        );
        assert!(!tracker.owns_enhanced_ui(&chrome_inst));
        assert!(
            backend.enhanced_writes.is_empty(),
            "should not write when already true"
        );

        tracker.cleanup_all_with(VoiceOverState::Inactive, &mut backend);
        assert!(
            backend.enhanced_writes.is_empty(),
            "should never clear a flag Slacker did not enable"
        );
    }

    #[test]
    fn cleanup_and_disable_preserve_enhanced_ui_when_voice_over_is_active() {
        let mut tracker = AppActivation::new();
        let mut backend = FakeBackend::new();
        let chrome = running(200, "com.google.Chrome");
        let arc = running(201, "company.thebrowser.Browser");
        let chrome_inst = AppInstance::from(&chrome);
        let arc_inst = AppInstance::from(&arc);

        tracker.prepare_with(&chrome, AppKind::ChromiumBrowser, &mut backend);
        tracker.prepare_with(&arc, AppKind::ChromiumBrowser, &mut backend);
        backend.enhanced_writes.clear();

        tracker.disable_bundle_with("com.google.Chrome", VoiceOverState::Active, &mut backend);
        assert!(!tracker.owns_enhanced_ui(&chrome_inst));
        assert!(
            backend.enhanced_writes.is_empty(),
            "must not clear on disable while VoiceOver is active"
        );

        tracker.cleanup_all_with(VoiceOverState::Active, &mut backend);
        assert!(!tracker.owns_enhanced_ui(&arc_inst));
        assert!(
            backend.enhanced_writes.is_empty(),
            "must not clear on quit while VoiceOver is active"
        );
    }

    #[test]
    fn electron_retries_after_transient_failure_and_caches_success() {
        let mut tracker = AppActivation::new();
        let mut backend = FakeBackend::new();
        backend.fail_writes = true;
        let slack = running(43, "com.tinyspeck.slackmacgap");

        assert_eq!(
            tracker.prepare_with(&slack, AppKind::Electron, &mut backend),
            ActivationState::Failed
        );
        assert_eq!(tracker.electron_state(&AppInstance::from(&slack)), None);

        backend.fail_writes = false;
        assert_eq!(
            tracker.prepare_with(&slack, AppKind::Electron, &mut backend),
            ActivationState::Preparing
        );
        assert_eq!(backend.manual_writes.len(), 1);
    }

    #[test]
    fn prune_exited_drops_stale_pids() {
        let mut tracker = AppActivation::new();
        let mut backend = FakeBackend::new();
        let slack = running(300, "com.tinyspeck.slackmacgap");
        let chrome = running(301, "com.google.Chrome");
        tracker.prepare_with(&slack, AppKind::Electron, &mut backend);
        tracker.prepare_with(&chrome, AppKind::ChromiumBrowser, &mut backend);

        let live = HashSet::from([301]);
        tracker.prune_exited(&live);

        assert_eq!(tracker.electron_state(&AppInstance::from(&slack)), None);
        assert!(tracker.owns_enhanced_ui(&AppInstance::from(&chrome)));
    }
}
