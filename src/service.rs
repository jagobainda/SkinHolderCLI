use std::{
    fs::{self, Metadata},
    io::{self, Write},
    path::Path,
    time::{Duration, Instant, SystemTime},
};

use jiff::{SignedDuration, Timestamp};

use crate::{
    config::{self, Error, HOURS, Paths, Session, Settings},
    log,
    registro::{self, MarketStats, Owner, Report, ResultCode, RunOutcome, Running},
    schedule,
    stop::Stop,
    ui::{self, MARKETS, MISSING_RECEIPT, STEAM_STOPPED, UNKNOWN},
};

const IDLE: Duration = Duration::from_secs(60);
const TOLERANCE: SignedDuration = SignedDuration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceState {
    Absent,
    Stopped,
    Running,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub settings: Settings,
    pub session: Session,
    pub last: Option<RunOutcome>,
    pub next: Option<Timestamp>,
    pub service: ServiceState,
    pub running: Option<Running>,
}

pub fn snapshot(paths: &Paths, now: Timestamp) -> Result<Snapshot, Error> {
    let settings = config::load(paths)?;
    let running = registro::running(paths);
    let session = match config::session(paths) {
        Err(Error::Busy) if running.is_some() => Session::Stored,
        session => session?,
    };
    let last = registro::last(paths)?;
    let next = schedule::next(now, &settings.hours)?;
    Ok(Snapshot {
        settings,
        session,
        last,
        next,
        service: platform_status(),
        running,
    })
}

pub fn run() -> Result<(), Error> {
    #[cfg(target_os = "linux")]
    {
        crate::systemd::run()
    }
    #[cfg(target_os = "windows")]
    {
        crate::windows::run()
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        Err(Error::Service)
    }
}

pub fn install() -> Result<(), Error> {
    #[cfg(target_os = "linux")]
    {
        crate::systemd::install()
    }
    #[cfg(target_os = "windows")]
    {
        crate::windows::install()
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        Err(Error::Service)
    }
}

pub fn uninstall() -> Result<(), Error> {
    #[cfg(target_os = "linux")]
    {
        crate::systemd::uninstall()
    }
    #[cfg(target_os = "windows")]
    {
        crate::windows::uninstall()
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        Err(Error::Service)
    }
}

pub fn print_status() -> Result<(), Error> {
    let paths = config::open()?;
    let snapshot = snapshot(&paths, Timestamp::now())?;
    print(&status_text(&snapshot)?)?;
    if snapshot.service == ServiceState::Unknown {
        return Err(Error::Service);
    }
    Ok(())
}

pub fn run_once() -> Result<(), Error> {
    let paths = config::open()?;
    let stop = Stop::default();
    let handler = stop.clone();
    ctrlc::set_handler(move || handler.request()).map_err(|_| Error::Service)?;
    let report = registro::run_once(&paths, &stop, Owner::RunOnce, &|_| {})?;
    print(&report_text(&report)?)?;
    report_result(&report)
}

pub(crate) fn run_loop(paths: &Paths, stop: &Stop) -> Result<(), Error> {
    let _lock = config::try_service_lock(paths)?;
    let mut scheduler = Scheduler::default();
    let mut files = Files::default();
    let mut clock = Clock::default();
    let mut failures = Failures::default();
    while !stop.requested() {
        let now = Timestamp::now();
        let jumped = clock.jumped(now, Instant::now());
        if files.stale(paths) || scheduler.due(now) {
            failures.note(paths, files.reload(paths));
        }
        let step = scheduler.step(now, jumped, files.settings.as_ref(), files.session);
        let wait = match step {
            Ok(Step::Run) => {
                let result = registro::run_once(paths, stop, Owner::Service, &|_| {});
                failures.note(paths, result.and_then(|report| storage_result(&report)));
                continue;
            }
            Ok(Step::Sleep(wait)) => wait,
            Err(error) => {
                failures.note(paths, Err(error));
                IDLE
            }
        };
        if stop.wait(wait) {
            break;
        }
    }
    Ok(())
}

