//! Streams or shows recent Slacker logs from the macOS unified log.

use duct::cmd as duct_cmd;

use crate::cmd;
use crate::paths::{EXEC_NAME, LOG_SUBSYSTEM};

/// Whether to stream live logs or inspect a historical window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LogMode {
    Stream,
    Last(String),
}

/// Runs `log stream` or `log show` filtered to Slacker's subsystem and process name.
pub(crate) fn logs(mode: &LogMode) -> Result<(), String> {
    let predicate = format!("subsystem == \"{LOG_SUBSYSTEM}\" OR process == \"{EXEC_NAME}\"");
    let expr = match mode {
        LogMode::Stream => duct_cmd!(
            "log",
            "stream",
            "--style",
            "compact",
            "--predicate",
            &predicate
        ),
        LogMode::Last(duration) => duct_cmd!(
            "log",
            "show",
            "--last",
            duration,
            "--style",
            "compact",
            "--predicate",
            &predicate,
        ),
    };
    cmd::run_passthrough(&expr, "log")
}
