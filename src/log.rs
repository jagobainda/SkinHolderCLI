use jiff::Timestamp;
use serde::Serialize;

use crate::{
    config::{Error, Paths},
    registro::{ResultCode, RunOutcome},
};

const MARKETS: [&str; 3] = ["steam", "cs_float", "buff"];

#[derive(Serialize)]
struct Attempt {
    at: Timestamp,
    result: &'static str,
    issues: Vec<&'static str>,
    error: Option<&'static str>,
}

#[derive(Serialize)]
struct Failure {
    at: Timestamp,
    error: &'static str,
}

pub(crate) fn record(paths: &Paths, outcome: &RunOutcome) -> Result<(), Error> {
    let line = attempt_line(outcome)?;
    write(paths, &line, outcome.result == ResultCode::Saved)
}

pub(crate) fn failure(paths: &Paths, error: Error) -> Result<(), Error> {
    let line = failure_line(Timestamp::now(), error)?;
    #[cfg(windows)]
    let _lock = crate::config::try_run_lock(paths)?;
    write(paths, &line, false)
}

fn attempt_line(outcome: &RunOutcome) -> Result<String, Error> {
    let issues = MARKETS
        .iter()
        .zip(&outcome.markets)
        .filter(|(_, stats)| stats.missing > 0 || stats.warnings > 0)
        .map(|(name, _)| *name)
        .collect();
    serde_json::to_string(&Attempt {
        at: outcome.finished_at,
        result: result_code(outcome.result),
        issues,
        error: outcome.error.map(error_code),
    })
    .map_err(|_| Error::Storage)
}

fn failure_line(now: Timestamp, error: Error) -> Result<String, Error> {
    let at = Timestamp::from_second(now.as_second()).map_err(|_| Error::Time)?;
    serde_json::to_string(&Failure {
        at,
        error: error_code(error),
    })
    .map_err(|_| Error::Storage)
}

fn result_code(result: ResultCode) -> &'static str {
    match result {
        ResultCode::Saved => "saved",
        ResultCode::Partial => "partial",
        ResultCode::Failed => "failed",
        ResultCode::Expired => "expired",
        ResultCode::Cancelled => "cancelled",
    }
}

fn error_code(error: Error) -> &'static str {
    match error {
        Error::InvalidUrl => "invalid_url",
        Error::InvalidSettings => "invalid_settings",
        Error::Storage => "storage",
        Error::Busy => "busy",
        Error::Credentials => "credentials",
        Error::RateLimited => "rate_limited",
        Error::Network => "network",
        Error::Api => "api",
        Error::Expired => "expired",
        Error::Uncertain => "uncertain",
        Error::Cancelled => "cancelled",
        Error::Service => "service",
        Error::Terminal => "terminal",
        Error::Time => "time",
    }
}

#[cfg(unix)]
fn write(_paths: &Paths, line: &str, success: bool) -> Result<(), Error> {
    use std::io::{self, IsTerminal, Write};

    use ratatui::crossterm::terminal;

    if io::stderr().is_terminal() && terminal::is_raw_mode_enabled().unwrap_or(false) {
        return journal(line, success);
    }
    let written = if success && stdout_is_journal() {
        writeln!(io::stdout().lock(), "{line}")
    } else {
        writeln!(io::stderr().lock(), "{line}")
    };
    written.map_err(|_| Error::Storage)
}

#[cfg(unix)]
fn stdout_is_journal() -> bool {
    use std::{fs::File, io, os::fd::AsFd, os::unix::fs::MetadataExt};

    let Some(expected) = std::env::var_os("JOURNAL_STREAM") else {
        return false;
    };
    let Ok(stdout) = io::stdout().as_fd().try_clone_to_owned() else {
        return false;
    };
    let Ok(metadata) = File::from(stdout).metadata() else {
        return false;
    };
    expected == format!("{}:{}", metadata.dev(), metadata.ino()).as_str()
}

#[cfg(unix)]
fn journal(line: &str, success: bool) -> Result<(), Error> {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };

    let priority = if success { "info" } else { "warning" };
    let mut child = Command::new("systemd-cat")
        .args(["-t", "skinholder-cli", "-p", priority])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| Error::Storage)?;
    let sent = child
        .stdin
        .take()
        .ok_or(Error::Storage)
        .and_then(|mut stdin| writeln!(stdin, "{line}").map_err(|_| Error::Storage));
    let status = child.wait().map_err(|_| Error::Storage)?;
    sent?;
    if status.success() {
        Ok(())
    } else {
        Err(Error::Storage)
    }
}

#[cfg(windows)]
fn write(paths: &Paths, line: &str, _success: bool) -> Result<(), Error> {
    use std::{
        fs::{self, OpenOptions},
        io::{ErrorKind, Write},
    };

    const LIMIT: u64 = 1024 * 1024;

    let path = paths.state.join("service.log");
    let entry = format!("{line}\n");
    let size = match fs::metadata(&path) {
        Ok(metadata) => metadata.len(),
        Err(error) if error.kind() == ErrorKind::NotFound => 0,
        Err(_) => return Err(Error::Storage),
    };
    if size > 0 && size + entry.len() as u64 > LIMIT {
        fs::rename(&path, paths.state.join("service.log.1")).map_err(|_| Error::Storage)?;
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut file| file.write_all(entry.as_bytes()))
        .map_err(|_| Error::Storage)
}

#[cfg(test)]
mod tests {
    use jiff::Timestamp;

    use super::{attempt_line, failure_line};
    use crate::{
        config::Error,
        registro::{MarketStats, ResultCode, RunOutcome},
    };

    fn stats(missing: u32, warnings: u32) -> MarketStats {
        MarketStats {
            priced: 2,
            missing,
            warnings,
            total_cents: Some(1350),
        }
    }

    #[test]
    fn attempt_projects_result_issues_and_error_only() {
        let outcome = RunOutcome {
            finished_at: "2026-12-21T09:02:00Z".parse().unwrap(),
            last_saved_at: Some("2026-12-21T09:02:00Z".parse().unwrap()),
            result: ResultCode::Partial,
            registro_id: Some(42),
            markets: [stats(0, 0), stats(1, 0), stats(0, 1)],
            error: None,
        };

        assert_eq!(
            attempt_line(&outcome).unwrap(),
            r#"{"at":"2026-12-21T09:02:00Z","result":"partial","issues":["cs_float","buff"],"error":null}"#
        );
    }

    #[test]
    fn failed_attempt_carries_the_error_code() {
        let outcome = RunOutcome {
            finished_at: "2026-12-21T12:00:03Z".parse().unwrap(),
            last_saved_at: None,
            result: ResultCode::Failed,
            registro_id: None,
            markets: [stats(0, 0); 3],
            error: Some(Error::RateLimited),
        };

        assert_eq!(
            attempt_line(&outcome).unwrap(),
            r#"{"at":"2026-12-21T12:00:03Z","result":"failed","issues":[],"error":"rate_limited"}"#
        );
    }

    #[test]
    fn failure_is_truncated_to_seconds() {
        let now: Timestamp = "2026-12-21T09:00:00.75Z".parse().unwrap();

        assert_eq!(
            failure_line(now, Error::Storage).unwrap(),
            r#"{"at":"2026-12-21T09:00:00Z","error":"storage"}"#
        );
    }
}
