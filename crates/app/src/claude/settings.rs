//! User-level `~/.claude/settings.json` loader with `mtime` caching.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde_json::Value;

use super::error::ClaudeError;
use super::token::Token;

/// Compiled-in default Haiku model when `env.ANTHROPIC_DEFAULT_HAIKU_MODEL` is unset.
pub(crate) const DEFAULT_MODEL: &str = "claude-haiku-5-5";

/// Default `apiKeyHelper` cache TTL (5 minutes).
pub(crate) const DEFAULT_HELPER_TTL: Duration = Duration::from_mins(5);

const MESSAGES_PATH: &str = "/v1/messages";

/// Credential configuration resolved from user-level Claude Code settings.
#[derive(Debug)]
pub(crate) enum CredentialSource {
    /// Run `command` via `/bin/sh -c` and cache its output for `ttl`.
    Helper { command: String, ttl: Duration },
    /// Static credential from `env.ANTHROPIC_AUTH_TOKEN` or `env.ANTHROPIC_API_KEY`.
    Static(Token),
}

/// Parsed Claude API settings.
#[derive(Debug)]
pub(crate) struct Settings {
    pub(crate) endpoint: String,
    pub(crate) model: String,
    pub(crate) credential: CredentialSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    modified: SystemTime,
    len: u64,
}

/// Reads and caches `~/.claude/settings.json`, re-parsing whenever its metadata changes.
#[derive(Debug)]
pub(crate) struct SettingsStore {
    path: PathBuf,
    stamp: Option<FileStamp>,
    cached: Option<Settings>,
    generation: u64,
}

impl SettingsStore {
    /// Creates a store pointing at `path` without touching the filesystem.
    pub(crate) const fn new(path: PathBuf) -> Self {
        Self {
            path,
            stamp: None,
            cached: None,
            generation: 0,
        }
    }

    /// Returns the default user-level `~/.claude/settings.json` path if `HOME` is set.
    pub(crate) fn default_path() -> Option<PathBuf> {
        let home = std::env::var_os("HOME")?;
        if home.is_empty() {
            return None;
        }
        Some(PathBuf::from(home).join(".claude").join("settings.json"))
    }

    /// Stats the settings file and re-parses it if its `mtime` or length changed.
    ///
    /// Returns the cached [`Settings`] alongside a monotonic generation number that
    /// increments whenever the file is re-parsed.
    pub(crate) fn load(&mut self) -> Result<(&Settings, u64), ClaudeError> {
        let meta = fs::metadata(&self.path).map_err(|err| {
            ClaudeError::NotConfigured(format!("cannot stat {}: {err}", self.path.display()))
        })?;
        let modified = meta.modified().map_err(|err| {
            ClaudeError::NotConfigured(format!(
                "cannot read mtime for {}: {err}",
                self.path.display()
            ))
        })?;
        let stamp = FileStamp {
            modified,
            len: meta.len(),
        };

        if self.stamp != Some(stamp) || self.cached.is_none() {
            let parsed = read_and_parse(&self.path)?;
            self.stamp = Some(stamp);
            self.cached = Some(parsed);
            self.generation = self.generation.wrapping_add(1);
        }

        let settings = self
            .cached
            .as_ref()
            .expect("settings cache populated immediately above");
        Ok((settings, self.generation))
    }
}

/// Checks user-level `~/.claude/settings.json` without exposing credentials (ADR 0003).
///
/// Returns the configured model name when ready, or a non-secret configuration
/// error detail when missing or invalid.
pub(crate) fn check_user_settings() -> Result<String, String> {
    let Some(path) = SettingsStore::default_path() else {
        return Err(String::from("HOME directory is not set"));
    };
    let mut store = SettingsStore::new(path);
    store
        .load()
        .map(|(settings, _)| settings.model.clone())
        .map_err(|err| match err {
            ClaudeError::NotConfigured(detail) => detail,
            other => other.to_string(),
        })
}

fn read_and_parse(path: &Path) -> Result<Settings, ClaudeError> {
    let bytes = fs::read(path).map_err(|err| {
        ClaudeError::NotConfigured(format!("cannot read {}: {err}", path.display()))
    })?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|err| {
        ClaudeError::NotConfigured(format!("invalid JSON in {}: {err}", path.display()))
    })?;
    parse_settings(&value)
}

