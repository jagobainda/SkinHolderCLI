use jiff::Timestamp;

use crate::{
    config::{self, Error, Paths, Session, Settings},
    log,
    registro::{self, RunOutcome},
    schedule,
    stop::Stop,
};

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
}

pub fn snapshot(paths: &Paths, now: Timestamp) -> Result<Snapshot, Error> {
    let settings = config::load(paths)?;
    let session = config::session(paths)?;
    let last = registro::last(paths)?;
    let next = schedule::next(now, &settings.hours)?;
    Ok(Snapshot {
        settings,
        session,
        last,
        next,
        service: platform_status(),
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
    let _snapshot = snapshot(&paths, Timestamp::now())?;
    Err(Error::Service)
}

pub fn run_once() -> Result<(), Error> {
    let paths = config::open()?;
    let stop = Stop::default();
    let _report = registro::run_once(&paths, &stop, &|_| {})?;
    Err(Error::Service)
}

pub(crate) fn run_loop(paths: &Paths, stop: &Stop) -> Result<(), Error> {
    let _lock = config::try_service_lock(paths)?;
    if stop.requested() {
        return Ok(());
    }
    let _ = log::failure(paths, Error::Service);
    Err(Error::Service)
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
