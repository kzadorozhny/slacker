//! `apiKeyHelper` runner with explicit `PATH`, 10 s timeout, and process-group kill.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use zeroize::Zeroizing;

use super::error::GatewayError;
use super::token::Token;

/// Default execution timeout for `apiKeyHelper`.
pub(crate) const HELPER_TIMEOUT: Duration = Duration::from_secs(10);

const MAX_OUTPUT_BYTES: u64 = 64 * 1024;
const ETC_PATHS: &str = "/etc/paths";
const ETC_PATHS_D: &str = "/etc/paths.d";

/// RAII guard that sends `SIGKILL` to a helper's process group if not disarmed.
struct ProcessGroupGuard {
    pgid: Option<u32>,
}

impl ProcessGroupGuard {
    const fn new(pgid: Option<u32>) -> Self {
        Self { pgid }
    }

    fn kill_now(&mut self) {
        if let Some(pgid) = self.pgid.take() {
            kill_process_group(pgid);
        }
    }

    fn disarm(&mut self) {
        self.pgid = None;
    }
}

impl Drop for ProcessGroupGuard {
    fn drop(&mut self) {
        self.kill_now();
    }
}

fn kill_process_group(pgid: u32) {
    let Ok(raw_pid) = i32::try_from(pgid) else {
        return;
    };
    if raw_pid <= 0 {
        return;
    }
    let Some(neg_pgid) = raw_pid.checked_neg() else {
        return;
    };
    // SAFETY: `neg_pgid` is strictly negative (guaranteed by `raw_pid > 0` and
    // `checked_neg`), targeting the dedicated process group created via
    // `process_group(0)` for the helper subprocess. `SIGKILL` cannot fail due to
    // memory safety, and ESRCH/EPERM return values are harmless on teardown.
    unsafe {
        libc::kill(neg_pgid, libc::SIGKILL);
    }
}

/// Executes `command` via `/bin/sh -c` and parses stdout as a single-line [`Token`].
///
/// Uses an explicit `PATH` built from `$HOME/.local/bin`, `/etc/paths`, and
/// `/etc/paths.d/*`, sets `HOME` and cwd to `$HOME`, detaches stdin, drains
/// stdout/stderr with bounded buffers, and kills the entire process group on
/// timeout or cancellation.
pub(crate) async fn run_helper(command: &str, timeout: Duration) -> Result<Token, GatewayError> {
    let home = std::env::var_os("HOME")
        .filter(|val| !val.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| GatewayError::HelperFailed("HOME is not set".into()))?;
    run_helper_with_home(command, &home, timeout).await
}

