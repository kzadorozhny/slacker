//! Repository build, packaging, signing, launch, and log tooling for Slacker.

mod app_test;
mod bundle;
mod cmd;
mod logs;
mod nsh;
mod paths;
mod plist;
mod run;
mod signing;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};

use crate::logs::LogMode;
use crate::paths::{BuildProfile, SIGNING_IDENTITY};
use crate::run::LaunchMode;
use crate::signing::SigningMode;

#[derive(Debug, Parser)]
#[command(
    name = "slacker-build",
    about = "Repository build, packaging, signing, launch, and log tooling for Slacker"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Create and trust the local self-signed code-signing certificate.
    InitSigning {
        #[arg(long, default_value = SIGNING_IDENTITY)]
        identity: String,
    },
    /// Build and sign `dist/Slacker.app`.
    Bundle(BuildArgs),
    /// Rebuild, sign, and launch `dist/Slacker.app`.
    Run(RunArgs),
    /// Stream or show Slacker logs from the unified macOS log.
    Logs {
        #[arg(long, value_name = "DURATION")]
        last: Option<String>,
    },
    /// Run Tier 2 off-screen macOS visual tests via NSH with piped output.
    VisualTest {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Launch the interactive Storybook walkthrough via NSH with piped output.
    Storybook {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Run Tier 3 live AppKit/AX host smoke verification against `dist/Slacker.app`.
    AppTest(AppTestArgs),
}

#[derive(Debug, Args)]
struct AppTestArgs {
    #[command(flatten)]
    build: BuildArgs,
    /// Optional directory for `screencapture -l <windowID>` snapshots of live panels.
    #[arg(long, alias = "screenshot-dir", value_name = "DIR")]
    capture: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct RunArgs {
    #[command(flatten)]
    build: BuildArgs,
    /// Run the bundle executable directly with attached stderr.
    #[arg(long, alias = "foreground")]
    direct: bool,
}

impl RunArgs {
    fn launch_mode(&self) -> LaunchMode {
        if self.direct {
            LaunchMode::Direct
        } else {
            LaunchMode::AppBundle
        }
    }
}

#[derive(Debug, Args)]
struct BuildArgs {
    #[arg(long)]
    release: bool,
    #[arg(long, conflicts_with = "sign")]
    ad_hoc: bool,
    #[arg(long, value_name = "IDENTITY", conflicts_with = "ad_hoc")]
    sign: Option<String>,
}

impl BuildArgs {
    fn into_parts(self) -> (BuildProfile, SigningMode) {
        let profile = if self.release {
            BuildProfile::Release
        } else {
            BuildProfile::Debug
        };
        let signing = if self.ad_hoc {
            SigningMode::AdHoc
        } else if let Some(identity) = self.sign {
            SigningMode::Identity(identity)
        } else {
            SigningMode::Auto
        };
        (profile, signing)
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match dispatch(cli.command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn dispatch(command: Command) -> Result<(), String> {
    match command {
        Command::InitSigning { identity } => signing::init_signing(&identity),
        Command::Bundle(args) => {
            let (profile, signing) = args.into_parts();
            bundle::bundle(profile, &signing).map(|_| ())
        }
        Command::Run(args) => {
            let mode = args.launch_mode();
            let (profile, signing) = args.build.into_parts();
            run::run(profile, &signing, mode)
        }
        Command::Logs { last } => {
            let mode = last.map_or(LogMode::Stream, LogMode::Last);
            logs::logs(&mode)
        }
        Command::VisualTest { args } => nsh::visual_test(&args),
        Command::Storybook { args } => nsh::storybook(&args),
        Command::AppTest(args) => {
            let (profile, signing) = args.build.into_parts();
            app_test::run(profile, &signing, args.capture.as_deref())
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser as _;

    use super::{Cli, Command};
    use crate::paths::{BuildProfile, SIGNING_IDENTITY};
    use crate::run::LaunchMode;
    use crate::signing::SigningMode;

    #[test]
    fn parses_init_signing_defaults_and_override() {
        let cli = Cli::try_parse_from(["slacker-build", "init-signing"])
            .expect("default init-signing should parse");
        assert!(
            matches!(cli.command, Command::InitSigning { identity } if identity == SIGNING_IDENTITY),
            "expected default signing identity"
        );

        let cli =
            Cli::try_parse_from(["slacker-build", "init-signing", "--identity", "Custom Cert"])
                .expect("custom init-signing should parse");
        assert!(
            matches!(cli.command, Command::InitSigning { identity } if identity == "Custom Cert"),
            "expected custom signing identity"
        );
    }

    #[test]
    fn parses_bundle_and_run_flags() {
        let cli = Cli::try_parse_from(["slacker-build", "bundle"]).expect("default bundle parses");
        match cli.command {
            Command::Bundle(args) => {
                assert_eq!(
                    args.into_parts(),
                    (BuildProfile::Debug, SigningMode::Auto),
                    "default bundle flags mismatch"
                );
            }
            other => panic!("expected Bundle, got {other:?}"),
        }

        let cli = Cli::try_parse_from(["slacker-build", "run", "--release", "--ad-hoc"])
            .expect("release ad-hoc run parses");
        match cli.command {
            Command::Run(args) => {
                assert_eq!(
                    args.launch_mode(),
                    LaunchMode::AppBundle,
                    "default run mode"
                );
                assert_eq!(
                    args.build.into_parts(),
                    (BuildProfile::Release, SigningMode::AdHoc),
                    "release ad-hoc run flags mismatch"
                );
            }
            other => panic!("expected Run, got {other:?}"),
        }

        let cli =
            Cli::try_parse_from(["slacker-build", "run", "--direct"]).expect("direct run parses");
        match cli.command {
            Command::Run(args) => {
                assert_eq!(args.launch_mode(), LaunchMode::Direct, "--direct mode");
            }
            other => panic!("expected Run, got {other:?}"),
        }

        let cli = Cli::try_parse_from(["slacker-build", "run", "--foreground"])
            .expect("foreground run alias parses");
        match cli.command {
            Command::Run(args) => {
                assert_eq!(
                    args.launch_mode(),
                    LaunchMode::Direct,
                    "--foreground alias mode"
                );
            }
            other => panic!("expected Run, got {other:?}"),
        }

        let cli = Cli::try_parse_from(["slacker-build", "bundle", "--sign", "My ID"])
            .expect("signed bundle parses");
        match cli.command {
            Command::Bundle(args) => {
                assert_eq!(
                    args.into_parts(),
                    (
                        BuildProfile::Debug,
                        SigningMode::Identity("My ID".to_string())
                    ),
                    "signed bundle flags mismatch"
                );
            }
            other => panic!("expected Bundle, got {other:?}"),
        }
    }

    #[test]
    fn rejects_conflicting_and_invalid_flags() {
        assert!(
            Cli::try_parse_from(["slacker-build", "bundle", "--ad-hoc", "--sign", "My ID"])
                .is_err(),
            "conflicting signing flags should fail"
        );
        assert!(
            Cli::try_parse_from(["slacker-build", "bundle", "--sign"]).is_err(),
            "missing --sign value should fail"
        );
        assert!(
            Cli::try_parse_from(["slacker-build", "logs", "--last"]).is_err(),
            "missing --last value should fail"
        );
        assert!(
            Cli::try_parse_from(["slacker-build", "unknown"]).is_err(),
            "unknown subcommand should fail"
        );
    }

    #[test]
    fn parses_logs_modes() {
        let cli = Cli::try_parse_from(["slacker-build", "logs"]).expect("default logs parses");
        assert!(
            matches!(cli.command, Command::Logs { last: None }),
            "expected streaming logs mode"
        );

        let cli = Cli::try_parse_from(["slacker-build", "logs", "--last", "10m"])
            .expect("logs --last parses");
        assert!(
            matches!(cli.command, Command::Logs { last: Some(d) } if d == "10m"),
            "expected --last 10m"
        );
    }

    #[test]
    fn parses_visual_test_and_storybook_args() {
        let cli = Cli::try_parse_from(["slacker-build", "visual-test"])
            .expect("default visual-test parses");
        assert!(
            matches!(cli.command, Command::VisualTest { args } if args.is_empty()),
            "expected empty visual-test args"
        );

        let cli = Cli::try_parse_from([
            "slacker-build",
            "visual-test",
            "--filter",
            "settings",
            "--reporter",
            "json",
        ])
        .expect("visual-test with trailing flags parses");
        assert!(
            matches!(
                cli.command,
                Command::VisualTest { args }
                if args == vec!["--filter", "settings", "--reporter", "json"]
            ),
            "expected forwarded visual-test flags"
        );

        let cli =
            Cli::try_parse_from(["slacker-build", "storybook"]).expect("default storybook parses");
        assert!(
            matches!(cli.command, Command::Storybook { args } if args.is_empty()),
            "expected empty storybook args"
        );

        let cli = Cli::try_parse_from(["slacker-build", "storybook", "--window-size", "800x600"])
            .expect("storybook with trailing flags parses");
        assert!(
            matches!(
                cli.command,
                Command::Storybook { args }
                if args == vec!["--window-size", "800x600"]
            ),
            "expected forwarded storybook flags"
        );
    }

    #[test]
    fn parses_app_test_flags_and_alias() {
        let cli = Cli::try_parse_from(["slacker-build", "app-test"])
            .expect("default app-test should parse");
        match cli.command {
            Command::AppTest(args) => {
                assert_eq!(
                    args.build.into_parts(),
                    (BuildProfile::Debug, SigningMode::Auto),
                    "default app-test build flags mismatch"
                );
                assert_eq!(args.capture, None, "default app-test has no capture dir");
            }
            other => panic!("expected AppTest, got {other:?}"),
        }

        let cli = Cli::try_parse_from([
            "slacker-build",
            "app-test",
            "--release",
            "--ad-hoc",
            "--capture",
            "/tmp/caps",
        ])
        .expect("app-test with --capture should parse");
        match cli.command {
            Command::AppTest(args) => {
                assert_eq!(
                    args.build.into_parts(),
                    (BuildProfile::Release, SigningMode::AdHoc),
                    "app-test release ad-hoc flags mismatch"
                );
                assert_eq!(
                    args.capture,
                    Some(std::path::PathBuf::from("/tmp/caps")),
                    "capture dir mismatch"
                );
            }
            other => panic!("expected AppTest, got {other:?}"),
        }

        let cli = Cli::try_parse_from(["slacker-build", "app-test", "--screenshot-dir", "out"])
            .expect("app-test with --screenshot-dir alias should parse");
        match cli.command {
            Command::AppTest(args) => {
                assert_eq!(
                    args.capture,
                    Some(std::path::PathBuf::from("out")),
                    "screenshot-dir alias mismatch"
                );
            }
            other => panic!("expected AppTest, got {other:?}"),
        }
    }
}
