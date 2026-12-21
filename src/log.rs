use crate::{
    config::{Error, Paths},
    registro::RunOutcome,
};

pub(crate) fn record(paths: &Paths, outcome: &RunOutcome) -> Result<(), Error> {
    let _ = (paths, outcome);
    Err(Error::Storage)
}

pub(crate) fn failure(paths: &Paths, error: Error) -> Result<(), Error> {
    let _ = (paths, error);
    Err(Error::Storage)
}
