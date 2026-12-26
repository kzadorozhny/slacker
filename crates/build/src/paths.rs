//! Shared workspace paths and app bundle constants for slacker-build.

use std::env;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

pub(crate) const APP_NAME: &str = "Slacker";
pub(crate) const BUNDLE_NAME: &str = "Slacker.app";
pub(crate) const BUNDLE_ID: &str = "com.kzadorozhny.slacker";
pub(crate) const EXEC_NAME: &str = "slacker";
pub(crate) const SIGNING_IDENTITY: &str = "Slacker Dev";
pub(crate) const LOG_SUBSYSTEM: &str = "com.kzadorozhny.slacker";

/// Cargo build profile for the `slacker` binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BuildProfile {
    Debug,
    Release,
}

impl BuildProfile {
    pub(crate) fn target_subdir(self) -> &'static str {
        match self {
            Self::Debug => "debug",
            Self::Release => "release",
        }
    }

    pub(crate) fn target_binary(self, root: &Path) -> PathBuf {
        let override_dir = env::var_os("CARGO_TARGET_DIR");
        self.target_binary_with_dir(root, override_dir.as_deref())
    }

    fn target_binary_with_dir(self, root: &Path, cargo_target_dir: Option<&OsStr>) -> PathBuf {
        let target_dir = cargo_target_dir
            .filter(|val| !val.is_empty())
            .map_or_else(|| root.join("target"), |val| root.join(val));
        target_dir.join(self.target_subdir()).join(EXEC_NAME)
    }
}

/// Returns the workspace root directory derived from `CARGO_MANIFEST_DIR`.
pub(crate) fn workspace_root() -> Result<PathBuf, String> {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or_else(|| {
            format!(
                "could not resolve workspace root from {}",
                manifest_dir.display()
            )
        })
}

/// Returns the output `.app` bundle directory (`<root>/dist/Slacker.app`).
pub(crate) fn dist_bundle(root: &Path) -> PathBuf {
    root.join("dist").join(BUNDLE_NAME)
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::path::{Path, PathBuf};

    use super::BuildProfile;

    #[test]
    fn target_binary_honors_cargo_target_dir() {
        let root = Path::new("/repo");
        assert_eq!(
            BuildProfile::Debug.target_binary_with_dir(root, None),
            PathBuf::from("/repo/target/debug/slacker"),
            "default target dir mismatch"
        );
        assert_eq!(
            BuildProfile::Release.target_binary_with_dir(root, Some(OsStr::new(""))),
            PathBuf::from("/repo/target/release/slacker"),
            "empty CARGO_TARGET_DIR should fall back to default"
        );
        assert_eq!(
            BuildProfile::Debug.target_binary_with_dir(root, Some(OsStr::new("custom-target"))),
            PathBuf::from("/repo/custom-target/debug/slacker"),
            "relative CARGO_TARGET_DIR mismatch"
        );
        assert_eq!(
            BuildProfile::Release.target_binary_with_dir(root, Some(OsStr::new("/abs/target"))),
            PathBuf::from("/abs/target/release/slacker"),
            "absolute CARGO_TARGET_DIR mismatch"
        );
    }
}