fn parse_settings(root: &Value) -> Result<Settings, ClaudeError> {
    let obj = root
        .as_object()
        .ok_or_else(|| ClaudeError::NotConfigured("settings root must be a JSON object".into()))?;
    let env = obj.get("env").and_then(Value::as_object);

    let base_url = env
        .and_then(|map| non_empty_str(map.get("ANTHROPIC_BASE_URL")))
        .ok_or_else(|| ClaudeError::NotConfigured("missing env.ANTHROPIC_BASE_URL".into()))?;
    let endpoint = build_endpoint(base_url)?;

    let model = env
        .and_then(|map| non_empty_str(map.get("ANTHROPIC_DEFAULT_HAIKU_MODEL")))
        .unwrap_or(DEFAULT_MODEL)
        .to_owned();

    let credential = parse_credential(obj, env)?;

    Ok(Settings {
        endpoint,
        model,
        credential,
    })
}

fn parse_credential(
    obj: &serde_json::Map<String, Value>,
    env: Option<&serde_json::Map<String, Value>>,
) -> Result<CredentialSource, ClaudeError> {
    if let Some(command) = non_empty_str(obj.get("apiKeyHelper")) {
        let ttl = env
            .and_then(|map| map.get("CLAUDE_CODE_API_KEY_HELPER_TTL_MS"))
            .and_then(parse_ttl_ms)
            .unwrap_or(DEFAULT_HELPER_TTL);
        return Ok(CredentialSource::Helper {
            command: command.to_owned(),
            ttl,
        });
    }

    if let Some(raw) = env.and_then(|map| non_empty_str(map.get("ANTHROPIC_AUTH_TOKEN"))) {
        let token = Token::from_raw(raw.to_owned()).map_err(|err| {
            ClaudeError::NotConfigured(format!("invalid ANTHROPIC_AUTH_TOKEN: {err}"))
        })?;
        return Ok(CredentialSource::Static(token));
    }

    if let Some(raw) = env.and_then(|map| non_empty_str(map.get("ANTHROPIC_API_KEY"))) {
        let token = Token::from_raw(raw.to_owned()).map_err(|err| {
            ClaudeError::NotConfigured(format!("invalid ANTHROPIC_API_KEY: {err}"))
        })?;
        return Ok(CredentialSource::Static(token));
    }

    Err(ClaudeError::NotConfigured(
        "missing apiKeyHelper, env.ANTHROPIC_AUTH_TOKEN, or env.ANTHROPIC_API_KEY".into(),
    ))
}

fn build_endpoint(base_url: &str) -> Result<String, ClaudeError> {
    if !base_url.starts_with("http://") && !base_url.starts_with("https://") {
        return Err(ClaudeError::NotConfigured(
            "env.ANTHROPIC_BASE_URL must start with http:// or https://".into(),
        ));
    }
    let trimmed = base_url.trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(ClaudeError::NotConfigured(
            "env.ANTHROPIC_BASE_URL is empty".into(),
        ));
    }
    Ok(format!("{trimmed}{MESSAGES_PATH}"))
}

fn non_empty_str(value: Option<&Value>) -> Option<&str> {
    let text = value?.as_str()?.trim();
    (!text.is_empty()).then_some(text)
}

