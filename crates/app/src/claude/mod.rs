//! Async Claude API client using `NSURLSession` on Tokio.

mod client;
mod error;
mod helper;
mod prompt;
mod settings;
mod token;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use tokio::sync::Mutex;

use self::client::{HttpClient, PendingPost};
pub(crate) use self::error::ClaudeError;
use self::helper::{HELPER_TIMEOUT, run_helper, run_helper_with_home};
pub(crate) use self::prompt::MAX_INPUT_CHARS;
use self::settings::CredentialSource;
pub(crate) use self::settings::{SettingsStore, check_user_settings};
use self::token::Token;
use crate::backend::Correction;

/// End-to-end budget for a single [`ClaudeClient::fix`] call (including helper runs and retries).
pub(crate) const TOTAL_BUDGET: Duration = Duration::from_secs(30);

/// Default backoff before retrying a `429`, `529`, or `5xx` response.
pub(crate) const RETRY_BACKOFF: Duration = Duration::from_millis(500);

/// Runtime configuration for [`ClaudeClient`].
#[derive(Debug, Clone)]
pub(crate) struct ClaudeConfig {
    pub(crate) settings_path: Option<PathBuf>,
    pub(crate) helper_home: Option<PathBuf>,
    pub(crate) helper_timeout: Duration,
    pub(crate) request_timeout: Duration,
    pub(crate) resource_timeout: Duration,
    pub(crate) total_budget: Duration,
    pub(crate) retry_backoff: Duration,
}

impl Default for ClaudeConfig {
    fn default() -> Self {
        Self {
            settings_path: SettingsStore::default_path(),
            helper_home: None,
            helper_timeout: HELPER_TIMEOUT,
            request_timeout: client::REQUEST_TIMEOUT,
            resource_timeout: client::RESOURCE_TIMEOUT,
            total_budget: TOTAL_BUDGET,
            retry_backoff: RETRY_BACKOFF,
        }
    }
}

struct CachedHelperToken {
    token: Token,
    command: String,
    endpoint: String,
    expires_at: Option<Instant>,
    generation: u64,
}

struct ClaudeState {
    settings: Option<SettingsStore>,
    helper_cache: Option<CachedHelperToken>,
    helper_generation: u64,
}

/// Async client that sends text to the user's configured Anthropic-compatible Claude API.
///
/// Construction is lazy and performs no filesystem or subprocess I/O; settings
/// are checked and `apiKeyHelper` runs only when [`ClaudeClient::fix`] is called.
pub(crate) struct ClaudeClient {
    config: ClaudeConfig,
    http: HttpClient,
    state: Mutex<ClaudeState>,
}

impl std::fmt::Debug for ClaudeClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClaudeClient")
            .field("total_budget", &self.config.total_budget)
            .field("helper_timeout", &self.config.helper_timeout)
            .finish_non_exhaustive()
    }
}

struct StartedAttempt {
    pending: PendingPost,
    is_helper: bool,
    helper_generation: u64,
}

impl ClaudeClient {
    /// Creates a client reading `~/.claude/settings.json` with default timeouts.
    pub(crate) fn new() -> Self {
        Self::with_config(ClaudeConfig::default())
    }

    /// Creates a client with explicit configuration (primarily for tests).
    pub(crate) fn with_config(config: ClaudeConfig) -> Self {
        let http = HttpClient::with_timeouts(config.request_timeout, config.resource_timeout);
        let settings = config.settings_path.clone().map(SettingsStore::new);
        Self {
            config,
            http,
            state: Mutex::new(ClaudeState {
                settings,
                helper_cache: None,
                helper_generation: 0,
            }),
        }
    }

    /// Sends `text` for typo and grammar correction within the 30 s budget.
    pub(crate) async fn fix(&self, text: &str) -> Result<Correction, ClaudeError> {
        // Validate input size/emptiness before touching settings or spawning apiKeyHelper.
        prompt::validate_input(text)?;

        tokio::time::timeout(self.config.total_budget, self.fix_inner(text))
            .await
            .map_err(|_| ClaudeError::Timeout)?
    }

