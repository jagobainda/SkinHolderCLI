use std::{
    fs::File,
    path::{Path, PathBuf},
};

pub const HOURS: [u8; 8] = [1, 4, 7, 10, 13, 16, 19, 22];

const DEFAULT_API_URL: &str = "https://shapi.jagoba.dev";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub config: PathBuf,
    pub state: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub api_url: String,
    pub hours: Vec<u8>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            api_url: DEFAULT_API_URL.to_string(),
            hours: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Session {
    Missing,
    Stored,
    Expired,
    Uncertain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidUrl,
    InvalidSettings,
    Storage,
    Busy,
    Credentials,
    RateLimited,
    Network,
    Api,
    Expired,
    Uncertain,
    Cancelled,
    Service,
    Terminal,
    Time,
}

impl Error {
    pub fn message(self) -> &'static str {
        match self {
            Self::InvalidUrl => "URL de la API no válida",
            Self::InvalidSettings => "Configuración no válida",
            Self::Storage => "Error de almacenamiento local",
            Self::Busy => "Hay otra operación en curso",
            Self::Credentials => "Credenciales no válidas o sin sesión",
            Self::RateLimited => "Demasiados intentos; espera antes de reintentar",
            Self::Network => "Error de red",
            Self::Api => "Error de la API de SkinHolder",
            Self::Expired => "Sesión caducada",
            Self::Uncertain => "Renovación sin confirmar",
            Self::Cancelled => "Operación cancelada",
            Self::Service => "Error del servicio",
            Self::Terminal => "Error del terminal",
            Self::Time => "Error de zona horaria",
        }
    }
}

pub fn open() -> Result<Paths, Error> {
    Err(Error::Storage)
}

pub fn load(paths: &Paths) -> Result<Settings, Error> {
    let _ = (&paths.config, &paths.state);
    Err(Error::Storage)
}

pub fn save_hours(paths: &Paths, hours: &[u8]) -> Result<Settings, Error> {
    let _lock = token_lock(paths)?;
    atomic_write(&paths.config, hours)?;
    Err(Error::Storage)
}

pub fn session(paths: &Paths) -> Result<Session, Error> {
    let _ = &paths.state;
    Err(Error::Storage)
}

pub(crate) fn try_run_lock(paths: &Paths) -> Result<File, Error> {
    let _ = &paths.state;
    Err(Error::Storage)
}

pub(crate) fn try_service_lock(paths: &Paths) -> Result<File, Error> {
    let _ = &paths.state;
    Err(Error::Storage)
}

pub(crate) fn token_lock(paths: &Paths) -> Result<File, Error> {
    let _ = &paths.state;
    Err(Error::Storage)
}

pub(crate) fn atomic_write(path: &Path, data: &[u8]) -> Result<(), Error> {
    let _ = (path, data);
    Err(Error::Storage)
}
