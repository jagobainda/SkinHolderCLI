use crate::config::{self, Error, Paths};

pub fn login(paths: &Paths, api_url: &str, username: &str, password: &str) -> Result<(), Error> {
    if api_url.is_empty() {
        return Err(Error::InvalidUrl);
    }
    if username.is_empty() || password.is_empty() {
        return Err(Error::Credentials);
    }
    let _run = config::try_run_lock(paths)?;
    let _token = config::token_lock(paths)?;
    Err(Error::Service)
}