pub(crate) async fn run_helper_with_home(
    command: &str,
    home: &Path,
    timeout: Duration,
) -> Result<Token, GatewayError> {
    let path_env = build_helper_path(home);
    let mut child = Command::new("/bin/sh")
        .args(["-c", command])
        .env("PATH", path_env)
        .env("HOME", home)
        .current_dir(home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(false)
        .spawn()
        .map_err(|err| GatewayError::HelperFailed(format!("failed to spawn /bin/sh: {err}")))?;

    let mut group_guard = ProcessGroupGuard::new(child.id());
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let outcome = tokio::time::timeout(timeout, async {
        let (stdout_res, stderr_res, status_res) = tokio::join!(
            drain_bounded(stdout, MAX_OUTPUT_BYTES),
            drain_bounded(stderr, MAX_OUTPUT_BYTES),
            child.wait()
        );
        (stdout_res, stderr_res, status_res)
    })
    .await;

    let Ok((stdout_res, _stderr_res, status_res)) = outcome else {
        // Kill the entire process group (including grandchildren) and reap the shell.
        group_guard.kill_now();
        let _ = tokio::time::timeout(Duration::from_secs(1), child.wait()).await;
        return Err(GatewayError::HelperFailed(format!(
            "timed out after {}s",
            timeout.as_secs()
        )));
    };

    // Shell has already been reaped by `child.wait()`; disarm instead of killing
    // a potentially recycled PGID.
    group_guard.disarm();

    let status = status_res
        .map_err(|err| GatewayError::HelperFailed(format!("failed waiting on helper: {err}")))?;
    if !status.success() {
        let detail = status.code().map_or_else(
            || String::from("terminated by signal"),
            |code| format!("exited with status {code}"),
        );
        return Err(GatewayError::HelperFailed(detail));
    }

    let mut stdout_bytes = stdout_res
        .map_err(|err| GatewayError::HelperFailed(format!("failed reading stdout: {err}")))?;
    if u64::try_from(stdout_bytes.len()).is_ok_and(|len| len > MAX_OUTPUT_BYTES) {
        return Err(GatewayError::HelperFailed(
            "stdout exceeded 64 KiB limit".into(),
        ));
    }
    let stdout_vec = std::mem::take(&mut *stdout_bytes);
    let stdout_str = String::from_utf8(stdout_vec).map_err(|err| {
        let mut bytes = err.into_bytes();
        zeroize::Zeroize::zeroize(&mut bytes);
        GatewayError::HelperFailed("stdout was not valid UTF-8".into())
    })?;

    Token::from_raw(stdout_str).map_err(|err| GatewayError::HelperFailed(err.to_string()))
}

async fn drain_bounded<R>(stream: Option<R>, limit: u64) -> std::io::Result<Zeroizing<Vec<u8>>>
where
    R: AsyncRead + Unpin,
{
    let mut buf = Zeroizing::new(Vec::new());
    let Some(reader) = stream else {
        return Ok(buf);
    };
    // Read one byte past `limit` so callers can detect and reject truncated output.
    let mut limited = reader.take(limit.saturating_add(1));
    limited.read_to_end(&mut buf).await?;
    Ok(buf)
}

/// Builds the explicit `PATH` used for `apiKeyHelper`:
/// `$HOME/.local/bin`, `/etc/paths`, and `/etc/paths.d/*`.
pub(crate) fn build_helper_path(home: &Path) -> OsString {
    build_path_from(home, Path::new(ETC_PATHS), Path::new(ETC_PATHS_D))
}

fn build_path_from(home: &Path, etc_paths: &Path, etc_paths_d: &Path) -> OsString {
    let mut entries: Vec<String> = Vec::new();
    push_unique(
        &mut entries,
        home.join(".local/bin").to_string_lossy().into_owned(),
    );

    if let Ok(content) = fs::read_to_string(etc_paths) {
        for line in parse_path_entries(&content) {
            push_unique(&mut entries, line.to_owned());
        }
    }

    if let Ok(dir) = fs::read_dir(etc_paths_d) {
        let mut files: Vec<PathBuf> = dir
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.is_file())
            .collect();
        files.sort();
        for file in files {
            if let Ok(content) = fs::read_to_string(file) {
                for line in parse_path_entries(&content) {
                    push_unique(&mut entries, line.to_owned());
                }
            }
        }
    }

    OsString::from(entries.join(":"))
}

fn parse_path_entries(content: &str) -> impl Iterator<Item = &str> {
    content
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
}

