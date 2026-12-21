use std::{env, process::ExitCode};

use skinholder_cli::{
    args::{self, Command},
    service, tui,
};

fn main() -> ExitCode {
    let command = match args::parse(env::args_os().skip(1)) {
        Ok(command) => command,
        Err(error) => {
            eprintln!("skinholder-cli: {error}");
            return ExitCode::from(2);
        }
    };
    #[expect(deprecated, reason = "ADR-0014 keeps the ring provider")]
    let provider = rustls::crypto::ring::default_provider();
    if provider.install_default().is_err() {
        eprintln!("skinholder-cli: no se pudo inicializar TLS");
        return ExitCode::FAILURE;
    }
    let result = match command {
        Command::Tui => tui::run(),
        Command::Run => service::run(),
        Command::Install => service::install(),
        Command::Uninstall => service::uninstall(),
        Command::Status => service::print_status(),
        Command::RunOnce => service::run_once(),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("skinholder-cli: {}", error.message());
            ExitCode::FAILURE
        }
    }
}
