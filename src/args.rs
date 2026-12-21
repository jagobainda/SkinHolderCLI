use std::ffi::OsString;

const INVALID_ARGS: &str =
    "argumento no válido; uso: skinholder-cli [run|install|uninstall|status|run-once]";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Tui,
    Run,
    Install,
    Uninstall,
    Status,
    RunOnce,
}

pub fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Command, &'static str> {
    let Some(first) = args.next() else {
        return Ok(Command::Tui);
    };
    if args.next().is_some() {
        return Err(INVALID_ARGS);
    }
    match first.to_str() {
        Some("run") => Ok(Command::Run),
        Some("install") => Ok(Command::Install),
        Some("uninstall") => Ok(Command::Uninstall),
        Some("status") => Ok(Command::Status),
        Some("run-once") => Ok(Command::RunOnce),
        _ => Err(INVALID_ARGS),
    }
}
