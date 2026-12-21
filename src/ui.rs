use ratatui::Frame;

use crate::{
    config::Error,
    palette::ColorMode,
    registro::{Progress, Report},
    service::Snapshot,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Url,
    Username,
    Password,
}

pub enum Screen<'a> {
    Status,
    Login {
        url: &'a str,
        username: &'a str,
        masked_len: usize,
        field: Field,
    },
    Slots {
        selected: usize,
    },
    LoggingIn,
    Stopping,
    Recording(Progress),
    Result(&'a Report),
}

pub struct View<'a> {
    pub snapshot: &'a Snapshot,
    pub screen: Screen<'a>,
    pub error: Option<Error>,
    pub colors: ColorMode,
}

pub fn draw(frame: &mut Frame<'_>, view: &View<'_>) {
    let _ = (frame, view);
}
