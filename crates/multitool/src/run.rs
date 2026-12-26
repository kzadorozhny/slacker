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

    cmd::run_passthrough(&duct_cmd!("open", &app_dir), "open Slacker.app")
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
