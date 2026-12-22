use std::{ffi::OsString, process::Command as ProcessCommand};

#[cfg(unix)]
use skinholder_cli::config;
use skinholder_cli::{
    args::{Command, parse},
    config::{Error, HOURS, Settings},
};

#[cfg(unix)]
#[path = "fixtures/profile.rs"]
mod profile;

fn parse_slice(args: &[&str]) -> Result<Command, &'static str> {
    parse(args.iter().map(OsString::from))
}

#[test]
fn empty_arguments_select_tui() {
    assert_eq!(parse_slice(&[]), Ok(Command::Tui));
}

#[test]
fn recognizes_every_subcommand() {
    for (arg, expected) in [
        ("run", Command::Run),
        ("install", Command::Install),
        ("uninstall", Command::Uninstall),
        ("status", Command::Status),
        ("run-once", Command::RunOnce),
    ] {
        assert_eq!(parse_slice(&[arg]), Ok(expected), "{arg}");
    }
}

#[test]
fn rejects_invalid_and_extra_arguments_without_echo() {
    for args in [
        &["--bogus"][..],
        &["--secret=token"],
        &["-h"],
        &["--help"],
        &["-V"],
        &["--version"],
        &[""],
        &["RUN"],
        &["run "],
        &[" run"],
        &["run_once"],
        &["--"],
        &["secret"],
        &["run", "secret"],
        &["status", "--secret"],
        &["install", "extra"],
        &["run-once", "run"],
    ] {
        let error = parse_slice(args).expect_err(&format!("{args:?}"));

        assert!(!error.is_empty());
        assert!(!error.contains("bogus"), "{error}");
        assert!(!error.contains("secret"), "{error}");
        assert!(!error.contains("token"), "{error}");
        assert!(!error.contains("extra"), "{error}");
    }
}

#[test]
fn rejects_non_utf8_arguments() {
    #[cfg(windows)]
    let invalid = {
        use std::os::windows::ffi::OsStringExt;
        OsString::from_wide(&[0xD800])
    };
    #[cfg(unix)]
    let invalid = {
        use std::os::unix::ffi::OsStringExt;
        OsString::from_vec(vec![0xff])
    };

    assert!(parse(std::iter::once(invalid)).is_err());
}

#[test]
fn defaults_and_error_messages_are_configured() {
    assert_eq!(HOURS, [1, 4, 7, 10, 13, 16, 19, 22]);
    assert_eq!(
        Settings::default(),
        Settings {
            api_url: "https://shapi.jagoba.dev".to_string(),
            hours: Vec::new(),
        }
    );

    for error in [
        Error::InvalidUrl,
        Error::InvalidSettings,
        Error::Storage,
        Error::Busy,
        Error::Credentials,
        Error::RateLimited,
        Error::Network,
        Error::Api,
        Error::Expired,
        Error::Uncertain,
        Error::Cancelled,
        Error::Service,
        Error::Terminal,
        Error::Time,
        Error::Holdings,
        Error::Elevation,
    ] {
        assert!(!error.message().is_empty(), "{error:?}");
    }
}

#[test]
fn binary_rejects_bogus_argument_with_exit_code_2_and_no_echo() {
    let output = ProcessCommand::new(env!("CARGO_BIN_EXE_skinholder-cli"))
        .arg("--bogus")
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.trim().is_empty());
    assert!(!stderr.contains("bogus"), "{stderr}");
}

#[cfg(target_os = "linux")]
#[test]
fn binary_keeps_exit_code_2_when_stderr_write_fails() {
    let full = std::fs::File::options()
        .write(true)
        .open("/dev/full")
        .unwrap();

    let status = ProcessCommand::new(env!("CARGO_BIN_EXE_skinholder-cli"))
        .arg("--bogus")
        .stderr(full)
        .status()
        .unwrap();

    assert_eq!(status.code(), Some(2));
}

#[cfg(unix)]
#[test]
fn binary_status_prints_local_state_or_a_fixed_error() {
    let profile = profile::Profile::new();
    let paths = &profile.paths;

    let output = ProcessCommand::new(env!("CARGO_BIN_EXE_skinholder-cli"))
        .arg("status")
        .env("XDG_CONFIG_HOME", paths.config.canonicalize().unwrap())
        .env("XDG_STATE_HOME", paths.state.canonicalize().unwrap())
        .output()
        .unwrap();

    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    match output.status.code() {
        Some(0) => {
            assert!(stdout.starts_with("Sesión: Sin sesión\n"), "{stdout}");
            assert!(stderr.is_empty(), "{stderr}");
        }
        Some(1) => assert!(
            [Error::Storage, Error::Service]
                .iter()
                .any(|error| stderr == format!("skinholder-cli: {}\n", error.message())),
            "{stderr}"
        ),
        code => panic!("unexpected exit code {code:?}"),
    }
}

#[cfg(windows)]
#[test]
fn binary_status_reports_storage_error_without_program_data() {
    let output = ProcessCommand::new(env!("CARGO_BIN_EXE_skinholder-cli"))
        .arg("status")
        .env_remove("ProgramData")
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        "skinholder-cli: Error de almacenamiento local\n"
    );
}