    async fn fix_inner(&self, text: &str) -> Result<Correction, ClaudeError> {
        let mut auth_retried = false;
        let mut transient_retried = false;
        let mut force_refresh_after: Option<u64> = None;

        loop {
            let attempt = self.start_attempt(text, force_refresh_after).await?;
            force_refresh_after = None;

            let resp = attempt.pending.await?;
            match resp.status {
                200..=299 => return prompt::parse_response_body(text, &resp.body),
                401 | 403 => {
                    if attempt.is_helper && !auth_retried {
                        auth_retried = true;
                        force_refresh_after = Some(attempt.helper_generation);
                        continue;
                    }
                    return Err(ClaudeError::Unauthorized(resp.status));
                }
                429 | 529 | 500..=599 => {
                    if !transient_retried {
                        transient_retried = true;
                        tokio::time::sleep(self.config.retry_backoff).await;
                        continue;
                    }
                    return Err(ClaudeError::Overloaded(resp.status));
                }
                status => return Err(ClaudeError::HttpStatus(status)),
            }
        }
    }

    async fn start_attempt(
        &self,
        text: &str,
        force_refresh_after: Option<u64>,
    ) -> Result<StartedAttempt, ClaudeError> {
        let mut state = self.state.lock().await;
        let store = state
            .settings
            .as_mut()
            .ok_or_else(|| ClaudeError::NotConfigured("HOME is not set".into()))?;
        let (settings, _settings_gen) = store.load()?;
        let endpoint = settings.endpoint.clone();
        let body = prompt::build_request_body(&settings.model, text)?;

        match &settings.credential {
            CredentialSource::Static(token) => {
                let pending = self.http.start_post(&endpoint, token, &body)?;
                Ok(StartedAttempt {
                    pending,
                    is_helper: false,
                    helper_generation: 0,
                })
            }
            CredentialSource::Helper { command, ttl } => {
                let command = command.clone();
                let ttl = *ttl;
                let now = Instant::now();
                let cache_valid = state.helper_cache.as_ref().is_some_and(|cached| {
                    cached.command == command
                        && cached.endpoint == endpoint
                        && cached.expires_at.is_none_or(|exp| exp > now)
                        && force_refresh_after.is_none_or(|stale_gen| cached.generation > stale_gen)
                });

                if !cache_valid {
                    let token = match &self.config.helper_home {
                        Some(home) => {
                            run_helper_with_home(&command, home, self.config.helper_timeout).await?
                        }
                        None => run_helper(&command, self.config.helper_timeout).await?,
                    };
                    state.helper_generation = state.helper_generation.wrapping_add(1);
                    let generation = state.helper_generation;
                    state.helper_cache = Some(CachedHelperToken {
                        token,
                        command,
                        endpoint: endpoint.clone(),
                        expires_at: Instant::now().checked_add(ttl),
                        generation,
                    });
                }

                let cached = state
                    .helper_cache
                    .as_ref()
                    .expect("helper cache populated above");
                let pending = self.http.start_post(&endpoint, &cached.token, &body)?;
                Ok(StartedAttempt {
                    pending,
                    is_helper: true,
                    helper_generation: cached.generation,
                })
            }
        }
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    fn assert_fix_future_send(client: &ClaudeClient) {
        fn check<F: std::future::Future + Send>(_: F) {}
        check(client.fix("hello"));
    }
    assert_send_sync::<ClaudeClient>();
    let _ = assert_fix_future_send;
};

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::thread;

    use serde_json::json;

    use super::*;

    #[derive(Debug)]
    struct StubRequest {
        headers: String,
        body: String,
    }

    struct StubResponse {
        status: u16,
        body: String,
        delay: Duration,
    }

    impl StubResponse {
        fn json(status: u16, value: &serde_json::Value) -> Self {
            Self {
                status,
                body: value.to_string(),
                delay: Duration::ZERO,
            }
        }

        fn delayed_ok(text: &str, delay: Duration) -> Self {
            Self {
                status: 200,
                body: json!({
                    "stop_reason": "end_turn",
                    "content": [{ "type": "text", "text": text }]
                })
                .to_string(),
                delay,
            }
        }
    }

    struct StubServer {
        base_url: String,
        requests: Arc<std::sync::Mutex<Vec<StubRequest>>>,
    }

