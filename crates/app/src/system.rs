//! Shared macOS system helpers for System Settings shortcuts, TCC reset, and
//! Launch at Login via `SMAppService.mainApp`.
//!
//! Used by the menu bar Accessibility shortcut and reusable by Settings panes
//! (`slacker-mbu` General pane and `slacker-3gj` Apps & Permissions pane).

use std::{fmt, process::Command};

use objc2::{
    msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject},
};
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSBundle, NSError, NSString, NSURL};

/// System Settings deep link for Privacy & Security → Accessibility.
pub(crate) const ACCESSIBILITY_SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";
/// System Settings deep link for Apple Intelligence & Siri.
pub(crate) const APPLE_INTELLIGENCE_SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.Siri-Settings.extension";

/// Required URL scheme prefix for System Settings deep links.
const SYSTEM_SETTINGS_URL_PREFIX: &str = "x-apple.systempreferences:";

/// Absolute path to macOS's `tccutil` utility.
#[expect(dead_code, reason = "consumed by slacker-mbu / slacker-3gj")]
const TCCUTIL_PATH: &str = "/usr/bin/tccutil";

/// Raw `SMAppServiceStatus` values from `ServiceManagement/SMAppService.h` (macOS 13+).
const SM_APP_SERVICE_STATUS_NOT_REGISTERED: isize = 0;
const SM_APP_SERVICE_STATUS_ENABLED: isize = 1;
const SM_APP_SERVICE_STATUS_REQUIRES_APPROVAL: isize = 2;
const SM_APP_SERVICE_STATUS_NOT_FOUND: isize = 3;

// Force-link `ServiceManagement.framework` so `AnyClass::get(c"SMAppService")`
// resolves at runtime on macOS 13+ without pulling in an external binding crate.
// `ServiceManagement.framework` itself has existed since macOS 10.6; the
// `SMAppService` class is looked up dynamically so older OS versions degrade
// cleanly to `SystemError::ServiceManagementUnavailable`.
#[link(name = "ServiceManagement", kind = "framework")]
unsafe extern "C" {}

/// Registration status reported by `SMAppService.mainApp`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "consumed by slacker-mbu / slacker-3gj")
)]
pub(crate) enum LaunchAtLoginStatus {
    /// Not registered, or unregistered after prior registration.
    NotRegistered,
    /// Registered and eligible to launch at login.
    Enabled,
    /// Registered, but user approval is required in System Settings → Login Items.
    RequiresApproval,
    /// `ServiceManagement` reported no such service could be found.
    NotFound,
    /// macOS returned an unrecognized `SMAppServiceStatus` value.
    Unknown(isize),
}

impl LaunchAtLoginStatus {
    /// Returns `true` when Slacker is registered and eligible to launch at login.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "consumed by slacker-mbu / slacker-3gj")
    )]
    pub(crate) const fn is_enabled(self) -> bool {
        matches!(self, Self::Enabled)
    }

    /// Returns `true` when the user must approve Launch at Login in System Settings.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "consumed by slacker-mbu / slacker-3gj")
    )]
    pub(crate) const fn requires_approval(self) -> bool {
        matches!(self, Self::RequiresApproval)
    }

    /// Short human-readable label for Settings UI display.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "consumed by slacker-mbu / slacker-3gj")
    )]
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::NotRegistered => "Off",
            Self::Enabled => "Enabled",
            Self::RequiresApproval => "Requires approval in System Settings",
            Self::NotFound => "Unavailable",
            Self::Unknown(_) => "Unknown",
        }
    }
}

/// Errors returned by shared macOS system helpers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SystemError {
    /// The System Settings URL string was empty, malformed, or used an unexpected scheme.
    InvalidUrl(String),
    /// `NSWorkspace` could not open the System Settings URL.
    OpenUrlFailed { url: String },
    /// A bundle identifier supplied to `tccutil` was empty or invalid.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "consumed by slacker-mbu / slacker-3gj")
    )]
    InvalidBundleId(String),
    /// Spawning `/usr/bin/tccutil` failed.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "consumed by slacker-mbu / slacker-3gj")
    )]
    TccResetSpawn { source: String },
    /// `/usr/bin/tccutil` exited with a non-zero status.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "consumed by slacker-mbu / slacker-3gj")
    )]
    TccResetFailed {
        bundle_id: String,
        code: Option<i32>,
        detail: String,
    },
    /// `SMAppService` is unavailable on this macOS version or returned a null main-app service.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "consumed by slacker-mbu / slacker-3gj")
    )]
    ServiceManagementUnavailable,
    /// `SMAppService` failed to register or unregister the main app.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "consumed by slacker-mbu / slacker-3gj")
    )]
    LaunchAtLogin {
        action: &'static str,
        domain: String,
        code: isize,
        message: String,
    },
}

