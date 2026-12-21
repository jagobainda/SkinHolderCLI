use jiff::{Timestamp, tz::TimeZone};

use crate::config::{Error, HOURS};

const ZONE: &str = "Europe/Madrid";

pub fn next(now: Timestamp, hours: &[u8]) -> Result<Option<Timestamp>, Error> {
    let active: Vec<i8> = HOURS
        .iter()
        .filter(|hour| hours.contains(hour))
        .map(|&hour| hour as i8)
        .collect();
    if active.is_empty() {
        return Ok(None);
    }
    let zone = madrid_zone()?;
    let today = zone.to_datetime(now).date();
    let tomorrow = today.tomorrow().map_err(|_| Error::Time)?;
    for date in [today, tomorrow] {
        for &hour in &active {
            let slot = zone
                .to_ambiguous_timestamp(date.at(hour, 0, 0, 0))
                .unambiguous()
                .map_err(|_| Error::Time)?;
            if slot > now {
                return Ok(Some(slot));
            }
        }
    }
    Err(Error::Time)
}

pub fn madrid(at: Timestamp) -> Result<String, Error> {
    let local = madrid_zone()?.to_datetime(at);
    Ok(format!(
        "{:02}/{:02}/{:04} {:02}:{:02}",
        local.day(),
        local.month(),
        local.year(),
        local.hour(),
        local.minute()
    ))
}

fn madrid_zone() -> Result<TimeZone, Error> {
    TimeZone::get(ZONE).map_err(|_| Error::Time)
}
