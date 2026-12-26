//! Local code-signing identity creation and bundle signing for macOS.

use std::env;
use std::fmt::Write as _;
use std::fs::{self, DirBuilder, File};
use std::io::Read as _;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use duct::cmd as duct_cmd;

use crate::cmd;
use crate::paths::SIGNING_IDENTITY;

const SIGN_IDENTITY_ENV: &str = "SLACKER_SIGN_IDENTITY";
// Use macOS LibreSSL explicitly so PKCS#12 output stays compatible with `security import`
// even when Homebrew OpenSSL 3/4 is earlier on PATH.
const SYSTEM_OPENSSL: &str = "/usr/bin/openssl";
const CODESIGN_PATH: &str = "/usr/bin/codesign";

/// How `bundle` chooses the code-signing identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SigningMode {
    /// Use `SLACKER_SIGN_IDENTITY` if set, else `SIGNING_IDENTITY` if present, else ad-hoc (`-`).
    Auto,
    /// Force ad-hoc signing (`-`).
    AdHoc,
    /// Sign with the given keychain identity name.
    Identity(String),
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn create() -> Result<Self, String> {
        let pid = std::process::id();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |dur| dur.as_nanos());
        let path = env::temp_dir().join(format!("slacker-signing-{pid}-{nanos}"));
        DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|err| format!("failed to create temp dir {}: {err}", path.display()))?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Checks whether a valid code-signing identity matching `identity` exists in the keychain.
pub(crate) fn has_signing_identity(identity: &str) -> Result<bool, String> {
    let stdout = cmd::capture_stdout(
        &duct_cmd!("security", "find-identity", "-v", "-p", "codesigning"),
        "security find-identity",
    )?;
    Ok(parse_identity_present(&stdout, identity))
}

/// Parses `security find-identity -v -p codesigning` output for an exact quoted identity match.
pub(crate) fn parse_identity_present(stdout: &str, identity: &str) -> bool {
    let needle = format!("\"{identity}\"");
    stdout
        .lines()
        .any(|line| line.trim_end().ends_with(&needle))
}

/// Creates and trusts a self-signed code-signing identity in the user's login keychain.
pub(crate) fn init_signing(identity: &str) -> Result<(), String> {
    if identity.trim().is_empty() || identity.contains('\n') || identity.contains('\r') {
        return Err(format!("invalid signing identity name: {identity:?}"));
    }

    if has_signing_identity(identity)? {
        println!("Signing identity {identity:?} already exists in the login keychain.");
        return Ok(());
    }

    let keychain = login_keychain_path()?;
    let tmp = TempDir::create()?;
    let config_path = tmp.path().join("openssl.cnf");
    let key_path = tmp.path().join("key.pem");
    let cert_path = tmp.path().join("cert.pem");
    let p12_path = tmp.path().join("identity.p12");
    let pass_path = tmp.path().join("p12.pass");

    let config = format!(
        "[req]\n\
         distinguished_name = dn\n\
         prompt = no\n\
         x509_extensions = v3_codesign\n\n\
         [dn]\n\
         CN = {identity}\n\n\
         [v3_codesign]\n\
         basicConstraints = critical, CA:FALSE\n\
         keyUsage = critical, digitalSignature\n\
         extendedKeyUsage = critical, codeSigning\n"
    );
    fs::write(&config_path, config)
        .map_err(|err| format!("failed to write {}: {err}", config_path.display()))?;

    let password = random_hex_secret()?;
    fs::write(&pass_path, &password)
        .map_err(|err| format!("failed to write {}: {err}", pass_path.display()))?;

    cmd::run_checked(
        &duct_cmd!(
            SYSTEM_OPENSSL,
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-days",
            "3650",
            "-config",
            &config_path,
            "-keyout",
            &key_path,
            "-out",
            &cert_path,
        ),
        "openssl req",
    )?;

    let pass_arg = format!("file:{}", pass_path.display());
    cmd::run_checked(
        &duct_cmd!(
            SYSTEM_OPENSSL,
            "pkcs12",
            "-export",
            "-inkey",
            &key_path,
            "-in",
            &cert_path,
            "-out",
            &p12_path,
            "-passout",
            &pass_arg,
        ),
        "openssl pkcs12",
    )?;

    cmd::run_checked(
        &duct_cmd!(
            "security",
            "import",
            &p12_path,
            "-k",
            &keychain,
            "-P",
            &password,
            "-T",
            CODESIGN_PATH,
        ),
        "security import",
    )?;

    cmd::run_checked(
        &duct_cmd!(
            "security",
            "add-trusted-cert",
            "-p",
            "codeSign",
            "-k",
            &keychain,
            &cert_path,
        ),
        "security add-trusted-cert",
    )?;

    println!(
        "Created and trusted signing identity {identity:?} in {}.",
        keychain.display()
    );
    Ok(())
}

