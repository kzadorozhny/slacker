//! Builds, assembles, and signs `dist/Slacker.app`.

use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;

use crate::cmd;
use crate::paths::{BuildProfile, EXEC_NAME, dist_bundle, workspace_root};
use crate::plist::render_info_plist;
use crate::signing::{SigningMode, codesign_bundle};

/// Builds `slacker`, creates `dist/Slacker.app`, signs it, and returns the bundle path.
pub(crate) fn bundle(profile: BuildProfile, signing: &SigningMode) -> Result<PathBuf, String> {
    let root = workspace_root()?;
    let mut args = vec!["build", "-p", EXEC_NAME];
    if profile == BuildProfile::Release {
        args.push("--release");
    }
    cmd::run_passthrough(
        &duct::cmd("cargo", args).dir(&root),
        "cargo build -p slacker",
    )?;

    let src_bin = profile.target_binary(&root);
    let app_dir = dist_bundle(&root);
    let contents_dir = app_dir.join("Contents");
    let macos_dir = contents_dir.join("MacOS");

    match fs::remove_dir_all(&app_dir) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(format!("failed to remove {}: {err}", app_dir.display())),
    }
    fs::create_dir_all(&macos_dir)
        .map_err(|err| format!("failed to create {}: {err}", macos_dir.display()))?;

    let dst_bin = macos_dir.join(EXEC_NAME);
    fs::copy(&src_bin, &dst_bin).map_err(|err| {
        format!(
            "failed to copy {} to {}: {err}",
            src_bin.display(),
            dst_bin.display()
        )
    })?;
    fs::set_permissions(&dst_bin, fs::Permissions::from_mode(0o755))
        .map_err(|err| format!("failed to chmod {}: {err}", dst_bin.display()))?;

    let plist_path = contents_dir.join("Info.plist");
    let plist = render_info_plist(env!("CARGO_PKG_VERSION"));
    fs::write(&plist_path, plist)
        .map_err(|err| format!("failed to write {}: {err}", plist_path.display()))?;

    codesign_bundle(&app_dir, signing)?;
    println!("Built bundle at {}.", app_dir.display());
    Ok(app_dir)
}
