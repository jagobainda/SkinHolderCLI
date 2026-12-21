use crate::{
    config::{self, Error},
    service::{self, ServiceState},
    stop::Stop,
};

pub(crate) fn run() -> Result<(), Error> {
    let paths = config::open()?;
    let stop = Stop::default();
    service::run_loop(&paths, &stop)
}

pub(crate) fn install() -> Result<(), Error> {
    Err(Error::Service)
}

pub(crate) fn uninstall() -> Result<(), Error> {
    Err(Error::Service)
}

pub(crate) fn status() -> ServiceState {
    ServiceState::Unknown
}
