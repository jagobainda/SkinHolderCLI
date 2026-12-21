use jiff::Timestamp;

use crate::{
    config::{self, Error, Paths},
    log,
    stop::Stop,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Session,
    Items,
    CsFloat,
    Buff,
    Steam,
    Saving,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub stage: Stage,
    pub done: u32,
    pub total: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResultCode {
    Saved,
    Partial,
    Failed,
    Expired,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MarketStats {
    pub priced: u32,
    pub missing: u32,
    pub warnings: u32,
    pub total_cents: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunOutcome {
    pub finished_at: Timestamp,
    pub last_saved_at: Option<Timestamp>,
    pub result: ResultCode,
    pub registro_id: Option<i64>,
    pub markets: [MarketStats; 3],
    pub error: Option<Error>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Report {
    pub outcome: RunOutcome,
    pub state_saved: bool,
    pub logged: bool,
}

pub fn last(paths: &Paths) -> Result<Option<RunOutcome>, Error> {
    let _ = &paths.state;
    Err(Error::Storage)
}

pub fn run_once(paths: &Paths, stop: &Stop, progress: &dyn Fn(Progress)) -> Result<Report, Error> {
    let _lock = config::try_run_lock(paths)?;
    if stop.requested() {
        return Err(Error::Cancelled);
    }
    progress(Progress {
        stage: Stage::Session,
        done: 0,
        total: 0,
    });
    let outcome = RunOutcome {
        finished_at: Timestamp::UNIX_EPOCH,
        last_saved_at: None,
        result: ResultCode::Failed,
        registro_id: None,
        markets: [MarketStats {
            priced: 0,
            missing: 0,
            warnings: 0,
            total_cents: None,
        }; 3],
        error: Some(Error::Service),
    };
    let logged = log::record(paths, &outcome).is_ok();
    Ok(Report {
        outcome,
        state_saved: false,
        logged,
    })
}
