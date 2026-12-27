//! Rebuilds, stops any existing instance, and launches `dist/Slacker.app`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use duct::cmd as duct_cmd;

use crate::bundle::bundle;
use crate::cmd;
use crate::paths::{BuildProfile, EXEC_NAME};
use crate::signing::SigningMode;

const EXIT_POLL_INTERVAL: Duration = Duration::from_millis(50);
const EXIT_POLL_ATTEMPTS: usize = 40;
const LAUNCH_POLL_INTERVAL: Duration = Duration::from_millis(50);
const LAUNCH_POLL_ATTEMPTS: usize = 40;
const FORWARDED_ENV_VARS: &[&str] = &["NSH_FPS", "RUST_LOG"];

/// How `slacker-build run` launches the freshly bundled app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LaunchMode {
    /// Launch via `LaunchServices` (`open -n`), forwarding debug env vars.
    AppBundle,
    /// Execute the bundle binary directly with inherited env and stdio.
    Direct,
}

/// Bundles, stops any running `slacker` process, and launches `dist/Slacker.app`.
pub(crate) fn run(
    profile: BuildProfile,
    signing: &SigningMode,
    mode: LaunchMode,
) -> Result<(), String> {
    let app_dir = bundle(profile, signing)?;

    let output = duct_cmd!("pkill", "-x", EXEC_NAME)
        .unchecked()
        .run()
        .map_err(|err| format!("pkill: failed to run: {err}"))?;
    if output.status.success() {
        wait_for_exit()?;
    } else if output.status.code() != Some(1) {
        // pkill exits 1 when no matching process is running.
        return Err(format!("pkill: exited with {}", output.status));
    }

    match mode {
        LaunchMode::AppBundle => {
            let env_vars = collect_forwarded_env(|name| std::env::var(name).ok());
            let args = open_args(&app_dir, &env_vars);
            cmd::run_passthrough(&duct::cmd("open", args), "open Slacker.app")?;
            let pid = wait_for_launch()?;
            println!("Launched {} (pid {pid}).", app_dir.display());
            Ok(())
        }
        LaunchMode::Direct => {
            let executable = bundle_executable(&app_dir);
            cmd::run_passthrough(
                &duct::cmd(executable, Vec::<OsString>::new()),
                "run slacker directly",
            )
        }
    }
}

fn collect_forwarded_env<F>(get_var: F) -> Vec<(String, String)>
where
    F: Fn(&str) -> Option<String>,
{
    FORWARDED_ENV_VARS
        .iter()
        .filter_map(|&name| {
            let value = get_var(name)?;
            (!value.is_empty()).then(|| (name.to_owned(), value))
        })
        .collect()
}

pub(crate) fn open_args(app_dir: &Path, env_vars: &[(String, String)]) -> Vec<OsString> {
    let mut args = Vec::with_capacity(2 + env_vars.len() * 2);
    args.push(OsString::from("-n"));
    for (key, value) in env_vars {
        args.push(OsString::from("--env"));
        args.push(OsString::from(format!("{key}={value}")));
    }
    args.push(app_dir.as_os_str().to_owned());
    args
}

fn bundle_executable(app_dir: &Path) -> PathBuf {
    app_dir.join("Contents").join("MacOS").join(EXEC_NAME)
}

fn wait_for_exit() -> Result<(), String> {
    for _ in 0..EXIT_POLL_ATTEMPTS {
        let output = duct_cmd!("pgrep", "-x", EXEC_NAME)
            .stdout_null()
            .unchecked()
            .run()
            .map_err(|err| format!("pgrep: failed to run: {err}"))?;
        if !output.status.success() {
            return Ok(());
        }
        thread::sleep(EXIT_POLL_INTERVAL);
    }
    Err(format!("timed out waiting for {EXEC_NAME} to exit"))
}

fn wait_for_launch() -> Result<u32, String> {
    for _ in 0..LAUNCH_POLL_ATTEMPTS {
        let output = duct_cmd!("pgrep", "-x", EXEC_NAME)
            .stdout_capture()
            .unchecked()
            .run()
            .map_err(|err| format!("pgrep: failed to run: {err}"))?;
        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            if let Some(pid) = parse_first_pid(&stdout) {
                return Ok(pid);
            }
        }
        thread::sleep(LAUNCH_POLL_INTERVAL);
    }
    Err(format!("timed out waiting for {EXEC_NAME} to launch"))
}

fn parse_first_pid(stdout: &str) -> Option<u32> {
    stdout
        .lines()
        .find_map(|line| line.trim().parse::<u32>().ok())
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};

    use super::{bundle_executable, collect_forwarded_env, open_args, parse_first_pid};

    #[test]
    fn parse_first_pid_handles_single_and_multiline_output() {
        assert_eq!(parse_first_pid("12345\n"), Some(12345), "single PID failed");
        assert_eq!(
            parse_first_pid("  42  \n99\n"),
            Some(42),
            "multiline padded PID failed"
        );
    }

    #[test]
    fn parse_first_pid_rejects_empty_and_non_numeric_output() {
        assert_eq!(parse_first_pid(""), None, "empty string should return None");
        assert_eq!(
            parse_first_pid("   \n\n"),
            None,
            "whitespace-only string should return None"
        );
        assert_eq!(
            parse_first_pid("not-a-pid\nabc\n"),
            None,
            "non-numeric output should return None"
        );
    }

    #[test]
    fn collect_forwarded_env_picks_only_non_empty_known_vars() {
        let vars = collect_forwarded_env(|name| match name {
            "NSH_FPS" => Some(String::from("1")),
            "RUST_LOG" => Some(String::new()),
            _ => Some(String::from("ignored")),
        });
        assert_eq!(
            vars,
            vec![(String::from("NSH_FPS"), String::from("1"))],
            "should forward only non-empty allowlisted vars"
        );

        let both = collect_forwarded_env(|name| match name {
            "NSH_FPS" => Some(String::from("collapsed")),
            "RUST_LOG" => Some(String::from("debug,nsh_engine=trace")),
            _ => None,
        });
        assert_eq!(
            both,
            vec![
                (String::from("NSH_FPS"), String::from("collapsed")),
                (
                    String::from("RUST_LOG"),
                    String::from("debug,nsh_engine=trace")
                ),
            ],
            "should preserve order when both vars are set"
        );
    }

    #[test]
    fn open_args_includes_env_flags_before_app_path() {
        let app_dir = Path::new("/repo/dist/Slacker.app");
        assert_eq!(
            open_args(app_dir, &[]),
            vec![
                OsString::from("-n"),
                OsString::from("/repo/dist/Slacker.app")
            ],
            "no env vars should emit plain open -n <app>"
        );

        let env_vars = vec![
            (String::from("NSH_FPS"), String::from("1")),
            (String::from("RUST_LOG"), String::from("info")),
        ];
        assert_eq!(
            open_args(app_dir, &env_vars),
            vec![
                OsString::from("-n"),
                OsString::from("--env"),
                OsString::from("NSH_FPS=1"),
                OsString::from("--env"),
                OsString::from("RUST_LOG=info"),
                OsString::from("/repo/dist/Slacker.app"),
            ],
            "env vars should be forwarded with --env flags"
        );
    }

    #[test]
    fn bundle_executable_points_inside_macos_dir() {
        assert_eq!(
            bundle_executable(Path::new("/repo/dist/Slacker.app")),
            PathBuf::from("/repo/dist/Slacker.app/Contents/MacOS/slacker"),
            "executable path mismatch"
        );
    }
}