impl fmt::Display for SystemError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUrl(url) => write!(f, "invalid System Settings URL: {url:?}"),
            Self::OpenUrlFailed { url } => {
                write!(f, "failed to open System Settings URL: {url}")
            }
            Self::InvalidBundleId(id) => write!(f, "invalid bundle identifier: {id:?}"),
            Self::TccResetSpawn { source } => {
                write!(f, "failed to launch tccutil: {source}")
            }
            Self::TccResetFailed {
                bundle_id,
                code,
                detail,
            } => match code {
                Some(code) => {
                    write!(
                        f,
                        "tccutil reset Accessibility {bundle_id} failed (exit {code}): {detail}"
                    )
                }
                None => {
                    write!(
                        f,
                        "tccutil reset Accessibility {bundle_id} terminated unexpectedly: {detail}"
                    )
                }
            },
            Self::ServiceManagementUnavailable => {
                f.write_str("SMAppService is unavailable on this macOS version")
            }
            Self::LaunchAtLogin {
                action,
                domain,
                code,
                message,
            } => write!(
                f,
                "failed to {action} Launch at Login ({domain} {code}): {message}"
            ),
        }
    }
}

impl std::error::Error for SystemError {}

/// Returns the current main bundle identifier, trimmed, if non-empty.
pub(crate) fn current_bundle_id() -> Option<String> {
    let raw = NSBundle::mainBundle().bundleIdentifier()?.to_string();
    normalize_bundle_id(&raw).map(str::to_owned)
}

/// Opens macOS System Settings to Privacy & Security → Accessibility.
///
/// # Errors
///
/// Returns [`SystemError`] if the URL is invalid or `NSWorkspace` fails to open it.
pub(crate) fn open_accessibility_settings() -> Result<(), SystemError> {
    open_system_settings_url(ACCESSIBILITY_SETTINGS_URL)
}

/// Opens macOS System Settings to Apple Intelligence & Siri.
///
/// # Errors
///
/// Returns [`SystemError`] if the URL is invalid or `NSWorkspace` fails to open it.
pub(crate) fn open_apple_intelligence_settings() -> Result<(), SystemError> {
    open_system_settings_url(APPLE_INTELLIGENCE_SETTINGS_URL)
}

/// Opens System Settings using a validated `x-apple.systempreferences:` URL via `NSWorkspace`.
fn open_system_settings_url(raw: &str) -> Result<(), SystemError> {
    let validated = validate_system_settings_url(raw)?;
    let ns_string = NSString::from_str(validated);
    let url = NSURL::URLWithString(&ns_string)
        .ok_or_else(|| SystemError::InvalidUrl(validated.to_owned()))?;
    let opened = NSWorkspace::sharedWorkspace().openURL(&url);
    if opened {
        Ok(())
    } else {
        Err(SystemError::OpenUrlFailed {
            url: validated.to_owned(),
        })
    }
}

/// Resets Accessibility permission for `bundle_id` via `/usr/bin/tccutil`.
///
/// # Errors
///
/// Returns [`SystemError`] if `bundle_id` is empty/malformed, `tccutil` fails to
/// launch, or `tccutil` exits with a non-zero status.
#[expect(dead_code, reason = "consumed by slacker-mbu / slacker-3gj")]
pub(crate) fn reset_accessibility_permission(bundle_id: &str) -> Result<(), SystemError> {
    let args = tcc_reset_command_args(bundle_id)?;
    let [_, _, ref normalized] = args;
    let output = Command::new(TCCUTIL_PATH)
        .args(&args)
        .output()
        .map_err(|err| SystemError::TccResetSpawn {
            source: err.to_string(),
        })?;
    let exit = if output.status.success() {
        TccExit::Succeeded
    } else {
        TccExit::Failed {
            code: output.status.code(),
        }
    };
    check_tcc_output(normalized, exit, &output.stderr, &output.stdout)
}