fn push_unique(entries: &mut Vec<String>, candidate: String) {
    if !candidate.is_empty() && !entries.contains(&candidate) {
        entries.push(candidate);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("slacker-helper-{tag}-{}-{id}", std::process::id()));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn builds_explicit_path_in_order_and_deduplicates() {
        let root = temp_dir("path");
        let home = root.join("home");
        let etc_paths = root.join("paths");
        let etc_paths_d = root.join("paths.d");
        fs::create_dir_all(&etc_paths_d).expect("create paths.d");

        fs::write(&etc_paths, "/usr/local/bin\n# comment\n/usr/bin\n\n").expect("write paths");
        fs::write(
            etc_paths_d.join("02-extra"),
            "/opt/homebrew/bin\n/usr/bin\n",
        )
        .expect("write 02-extra");
        fs::write(etc_paths_d.join("01-first"), "/opt/first/bin\n").expect("write 01-first");

        let built = build_path_from(&home, &etc_paths, &etc_paths_d);
        let built = built.to_string_lossy();
        let expected = format!(
            "{}:/usr/local/bin:/usr/bin:/opt/first/bin:/opt/homebrew/bin",
            home.join(".local/bin").display()
        );
        assert_eq!(built, expected, "PATH assembly order/dedup mismatch");

        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn runs_helper_with_home_cwd_and_explicit_path() {
        let home = temp_dir("run");
        let token = run_helper_with_home(
            "test \"$(pwd -P)\" = \"$(cd \"$HOME\" && pwd -P)\" && echo tok-abc-123",
            &home,
            Duration::from_secs(5),
        )
        .await
        .expect("helper should succeed");
        assert_eq!(token.expose(), "tok-abc-123");

        let path_out = run_helper_with_home("echo \"$PATH\"", &home, Duration::from_secs(5))
            .await
            .expect("path helper should succeed");
        assert!(
            path_out
                .expose()
                .starts_with(&home.join(".local/bin").to_string_lossy().to_string()),
            "PATH must begin with $HOME/.local/bin, got {:?}",
            path_out.expose()
        );

        let _ = fs::remove_dir_all(&home);
    }

    #[tokio::test]
    async fn nonzero_exit_and_invalid_output_return_errors_without_leaking_secret() {
        let home = temp_dir("fail");
        let secret = "should-not-leak-secret";
        let err = run_helper_with_home(
            &format!("echo {secret}; echo {secret} >&2; exit 7"),
            &home,
            Duration::from_secs(5),
        )
        .await
        .expect_err("nonzero exit should fail");
        let msg = err.to_string();
        assert!(msg.contains('7'), "expected exit code in error: {msg}");
        assert!(!msg.contains(secret), "error must not leak helper output");

        let bad = run_helper_with_home("echo 'two words'", &home, Duration::from_secs(5))
            .await
            .expect_err("space in token should fail");
        assert!(
            matches!(bad, GatewayError::HelperFailed(_)),
            "expected HelperFailed, got {bad:?}"
        );
        assert!(
            !bad.to_string().contains("two words"),
            "error must not leak invalid token"
        );

        let _ = fs::remove_dir_all(&home);
    }

    #[tokio::test]
    async fn timeout_kills_process_group_including_grandchild() {
        let home = temp_dir("timeout");
        let pid_file = home.join("grandchild.pid");
        let cmd = format!("sleep 30 & echo $! > '{}' && wait", pid_file.display());

        let err = run_helper_with_home(&cmd, &home, Duration::from_millis(300))
            .await
            .expect_err("helper should time out");
        assert!(
            matches!(err, GatewayError::HelperFailed(_)),
            "expected HelperFailed on timeout, got {err:?}"
        );

        // Give the kernel a brief moment to clean up the killed grandchild.
        tokio::time::sleep(Duration::from_millis(100)).await;
        if let Ok(pid_text) = fs::read_to_string(&pid_file)
            && let Ok(pid) = pid_text.trim().parse::<i32>()
        {
            // SAFETY: signal 0 only checks whether the process exists.
            let alive = unsafe { libc::kill(pid, 0) } == 0;
            assert!(
                !alive,
                "grandchild process {pid} should be dead after group kill"
            );
        }

        let _ = fs::remove_dir_all(&home);
    }

    #[tokio::test]
    async fn rejects_oversized_stdout_instead_of_truncating() {
        let home = temp_dir("oversized");
        let cmd = "printf 'a%.0s' $(seq 1 65537)";
        let err = run_helper_with_home(cmd, &home, Duration::from_secs(5))
            .await
            .expect_err("oversized stdout should fail");
        assert!(
            matches!(err, GatewayError::HelperFailed(ref msg) if msg.contains("64 KiB")),
            "expected size limit error, got {err:?}"
        );
        let _ = fs::remove_dir_all(&home);
    }
}