pub(crate) fn explain(message: &str) -> Error {
    let _ = writeln!(io::stderr().lock(), "skinholder-cli: {message}");
    Error::Service
}

fn platform_status() -> ServiceState {
    #[cfg(target_os = "linux")]
    {
        crate::systemd::status()
    }
    #[cfg(target_os = "windows")]
    {
        crate::windows::status()
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        ServiceState::Unknown
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Step {
    Run,
    Sleep(Duration),
}

#[derive(Default)]
struct Scheduler {
    armed: Option<(Timestamp, String)>,
    consumed: Option<Timestamp>,
}

impl Scheduler {
    fn due(&self, now: Timestamp) -> bool {
        self.armed.as_ref().is_some_and(|(at, _)| now >= *at)
    }

    fn step(
        &mut self,
        now: Timestamp,
        jumped: bool,
        settings: Option<&Settings>,
        session: Session,
    ) -> Result<Step, Error> {
        let ready = settings.filter(|_| session == Session::Stored);
        if let Some((at, api_url)) = self.armed.take()
            && !jumped
            && now >= at
        {
            self.consumed = self.consumed.max(Some(at));
            if let Some(settings) = ready
                && settings.api_url == api_url
                && now < at.checked_add(TOLERANCE).map_err(|_| Error::Time)?
                && still_enabled(at, &settings.hours)?
            {
                return Ok(Step::Run);
            }
        }
        let Some(settings) = ready else {
            return Ok(Step::Sleep(IDLE));
        };
        let from = self.consumed.map_or(now, |consumed| consumed.max(now));
        let Some(at) = schedule::next(from, &settings.hours)? else {
            return Ok(Step::Sleep(IDLE));
        };
        self.armed = Some((at, settings.api_url.clone()));
        Ok(Step::Sleep(until(now, at)))
    }
}

fn still_enabled(at: Timestamp, hours: &[u8]) -> Result<bool, Error> {
    let before = at
        .checked_sub(SignedDuration::from_nanos(1))
        .map_err(|_| Error::Time)?;
    Ok(schedule::next(before, hours)? == Some(at))
}

fn until(now: Timestamp, at: Timestamp) -> Duration {
    Duration::try_from(at.duration_since(now)).map_or(IDLE, |remaining| remaining.min(IDLE))
}

#[derive(Default)]
struct Clock {
    last: Option<(Timestamp, Instant)>,
}

impl Clock {
    fn jumped(&mut self, wall: Timestamp, monotonic: Instant) -> bool {
        let previous = self.last.replace((wall, monotonic));
        let Some((last_wall, last_monotonic)) = previous else {
            return false;
        };
        let wall_elapsed = wall.duration_since(last_wall);
        let Ok(monotonic_elapsed) =
            SignedDuration::try_from(monotonic.saturating_duration_since(last_monotonic))
        else {
            return true;
        };
        wall_elapsed
            .checked_sub(monotonic_elapsed)
            .is_none_or(|drift| drift.abs() >= TOLERANCE)
    }
}

#[cfg(unix)]
type Identity = (u64, u64);
#[cfg(not(unix))]
type Identity = ();
type Stamp = Option<(SystemTime, u64, Identity)>;

struct Files {
    stamps: Option<[Stamp; 2]>,
    settings: Option<Settings>,
    session: Session,
}

impl Default for Files {
    fn default() -> Self {
        Self {
            stamps: None,
            settings: None,
            session: Session::Missing,
        }
    }
}

impl Files {
    fn stale(&self, paths: &Paths) -> bool {
        self.stamps != Some(stamps(paths))
    }

    fn reload(&mut self, paths: &Paths) -> Result<(), Error> {
        let stamps = stamps(paths);
        self.stamps = None;
        self.settings = None;
        self.session = Session::Missing;
        let (settings, session) = config::settled_session(paths)?;
        self.stamps = Some(stamps);
        self.settings = Some(settings);
        self.session = session;
        Ok(())
    }
}

fn stamps(paths: &Paths) -> [Stamp; 2] {
    [
        stamp(&paths.config.join("settings.json")),
        stamp(&paths.state.join("token.json")),
    ]
}

fn stamp(path: &Path) -> Stamp {
    let metadata = fs::metadata(path).ok()?;
    Some((
        metadata.modified().ok()?,
        metadata.len(),
        identity(&metadata),
    ))
}

#[cfg(unix)]
fn identity(metadata: &Metadata) -> Identity {
    use std::os::unix::fs::MetadataExt;

    (metadata.dev(), metadata.ino())
}

#[cfg(not(unix))]
fn identity(_metadata: &Metadata) -> Identity {}

#[derive(Default)]
struct Failures {
    last: Option<Error>,
}

impl Failures {
    fn note(&mut self, paths: &Paths, result: Result<(), Error>) {
        let current = result.err();
        if let Some(error) = current
            && current != self.last
        {
            let _ = log::failure(paths, error);
        }
        self.last = current;
    }
}

fn print(text: &str) -> Result<(), Error> {
    io::stdout()
        .lock()
        .write_all(text.as_bytes())
        .map_err(|_| Error::Terminal)
}

fn status_text(snapshot: &Snapshot) -> Result<String, Error> {
    let mut text = format!("Sesión: {}\n", ui::session_text(snapshot.session));
    let last_saved = snapshot.last.and_then(|last| last.last_saved_at);
    text += &format!("Último registro: {}\n", time_label(last_saved)?);
    match snapshot.last {
        Some(last) => {
            text += &format!(
                "Último intento: {} · {}{}\n",
                schedule::madrid(last.finished_at)?,
                ui::result_text(last.result),
                issues_label(&last.markets)
            );
            if let Some(error) = last.error {
                text += &format!("Error: {}\n", error.message());
            }
        }
        None => text += &format!("Último intento: {UNKNOWN}\n"),
    }
    let next = match snapshot.next {
        Some(at) => schedule::madrid(at)?,
        None => "Sin franjas".to_string(),
    };
    text += &format!(
        "Próxima franja: {next} · {}/{} franjas\n",
        snapshot.settings.hours.len(),
        HOURS.len()
    );
    text += &format!("Servicio: {}\n", ui::service_text(snapshot.service));
    if let Some(running) = snapshot.running {
        let cutoff = if running.steam_stopped {
            format!(" · {STEAM_STOPPED}")
        } else {
            String::new()
        };
        text += &format!(
            "Registro en curso: {} · {}{} · desde {}{cutoff}\n",
            ui::owner_text(running.owner),
            ui::stage_label(running.stage),
            ui::progress_suffix(running.done, running.total),
            schedule::madrid(running.started_at)?
        );
    }
    Ok(text)
}

fn report_text(report: &Report) -> Result<String, Error> {
    let outcome = &report.outcome;
    let mut text = format!(
        "Resultado: {} · {}\n",
        ui::result_text(outcome.result),
        schedule::madrid(outcome.finished_at)?
    );
    let registro = outcome
        .registro_id
        .map_or(UNKNOWN.to_string(), |id| id.to_string());
    text += &format!("Registro: {registro}\n");
    for (name, stats) in MARKETS.iter().zip(&outcome.markets) {
        text += &format!(
            "{name}: {} con precio, {} sin precio, {} avisos, total {}\n",
            stats.priced,
            stats.missing,
            stats.warnings,
            ui::format_eur(stats.total_cents)
        );
    }
    if let Some(error) = outcome.error {
        text += &format!("Error: {}\n", error.message());
    }
    if ui::missing_receipt(outcome) {
        text += &format!("{MISSING_RECEIPT}\n");
    }
    if !report.state_saved {
        text += "Aviso: no se pudo guardar el estado\n";
    }
    if !report.logged {
        text += "Aviso: no se pudo escribir el log\n";
    }
    Ok(text)
}

fn storage_result(report: &Report) -> Result<(), Error> {
    if report.state_saved && report.logged {
        Ok(())
    } else {
        Err(Error::Storage)
    }
}

fn report_result(report: &Report) -> Result<(), Error> {
    let outcome = &report.outcome;
    match outcome.result {
        ResultCode::Saved | ResultCode::Partial => storage_result(report),
        ResultCode::Failed => Err(outcome.error.unwrap_or(Error::Service)),
        ResultCode::Expired => Err(Error::Expired),
        ResultCode::Cancelled => Err(Error::Cancelled),
    }
}

fn issues_label(markets: &[MarketStats; 3]) -> String {
    let affected = ui::affected_markets(markets);
    if affected.is_empty() {
        String::new()
    } else {
        format!(" · {}", affected.join(", "))
    }
}

fn time_label(at: Option<Timestamp>) -> Result<String, Error> {
    at.map_or(Ok(UNKNOWN.to_string()), schedule::madrid)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use jiff::{SignedDuration, Timestamp};

    use super::{
        Clock, IDLE, Scheduler, ServiceState, Snapshot, Step, report_result, report_text, stamp,
        status_text, storage_result,
    };
    use crate::{
        config::{Error, Session, Settings},
        registro::{MarketStats, Owner, Report, ResultCode, RunOutcome, Running, Stage},
        schedule,
    };

    const API: &str = "https://example.invalid";

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    fn settings(hours: &[u8]) -> Settings {
        Settings {
            api_url: API.to_string(),
            hours: hours.to_vec(),
        }
    }

    fn step(scheduler: &mut Scheduler, now: &str, settings: &Settings, session: Session) -> Step {
        scheduler
            .step(at(now), false, Some(settings), session)
            .unwrap()
    }

    fn armed(scheduler: &Scheduler) -> Option<Timestamp> {
        scheduler.armed.as_ref().map(|(at, _)| *at)
    }

    #[test]
    fn without_settings_or_session_only_rechecks_files() {
        let mut scheduler = Scheduler::default();
        let configured = settings(&[10]);

        assert_eq!(
            scheduler
                .step(at("2026-12-21T08:00:00Z"), false, None, Session::Stored)
                .unwrap(),
            Step::Sleep(IDLE)
        );
        for session in [Session::Missing, Session::Expired, Session::Uncertain] {
            assert_eq!(
                step(&mut scheduler, "2026-12-21T08:00:00Z", &configured, session),
                Step::Sleep(IDLE)
            );
            assert_eq!(armed(&scheduler), None);
        }
    }

    #[test]
    fn zero_hours_only_recheck_files() {
        let mut scheduler = Scheduler::default();

        assert_eq!(
            step(
                &mut scheduler,
                "2026-12-21T08:00:00Z",
                &settings(&[]),
                Session::Stored
            ),
            Step::Sleep(IDLE)
        );
        assert_eq!(armed(&scheduler), None);
    }

    #[test]
    fn arms_the_next_slot_and_waits_at_most_a_minute() {
        let mut scheduler = Scheduler::default();
        let configured = settings(&[10]);

        assert_eq!(
            step(
                &mut scheduler,
                "2026-12-21T08:00:00Z",
                &configured,
                Session::Stored
            ),
            Step::Sleep(IDLE)
        );
        assert_eq!(armed(&scheduler), Some(at("2026-12-21T09:00:00Z")));
        assert_eq!(
            step(
                &mut scheduler,
                "2026-12-21T08:59:30Z",
                &configured,
                Session::Stored
            ),
            Step::Sleep(Duration::from_secs(30))
        );
        assert_eq!(armed(&scheduler), Some(at("2026-12-21T09:00:00Z")));
    }

    #[test]
    fn runs_an_armed_deadline_once_within_tolerance() {
        let mut scheduler = Scheduler::default();
        let configured = settings(&[10, 13]);
        step(
            &mut scheduler,
            "2026-12-21T08:59:30Z",
            &configured,
            Session::Stored,
        );

        assert_eq!(
            step(
                &mut scheduler,
                "2026-12-21T09:00:00.020Z",
                &configured,
                Session::Stored
            ),
            Step::Run
        );
        assert_eq!(
            step(
                &mut scheduler,
                "2026-12-21T09:00:00.500Z",
                &configured,
                Session::Stored
            ),
            Step::Sleep(IDLE)
        );
        assert_eq!(armed(&scheduler), Some(at("2026-12-21T12:00:00Z")));
    }

    #[test]
    fn an_unarmed_due_instant_never_runs() {
        let mut scheduler = Scheduler::default();

        assert_eq!(
            step(
                &mut scheduler,
                "2026-12-21T09:00:00Z",
                &settings(&[10]),
                Session::Stored
            ),
            Step::Sleep(IDLE)
        );
        assert_eq!(armed(&scheduler), Some(at("2026-12-22T09:00:00Z")));
    }

    #[test]
    fn late_wake_skips_the_slot() {
        let mut scheduler = Scheduler::default();
        let configured = settings(&[10, 13]);
        step(
            &mut scheduler,
            "2026-12-21T08:59:30Z",
            &configured,
            Session::Stored,
        );

        assert_eq!(
            step(
                &mut scheduler,
                "2026-12-21T09:00:01Z",
                &configured,
                Session::Stored
            ),
            Step::Sleep(IDLE)
        );
        assert_eq!(armed(&scheduler), Some(at("2026-12-21T12:00:00Z")));
    }

    #[test]
    fn clock_jump_discards_the_deadline() {
        let mut scheduler = Scheduler::default();
        let configured = settings(&[10, 13]);
        step(
            &mut scheduler,
            "2026-12-21T08:59:30Z",
            &configured,
            Session::Stored,
        );

        assert_eq!(
            scheduler
                .step(
                    at("2026-12-21T09:00:00.100Z"),
                    true,
                    Some(&configured),
                    Session::Stored
                )
                .unwrap(),
            Step::Sleep(IDLE)
        );
        assert_eq!(armed(&scheduler), Some(at("2026-12-21T12:00:00Z")));
    }

    #[test]
    fn disabled_slot_base_change_or_lost_session_skip_the_deadline() {
        let changed = [
            (settings(&[13]), Session::Stored),
            (
                Settings {
                    api_url: "https://other.invalid".to_string(),
                    hours: vec![10, 13],
                },
                Session::Stored,
            ),
            (settings(&[10, 13]), Session::Expired),
        ];

        for (current, session) in changed {
            let mut scheduler = Scheduler::default();
            step(
                &mut scheduler,
                "2026-12-21T08:59:30Z",
                &settings(&[10, 13]),
                Session::Stored,
            );

            assert_ne!(
                step(&mut scheduler, "2026-12-21T09:00:00Z", &current, session),
                Step::Run,
                "{current:?} {session:?}"
            );
        }
    }

    #[test]
    fn early_wake_recalculates_after_a_reload() {
        let mut scheduler = Scheduler::default();
        step(
            &mut scheduler,
            "2026-12-21T08:30:00Z",
            &settings(&[10, 13]),
            Session::Stored,
        );

        step(
            &mut scheduler,
            "2026-12-21T08:31:00Z",
            &settings(&[13]),
            Session::Stored,
        );

        assert_eq!(armed(&scheduler), Some(at("2026-12-21T12:00:00Z")));
    }

    #[test]
    fn newly_enabled_past_slot_is_not_recovered() {
        let mut scheduler = Scheduler::default();
        step(
            &mut scheduler,
            "2026-12-21T09:10:00Z",
            &settings(&[]),
            Session::Stored,
        );

        step(
            &mut scheduler,
            "2026-12-21T09:11:00Z",
            &settings(&[10]),
            Session::Stored,
        );

        assert_eq!(armed(&scheduler), Some(at("2026-12-22T09:00:00Z")));
    }

    #[test]
    fn consumed_deadline_is_not_repeated_after_the_clock_goes_back() {
        let mut scheduler = Scheduler::default();
        let configured = settings(&[10, 13]);
        step(
            &mut scheduler,
            "2026-12-21T08:59:59Z",
            &configured,
            Session::Stored,
        );
        assert_eq!(
            step(
                &mut scheduler,
                "2026-12-21T09:00:00Z",
                &configured,
                Session::Stored
            ),
            Step::Run
        );

        scheduler
            .step(
                at("2026-12-21T08:30:00Z"),
                true,
                Some(&configured),
                Session::Stored,
            )
            .unwrap();

        assert_eq!(armed(&scheduler), Some(at("2026-12-21T12:00:00Z")));
    }

    #[test]
    fn simulated_service_runs_each_enabled_slot_once_across_both_dst_changes() {
        for (start, end, hours, expected) in [
            (
                "2026-03-28T20:00:00Z",
                "2026-03-29T20:00:00Z",
                vec![1, 4, 22],
                vec!["28/03/2026 22:00", "29/03/2026 01:00", "29/03/2026 04:00"],
            ),
            (
                "2026-10-24T19:00:00Z",
                "2026-10-25T20:00:00Z",
                vec![1, 4, 22],
                vec!["24/10/2026 22:00", "25/10/2026 01:00", "25/10/2026 04:00"],
            ),
        ] {
            let mut scheduler = Scheduler::default();
            let configured = settings(&hours);
            let mut now = at(start);
            let end = at(end);
            let mut runs = Vec::new();
            let mut wakes = 0;

            while now < end {
                wakes += 1;
                match scheduler
                    .step(now, false, Some(&configured), Session::Stored)
                    .unwrap()
                {
                    Step::Run => {
                        runs.push(schedule::madrid(now).unwrap());
                        now += SignedDuration::from_mins(3);
                    }
                    Step::Sleep(wait) => {
                        assert!(wait > Duration::ZERO && wait <= IDLE);
                        now += SignedDuration::try_from(wait).unwrap()
                            + SignedDuration::from_millis(15);
                    }
                }
            }

            assert_eq!(runs, expected, "{start}");
            let minutes = end.duration_since(at(start)).as_secs() / 60;
            assert!(wakes <= minutes + 10, "{wakes} {minutes}");
        }
    }

    #[test]
    fn clock_detects_wall_jumps_and_suspension() {
        let mut clock = Clock::default();
        let start = Instant::now();
        let wall = at("2026-12-21T09:00:00Z");

        assert!(!clock.jumped(wall, start));
        assert!(!clock.jumped(
            wall + SignedDuration::from_millis(60_400),
            start + Duration::from_secs(60)
        ));
        assert!(clock.jumped(
            wall + SignedDuration::from_secs(3_600),
            start + Duration::from_secs(120)
        ));
        assert!(clock.jumped(
            wall + SignedDuration::from_secs(3_590),
            start + Duration::from_secs(180)
        ));
        assert!(!clock.jumped(
            wall + SignedDuration::from_secs(3_650),
            start + Duration::from_secs(240)
        ));
    }

    #[test]
    fn stamp_changes_when_a_file_is_replaced() {
        let dir = std::env::temp_dir().join(format!("skinholder-cli-stamp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        let _ = std::fs::remove_file(&path);

        let missing = stamp(&path);
        std::fs::write(&path, "{}").unwrap();
        let first = stamp(&path);
        std::fs::write(&path, "{\"hours\":[]}").unwrap();
        let second = stamp(&path);
        std::fs::remove_dir_all(&dir).unwrap();

        assert_eq!(missing, None);
        assert!(first.is_some());
        assert_ne!(first, second);
    }

    #[cfg(unix)]
    #[test]
    fn stamp_changes_when_a_same_size_file_replaces_it_within_one_tick() {
        let dir = std::env::temp_dir().join(format!("skinholder-cli-inode-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        let replacement = dir.join("settings.json.tmp");
        std::fs::write(&path, "{\"hours\":[1]}").unwrap();
        let first = stamp(&path);
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::fs::write(&replacement, "{\"hours\":[4]}").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&replacement)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        std::fs::rename(&replacement, &path).unwrap();
        let second = stamp(&path);
        std::fs::remove_dir_all(&dir).unwrap();

        let (first_modified, first_len, _) = first.unwrap();
        let (second_modified, second_len, _) = second.unwrap();
        assert_eq!((first_modified, first_len), (second_modified, second_len));
        assert_ne!(first, second);
    }

    fn outcome(result: ResultCode, error: Option<Error>) -> RunOutcome {
        RunOutcome {
            finished_at: at("2026-12-21T09:02:00Z"),
            last_saved_at: Some(at("2026-12-21T09:02:00Z")),
            result,
            registro_id: Some(42),
            markets: [
                MarketStats {
                    priced: 2,
                    missing: 0,
                    warnings: 0,
                    total_cents: Some(1350),
                },
                MarketStats {
                    priced: 1,
                    missing: 1,
                    warnings: 0,
                    total_cents: Some(510),
                },
                MarketStats {
                    priced: 0,
                    missing: 2,
                    warnings: 1,
                    total_cents: None,
                },
            ],
            error,
        }
    }

    #[test]
    fn status_text_lists_session_history_next_slot_and_service() {
        let snapshot = Snapshot {
            settings: settings(&[1, 7, 22]),
            session: Session::Stored,
            last: Some(outcome(ResultCode::Partial, None)),
            next: Some(at("2026-12-21T21:00:00Z")),
            service: ServiceState::Running,
            running: None,
        };

        assert_eq!(
            status_text(&snapshot).unwrap(),
            "Sesión: Sesión guardada\n\
             Último registro: 21/12/2026 10:02\n\
             Último intento: 21/12/2026 10:02 · Guardado parcial · CSFloat, Buff\n\
             Próxima franja: 21/12/2026 22:00 · 3/8 franjas\n\
             Servicio: Activo\n"
        );
    }

    #[test]
    fn status_text_marks_unknown_values() {
        let snapshot = Snapshot {
            settings: settings(&[]),
            session: Session::Missing,
            last: None,
            next: None,
            service: ServiceState::Absent,
            running: None,
        };

        assert_eq!(
            status_text(&snapshot).unwrap(),
            "Sesión: Sin sesión\n\
             Último registro: –\n\
             Último intento: –\n\
             Próxima franja: Sin franjas · 0/8 franjas\n\
             Servicio: No instalado\n"
        );
    }

    #[test]
    fn status_text_adds_the_recording_in_progress_after_the_service() {
        let mut snapshot = Snapshot {
            settings: settings(&[1, 7, 22]),
            session: Session::Stored,
            last: Some(outcome(ResultCode::Partial, None)),
            next: Some(at("2026-12-21T21:00:00Z")),
            service: ServiceState::Running,
            running: Some(Running {
                owner: Owner::Service,
                stage: Stage::Steam,
                done: 3,
                total: 28,
                started_at: at("2026-12-21T09:00:00Z"),
                steam_stopped: false,
            }),
        };
        let header = "Sesión: Sesión guardada\n\
             Último registro: 21/12/2026 10:02\n\
             Último intento: 21/12/2026 10:02 · Guardado parcial · CSFloat, Buff\n\
             Próxima franja: 21/12/2026 22:00 · 3/8 franjas\n\
             Servicio: Activo\n";

        assert_eq!(
            status_text(&snapshot).unwrap(),
            format!(
                "{header}Registro en curso: servicio · Consultando precios de Steam 3/28 · desde 21/12/2026 10:00\n"
            )
        );

        snapshot.running = snapshot.running.map(|running| Running {
            steam_stopped: true,
            ..running
        });
        assert_eq!(
            status_text(&snapshot).unwrap(),
            format!(
                "{header}Registro en curso: servicio · Consultando precios de Steam 3/28 · desde 21/12/2026 10:00 · Steam cortado (429)\n"
            )
        );

        snapshot.running = snapshot.running.map(|running| Running {
            owner: Owner::Tui,
            stage: Stage::Items,
            done: 0,
            total: 0,
            steam_stopped: false,
            ..running
        });
        assert_eq!(
            status_text(&snapshot).unwrap(),
            format!(
                "{header}Registro en curso: otra TUI · Cargando ítems · desde 21/12/2026 10:00\n"
            )
        );
    }

    #[test]
    fn report_text_lists_result_markets_error_and_warnings() {
        let saved = Report {
            outcome: outcome(ResultCode::Partial, None),
            state_saved: true,
            logged: true,
        };
        assert_eq!(
            report_text(&saved).unwrap(),
            "Resultado: Guardado parcial · 21/12/2026 10:02\n\
             Registro: 42\n\
             Steam: 2 con precio, 0 sin precio, 0 avisos, total 13,50 €\n\
             CSFloat: 1 con precio, 1 sin precio, 0 avisos, total 5,10 €\n\
             Buff: 0 con precio, 2 sin precio, 1 avisos, total –\n"
        );

        let mut unconfirmed = outcome(ResultCode::Saved, None);
        unconfirmed.registro_id = None;
        let text = report_text(&Report {
            outcome: unconfirmed,
            state_saved: false,
            logged: false,
        })
        .unwrap();
        assert!(text.starts_with("Resultado: Guardado · 21/12/2026 10:02\nRegistro: –\n"));
        assert!(text.ends_with(
            "Aviso: registro creado sin recibo de la API\n\
             Aviso: no se pudo guardar el estado\n\
             Aviso: no se pudo escribir el log\n"
        ));

        let mut failed = outcome(ResultCode::Failed, Some(Error::Network));
        failed.registro_id = None;
        let text = report_text(&Report {
            outcome: failed,
            state_saved: true,
            logged: true,
        })
        .unwrap();
        assert!(text.ends_with("total –\nError: Error de red\n"), "{text}");
    }

    #[test]
    fn service_reports_write_failures_without_repeating_attempt_errors() {
        for outcome in [
            outcome(ResultCode::Saved, None),
            outcome(ResultCode::Failed, Some(Error::Network)),
        ] {
            for (state_saved, logged, expected) in [
                (true, true, Ok(())),
                (true, false, Err(Error::Storage)),
                (false, true, Err(Error::Storage)),
                (false, false, Err(Error::Storage)),
            ] {
                let report = Report {
                    outcome,
                    state_saved,
                    logged,
                };

                assert_eq!(storage_result(&report), expected, "{report:?}");
            }
        }
    }

    #[test]
    fn run_once_succeeds_only_with_confirmed_creation_and_both_writes() {
        let report = |result, error, state_saved, logged| Report {
            outcome: outcome(result, error),
            state_saved,
            logged,
        };

        assert_eq!(
            report_result(&report(ResultCode::Saved, None, true, true)),
            Ok(())
        );
        assert_eq!(
            report_result(&report(ResultCode::Partial, None, true, true)),
            Ok(())
        );
        assert_eq!(
            report_result(&report(ResultCode::Saved, None, false, true)),
            Err(Error::Storage)
        );
        assert_eq!(
            report_result(&report(ResultCode::Partial, None, true, false)),
            Err(Error::Storage)
        );
        assert_eq!(
            report_result(&report(
                ResultCode::Failed,
                Some(Error::Network),
                true,
                true
            )),
            Err(Error::Network)
        );
        assert_eq!(
            report_result(&report(
                ResultCode::Cancelled,
                Some(Error::Cancelled),
                true,
                true
            )),
            Err(Error::Cancelled)
        );
    }
}
