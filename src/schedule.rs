use jiff::Timestamp;

use crate::config::Error;

pub fn next(now: Timestamp, hours: &[u8]) -> Result<Option<Timestamp>, Error> {
    let _ = now;
    if hours.is_empty() {
        return Ok(None);
    }
    Err(Error::Time)
}

pub fn madrid(at: Timestamp) -> Result<String, Error> {
    let _ = at;
    Err(Error::Time)
}
