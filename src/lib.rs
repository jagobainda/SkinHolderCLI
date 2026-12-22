pub mod api;
pub mod args;
pub mod config;
mod log;
pub mod palette;
mod prices;
pub mod registro;
pub mod schedule;
pub mod service;
pub mod stop;
#[cfg(target_os = "linux")]
mod systemd;
#[cfg(test)]
#[path = "../tests/fixtures/profile.rs"]
mod test_profile;
pub mod tui;
pub mod ui;
#[cfg(target_os = "windows")]
mod windows;