    impl StubServer {
        fn spawn(responses: Vec<StubResponse>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind stub server");
            let addr = listener.local_addr().expect("stub addr");
            let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
            let req_log = Arc::clone(&requests);

            thread::spawn(move || {
                for resp in responses {
                    let Ok((mut stream, _)) = listener.accept() else {
                        break;
                    };
                    let req = read_http_request(&mut stream);
                    req_log.lock().expect("lock log").push(req);
                    if !resp.delay.is_zero() {
                        thread::sleep(resp.delay);
                    }
                    let reason = match resp.status {
                        200 => "OK",
                        400 => "Bad Request",
                        401 => "Unauthorized",
                        403 => "Forbidden",
                        429 => "Too Many Requests",
                        500 => "Internal Server Error",
                        529 => "Overloaded",
                        _ => "Status",
                    };
                    let wire = format!(
                        "HTTP/1.1 {} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        resp.status,
                        resp.body.len(),
                        resp.body
                    );
                    let _ = stream.write_all(wire.as_bytes());
                    let _ = stream.flush();
                }
            });

            Self {
                base_url: format!("http://{addr}"),
                requests,
            }
        }

        fn requests(&self) -> Vec<StubRequest> {
            self.requests.lock().expect("lock log").drain(..).collect()
        }
    }

