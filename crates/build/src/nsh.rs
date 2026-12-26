//! NSH CLI invocation helpers that pipe stdout and stderr to suppress TTY spinners.

use std::fs;
use std::io::{self, ErrorKind, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;

use crate::paths;

const TEST_CRATE_REL: &str = "crates/test";
const ARTIFACTS_DIR_REL: &str = "crates/test/artifacts";
const FORWARD_BUF_SIZE: usize = 4096;

/// Runs Tier 2 off-screen macOS visual tests via `nsh test --target macos --headless`.
pub(crate) fn visual_test(extra_args: &[String]) -> Result<(), String> {
    let root = paths::workspace_root()?;
    let artifacts_dir = root.join(ARTIFACTS_DIR_REL);
    fs::create_dir_all(&artifacts_dir).map_err(|err| {
        format!(
            "failed to create artifacts directory {}: {err}",
            artifacts_dir.display()
        )
    })?;
    let test_dir = root.join(TEST_CRATE_REL);
    run_command_piped("nsh", &test_dir, &visual_test_args(extra_args))
}

/// Launches the interactive Storybook visual walkthrough via `nsh run --target macos`.
pub(crate) fn storybook(extra_args: &[String]) -> Result<(), String> {
    let root = paths::workspace_root()?;
    let test_dir = root.join(TEST_CRATE_REL);
    run_command_piped("nsh", &test_dir, &storybook_args(extra_args))
}

fn visual_test_args(extra_args: &[String]) -> Vec<String> {
    let mut args = vec![
        "test".to_string(),
        "--target".to_string(),
        "macos".to_string(),
        "--headless".to_string(),
    ];
    args.extend(extra_args.iter().cloned());
    args
}

fn storybook_args(extra_args: &[String]) -> Vec<String> {
    let mut args = vec![
        "run".to_string(),
        "--target".to_string(),
        "macos".to_string(),
    ];
    args.extend(extra_args.iter().cloned());
    args
}

/// Spawns `program` with piped stdout and stderr so tools like `nsh` see non-TTY
/// streams and skip animated spinner frames, while forwarding both streams live.
fn run_command_piped(program: &str, dir: &Path, args: &[String]) -> Result<(), String> {
    let mut child = Command::new(program)
        .current_dir(dir)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| {
            if program == "nsh" {
                format!(
                    "failed to spawn `{program}` in {} (ensure `nsh` is installed via `mise` and on PATH): {err}",
                    dir.display()
                )
            } else {
                format!("failed to spawn `{program}` in {}: {err}", dir.display())
            }
        })?;

    let child_stdout = child
        .stdout
        .take()
        .ok_or_else(|| format!("failed to capture stdout pipe for `{program}`"))?;
    let child_stderr = child
        .stderr
        .take()
        .ok_or_else(|| format!("failed to capture stderr pipe for `{program}`"))?;

    let (stdout_res, stderr_res) = thread::scope(|scope| {
        let stdout_handle = scope.spawn(|| forward_stream(child_stdout, io::stdout()));
        let stderr_handle = scope.spawn(|| forward_stream(child_stderr, io::stderr()));
        let stdout_res = stdout_handle
            .join()
            .unwrap_or_else(|_| Err(io::Error::other("stdout forwarding thread panicked")));
        let stderr_res = stderr_handle
            .join()
            .unwrap_or_else(|_| Err(io::Error::other("stderr forwarding thread panicked")));
        (stdout_res, stderr_res)
    });

    let status = child
        .wait()
        .map_err(|err| format!("failed to wait for `{program}`: {err}"))?;

    if !status.success() {
        return Err(format!("{program} exited with {status}"));
    }

    stdout_res.map_err(|err| format!("failed to forward stdout from `{program}`: {err}"))?;
    stderr_res.map_err(|err| format!("failed to forward stderr from `{program}`: {err}"))?;

    Ok(())
}

fn forward_stream<R: Read, W: Write>(mut reader: R, mut writer: W) -> io::Result<()> {
    let mut buf = [0u8; FORWARD_BUF_SIZE];
    loop {
        let bytes_read = match reader.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };

        let chunk = &buf[..bytes_read];
        match writer.write_all(chunk).and_then(|()| writer.flush()) {
            Ok(()) => {}
            Err(err) if err.kind() == ErrorKind::BrokenPipe => return Ok(()),
            Err(err) => return Err(err),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{run_command_piped, storybook_args, visual_test_args};

    #[test]
    fn builds_visual_test_args() {
        assert_eq!(
            visual_test_args(&[]),
            vec!["test", "--target", "macos", "--headless"],
            "default visual-test args mismatch"
        );
        let extra = vec![
            "--filter".to_string(),
            "settings".to_string(),
            "--reporter".to_string(),
            "json".to_string(),
        ];
        assert_eq!(
            visual_test_args(&extra),
            vec![
                "test",
                "--target",
                "macos",
                "--headless",
                "--filter",
                "settings",
                "--reporter",
                "json",
            ],
            "visual-test args should append extra arguments"
        );
    }

    #[test]
    fn builds_storybook_args() {
        assert_eq!(
            storybook_args(&[]),
            vec!["run", "--target", "macos"],
            "default storybook args mismatch"
        );
        let extra = vec!["--window-size".to_string(), "800x600".to_string()];
        assert_eq!(
            storybook_args(&extra),
            vec!["run", "--target", "macos", "--window-size", "800x600"],
            "storybook args should append extra arguments"
        );
    }

    #[test]
    fn run_command_piped_presents_non_tty_stdout_and_stderr() {
        let args = vec!["-c".to_string(), "test ! -t 1 && test ! -t 2".to_string()];
        let res = run_command_piped("/bin/sh", Path::new("."), &args);
        assert!(
            res.is_ok(),
            "expected stdout and stderr to be non-TTY pipes: {res:?}"
        );
    }

    #[test]
    fn run_command_piped_reports_non_zero_exit() {
        let args = vec!["-c".to_string(), "exit 42".to_string()];
        let err = run_command_piped("/bin/sh", Path::new("."), &args)
            .expect_err("expected non-zero exit status to fail");
        assert!(
            err.contains("42"),
            "expected error message to include exit code 42, got: {err}"
        );
    }
}
