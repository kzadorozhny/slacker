//! Subprocess helpers built on `duct` with clear error reporting.

use std::process::Output;

use duct::Expression;

/// Runs a command inheriting stdio and fails on a non-zero exit status.
pub(crate) fn run_passthrough(expr: &Expression, label: &str) -> Result<(), String> {
    expr.run()
        .map(|_| ())
        .map_err(|err| format!("{label}: {err}"))
}

/// Runs a command capturing output and fails on a non-zero exit status.
pub(crate) fn run_checked(expr: &Expression, label: &str) -> Result<(), String> {
    capture_output(expr, label).map(|_| ())
}

/// Runs a command and returns its UTF-8 stdout on success.
pub(crate) fn capture_stdout(expr: &Expression, label: &str) -> Result<String, String> {
    let output = capture_output(expr, label)?;
    String::from_utf8(output.stdout).map_err(|err| format!("{label}: invalid UTF-8 stdout: {err}"))
}

fn capture_output(expr: &Expression, label: &str) -> Result<Output, String> {
    let output = expr
        .stdout_capture()
        .stderr_capture()
        .unchecked()
        .run()
        .map_err(|err| format!("{label}: failed to run: {err}"))?;
    if output.status.success() {
        Ok(output)
    } else {
        Err(format_failure(label, &output))
    }
}

fn format_failure(label: &str, output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stderr = stderr.trim();
    if stderr.is_empty() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stdout = stdout.trim();
        if stdout.is_empty() {
            format!("{label}: exited with {}", output.status)
        } else {
            format!("{label}: exited with {}: {stdout}", output.status)
        }
    } else {
        format!("{label}: exited with {}: {stderr}", output.status)
    }
}