enum ResolvedIdentity {
    AdHoc,
    Named(String),
}

impl ResolvedIdentity {
    fn as_codesign_arg(&self) -> &str {
        match self {
            Self::AdHoc => "-",
            Self::Named(name) => name.as_str(),
        }
    }
}

/// Signs and strictly verifies `app_dir` according to `mode`.
pub(crate) fn codesign_bundle(app_dir: &Path, mode: &SigningMode) -> Result<(), String> {
    let identity = resolve_identity(mode)?;
    cmd::run_checked(
        &duct_cmd!(
            CODESIGN_PATH,
            "--force",
            "--sign",
            identity.as_codesign_arg(),
            app_dir
        ),
        "codesign",
    )?;
    cmd::run_checked(
        &duct_cmd!(CODESIGN_PATH, "--verify", "--strict", app_dir),
        "codesign --verify",
    )?;
    match &identity {
        ResolvedIdentity::AdHoc => println!("Signed {} (ad-hoc).", app_dir.display()),
        ResolvedIdentity::Named(name) => {
            println!("Signed {} with identity {name:?}.", app_dir.display());
        }
    }
    Ok(())
}

fn resolve_identity(mode: &SigningMode) -> Result<ResolvedIdentity, String> {
    match mode {
        SigningMode::AdHoc => Ok(ResolvedIdentity::AdHoc),
        SigningMode::Identity(name) => Ok(ResolvedIdentity::Named(name.clone())),
        SigningMode::Auto => {
            if let Ok(from_env) = env::var(SIGN_IDENTITY_ENV) {
                let trimmed = from_env.trim();
                if !trimmed.is_empty() {
                    return Ok(ResolvedIdentity::Named(trimmed.to_string()));
                }
            }
            if has_signing_identity(SIGNING_IDENTITY)? {
                Ok(ResolvedIdentity::Named(SIGNING_IDENTITY.to_string()))
            } else {
                println!(
                    "Note: signing identity {SIGNING_IDENTITY:?} not found; falling back to ad-hoc signing. Run `mise run init-signing` so macOS Accessibility approval persists across rebuilds."
                );
                Ok(ResolvedIdentity::AdHoc)
            }
        }
    }
}

fn login_keychain_path() -> Result<PathBuf, String> {
    let home = env::var_os("HOME").ok_or_else(|| "HOME is not set".to_string())?;
    Ok(PathBuf::from(home)
        .join("Library")
        .join("Keychains")
        .join("login.keychain-db"))
}

fn random_hex_secret() -> Result<String, String> {
    let mut bytes = [0u8; 24];
    let mut file =
        File::open("/dev/urandom").map_err(|err| format!("failed to open /dev/urandom: {err}"))?;
    file.read_exact(&mut bytes)
        .map_err(|err| format!("failed to read /dev/urandom: {err}"))?;
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(hex, "{byte:02x}");
    }
    Ok(hex)
}

#[cfg(test)]
mod tests {
    use super::parse_identity_present;

    const SAMPLE_OUTPUT: &str = "\
  1) 0123456789ABCDEF0123456789ABCDEF01234567 \"Slacker Dev\"
  2) FEDCBA9876543210FEDCBA9876543210FEDCBA98 \"Slacker Dev Extra\"
     2 valid identities found
";

    #[test]
    fn finds_exact_quoted_identity() {
        assert!(
            parse_identity_present(SAMPLE_OUTPUT, "Slacker Dev"),
            "expected to find exact identity"
        );
        assert!(
            !parse_identity_present(SAMPLE_OUTPUT, "Slacker"),
            "prefix should not match full identity"
        );
        assert!(
            !parse_identity_present("     0 valid identities found\n", "Slacker Dev"),
            "empty list should not match"
        );
    }
}