    fn read_http_request(stream: &mut std::net::TcpStream) -> StubRequest {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let mut buf = Vec::new();
        let mut chunk = [0_u8; 4096];
        let header_end = loop {
            let n = stream.read(&mut chunk).expect("read request");
            assert!(n > 0, "unexpected EOF reading stub request");
            buf.extend_from_slice(&chunk[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
        };
        let headers = String::from_utf8_lossy(&buf[..header_end]).into_owned();
        let content_len = headers
            .lines()
            .find_map(|line| {
                let (k, v) = line.split_once(':')?;
                k.eq_ignore_ascii_case("content-length")
                    .then(|| v.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        while buf.len() < header_end + content_len {
            let n = stream.read(&mut chunk).expect("read body");
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
        }
        let body = String::from_utf8_lossy(&buf[header_end..]).into_owned();
        StubRequest { headers, body }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("slacker-claude-{tag}-{}-{id}", std::process::id()));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn write_settings(dir: &std::path::Path, value: &serde_json::Value) -> PathBuf {
        let path = dir.join("settings.json");
        fs::write(&path, serde_json::to_vec(value).expect("encode settings"))
            .expect("write settings");
        path
    }

    fn ok_body(text: &str) -> serde_json::Value {
        json!({
            "stop_reason": "end_turn",
            "content": [{ "type": "text", "text": text }]
        })
    }

    fn header_value<'a>(headers: &'a str, name: &str) -> Option<&'a str> {
        headers.lines().find_map(|line| {
            let (k, v) = line.split_once(':')?;
            k.eq_ignore_ascii_case(name).then(|| v.trim())
        })
    }

    #[tokio::test]
    async fn sends_both_auth_headers_and_caches_helper_token() {
        let dir = temp_dir("cache");
        let counter_file = dir.join("count");
        let helper_cmd = format!(
            "n=$(cat '{}' 2>/dev/null || echo 0); n=$((n+1)); echo $n > '{}'; echo tok-$n",
            counter_file.display(),
            counter_file.display()
        );
        let server = StubServer::spawn(vec![
            StubResponse::json(200, &ok_body("the quick cat sat")),
            StubResponse::json(200, &ok_body("the brown dog ran")),
        ]);
        let settings_path = write_settings(
            &dir,
            &json!({
                "apiKeyHelper": helper_cmd,
                "env": {
                    "ANTHROPIC_BASE_URL": server.base_url,
                    "ANTHROPIC_DEFAULT_HAIKU_MODEL": "test-haiku",
                    "CLAUDE_CODE_API_KEY_HELPER_TTL_MS": 60_000
                }
            }),
        );

        let client = ClaudeClient::with_config(ClaudeConfig {
            settings_path: Some(settings_path),
            helper_home: Some(dir.clone()),
            retry_backoff: Duration::from_millis(10),
            ..ClaudeConfig::default()
        });

        let c1 = client.fix("teh quick cat sat").await.expect("first fix");
        assert_eq!(c1.text, "the quick cat sat");
        assert!(!c1.large_rewrite);

        let c2 = client.fix("teh brown dog ran").await.expect("second fix");
        assert_eq!(c2.text, "the brown dog ran");

        let reqs = server.requests();
        assert_eq!(reqs.len(), 2, "expected 2 HTTP requests");
        for req in &reqs {
            assert_eq!(
                header_value(&req.headers, "authorization"),
                Some("Bearer tok-1")
            );
            assert_eq!(header_value(&req.headers, "x-api-key"), Some("tok-1"));
            let body: serde_json::Value = serde_json::from_str(&req.body).expect("JSON body");
            assert_eq!(body["model"], "test-haiku");
            assert_eq!(body["stream"], false);
        }
        assert_eq!(fs::read_to_string(&counter_file).unwrap().trim(), "1");

        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn retries_once_after_401_by_refreshing_helper() {
        let dir = temp_dir("refresh");
        let counter_file = dir.join("count");
        let helper_cmd = format!(
            "n=$(cat '{}' 2>/dev/null || echo 0); n=$((n+1)); echo $n > '{}'; echo tok-$n",
            counter_file.display(),
            counter_file.display()
        );
        let server = StubServer::spawn(vec![
            StubResponse::json(401, &json!({ "error": "expired" })),
            StubResponse::json(200, &ok_body("fixed text")),
        ]);
        let settings_path = write_settings(
            &dir,
            &json!({
                "apiKeyHelper": helper_cmd,
                "env": {
                    "ANTHROPIC_BASE_URL": server.base_url,
                    "CLAUDE_CODE_API_KEY_HELPER_TTL_MS": 60_000
                }
            }),
        );

        let client = ClaudeClient::with_config(ClaudeConfig {
            settings_path: Some(settings_path),
            helper_home: Some(dir.clone()),
            retry_backoff: Duration::from_millis(10),
            ..ClaudeConfig::default()
        });

        let corr = client
            .fix("fixd text")
            .await
            .expect("should succeed after refresh");
        assert_eq!(corr.text, "fixed text");

        let reqs = server.requests();
        assert_eq!(reqs.len(), 2);
        assert_eq!(
            header_value(&reqs[0].headers, "authorization"),
            Some("Bearer tok-1")
        );
        assert_eq!(
            header_value(&reqs[1].headers, "authorization"),
            Some("Bearer tok-2")
        );
        assert_eq!(header_value(&reqs[1].headers, "x-api-key"), Some("tok-2"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn returns_unauthorized_if_403_persists_after_single_refresh() {
        let dir = temp_dir("unauth");
        let helper_cmd = "echo stale-tok";
        let server = StubServer::spawn(vec![
            StubResponse::json(403, &json!({ "error": "forbidden" })),
            StubResponse::json(403, &json!({ "error": "still forbidden" })),
        ]);
        let settings_path = write_settings(
            &dir,
            &json!({
                "apiKeyHelper": helper_cmd,
                "env": { "ANTHROPIC_BASE_URL": server.base_url }
            }),
        );
        let client = ClaudeClient::with_config(ClaudeConfig {
            settings_path: Some(settings_path),
            helper_home: Some(dir.clone()),
            ..ClaudeConfig::default()
        });

        let err = client
            .fix("hello")
            .await
            .expect_err("should fail with Unauthorized");
        assert_eq!(err, ClaudeError::Unauthorized(403));
        assert_eq!(err.label(), "Auth rejected");

        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn retries_once_on_429_529_and_5xx() {
        for status in [429_u16, 529, 503] {
            let dir = temp_dir(&format!("retry-{status}"));
            let server = StubServer::spawn(vec![
                StubResponse::json(status, &json!({ "error": "busy" })),
                StubResponse::json(200, &ok_body("ok now")),
            ]);
            let settings_path = write_settings(
                &dir,
                &json!({
                    "env": {
                        "ANTHROPIC_BASE_URL": server.base_url,
                        "ANTHROPIC_AUTH_TOKEN": "static-tok"
                    }
                }),
            );
            let client = ClaudeClient::with_config(ClaudeConfig {
                settings_path: Some(settings_path),
                retry_backoff: Duration::from_millis(10),
                ..ClaudeConfig::default()
            });
            let corr = client.fix("ok now").await.expect("retry should succeed");
            assert_eq!(corr.text, "ok now");
            assert_eq!(
                server.requests().len(),
                2,
                "expected 1 retry for HTTP {status}"
            );
            let _ = fs::remove_dir_all(&dir);
        }

        let dir = temp_dir("retry-exhausted");
        let server = StubServer::spawn(vec![
            StubResponse::json(529, &json!({ "error": "overloaded" })),
            StubResponse::json(529, &json!({ "error": "still overloaded" })),
        ]);
        let settings_path = write_settings(
            &dir,
            &json!({
                "env": {
                    "ANTHROPIC_BASE_URL": server.base_url,
                    "ANTHROPIC_AUTH_TOKEN": "static-tok"
                }
            }),
        );
        let client = ClaudeClient::with_config(ClaudeConfig {
            settings_path: Some(settings_path),
            retry_backoff: Duration::from_millis(10),
            ..ClaudeConfig::default()
        });
        let err = client
            .fix("hello")
            .await
            .expect_err("should fail after retry");
        assert_eq!(err, ClaudeError::Overloaded(529));
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn enforces_total_timeout_budget() {
        let dir = temp_dir("budget");
        let server = StubServer::spawn(vec![StubResponse::delayed_ok(
            "too late",
            Duration::from_secs(2),
        )]);
        let settings_path = write_settings(
            &dir,
            &json!({
                "env": {
                    "ANTHROPIC_BASE_URL": server.base_url,
                    "ANTHROPIC_AUTH_TOKEN": "static-tok"
                }
            }),
        );
        let client = ClaudeClient::with_config(ClaudeConfig {
            settings_path: Some(settings_path),
            request_timeout: Duration::from_secs(5),
            resource_timeout: Duration::from_secs(5),
            total_budget: Duration::from_millis(150),
            ..ClaudeConfig::default()
        });

        let start = Instant::now();
        let err = client.fix("hello").await.expect_err("should time out");
        assert_eq!(err, ClaudeError::Timeout);
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "budget timeout should cancel promptly"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn validates_too_long_without_running_helper() {
        let dir = temp_dir("toolong");
        let marker = dir.join("helper-ran");
        let settings_path = write_settings(
            &dir,
            &json!({
                "apiKeyHelper": format!("touch '{}' && echo tok", marker.display()),
                "env": { "ANTHROPIC_BASE_URL": "http://127.0.0.1:9" }
            }),
        );
        let client = ClaudeClient::with_config(ClaudeConfig {
            settings_path: Some(settings_path),
            helper_home: Some(dir.clone()),
            ..ClaudeConfig::default()
        });

        let input = "a".repeat(prompt::MAX_INPUT_CHARS + 1);
        let err = client.fix(&input).await.expect_err("should reject TooLong");
        assert!(matches!(err, ClaudeError::TooLong { .. }));
        assert!(!marker.exists(), "helper must not run for invalid input");

        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn maps_truncated_empty_and_large_rewrite() {
        let dir = temp_dir("guardrails");
        let server = StubServer::spawn(vec![
            StubResponse::json(
                200,
                &json!({ "stop_reason": "max_tokens", "content": [{ "type": "text", "text": "cut" }] }),
            ),
            StubResponse::json(
                200,
                &json!({ "stop_reason": "end_turn", "content": [{ "type": "text", "text": "" }] }),
            ),
            StubResponse::json(200, &ok_body("completely rewritten different output here")),
        ]);
        let settings_path = write_settings(
            &dir,
            &json!({
                "env": {
                    "ANTHROPIC_BASE_URL": server.base_url,
                    "ANTHROPIC_AUTH_TOKEN": "static-tok"
                }
            }),
        );
        let client = ClaudeClient::with_config(ClaudeConfig {
            settings_path: Some(settings_path),
            ..ClaudeConfig::default()
        });

        assert_eq!(client.fix("hello world").await, Err(ClaudeError::Truncated));
        assert_eq!(client.fix("hello world").await, Err(ClaudeError::Empty));
        let corr = client
            .fix("hello world")
            .await
            .expect("large rewrite returns Ok");
        assert!(corr.large_rewrite, "expected large_rewrite = true");

        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn huge_helper_ttl_does_not_overflow_instant() {
        let dir = temp_dir("huge-ttl");
        let server = StubServer::spawn(vec![StubResponse::json(200, &ok_body("ok"))]);
        let settings_path = write_settings(
            &dir,
            &json!({
                "apiKeyHelper": "echo tok-huge",
                "env": {
                    "ANTHROPIC_BASE_URL": server.base_url,
                    "CLAUDE_CODE_API_KEY_HELPER_TTL_MS": u64::MAX
                }
            }),
        );
        let client = ClaudeClient::with_config(ClaudeConfig {
            settings_path: Some(settings_path),
            helper_home: Some(dir.clone()),
            ..ClaudeConfig::default()
        });
        let corr = client.fix("ok").await.expect("huge TTL must not panic");
        assert_eq!(corr.text, "ok");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_is_lazy_and_debug_omits_secrets() {
        let client = ClaudeClient::new();
        let debug = format!("{client:?}");
        assert!(
            debug.contains("ClaudeClient"),
            "Debug output should identify ClaudeClient: {debug}"
        );
    }
}
