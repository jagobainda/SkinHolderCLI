use std::{
    env,
    io::{self, Write},
    process::ExitCode,
};

use skinholder_cli::{
    args::{self, Command},
    service, tui,
};

fn print_error(message: &str) {
    let _ = writeln!(io::stderr().lock(), "skinholder-cli: {message}");
}

fn main() -> ExitCode {
    let command = match args::parse(env::args_os().skip(1)) {
        Ok(command) => command,
        Err(error) => {
            print_error(error);
            return ExitCode::from(2);
        }
    };
    #[expect(deprecated, reason = "ADR-0014 keeps the ring provider")]
    let provider = rustls::crypto::ring::default_provider();
    if provider.install_default().is_err() {
        print_error("no se pudo inicializar TLS");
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
            print_error(error.message());
            ExitCode::FAILURE
        }
    }
}
