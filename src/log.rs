use jiff::Timestamp;
use serde::Serialize;

use crate::{
    config::{Error, Paths},
    registro::{Owner, ResultCode, RunOutcome},
};

const MARKETS: [&str; 3] = ["steam", "cs_float", "buff"];

#[derive(Serialize)]
struct Attempt {
    at: Timestamp,
    result: ResultCode,
    issues: Vec<&'static str>,
    error: Option<Error>,
}

#[derive(Serialize)]
struct Failure {
    at: Timestamp,
    error: Error,
}

#[derive(Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum Event {
    Started { owner: Owner },
    SteamStopped { done: u32, total: u32 },
}

#[derive(Serialize)]
struct EventLine {
    at: Timestamp,
    #[serde(flatten)]
    event: Event,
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

pub(crate) fn started(paths: &Paths, owner: Owner) -> Result<(), Error> {
    let line = event_line(Timestamp::now(), Event::Started { owner })?;
    write(paths, &line, true)
}

pub(crate) fn steam_stopped(paths: &Paths, done: u32, total: u32) -> Result<(), Error> {
    let line = event_line(Timestamp::now(), Event::SteamStopped { done, total })?;
    write(paths, &line, false)
}

pub(crate) fn whole_seconds(at: Timestamp) -> Result<Timestamp, Error> {
    Timestamp::from_second(at.as_second()).map_err(|_| Error::Time)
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
        result: outcome.result,
        issues,
        error: outcome.error,
    })
    .map_err(|_| Error::Storage)
}

fn failure_line(now: Timestamp, error: Error) -> Result<String, Error> {
    let at = whole_seconds(now)?;
    serde_json::to_string(&Failure { at, error }).map_err(|_| Error::Storage)
}

fn event_line(now: Timestamp, event: Event) -> Result<String, Error> {
    let at = whole_seconds(now)?;
    serde_json::to_string(&EventLine { at, event }).map_err(|_| Error::Storage)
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
    append(paths, line, 1024 * 1024)
}

#[cfg(windows)]
fn append(paths: &Paths, line: &str, limit: u64) -> Result<(), Error> {
    use std::{
        fs::{self, OpenOptions},
        io::{ErrorKind, Write},
    };

    let path = paths.state.join("service.log");
    let entry = format!("{line}\n");
    let size = match fs::metadata(&path) {
        Ok(metadata) => metadata.len(),
        Err(error) if error.kind() == ErrorKind::NotFound => 0,
        Err(_) => return Err(Error::Storage),
    };
    if size > 0 && size + entry.len() as u64 > limit {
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

    use super::{Event, attempt_line, event_line, failure_line};
    use crate::{
        config::Error,
        registro::{MarketStats, Owner, ResultCode, RunOutcome},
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

    #[test]
    fn progress_events_use_whole_seconds_and_counters_only() {
        let now: Timestamp = "2026-12-21T09:07:10.999Z".parse().unwrap();

        assert_eq!(
            event_line(
                now,
                Event::Started {
                    owner: Owner::Service
                }
            )
            .unwrap(),
            r#"{"at":"2026-12-21T09:07:10Z","event":"started","owner":"service"}"#
        );
        assert_eq!(
            event_line(
                now,
                Event::Started {
                    owner: Owner::RunOnce
                }
            )
            .unwrap(),
            r#"{"at":"2026-12-21T09:07:10Z","event":"started","owner":"run_once"}"#
        );
        assert_eq!(
            event_line(now, Event::SteamStopped { done: 2, total: 28 }).unwrap(),
            r#"{"at":"2026-12-21T09:07:10Z","event":"steam_stopped","done":2,"total":28}"#
        );
    }

    #[cfg(windows)]
    #[test]
    fn service_log_rotates_to_a_single_previous_file() {
        use std::{env, fs, process};

        use super::append;
        use crate::config::Paths;

        let root = env::temp_dir().join(format!("skinholder-cli-log-{}", process::id()));
        fs::create_dir_all(&root).unwrap();
        let paths = Paths {
            config: root.clone(),
            state: root.clone(),
        };
        let read = |name: &str| fs::read_to_string(root.join(name)).unwrap();

        append(&paths, "first", 12).unwrap();
        append(&paths, "second", 12).unwrap();
        let after_first_rotation = (read("service.log"), read("service.log.1"));
        append(&paths, "third", 12).unwrap();
        append(&paths, "4", 12).unwrap();
        let after_second_rotation = (read("service.log"), read("service.log.1"));
        fs::remove_dir_all(&root).unwrap();

        assert_eq!(
            after_first_rotation,
            ("second\n".to_string(), "first\n".to_string())
        );
        assert_eq!(
            after_second_rotation,
            ("third\n4\n".to_string(), "second\n".to_string())
        );
    }
}
