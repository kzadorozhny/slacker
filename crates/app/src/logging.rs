//! Logging setup combining NSH's rolling file logger and macOS unified logging (`os_log`).

use std::io::{self, IsTerminal as _, Write as _};
use std::path::PathBuf;

use log::{LevelFilter, Log as _};
use nsh_engine::logging::{LogOptions, install, log_dir};
use oslog::OsLogger;

/// Unified logging (`os_log`) subsystem matching `crates/build/src/logs.rs`.
pub(crate) const LOG_SUBSYSTEM: &str = "com.kzadorozhny.slacker";

/// Whether log records are also written to stderr alongside `os_log` and `app.log`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StderrMirror {
    Enabled,
    Disabled,
}

/// Installs the process logger using `nsh_engine::logging::install`.
///
/// Logs go to a rolling `app.log` in NSH's per-app log directory (capturing panics
/// regardless of `RUST_LOG`), to macOS unified logging under [`LOG_SUBSYSTEM`], and
/// to stderr when stderr is attached to a terminal (such as `--direct` runs).
pub(crate) fn init() {
    let directory = log_dir(LOG_SUBSYSTEM);
    let mirror_stderr = if io::stderr().is_terminal() {
        StderrMirror::Enabled
    } else {
        StderrMirror::Disabled
    };
    let installed = install(build_log_options(directory.clone(), mirror_stderr));
    log::info!(
        "Slacker logging initialized (subsystem={LOG_SUBSYSTEM}, dir={directory:?}, installed={installed})"
    );
}

fn build_log_options(directory: Option<PathBuf>, mirror_stderr: StderrMirror) -> LogOptions {
    // Use `Trace` so `oslog` forwards every record already accepted by
    // `nsh_engine::logging`'s `RUST_LOG` filter without double-filtering.
    let os_logger = OsLogger::new(LOG_SUBSYSTEM).level_filter(LevelFilter::Trace);
    let mut options = LogOptions::default();
    options.development = cfg!(debug_assertions);
    options.directory = directory;
    options.output = Some(Box::new(move |record| {
        os_logger.log(record);
        if mirror_stderr == StderrMirror::Enabled {
            let _ = writeln!(
                io::stderr(),
                "{} {}: {}",
                record.level(),
                record.target(),
                record.args()
            );
        }
    }));
    options
}

#[cfg(test)]
mod tests {
    use log::{Level, Record};

    use super::{LOG_SUBSYSTEM, StderrMirror, build_log_options};

    #[test]
    fn subsystem_matches_bundle_identifier() {
        assert_eq!(
            LOG_SUBSYSTEM, "com.kzadorozhny.slacker",
            "log subsystem must match slacker-build LOG_SUBSYSTEM"
        );
    }

    #[test]
    fn build_log_options_sets_directory_mode_and_output() {
        let dir = std::env::temp_dir().join("slacker-logging-test");
        let options = build_log_options(Some(dir.clone()), StderrMirror::Disabled);

        assert_eq!(
            options.directory,
            Some(dir),
            "log directory should be preserved"
        );
        assert_eq!(
            options.development,
            cfg!(debug_assertions),
            "development mode should match build profile"
        );
        assert!(
            options.output.is_some(),
            "os_log output sink must be installed"
        );
    }

    #[test]
    fn output_sink_forwards_record_without_panicking() {
        let options = build_log_options(None, StderrMirror::Disabled);
        let output = options.output.expect("output sink should be present");
        let record = Record::builder()
            .level(Level::Info)
            .target("slacker::logging::tests")
            .args(format_args!("unit test log record"))
            .build();
        output(&record);
    }
}