/// Queries the current Launch at Login status from `SMAppService.mainApp`.
///
/// # Errors
///
/// Returns [`SystemError::ServiceManagementUnavailable`] if `SMAppService` is
/// unavailable on this macOS version or returns a null service object.
#[expect(dead_code, reason = "consumed by slacker-mbu / slacker-3gj")]
pub(crate) fn launch_at_login_status() -> Result<LaunchAtLoginStatus, SystemError> {
    let service = main_app_service()?;
    Ok(service_status(&service))
}

/// Registers the main app for Launch at Login via `SMAppService.mainApp` and
/// returns the resulting status (which may be [`LaunchAtLoginStatus::RequiresApproval`]).
///
/// # Errors
///
/// Returns [`SystemError`] if `SMAppService` is unavailable or registration fails.
#[expect(dead_code, reason = "consumed by slacker-mbu / slacker-3gj")]
pub(crate) fn register_launch_at_login() -> Result<LaunchAtLoginStatus, SystemError> {
    let service = main_app_service()?;
    // SAFETY:
    // - `service` was returned by `+[SMAppService mainAppService]` (macOS 13+),
    //   which guarantees `- (BOOL)registerAndReturnError:(NSError **)error`.
    // - Passing `_` lets `objc2` allocate the `__autoreleasing` error slot, check
    //   the `BOOL` return value, and retain the `NSError` on failure.
    let result: Result<(), Retained<NSError>> =
        unsafe { msg_send![&service, registerAndReturnError: _] };
    result.map_err(|err| map_ns_error("register", &err))?;
    Ok(service_status(&service))
}

/// Unregisters the main app from Launch at Login via `SMAppService.mainApp` and
/// returns the resulting status.
///
/// # Errors
///
/// Returns [`SystemError`] if `SMAppService` is unavailable or unregistration fails.
#[expect(dead_code, reason = "consumed by slacker-mbu / slacker-3gj")]
pub(crate) fn unregister_launch_at_login() -> Result<LaunchAtLoginStatus, SystemError> {
    let service = main_app_service()?;
    // SAFETY:
    // - `service` was returned by `+[SMAppService mainAppService]` (macOS 13+),
    //   which guarantees `- (BOOL)unregisterAndReturnError:(NSError **)error`.
    // - Passing `_` lets `objc2` allocate the `__autoreleasing` error slot, check
    //   the `BOOL` return value, and retain the `NSError` on failure.
    let result: Result<(), Retained<NSError>> =
        unsafe { msg_send![&service, unregisterAndReturnError: _] };
    result.map_err(|err| map_ns_error("unregister", &err))?;
    Ok(service_status(&service))
}

/// Opens System Settings directly to Login Items via
/// `+[SMAppService openSystemSettingsLoginItems]`.
///
/// # Errors
///
/// Returns [`SystemError::ServiceManagementUnavailable`] if `SMAppService` is
/// unavailable on this macOS version.
#[expect(dead_code, reason = "consumed by slacker-mbu / slacker-3gj")]
pub(crate) fn open_login_items_settings() -> Result<(), SystemError> {
    let cls = sm_app_service_class()?;
    // SAFETY:
    // - `cls` is the `SMAppService` class object (verified present, macOS 13+),
    //   which declares `+ (void)openSystemSettingsLoginItems`.
    // - The method takes no arguments and returns no object (`void`).
    let (): () = unsafe { msg_send![cls, openSystemSettingsLoginItems] };
    Ok(())
}

#[expect(dead_code, reason = "consumed by slacker-mbu / slacker-3gj")]
fn sm_app_service_class() -> Result<&'static AnyClass, SystemError> {
    AnyClass::get(c"SMAppService").ok_or(SystemError::ServiceManagementUnavailable)
}

#[expect(dead_code, reason = "consumed by slacker-mbu / slacker-3gj")]
fn main_app_service() -> Result<Retained<AnyObject>, SystemError> {
    let cls = sm_app_service_class()?;
    // SAFETY:
    // - `cls` is the `SMAppService` class object (verified present, macOS 13+),
    //   which declares `@property (class, readonly) SMAppService *mainAppService`.
    // - `mainAppService` returns an unowned/autoreleased `SMAppService *` under
    //   standard Objective-C naming conventions; `msg_send!` returning
    //   `Option<Retained<AnyObject>>` retains it safely and handles unexpected nil.
    let service: Option<Retained<AnyObject>> = unsafe { msg_send![cls, mainAppService] };
    service.ok_or(SystemError::ServiceManagementUnavailable)
}

