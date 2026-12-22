use std::{
    io::{self, IsTerminal, Write, stdin, stdout},
    mem,
    ops::ControlFlow,
    panic, process,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, TryLockError,
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use jiff::Timestamp;
use ratatui::{
    DefaultTerminal, Frame,
    crossterm::{
        cursor::Show,
        event::{self, Event as TermEvent, KeyCode, KeyModifiers},
        execute,
        style::force_color_output,
    },
};

use crate::{
    api::{self, clear_secret},
    config::{self, Error, HOURS, Paths, Session, Settings},
    palette::{self, ColorMode},
    registro::{self, Owner, Progress, Report, Stage},
    service::{self, ServiceState, Snapshot},
    stop::Stop,
    ui::{self, Field, Screen, View},
};

const ESCAPE_DELAY: Duration = Duration::from_millis(100);
const EXIT_DEADLINE: Duration = Duration::from_millis(500);
const REFRESH_INTERVAL: Duration = Duration::from_secs(60);
const RUNNING_REFRESH_INTERVAL: Duration = Duration::from_secs(2);
const MAX_URL_CHARS: usize = 2048;
const MAX_USERNAME_CHARS: usize = 128;
const MAX_PASSWORD_CHARS: usize = 256;
const PASSWORD_CAPACITY: usize = MAX_PASSWORD_CHARS * char::MAX.len_utf8();

enum Work {
    Snapshot,
    Login {
        url: String,
        username: String,
        password: String,
    },
    SaveHours(Vec<u8>),
    Record,
}

enum Event {
    Input(io::Result<TermEvent>),
    Signal,
    Snapshot(Result<Snapshot, Error>),
    LoginDone(Result<(), Error>),
    HoursSaved(Result<Settings, Error>),
    Progress(Progress),
    RecordDone(Result<Report, Error>),
}

#[derive(Default)]
struct Escape {
    deadline: Option<Instant>,
}

impl Escape {
    fn press(&mut self, code: KeyCode, at: Instant) {
        self.deadline = (code == KeyCode::Esc).then(|| at + ESCAPE_DELAY);
    }

    fn left(&self, now: Instant) -> Option<Duration> {
        Some(self.deadline?.saturating_duration_since(now))
    }
}

struct TerminalState {
    active: bool,
    restored: bool,
}

#[derive(Clone)]
struct TerminalGate {
    state: Arc<Mutex<TerminalState>>,
}

impl TerminalGate {
    fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(TerminalState {
                active: false,
                restored: false,
            })),
        }
    }

    fn activate(&self) -> bool {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if !state.restored {
            state.active = true;
        }
        state.active
    }

    fn draw(
        &self,
        terminal: &mut DefaultTerminal,
        render: impl FnOnce(&mut Frame<'_>),
    ) -> io::Result<bool> {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if !state.active || state.restored {
            return Ok(false);
        }
        terminal.draw(render)?;
        Ok(true)
    }

    fn restore(&self) {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        finish_restore(Some(state), reset_terminal);
    }

    fn restore_after_panic(&self, reset: impl FnOnce()) {
        let state = match self.state.try_lock() {
            Ok(state) => Some(state),
            Err(TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        };
        finish_restore(state, reset);
    }
}

fn finish_restore(mut state: Option<MutexGuard<'_, TerminalState>>, reset: impl FnOnce()) {
    if let Some(state) = &mut state {
        if state.restored {
            return;
        }
        state.active = false;
        state.restored = true;
    }
    reset();
}

fn reset_terminal() {
    let _lock = stdout().lock();
    let _ = ratatui::try_restore();
    let _ = execute!(stdout(), Show);
}

struct RestoreGuard {
    gate: TerminalGate,
}

impl Drop for RestoreGuard {
    fn drop(&mut self) {
        self.gate.restore();
    }
}

struct LoginForm {
    url: String,
    username: String,
    password: String,
    field: Field,
}

impl LoginForm {
    fn open(api_url: &str) -> Self {
        let url = if api_url.is_empty() {
            Settings::default().api_url
        } else {
            api_url.to_string()
        };
        Self {
            url,
            username: String::new(),
            password: String::with_capacity(PASSWORD_CAPACITY),
            field: Field::Url,
        }
    }

    fn clear_all(&mut self) {
        self.url.clear();
        self.username.clear();
        clear_secret(&mut self.password);
        self.field = Field::Url;
    }

    fn clear_password(&mut self) {
        clear_secret(&mut self.password);
    }

    fn push_char(&mut self, ch: char) {
        match self.field {
            Field::Url => {
                if config::safe_char(ch) && self.url.chars().count() < MAX_URL_CHARS {
                    self.url.push(ch);
                }
            }
            Field::Username => {
                if config::safe_char(ch) && self.username.chars().count() < MAX_USERNAME_CHARS {
                    self.username.push(ch);
                }
            }
            Field::Password => {
                if !ch.is_control() && self.password.chars().count() < MAX_PASSWORD_CHARS {
                    self.password.push(ch);
                }
            }
        }
    }

    fn backspace(&mut self) {
        match self.field {
            Field::Url => {
                self.url.pop();
            }
            Field::Username => {
                self.username.pop();
            }
            Field::Password => {
                self.password.pop();
            }
        }
    }

    fn take_credentials(&mut self) -> (String, String, String) {
        let url = self.url.clone();
        let username = self.username.clone();
        let password = mem::replace(&mut self.password, String::with_capacity(PASSWORD_CAPACITY));
        (url, username, password)
    }
}

impl Drop for LoginForm {
    fn drop(&mut self) {
        clear_secret(&mut self.password);
    }
}

enum Mode {
    Status,
    Login,
    Slots { selected: usize },
    LoggingIn,
    Stopping,
    Recording(Progress),
    Result(Report),
}

struct App {
    snapshot: Snapshot,
    mode: Mode,
    login: LoginForm,
    error: Option<Error>,
    error_from_snapshot: bool,
    colors: ColorMode,
    work: Sender<Work>,
    stop: Stop,
    pending_hours: Option<Vec<u8>>,
    login_in_flight: bool,
    recording_in_flight: bool,
    snapshot_in_flight: bool,
    last_refresh: Instant,
    size: (u16, u16),
}

impl App {
    fn new(
        settings: Settings,
        colors: ColorMode,
        work: Sender<Work>,
        stop: Stop,
        size: (u16, u16),
        now: Instant,
    ) -> Self {
        Self {
            snapshot: Snapshot {
                settings,
                session: Session::Missing,
                last: None,
                next: None,
                service: ServiceState::Unknown,
                running: None,
            },
            mode: Mode::Status,
            login: LoginForm::open(""),
            error: None,
            error_from_snapshot: false,
            colors,
            work,
            stop,
            pending_hours: None,
            login_in_flight: false,
            recording_in_flight: false,
            snapshot_in_flight: false,
            last_refresh: now,
            size,
        }
    }

    fn request_snapshot(&mut self, now: Instant) {
        if self.snapshot_in_flight || self.is_stopping() {
            return;
        }
        if self.work.send(Work::Snapshot).is_ok() {
            self.snapshot_in_flight = true;
            self.last_refresh = now;
        }
    }

    fn is_busy(&self) -> bool {
        self.login_in_flight || self.recording_in_flight || self.pending_hours.is_some()
    }

    fn is_stopping(&self) -> bool {
        matches!(self.mode, Mode::Stopping)
    }

    fn is_too_small(&self) -> bool {
        self.size.0 < 26 || self.size.1 < 6
    }

    fn refresh_interval(&self) -> Duration {
        if self.snapshot.running.is_some() {
            RUNNING_REFRESH_INTERVAL
        } else {
            REFRESH_INTERVAL
        }
    }

    fn draw(&self, frame: &mut Frame<'_>) {
        let screen = match &self.mode {
            Mode::Status => Screen::Status,
            Mode::Login => Screen::Login {
                url: &self.login.url,
                username: &self.login.username,
                masked_len: self.login.password.chars().count(),
                field: self.login.field,
            },
            Mode::Slots { selected } => Screen::Slots {
                selected: *selected,
            },
            Mode::LoggingIn => Screen::LoggingIn,
            Mode::Stopping => Screen::Stopping,
            Mode::Recording(progress) => Screen::Recording(*progress),
            Mode::Result(report) => Screen::Result(report),
        };
        let view = View {
            snapshot: &self.snapshot,
            screen,
            error: self.error,
            colors: self.colors,
        };
        ui::draw(frame, &view);
    }

    fn request_exit(&mut self) -> ControlFlow<()> {
        self.login.clear_all();
        self.stop.request();
        if self.is_busy() {
            self.mode = Mode::Stopping;
            ControlFlow::Continue(())
        } else {
            ControlFlow::Break(())
        }
    }

    fn press(&mut self, code: KeyCode, modifiers: KeyModifiers) -> ControlFlow<()> {
        if code == KeyCode::Char('c') && modifiers == KeyModifiers::CONTROL {
            return self.request_exit();
        }
        if self.is_stopping() {
            return ControlFlow::Continue(());
        }
        if self.is_too_small() {
            if code == KeyCode::Char('q') && modifiers.is_empty() {
                return self.request_exit();
            }
            return ControlFlow::Continue(());
        }

        match self.mode {
            Mode::Login => self.press_login(code, modifiers),
            Mode::Status => self.press_status(code, modifiers),
            Mode::Slots { selected } => self.press_slots(selected, code, modifiers),
            Mode::LoggingIn | Mode::Recording(_) => {
                if code == KeyCode::Char('q') && modifiers.is_empty() {
                    return self.request_exit();
                }
                ControlFlow::Continue(())
            }
            Mode::Result(_) => {
                if code == KeyCode::Char('q') && modifiers.is_empty() {
                    return self.request_exit();
                }
                if code == KeyCode::Enter {
                    self.mode = Mode::Status;
                }
                ControlFlow::Continue(())
            }
            Mode::Stopping => ControlFlow::Continue(()),
        }
    }

    fn press_status(&mut self, code: KeyCode, modifiers: KeyModifiers) -> ControlFlow<()> {
        if !modifiers.is_empty() {
            return ControlFlow::Continue(());
        }
        match code {
            KeyCode::Char('q') => return self.request_exit(),
            KeyCode::Char('l') if !self.is_busy() => {
                self.login = LoginForm::open(&self.snapshot.settings.api_url);
                self.error = None;
                self.error_from_snapshot = false;
                self.mode = Mode::Login;
            }
            KeyCode::Char('m') if !self.is_busy() => {
                self.error = None;
                self.error_from_snapshot = false;
                self.mode = Mode::Slots { selected: 0 };
            }
            KeyCode::Char('r') if !self.is_busy() && self.snapshot.session == Session::Stored => {
                self.error_from_snapshot = false;
                if self.snapshot.running.is_some() {
                    self.error = Some(Error::Busy);
                    return ControlFlow::Continue(());
                }
                self.error = None;
                if self.work.send(Work::Record).is_ok() {
                    self.recording_in_flight = true;
                    self.mode = Mode::Recording(Progress {
                        stage: Stage::Session,
                        done: 0,
                        total: 0,
                    });
                }
            }
            _ => {}
        }
        ControlFlow::Continue(())
    }

    fn press_login(&mut self, code: KeyCode, modifiers: KeyModifiers) -> ControlFlow<()> {
        match code {
            KeyCode::Tab if modifiers.contains(KeyModifiers::SHIFT) => {
                self.login.field = self.login.field.prev();
            }
            KeyCode::BackTab => {
                self.login.field = self.login.field.prev();
            }
            KeyCode::Tab => {
                self.login.field = self.login.field.next();
            }
            KeyCode::Backspace => {
                self.login.backspace();
            }
            KeyCode::Enter => match self.login.field {
                Field::Url => self.login.field = Field::Username,
                Field::Username => self.login.field = Field::Password,
                Field::Password => {
                    let (url, username, password) = self.login.take_credentials();
                    self.error = None;
                    self.error_from_snapshot = false;
                    if self
                        .work
                        .send(Work::Login {
                            url,
                            username,
                            password,
                        })
                        .is_ok()
                    {
                        self.login_in_flight = true;
                        self.mode = Mode::LoggingIn;
                    }
                }
            },
            KeyCode::Char(ch) if is_text_modifier(modifiers) => {
                self.login.push_char(ch);
            }
            _ => {}
        }
        ControlFlow::Continue(())
    }

    fn press_slots(
        &mut self,
        selected: usize,
        code: KeyCode,
        modifiers: KeyModifiers,
    ) -> ControlFlow<()> {
        match code {
            KeyCode::Char('q') if modifiers.is_empty() => return self.request_exit(),
            KeyCode::Char('m') if modifiers.is_empty() => {
                self.error = None;
                self.error_from_snapshot = false;
                self.mode = Mode::Status;
            }
            KeyCode::Up => {
                self.mode = Mode::Slots {
                    selected: selected.saturating_sub(1),
                };
            }
            KeyCode::Down => {
                self.mode = Mode::Slots {
                    selected: (selected + 1).min(HOURS.len() - 1),
                };
            }
            KeyCode::Char(' ') if modifiers.is_empty() => self.toggle_slot(selected),
            KeyCode::Enter => self.toggle_slot(selected),
            _ => {}
        }
        ControlFlow::Continue(())
    }

    fn toggle_slot(&mut self, selected: usize) {
        if self.pending_hours.is_some() {
            return;
        }
        let hour = HOURS[selected.min(HOURS.len() - 1)];
        let previous = self.snapshot.settings.hours.clone();
        let next = toggled_hours(&previous, hour);
        self.error = None;
        self.error_from_snapshot = false;
        if self.work.send(Work::SaveHours(next.clone())).is_ok() {
            self.pending_hours = Some(previous);
            self.snapshot.settings.hours = next;
        }
    }

    fn escape(&mut self) -> ControlFlow<()> {
        if self.is_stopping() {
            return ControlFlow::Continue(());
        }
        if self.is_too_small() {
            return self.request_exit();
        }
        match self.mode {
            Mode::Status => self.request_exit(),
            Mode::Login => {
                self.login.clear_all();
                self.error = None;
                self.error_from_snapshot = false;
                self.mode = Mode::Status;
                ControlFlow::Continue(())
            }
            Mode::Slots { .. } | Mode::Result(_) => {
                self.error = None;
                self.error_from_snapshot = false;
                self.mode = Mode::Status;
                ControlFlow::Continue(())
            }
            Mode::LoggingIn | Mode::Recording(_) | Mode::Stopping => ControlFlow::Continue(()),
        }
    }

    fn on_snapshot(&mut self, result: Result<Snapshot, Error>, now: Instant) {
        self.snapshot_in_flight = false;
        self.last_refresh = now;
        match result {
            Ok(mut snap) => {
                if self.pending_hours.is_some() {
                    snap.settings.hours = self.snapshot.settings.hours.clone();
                }
                let foreign_finished = self.snapshot.running.is_some() && snap.running.is_none();
                self.snapshot = snap;
                if self.error_from_snapshot || (foreign_finished && self.error == Some(Error::Busy))
                {
                    self.error = None;
                    self.error_from_snapshot = false;
                }
            }
            Err(err) => {
                if matches!(self.mode, Mode::Status) {
                    self.error = Some(err);
                    self.error_from_snapshot = true;
                }
            }
        }
    }

    fn on_login_done(&mut self, result: Result<(), Error>, now: Instant) -> ControlFlow<()> {
        self.login_in_flight = false;
        self.login.clear_password();
        if self.is_stopping() {
            self.login.clear_all();
            return if self.is_busy() {
                ControlFlow::Continue(())
            } else {
                ControlFlow::Break(())
            };
        }
        match result {
            Ok(()) => {
                self.login.clear_all();
                self.error = None;
                self.error_from_snapshot = false;
                self.mode = Mode::Status;
                self.request_snapshot(now);
            }
            Err(err) => {
                self.login.field = if err == Error::InvalidUrl {
                    Field::Url
                } else {
                    Field::Password
                };
                self.error = Some(err);
                self.error_from_snapshot = false;
                self.mode = Mode::Login;
            }
        }
        ControlFlow::Continue(())
    }

    fn on_hours_saved(&mut self, result: Result<Settings, Error>, now: Instant) -> ControlFlow<()> {
        let confirmed = self.pending_hours.take();
        if self.is_stopping() {
            return if self.is_busy() {
                ControlFlow::Continue(())
            } else {
                ControlFlow::Break(())
            };
        }
        match result {
            Ok(settings) => {
                self.snapshot.settings = settings;
                self.error = None;
                self.error_from_snapshot = false;
                self.request_snapshot(now);
            }
            Err(err) => {
                if let Some(previous) = confirmed {
                    self.snapshot.settings.hours = previous;
                }
                self.error = Some(err);
                self.error_from_snapshot = false;
            }
        }
        ControlFlow::Continue(())
    }

    fn on_progress(&mut self, progress: Progress) {
        if matches!(self.mode, Mode::Recording(_)) {
            self.mode = Mode::Recording(progress);
        }
    }

    fn on_record_done(&mut self, result: Result<Report, Error>, now: Instant) -> ControlFlow<()> {
        self.recording_in_flight = false;
        if self.is_stopping() {
            return if self.is_busy() {
                ControlFlow::Continue(())
            } else {
                ControlFlow::Break(())
            };
        }
        match result {
            Ok(report) => {
                self.snapshot.last = Some(report.outcome);
                self.error = None;
                self.error_from_snapshot = false;
                self.mode = Mode::Result(report);
                self.request_snapshot(now);
            }
            Err(err) => {
                self.error = Some(err);
                self.error_from_snapshot = false;
                self.mode = Mode::Status;
                self.request_snapshot(now);
            }
        }
        ControlFlow::Continue(())
    }

    fn maybe_refresh(&mut self, now: Instant) {
        if !self.is_busy()
            && !self.snapshot_in_flight
            && !self.is_stopping()
            && now.duration_since(self.last_refresh) >= self.refresh_interval()
        {
            self.request_snapshot(now);
        }
    }

    fn next_timeout(&self, now: Instant, escape: &Escape) -> Duration {
        let interval = self.refresh_interval();
        let refresh_left = if self.is_busy() || self.snapshot_in_flight || self.is_stopping() {
            interval
        } else {
            interval.saturating_sub(now.duration_since(self.last_refresh))
        };
        match escape.left(now) {
            Some(esc_left) => esc_left.min(refresh_left),
            None => refresh_left,
        }
    }
}

pub fn run() -> Result<(), Error> {
    if !stdin().is_terminal() || !stdout().is_terminal() {
        return Err(Error::Terminal);
    }
    let paths = config::open()?;
    let settings = config::load(&paths).unwrap_or_default();
    let colors = palette::detect();
    force_color_output(true);

    let gate = TerminalGate::new();
    let stop = Stop::default();
    let (event_tx, event_rx) = mpsc::channel();

    install_signal_handler(gate.clone(), stop.clone(), event_tx.clone())?;
    let _guard = RestoreGuard { gate: gate.clone() };
    let mut terminal = ratatui::try_init().map_err(|_| Error::Terminal)?;
    if !gate.activate() {
        reset_terminal();
        return Ok(());
    }
    install_panic_hook(gate.clone());

    let size = terminal
        .size()
        .map(|rect| (rect.width, rect.height))
        .unwrap_or((80, 24));
    let (work_tx, worker_handle) = spawn_worker(paths, stop.clone(), event_tx.clone());
    spawn_input_reader(event_tx);

    let now = Instant::now();
    let app = App::new(settings, colors, work_tx, stop.clone(), size, now);
    let result = event_loop(&mut terminal, &gate, app, event_rx);
    stop.request();
    gate.restore();
    let _ = worker_handle.join();
    result
}

fn install_signal_handler(
    gate: TerminalGate,
    stop: Stop,
    events: Sender<Event>,
) -> Result<(), Error> {
    ctrlc::set_handler(move || {
        let watchdog = Stop::default();
        let watchdog_thread = watchdog.clone();
        thread::spawn(move || {
            if !watchdog_thread.wait(EXIT_DEADLINE) {
                process::exit(0);
            }
        });
        gate.restore();
        watchdog.request();
        stop.request();
        let _ = events.send(Event::Signal);
    })
    .map_err(|_| Error::Terminal)
}

fn install_panic_hook(gate: TerminalGate) {
    panic::set_hook(Box::new(move |_| {
        gate.restore_after_panic(reset_terminal);
        let _ = writeln!(io::stderr().lock(), "skinholder-cli: error interno");
        process::exit(101);
    }));
}

fn spawn_input_reader(events: Sender<Event>) {
    thread::spawn(move || {
        loop {
            let event = event::read();
            let failed = event.is_err();
            if events.send(Event::Input(event)).is_err() || failed {
                return;
            }
        }
    });
}

fn spawn_worker(paths: Paths, stop: Stop, events: Sender<Event>) -> (Sender<Work>, JoinHandle<()>) {
    let (work_tx, work_rx) = mpsc::channel();
    let handle = thread::spawn(move || worker_loop(paths, stop, work_rx, events));
    (work_tx, handle)
}

fn worker_loop(paths: Paths, stop: Stop, work_rx: Receiver<Work>, events: Sender<Event>) {
    while let Ok(job) = work_rx.recv() {
        match job {
            Work::Snapshot => {
                if stop.requested() {
                    continue;
                }
                let result = service::snapshot(&paths, Timestamp::now());
                let _ = events.send(Event::Snapshot(result));
            }
            Work::Login {
                url,
                username,
                mut password,
            } => {
                let result = api::login(&paths, &url, &username, &password);
                clear_secret(&mut password);
                let _ = events.send(Event::LoginDone(result));
            }
            Work::SaveHours(hours) => {
                let result = config::save_hours(&paths, &hours);
                let _ = events.send(Event::HoursSaved(result));
            }
            Work::Record => {
                let progress_tx = events.clone();
                let result = registro::run_once(&paths, &stop, Owner::Tui, &|progress| {
                    let _ = progress_tx.send(Event::Progress(progress));
                });
                let _ = events.send(Event::RecordDone(result));
            }
        }
    }
}

fn event_loop(
    terminal: &mut DefaultTerminal,
    gate: &TerminalGate,
    mut app: App,
    events: Receiver<Event>,
) -> Result<(), Error> {
    app.request_snapshot(Instant::now());
    let mut escape = Escape::default();
    let mut dirty = true;

    loop {
        if dirty {
            if !gate
                .draw(terminal, |frame| app.draw(frame))
                .map_err(|_| Error::Terminal)?
            {
                return Ok(());
            }
            dirty = false;
        }

        let wait = app.next_timeout(Instant::now(), &escape);
        let first = events.recv_timeout(wait).ok();
        for event in first.into_iter().chain(events.try_iter()) {
            let now = Instant::now();
            match event {
                Event::Signal => {
                    if app.request_exit().is_break() {
                        return Ok(());
                    }
                    dirty = true;
                }
                Event::Input(input) => {
                    let input = input.map_err(|_| Error::Terminal)?;
                    if let TermEvent::Resize(w, h) = input {
                        app.size = (w, h);
                        dirty = true;
                        continue;
                    }
                    let Some((code, modifiers)) = key_press(&input) else {
                        continue;
                    };
                    escape.press(code, now);
                    dirty = true;
                    if app.press(code, modifiers).is_break() {
                        return Ok(());
                    }
                }
                Event::Snapshot(result) => {
                    app.on_snapshot(result, now);
                    dirty = true;
                }
                Event::LoginDone(result) => {
                    dirty = true;
                    if app.on_login_done(result, now).is_break() {
                        return Ok(());
                    }
                }
                Event::HoursSaved(result) => {
                    dirty = true;
                    if app.on_hours_saved(result, now).is_break() {
                        return Ok(());
                    }
                }
                Event::Progress(progress) => {
                    app.on_progress(progress);
                    dirty = true;
                }
                Event::RecordDone(result) => {
                    dirty = true;
                    if app.on_record_done(result, now).is_break() {
                        return Ok(());
                    }
                }
            }
        }

        let now = Instant::now();
        if escape.left(now) == Some(Duration::ZERO) {
            escape = Escape::default();
            dirty = true;
            if app.escape().is_break() {
                return Ok(());
            }
        }
        app.maybe_refresh(now);
    }
}

fn key_press(event: &TermEvent) -> Option<(KeyCode, KeyModifiers)> {
    let key = event.as_key_press_event()?;
    Some((key.code, key.modifiers))
}

fn is_text_modifier(modifiers: KeyModifiers) -> bool {
    modifiers.is_empty()
        || modifiers == KeyModifiers::SHIFT
        || modifiers == (KeyModifiers::CONTROL | KeyModifiers::ALT)
        || modifiers == (KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SHIFT)
}

fn toggled_hours(current: &[u8], hour: u8) -> Vec<u8> {
    HOURS
        .into_iter()
        .filter(|candidate| {
            if *candidate == hour {
                !current.contains(&hour)
            } else {
                current.contains(candidate)
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyEvent, KeyEventKind};

    use crate::registro::{MarketStats, ResultCode, RunOutcome, Running};

    use super::*;

    const MOMENT: Duration = Duration::from_millis(99);

    fn make_app() -> (App, Receiver<Work>, Stop) {
        make_app_with_settings(Settings::default())
    }

    fn make_app_with_settings(settings: Settings) -> (App, Receiver<Work>, Stop) {
        let (work_tx, work_rx) = mpsc::channel();
        let stop = Stop::default();
        let app = App::new(
            settings,
            ColorMode::TrueColor,
            work_tx,
            stop.clone(),
            (100, 50),
            Instant::now(),
        );
        (app, work_rx, stop)
    }

    fn after(events: &[(KeyCode, KeyEventKind, Duration)]) -> (Escape, Instant) {
        let mut escape = Escape::default();
        let mut now = Instant::now();
        for (code, kind, elapsed) in events {
            let event = KeyEvent::new_with_kind(*code, KeyModifiers::NONE, *kind);
            if let Some((code, _)) = key_press(&TermEvent::Key(event)) {
                escape.press(code, now);
            }
            now += *elapsed;
        }
        (escape, now)
    }

    fn sample_report() -> Report {
        Report {
            outcome: RunOutcome {
                finished_at: Timestamp::UNIX_EPOCH,
                last_saved_at: Some(Timestamp::UNIX_EPOCH),
                result: ResultCode::Saved,
                registro_id: Some(7),
                markets: [MarketStats {
                    priced: 1,
                    missing: 0,
                    warnings: 0,
                    total_cents: Some(100),
                }; 3],
                error: None,
            },
            state_saved: true,
            logged: true,
        }
    }

    fn service_running() -> Running {
        Running {
            owner: Owner::Service,
            stage: Stage::Steam,
            done: 3,
            total: 28,
            started_at: Timestamp::UNIX_EPOCH,
            steam_stopped: false,
        }
    }

    #[test]
    fn escape_acts_after_delay_and_ignores_release_and_split_sequences() {
        let (escape, now) = after(&[(KeyCode::Esc, KeyEventKind::Press, MOMENT)]);
        assert_eq!(escape.left(now), Some(ESCAPE_DELAY - MOMENT));
        assert_eq!(escape.left(now + MOMENT), Some(Duration::ZERO));

        let (escape, now) = after(&[
            (KeyCode::Esc, KeyEventKind::Press, MOMENT),
            (KeyCode::Esc, KeyEventKind::Release, MOMENT),
        ]);
        assert_eq!(escape.left(now), Some(Duration::ZERO));

        for introducer in ['[', 'O'] {
            let (escape, now) = after(&[
                (KeyCode::Esc, KeyEventKind::Press, MOMENT),
                (KeyCode::Char(introducer), KeyEventKind::Press, MOMENT),
                (KeyCode::Char('D'), KeyEventKind::Press, MOMENT),
            ]);
            assert_eq!(escape.left(now), None);
        }
    }

    #[test]
    fn login_and_slots_use_saved_settings_before_the_first_snapshot() {
        let dir = std::env::temp_dir().join(format!("skinholder-cli-tui-{}", process::id()));
        let builder = &mut std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(builder, 0o700);
        builder.create(&dir).unwrap();
        let paths = Paths {
            config: dir.clone(),
            state: dir,
        };
        let settings = Settings {
            api_url: "https://api.test".to_string(),
            hours: vec![7, 13],
        };
        config::write_settings(&paths, &settings).unwrap();
        let (mut app, work_rx, _) = make_app_with_settings(config::load(&paths).unwrap());
        std::fs::remove_dir_all(&paths.config).unwrap();
        app.request_snapshot(Instant::now());
        assert!(matches!(work_rx.try_recv(), Ok(Work::Snapshot)));

        let _ = app.press(KeyCode::Char('l'), KeyModifiers::NONE);
        assert!(matches!(app.mode, Mode::Login));
        assert_eq!(app.login.url, settings.api_url);
        assert!(app.escape().is_continue());

        let _ = app.press(KeyCode::Char('m'), KeyModifiers::NONE);
        let _ = app.press(KeyCode::Char(' '), KeyModifiers::NONE);
        assert!(matches!(work_rx.try_recv(), Ok(Work::SaveHours(ref h)) if h == &[1, 7, 13]));
    }

    #[test]
    fn login_accepts_shortcuts_as_text_never_trims_password_and_clears_on_rejection() {
        let (mut app, work_rx, _stop) = make_app();
        app.snapshot.settings.api_url = "https://api.test".to_string();

        assert!(
            app.press(KeyCode::Char('l'), KeyModifiers::NONE)
                .is_continue()
        );
        assert!(matches!(app.mode, Mode::Login));
        assert_eq!(app.login.url, "https://api.test");

        assert!(app.press(KeyCode::Enter, KeyModifiers::NONE).is_continue());
        for ch in ['q', 'l', 'm', 'r'] {
            assert!(
                app.press(KeyCode::Char(ch), KeyModifiers::NONE)
                    .is_continue()
            );
        }
        assert_eq!(app.login.username, "qlmr");

        assert!(app.press(KeyCode::Tab, KeyModifiers::NONE).is_continue());
        for ch in [' ', 'p', 'w', ' '] {
            assert!(
                app.press(KeyCode::Char(ch), KeyModifiers::NONE)
                    .is_continue()
            );
        }
        assert_eq!(app.login.password, " pw ");

        assert!(app.press(KeyCode::Enter, KeyModifiers::NONE).is_continue());
        assert!(matches!(app.mode, Mode::LoggingIn));
        assert!(app.login.password.is_empty());

        match work_rx.try_recv().unwrap() {
            Work::Login {
                url,
                username,
                password,
            } => {
                assert_eq!(url, "https://api.test");
                assert_eq!(username, "qlmr");
                assert_eq!(password, " pw ");
            }
            _ => panic!("expected login work"),
        }

        let now = Instant::now();
        assert!(
            app.on_login_done(Err(Error::Credentials), now)
                .is_continue()
        );
        assert!(matches!(app.mode, Mode::Login));
        assert_eq!(app.error, Some(Error::Credentials));
        assert!(app.login.password.is_empty());
        assert_eq!(app.login.username, "qlmr");
        assert_eq!(app.login.field, Field::Password);

        assert!(app.escape().is_continue());
        assert!(matches!(app.mode, Mode::Status));
        assert!(app.login.url.is_empty());
        assert!(app.login.username.is_empty());
        assert!(app.login.password.is_empty());
    }

    #[test]
    fn login_clears_form_and_refreshes_snapshot_on_success() {
        let (mut app, work_rx, _stop) = make_app();
        let _ = app.press(KeyCode::Char('l'), KeyModifiers::NONE);
        let _ = app.press(KeyCode::Enter, KeyModifiers::NONE);
        let _ = app.press(KeyCode::Char('u'), KeyModifiers::NONE);
        let _ = app.press(KeyCode::Enter, KeyModifiers::NONE);
        let _ = app.press(KeyCode::Char('p'), KeyModifiers::NONE);
        let _ = app.press(KeyCode::Enter, KeyModifiers::NONE);
        let _ = work_rx.try_recv().unwrap();

        assert!(app.on_login_done(Ok(()), Instant::now()).is_continue());
        assert!(matches!(app.mode, Mode::Status));
        assert!(app.login.url.is_empty());
        assert!(app.login.username.is_empty());
        assert!(app.login.password.is_empty());
        assert!(matches!(work_rx.try_recv(), Ok(Work::Snapshot)));
    }

    #[test]
    fn slots_navigation_wait_for_save_and_rollback_on_error() {
        let (mut app, work_rx, _stop) = make_app();
        app.snapshot.settings.hours = vec![1];

        let _ = app.press(KeyCode::Char('m'), KeyModifiers::NONE);
        let _ = app.press(KeyCode::Up, KeyModifiers::NONE);
        assert!(matches!(app.mode, Mode::Slots { selected: 0 }));

        for _ in 0..20 {
            let _ = app.press(KeyCode::Down, KeyModifiers::NONE);
        }
        assert!(matches!(app.mode, Mode::Slots { selected: 7 }));

        let _ = app.press(KeyCode::Char(' '), KeyModifiers::NONE);
        assert_eq!(app.snapshot.settings.hours, vec![1, 22]);
        assert!(matches!(work_rx.try_recv(), Ok(Work::SaveHours(ref h)) if h == &[1, 22]));

        let _ = app.press(KeyCode::Enter, KeyModifiers::NONE);
        assert!(work_rx.try_recv().is_err());

        assert!(
            app.on_hours_saved(Err(Error::Storage), Instant::now())
                .is_continue()
        );
        assert_eq!(app.snapshot.settings.hours, vec![1]);
        assert_eq!(app.error, Some(Error::Storage));

        for _ in 0..10 {
            let _ = app.press(KeyCode::Up, KeyModifiers::NONE);
        }
        let _ = app.press(KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(app.snapshot.settings.hours, Vec::<u8>::new());
        assert!(matches!(work_rx.try_recv(), Ok(Work::SaveHours(ref h)) if h.is_empty()));
        assert!(
            app.on_hours_saved(
                Ok(Settings {
                    api_url: Settings::default().api_url,
                    hours: Vec::new(),
                }),
                Instant::now()
            )
            .is_continue()
        );
        assert!(app.snapshot.settings.hours.is_empty());
        assert_eq!(app.error, None);
        assert!(matches!(work_rx.try_recv(), Ok(Work::Snapshot)));
    }

    #[test]
    fn recording_requires_stored_session_and_supports_cooperative_stop() {
        let (mut app, work_rx, stop) = make_app();

        let _ = app.press(KeyCode::Char('r'), KeyModifiers::NONE);
        assert!(matches!(app.mode, Mode::Status));
        assert!(work_rx.try_recv().is_err());

        app.snapshot.session = Session::Stored;
        let _ = app.press(KeyCode::Char('r'), KeyModifiers::NONE);
        assert!(matches!(app.mode, Mode::Recording(_)));
        assert!(matches!(work_rx.try_recv(), Ok(Work::Record)));

        let _ = app.press(KeyCode::Char('l'), KeyModifiers::NONE);
        let _ = app.press(KeyCode::Char('m'), KeyModifiers::NONE);
        assert!(matches!(app.mode, Mode::Recording(_)));

        app.on_progress(Progress {
            stage: Stage::Steam,
            done: 3,
            total: 10,
        });
        assert!(matches!(
            app.mode,
            Mode::Recording(Progress {
                stage: Stage::Steam,
                done: 3,
                total: 10
            })
        ));

        assert!(
            app.press(KeyCode::Char('q'), KeyModifiers::NONE)
                .is_continue()
        );
        assert!(stop.requested());
        assert!(matches!(app.mode, Mode::Stopping));

        assert!(
            app.on_record_done(Ok(sample_report()), Instant::now())
                .is_break()
        );
    }

    #[test]
    fn result_closes_on_enter_or_escape_and_preserves_action_errors_on_snapshot() {
        let (mut app, work_rx, _stop) = make_app();
        app.snapshot.session = Session::Stored;
        let _ = app.press(KeyCode::Char('r'), KeyModifiers::NONE);
        let _ = work_rx.try_recv().unwrap();

        let now = Instant::now();
        assert!(app.on_record_done(Ok(sample_report()), now).is_continue());
        assert!(matches!(app.mode, Mode::Result(_)));
        assert!(matches!(work_rx.try_recv(), Ok(Work::Snapshot)));
        app.on_snapshot(Ok(app.snapshot.clone()), now);

        assert!(app.press(KeyCode::Enter, KeyModifiers::NONE).is_continue());
        assert!(matches!(app.mode, Mode::Status));

        let _ = app.press(KeyCode::Char('r'), KeyModifiers::NONE);
        let _ = work_rx.try_recv().unwrap();
        assert!(app.on_record_done(Err(Error::Busy), now).is_continue());
        assert_eq!(app.error, Some(Error::Busy));
        assert!(matches!(work_rx.try_recv(), Ok(Work::Snapshot)));

        app.on_snapshot(Ok(app.snapshot.clone()), now);
        assert_eq!(app.error, Some(Error::Busy));
    }

    #[test]
    fn refreshes_every_sixty_seconds_when_idle_and_keeps_snapshot_on_error() {
        let (mut app, work_rx, _stop) = make_app();
        let start = app.last_refresh;
        app.snapshot.session = Session::Stored;
        app.snapshot.settings.hours = vec![7];

        app.maybe_refresh(start + Duration::from_secs(59));
        assert!(work_rx.try_recv().is_err());

        app.maybe_refresh(start + REFRESH_INTERVAL);
        assert!(matches!(work_rx.try_recv(), Ok(Work::Snapshot)));

        app.on_snapshot(Err(Error::Storage), start + REFRESH_INTERVAL);
        assert_eq!(app.snapshot.session, Session::Stored);
        assert_eq!(app.snapshot.settings.hours, vec![7]);
        assert_eq!(app.error, Some(Error::Storage));
        assert!(app.error_from_snapshot);

        app.request_snapshot(start + REFRESH_INTERVAL * 2);
        app.on_snapshot(Ok(app.snapshot.clone()), start + REFRESH_INTERVAL * 2);
        assert_eq!(app.error, None);
    }

    #[test]
    fn refreshes_every_two_seconds_while_another_process_records() {
        let (mut app, work_rx, _stop) = make_app();
        let start = app.last_refresh;
        let escape = Escape::default();
        assert_eq!(app.next_timeout(start, &escape), REFRESH_INTERVAL);

        app.snapshot.running = Some(service_running());
        assert_eq!(app.next_timeout(start, &escape), RUNNING_REFRESH_INTERVAL);
        assert_eq!(
            app.next_timeout(start + Duration::from_secs(1), &escape),
            Duration::from_secs(1)
        );

        app.maybe_refresh(start + Duration::from_secs(1));
        assert!(work_rx.try_recv().is_err());

        app.maybe_refresh(start + RUNNING_REFRESH_INTERVAL);
        assert!(matches!(work_rx.try_recv(), Ok(Work::Snapshot)));

        let finished = Snapshot {
            running: None,
            ..app.snapshot.clone()
        };
        let later = start + RUNNING_REFRESH_INTERVAL;
        app.on_snapshot(Ok(finished), later);
        assert_eq!(app.next_timeout(later, &escape), REFRESH_INTERVAL);

        app.maybe_refresh(later + RUNNING_REFRESH_INTERVAL);
        assert!(work_rx.try_recv().is_err());
    }

    #[test]
    fn record_key_while_another_process_records_reports_busy_until_it_finishes() {
        let (mut app, work_rx, _stop) = make_app();
        app.snapshot.session = Session::Stored;
        app.snapshot.running = Some(service_running());

        let _ = app.press(KeyCode::Char('r'), KeyModifiers::NONE);
        assert!(matches!(app.mode, Mode::Status));
        assert_eq!(app.error, Some(Error::Busy));
        assert!(work_rx.try_recv().is_err());

        let now = Instant::now();
        app.on_snapshot(Ok(app.snapshot.clone()), now);
        assert_eq!(app.error, Some(Error::Busy));

        let finished = Snapshot {
            running: None,
            ..app.snapshot.clone()
        };
        app.on_snapshot(Ok(finished), now);
        assert_eq!(app.error, None);

        let _ = app.press(KeyCode::Char('r'), KeyModifiers::NONE);
        assert!(matches!(app.mode, Mode::Recording(_)));
        assert!(matches!(work_rx.try_recv(), Ok(Work::Record)));
    }

    #[test]
    fn busy_run_keeps_the_error_until_the_refreshed_foreign_recording_ends() {
        let (mut app, work_rx, _stop) = make_app();
        app.snapshot.session = Session::Stored;
        let _ = app.press(KeyCode::Char('r'), KeyModifiers::NONE);
        let _ = work_rx.try_recv().unwrap();

        let now = Instant::now();
        assert!(app.on_record_done(Err(Error::Busy), now).is_continue());
        assert!(matches!(work_rx.try_recv(), Ok(Work::Snapshot)));

        let foreign = Snapshot {
            running: Some(service_running()),
            ..app.snapshot.clone()
        };
        app.on_snapshot(Ok(foreign), now);
        assert_eq!(app.error, Some(Error::Busy));

        let finished = Snapshot {
            running: None,
            ..app.snapshot.clone()
        };
        app.on_snapshot(Ok(finished), now);
        assert_eq!(app.error, None);
    }

    #[test]
    fn too_small_terminal_blocks_actions_but_allows_exit() {
        let (mut app, _work_rx, _stop) = make_app();
        app.size = (20, 5);
        app.snapshot.session = Session::Stored;

        assert!(
            app.press(KeyCode::Char('l'), KeyModifiers::NONE)
                .is_continue()
        );
        assert!(
            app.press(KeyCode::Char('m'), KeyModifiers::NONE)
                .is_continue()
        );
        assert!(
            app.press(KeyCode::Char('r'), KeyModifiers::NONE)
                .is_continue()
        );
        assert!(matches!(app.mode, Mode::Status));

        assert!(app.press(KeyCode::Char('q'), KeyModifiers::NONE).is_break());
    }

    #[test]
    fn panic_restore_finishes_while_the_current_thread_holds_the_gate() {
        let gate = TerminalGate::new();
        assert!(gate.activate());
        let held = gate.state.lock().unwrap();
        let mut reset = false;

        gate.restore_after_panic(|| reset = true);

        assert!(reset);
        assert!(held.active);
        drop(held);
    }

    #[test]
    fn activation_after_a_restore_reports_that_raw_mode_must_not_start() {
        let gate = TerminalGate::new();
        gate.restore_after_panic(|| {});

        assert!(!gate.activate());
    }

    #[test]
    fn password_never_reallocates_and_is_cleared_in_place() {
        let mut form = LoginForm::open("");
        form.field = Field::Password;
        let buffer = form.password.as_ptr();
        let capacity = form.password.capacity();

        for _ in 0..=MAX_PASSWORD_CHARS {
            form.push_char('\u{10FFFF}');
        }
        assert_eq!(form.password.chars().count(), MAX_PASSWORD_CHARS);
        assert_eq!(form.password.as_ptr(), buffer);

        form.clear_password();
        assert!(form.password.is_empty());
        assert_eq!(form.password.as_ptr(), buffer);
        assert_eq!(form.password.capacity(), capacity);

        form.push_char('p');
        let (_, _, password) = form.take_credentials();
        assert_eq!(password, "p");
        assert!(form.password.capacity() >= PASSWORD_CAPACITY);
    }

    #[test]
    fn ctrl_c_exits_from_login_text_fields() {
        let (mut app, _work_rx, stop) = make_app();
        let _ = app.press(KeyCode::Char('l'), KeyModifiers::NONE);
        let _ = app.press(KeyCode::Char('q'), KeyModifiers::NONE);
        assert!(matches!(app.mode, Mode::Login));

        assert!(
            app.press(KeyCode::Char('c'), KeyModifiers::CONTROL)
                .is_break()
        );
        assert!(stop.requested());
        assert!(app.login.password.is_empty());
    }
}
