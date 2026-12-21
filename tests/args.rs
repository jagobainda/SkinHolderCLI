use std::{ffi::OsString, process::Command as ProcessCommand};

use skinholder_cli::{
    args::{Command, parse},
    config::{Error, HOURS, Settings},
};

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

#[test]
fn binary_status_prints_local_state_or_a_fixed_error() {
    let mut command = ProcessCommand::new(env!("CARGO_BIN_EXE_skinholder-cli"));
    command.arg("status");
    #[cfg(unix)]
    let root = std::env::temp_dir().join(format!("skinholder-args-{}", std::process::id()));
    #[cfg(unix)]
    command
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"));

    let output = command.output().unwrap();

    #[cfg(unix)]
    let _ = std::fs::remove_dir_all(&root);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    match output.status.code() {
        Some(0) => {
            #[cfg(unix)]
            let sessions = ["Sin sesión"];
            #[cfg(windows)]
            let sessions = [
                "Sin sesión",
                "Sesión guardada",
                "Renovación sin confirmar",
                "Sesión caducada",
            ];
            assert!(
                sessions
                    .iter()
                    .any(|session| stdout.starts_with(&format!("Sesión: {session}\n"))),
                "{stdout}"
            );
            assert!(stderr.is_empty(), "{stderr}");
        }
        Some(1) => {
            let message = stderr
                .strip_prefix("skinholder-cli: ")
                .and_then(|message| message.strip_suffix('\n'))
                .unwrap_or_default();
            assert!(
                [Error::Storage, Error::Service, Error::Elevation]
                    .iter()
                    .any(|error| error.message() == message),
                "{stderr}"
            );
        }
        code => panic!("unexpected exit code {code:?}"),
    }
}