#[expect(dead_code, reason = "consumed by slacker-mbu / slacker-3gj")]
fn service_status(service: &AnyObject) -> LaunchAtLoginStatus {
    // SAFETY:
    // - `service` was returned by `+[SMAppService mainAppService]` (macOS 13+),
    //   which declares `@property (readonly) SMAppServiceStatus status`.
    // - `SMAppServiceStatus` is `NS_ENUM(NSInteger, SMAppServiceStatus)`, which
    //   matches `isize` on 64-bit Apple platforms and transfers no ownership.
    let raw: isize = unsafe { msg_send![service, status] };
    map_sm_status(raw)
}

#[expect(dead_code, reason = "consumed by slacker-mbu / slacker-3gj")]
fn map_ns_error(action: &'static str, err: &NSError) -> SystemError {
    let domain = err.domain().to_string();
    let code = err.code();
    let description = err.localizedDescription().to_string();
    build_launch_at_login_error(action, &domain, code, &description)
}

fn normalize_bundle_id(bundle_id: &str) -> Option<&str> {
    let trimmed = bundle_id.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn validate_system_settings_url(raw: &str) -> Result<&str, SystemError> {
    let trimmed = raw.trim();
    let is_valid = trimmed.starts_with(SYSTEM_SETTINGS_URL_PREFIX)
        && trimmed.len() > SYSTEM_SETTINGS_URL_PREFIX.len()
        && !trimmed
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control());
    if is_valid {
        Ok(trimmed)
    } else {
        Err(SystemError::InvalidUrl(raw.to_owned()))
    }
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "consumed by slacker-mbu / slacker-3gj")
)]
fn tcc_reset_command_args(bundle_id: &str) -> Result<[String; 3], SystemError> {
    if bundle_id.chars().any(char::is_control) {
        return Err(SystemError::InvalidBundleId(bundle_id.to_owned()));
    }
    let Some(trimmed) = normalize_bundle_id(bundle_id) else {
        return Err(SystemError::InvalidBundleId(bundle_id.to_owned()));
    };
    if trimmed.starts_with('-') || trimmed.chars().any(char::is_whitespace) {
        return Err(SystemError::InvalidBundleId(bundle_id.to_owned()));
    }
    Ok([
        String::from("reset"),
        String::from("Accessibility"),
        trimmed.to_owned(),
    ])
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "consumed by slacker-mbu / slacker-3gj")
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TccExit {
    Succeeded,
    Failed { code: Option<i32> },
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "consumed by slacker-mbu / slacker-3gj")
)]
fn check_tcc_output(
    bundle_id: &str,
    exit: TccExit,
    stderr: &[u8],
    stdout: &[u8],
) -> Result<(), SystemError> {
    let code = match exit {
        TccExit::Succeeded => return Ok(()),
        TccExit::Failed { code } => code,
    };
    let stderr_text = String::from_utf8_lossy(stderr);
    let stdout_text = String::from_utf8_lossy(stdout);
    let detail = if !stderr_text.trim().is_empty() {
        stderr_text.trim().to_owned()
    } else if !stdout_text.trim().is_empty() {
        stdout_text.trim().to_owned()
    } else {
        String::from("tccutil exited with non-zero status")
    };
    Err(SystemError::TccResetFailed {
        bundle_id: bundle_id.to_owned(),
        code,
        detail,
    })
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "consumed by slacker-mbu / slacker-3gj")
)]
const fn map_sm_status(raw: isize) -> LaunchAtLoginStatus {
    match raw {
        SM_APP_SERVICE_STATUS_NOT_REGISTERED => LaunchAtLoginStatus::NotRegistered,
        SM_APP_SERVICE_STATUS_ENABLED => LaunchAtLoginStatus::Enabled,
        SM_APP_SERVICE_STATUS_REQUIRES_APPROVAL => LaunchAtLoginStatus::RequiresApproval,
        SM_APP_SERVICE_STATUS_NOT_FOUND => LaunchAtLoginStatus::NotFound,
        other => LaunchAtLoginStatus::Unknown(other),
    }
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "consumed by slacker-mbu / slacker-3gj")
)]
fn build_launch_at_login_error(
    action: &'static str,
    domain: &str,
    code: isize,
    description: &str,
) -> SystemError {
    let trimmed_domain = domain.trim();
    let trimmed_message = description.trim();
    SystemError::LaunchAtLogin {
        action,
        domain: if trimmed_domain.is_empty() {
            String::from("SMAppService")
        } else {
            trimmed_domain.to_owned()
        },
        code,
        message: if trimmed_message.is_empty() {
            String::from("ServiceManagement error")
        } else {
            trimmed_message.to_owned()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ACCESSIBILITY_SETTINGS_URL, APPLE_INTELLIGENCE_SETTINGS_URL, LaunchAtLoginStatus,
        SystemError, TccExit, build_launch_at_login_error, check_tcc_output, map_sm_status,
        normalize_bundle_id, tcc_reset_command_args, validate_system_settings_url,
    };

    #[test]
    fn accessibility_settings_url_is_valid() {
        assert_eq!(
            validate_system_settings_url(ACCESSIBILITY_SETTINGS_URL),
            Ok(ACCESSIBILITY_SETTINGS_URL)
        );
        assert_eq!(
            ACCESSIBILITY_SETTINGS_URL,
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
        );
        assert_eq!(
            validate_system_settings_url(&format!("  {ACCESSIBILITY_SETTINGS_URL}\n")),
            Ok(ACCESSIBILITY_SETTINGS_URL)
        );
        assert_eq!(
            validate_system_settings_url(APPLE_INTELLIGENCE_SETTINGS_URL),
            Ok(APPLE_INTELLIGENCE_SETTINGS_URL)
        );
        assert_eq!(
            APPLE_INTELLIGENCE_SETTINGS_URL,
            "x-apple.systempreferences:com.apple.Siri-Settings.extension"
        );
    }

    #[test]
    fn validate_system_settings_url_rejects_malformed_or_other_schemes() {
        for bad in [
            "",
            "   ",
            "x-apple.systempreferences:",
            "https://example.com",
            "x-apple.systempreferences:com.apple.preference.security?Privacy Accessibility",
            "x-apple.systempreferences:foo\nbar",
        ] {
            assert!(
                matches!(
                    validate_system_settings_url(bad),
                    Err(SystemError::InvalidUrl(_))
                ),
                "expected InvalidUrl for {bad:?}"
            );
        }
    }

    #[test]
    fn normalize_bundle_id_trims_and_rejects_blank() {
        assert_eq!(normalize_bundle_id(""), None);
        assert_eq!(normalize_bundle_id(" \t\n "), None);
        assert_eq!(
            normalize_bundle_id("  com.example.slacker "),
            Some("com.example.slacker")
        );
    }

    #[test]
    fn tcc_reset_command_args_builds_expected_arguments() {
        assert_eq!(
            tcc_reset_command_args("  com.example.slacker  "),
            Ok([
                String::from("reset"),
                String::from("Accessibility"),
                String::from("com.example.slacker"),
            ])
        );
    }

    #[test]
    fn tcc_reset_command_args_rejects_invalid_bundle_ids() {
        for bad in [
            "",
            "   ",
            "-flag",
            "com.example.slacker extra",
            "com.example.slacker\n",
            "com.example.slacker\nfoo",
        ] {
            assert!(
                matches!(
                    tcc_reset_command_args(bad),
                    Err(SystemError::InvalidBundleId(_))
                ),
                "expected InvalidBundleId for {bad:?}"
            );
        }
    }

    #[test]
    fn check_tcc_output_handles_success_stderr_stdout_and_empty_failure() {
        assert_eq!(
            check_tcc_output("com.example.slacker", TccExit::Succeeded, b"", b""),
            Ok(())
        );
        assert_eq!(
            check_tcc_output(
                "com.example.slacker",
                TccExit::Failed { code: Some(1) },
                b"  no such bundle id\n",
                b"ignored stdout",
            ),
            Err(SystemError::TccResetFailed {
                bundle_id: String::from("com.example.slacker"),
                code: Some(1),
                detail: String::from("no such bundle id"),
            })
        );
        assert_eq!(
            check_tcc_output(
                "com.example.slacker",
                TccExit::Failed { code: Some(2) },
                b"  ",
                b"stdout detail\n",
            ),
            Err(SystemError::TccResetFailed {
                bundle_id: String::from("com.example.slacker"),
                code: Some(2),
                detail: String::from("stdout detail"),
            })
        );
        assert_eq!(
            check_tcc_output(
                "com.example.slacker",
                TccExit::Failed { code: None },
                b"",
                b"",
            ),
            Err(SystemError::TccResetFailed {
                bundle_id: String::from("com.example.slacker"),
                code: None,
                detail: String::from("tccutil exited with non-zero status"),
            })
        );
    }

    #[test]
    fn map_sm_status_matches_sdk_enum_values() {
        assert_eq!(map_sm_status(0), LaunchAtLoginStatus::NotRegistered);
        assert_eq!(map_sm_status(1), LaunchAtLoginStatus::Enabled);
        assert_eq!(map_sm_status(2), LaunchAtLoginStatus::RequiresApproval);
        assert_eq!(map_sm_status(3), LaunchAtLoginStatus::NotFound);
        assert_eq!(map_sm_status(99), LaunchAtLoginStatus::Unknown(99));
        assert_eq!(map_sm_status(-1), LaunchAtLoginStatus::Unknown(-1));
    }

    #[test]
    fn launch_at_login_status_helpers_reflect_state() {
        assert!(!LaunchAtLoginStatus::NotRegistered.is_enabled());
        assert!(LaunchAtLoginStatus::Enabled.is_enabled());
        assert!(!LaunchAtLoginStatus::RequiresApproval.is_enabled());
        assert!(LaunchAtLoginStatus::RequiresApproval.requires_approval());
        assert!(!LaunchAtLoginStatus::Enabled.requires_approval());
        assert_eq!(LaunchAtLoginStatus::NotRegistered.label(), "Off");
        assert_eq!(LaunchAtLoginStatus::Enabled.label(), "Enabled");
        assert_eq!(
            LaunchAtLoginStatus::RequiresApproval.label(),
            "Requires approval in System Settings"
        );
        assert_eq!(LaunchAtLoginStatus::NotFound.label(), "Unavailable");
        assert_eq!(LaunchAtLoginStatus::Unknown(42).label(), "Unknown");
    }

    #[test]
    fn build_launch_at_login_error_trims_and_fills_defaults() {
        let err =
            build_launch_at_login_error("register", "  SMAppServiceErrorDomain ", 11, "  denied ");
        assert_eq!(
            err,
            SystemError::LaunchAtLogin {
                action: "register",
                domain: String::from("SMAppServiceErrorDomain"),
                code: 11,
                message: String::from("denied"),
            }
        );
        assert_eq!(
            err.to_string(),
            "failed to register Launch at Login (SMAppServiceErrorDomain 11): denied"
        );

        let fallback = build_launch_at_login_error("unregister", "  ", 6, "");
        assert_eq!(
            fallback,
            SystemError::LaunchAtLogin {
                action: "unregister",
                domain: String::from("SMAppService"),
                code: 6,
                message: String::from("ServiceManagement error"),
            }
        );
    }

    #[test]
    fn system_error_display_messages_are_actionable() {
        assert_eq!(
            SystemError::InvalidUrl(String::from("bad")).to_string(),
            "invalid System Settings URL: \"bad\""
        );
        assert_eq!(
            SystemError::OpenUrlFailed {
                url: String::from(ACCESSIBILITY_SETTINGS_URL),
            }
            .to_string(),
            format!("failed to open System Settings URL: {ACCESSIBILITY_SETTINGS_URL}")
        );
        assert_eq!(
            SystemError::InvalidBundleId(String::new()).to_string(),
            "invalid bundle identifier: \"\""
        );
        assert_eq!(
            SystemError::TccResetSpawn {
                source: String::from("not found"),
            }
            .to_string(),
            "failed to launch tccutil: not found"
        );
        assert_eq!(
            SystemError::TccResetFailed {
                bundle_id: String::from("com.example.slacker"),
                code: Some(1),
                detail: String::from("denied"),
            }
            .to_string(),
            "tccutil reset Accessibility com.example.slacker failed (exit 1): denied"
        );
        assert_eq!(
            SystemError::TccResetFailed {
                bundle_id: String::from("com.example.slacker"),
                code: None,
                detail: String::from("signal"),
            }
            .to_string(),
            "tccutil reset Accessibility com.example.slacker terminated unexpectedly: signal"
        );
        assert_eq!(
            SystemError::ServiceManagementUnavailable.to_string(),
            "SMAppService is unavailable on this macOS version"
        );
    }
}
