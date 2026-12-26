//! Rebuilds, stops any existing instance, and launches `dist/Slacker.app`.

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

/// Bundles, stops any running `slacker` process, and opens `dist/Slacker.app`.
pub(crate) fn run(profile: BuildProfile, signing: &SigningMode) -> Result<(), String> {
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

    cmd::run_passthrough(&duct_cmd!("open", "-n", &app_dir), "open Slacker.app")?;
    let pid = wait_for_launch()?;
    println!("Launched {} (pid {pid}).", app_dir.display());
    Ok(())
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
    use super::parse_first_pid;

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
}