fn parse_ttl_ms(value: &Value) -> Option<Duration> {
    let ms = match value {
        Value::Number(num) => num.as_u64()?,
        Value::String(text) => text.trim().parse::<u64>().ok()?,
        _ => return None,
    };
    Some(Duration::from_millis(ms))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use serde_json::json;

    use super::*;

    fn temp_settings_path(tag: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "slacker-settings-{tag}-{}-{id}.json",
            std::process::id()
        ))
    }

    #[test]
    fn parses_helper_custom_model_and_string_or_numeric_ttl() {
        let val = json!({
            "apiKeyHelper": "/usr/local/bin/my-helper",
            "env": {
                "ANTHROPIC_BASE_URL": "https://gw.example.com/",
                "ANTHROPIC_DEFAULT_HAIKU_MODEL": "claude-haiku-custom",
                "CLAUDE_CODE_API_KEY_HELPER_TTL_MS": "12000"
            }
        });
        let settings = parse_settings(&val).expect("settings should parse");
        assert_eq!(settings.endpoint, "https://gw.example.com/v1/messages");
        assert_eq!(settings.model, "claude-haiku-custom");
        match settings.credential {
            CredentialSource::Helper { command, ttl } => {
                assert_eq!(command, "/usr/local/bin/my-helper");
                assert_eq!(ttl, Duration::from_secs(12));
            }
            CredentialSource::Static(_) => panic!("expected helper credential"),
        }

        let numeric = json!({
            "apiKeyHelper": "echo tok",
            "env": {
                "ANTHROPIC_BASE_URL": "http://127.0.0.1:8080",
                "CLAUDE_CODE_API_KEY_HELPER_TTL_MS": 45000
            }
        });
        let parsed = parse_settings(&numeric).expect("numeric TTL should parse");
        assert_eq!(parsed.model, DEFAULT_MODEL);
        match parsed.credential {
            CredentialSource::Helper { ttl, .. } => {
                assert_eq!(ttl, Duration::from_secs(45));
            }
            CredentialSource::Static(_) => panic!("expected helper credential"),
        }
    }

    #[test]
    fn prefers_helper_then_auth_token_then_api_key() {
        let both = json!({
            "apiKeyHelper": "echo helper",
            "env": {
                "ANTHROPIC_BASE_URL": "http://127.0.0.1:9",
                "ANTHROPIC_AUTH_TOKEN": "auth-tok",
                "ANTHROPIC_API_KEY": "api-key"
            }
        });
        assert!(matches!(
            parse_settings(&both).expect("parse").credential,
            CredentialSource::Helper { .. }
        ));

        let static_both = json!({
            "env": {
                "ANTHROPIC_BASE_URL": "http://127.0.0.1:9",
                "ANTHROPIC_AUTH_TOKEN": "auth-tok",
                "ANTHROPIC_API_KEY": "api-key"
            }
        });
        match parse_settings(&static_both).expect("parse").credential {
            CredentialSource::Static(tok) => assert_eq!(tok.expose(), "auth-tok"),
            CredentialSource::Helper { .. } => panic!("expected static auth token"),
        }

        let api_only = json!({
            "env": {
                "ANTHROPIC_BASE_URL": "http://127.0.0.1:9",
                "ANTHROPIC_API_KEY": "api-key"
            }
        });
        match parse_settings(&api_only).expect("parse").credential {
            CredentialSource::Static(tok) => assert_eq!(tok.expose(), "api-key"),
            CredentialSource::Helper { .. } => panic!("expected static api key"),
        }
    }

    #[test]
    fn rejects_missing_base_url_bad_scheme_and_missing_credentials() {
        let no_url = json!({ "apiKeyHelper": "echo tok" });
        assert!(matches!(
            parse_settings(&no_url),
            Err(ClaudeError::NotConfigured(_))
        ));

        let bad_scheme = json!({
            "apiKeyHelper": "echo tok",
            "env": { "ANTHROPIC_BASE_URL": "ftp://example.com" }
        });
        assert!(matches!(
            parse_settings(&bad_scheme),
            Err(ClaudeError::NotConfigured(_))
        ));

        let no_cred = json!({
            "env": { "ANTHROPIC_BASE_URL": "http://127.0.0.1:9" }
        });
        assert!(matches!(
            parse_settings(&no_cred),
            Err(ClaudeError::NotConfigured(_))
        ));
    }

    #[test]
    fn caches_until_file_changes() {
        let path = temp_settings_path("cache");
        let first = json!({
            "apiKeyHelper": "echo one",
            "env": { "ANTHROPIC_BASE_URL": "http://127.0.0.1:1001" }
        });
        fs::write(&path, serde_json::to_vec(&first).expect("serialize")).expect("write");

        let mut store = SettingsStore::new(path.clone());
        let (s1, g1) = store.load().expect("first load");
        assert_eq!(s1.endpoint, "http://127.0.0.1:1001/v1/messages");
        assert_eq!(g1, 1);

        let (_s2, g2) = store.load().expect("cached load");
        assert_eq!(g2, g1, "unchanged file must reuse cached settings");

        let second = json!({
            "apiKeyHelper": "echo two-longer-cmd",
            "env": { "ANTHROPIC_BASE_URL": "http://127.0.0.1:2002" }
        });
        fs::write(&path, serde_json::to_vec(&second).expect("serialize")).expect("rewrite");
        let (s3, g3) = store.load().expect("reloaded settings");
        assert_eq!(s3.endpoint, "http://127.0.0.1:2002/v1/messages");
        assert_eq!(g3, 2, "changed file must bump generation");

        let _ = fs::remove_file(&path);
    }
}
