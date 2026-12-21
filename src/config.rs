use std::{
    fs::{self, File, Metadata, OpenOptions, TryLockError},
    io::{ErrorKind, Read, Write},
    net::Ipv6Addr,
    path::{Path, PathBuf},
    process,
};

use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use ureq::http::Uri;

pub const HOURS: [u8; 8] = [1, 4, 7, 10, 13, 16, 19, 22];

#[cfg(target_os = "linux")]
pub(crate) const GETENT: &str = "/usr/bin/getent";
const DEFAULT_API_URL: &str = "https://shapi.jagoba.dev";
const MAX_FILE_BYTES: usize = 64 * 1024;
const SETTINGS_FILE: &str = "settings.json";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub config: PathBuf,
    pub state: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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
    Holdings,
    Elevation,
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
            Self::Holdings => "La cartera debe tener entre 1 y 250 artículos",
            Self::Elevation => "Ejecuta skinholder-cli desde una consola de administrador",
        }
    }
}

#[cfg(windows)]
pub(crate) use platform::powershell;

pub fn open() -> Result<Paths, Error> {
    platform::open()
}

pub fn load(paths: &Paths) -> Result<Settings, Error> {
    let Some(mut settings) =
        read_json::<Settings>(&paths.config.join(SETTINGS_FILE), Error::InvalidSettings)?
    else {
        return Ok(Settings::default());
    };
    settings.api_url = normalize_url(&settings.api_url)?;
    let hours = sorted_hours(&settings.hours)?;
    if hours != settings.hours {
        return Err(Error::InvalidSettings);
    }
    Ok(settings)
}

pub fn save_hours(paths: &Paths, hours: &[u8]) -> Result<Settings, Error> {
    let hours = sorted_hours(hours)?;
    let _lock = token_lock(paths)?;
    let mut settings = load(paths)?;
    settings.hours = hours;
    write_settings(paths, &settings)?;
    Ok(settings)
}

pub fn session(paths: &Paths) -> Result<Session, Error> {
    let lock = try_token_lock(paths)?;
    locked_session(paths, lock).map(|(_, session)| session)
}

pub(crate) fn settled_session(paths: &Paths) -> Result<(Settings, Session), Error> {
    locked_session(paths, token_lock(paths)?)
}

fn locked_session(paths: &Paths, _lock: File) -> Result<(Settings, Session), Error> {
    let settings = load(paths)?;
    let session = crate::api::stored_session(paths, &settings.api_url)?;
    Ok((settings, session))
}

pub(crate) fn try_run_lock(paths: &Paths) -> Result<File, Error> {
    try_lock(paths, "run.lock")
}

pub(crate) fn try_service_lock(paths: &Paths) -> Result<File, Error> {
    try_lock(paths, "service.lock")
}

pub(crate) fn token_lock(paths: &Paths) -> Result<File, Error> {
    lock(paths, "token.lock")
}

pub(crate) fn try_token_lock(paths: &Paths) -> Result<File, Error> {
    try_lock(paths, "token.lock")
}

pub(crate) fn progress_lock(paths: &Paths) -> Result<File, Error> {
    lock(paths, "progress.lock")
}

pub(crate) fn try_shared_progress_lock(paths: &Paths) -> Result<File, Error> {
    let file = lock_file(paths, "progress.lock")?;
    file.try_lock_shared().map_err(busy)?;
    Ok(file)
}

fn lock(paths: &Paths, name: &str) -> Result<File, Error> {
    let file = lock_file(paths, name)?;
    file.lock().map_err(|_| Error::Storage)?;
    Ok(file)
}

fn try_lock(paths: &Paths, name: &str) -> Result<File, Error> {
    let file = lock_file(paths, name)?;
    file.try_lock().map_err(busy)?;
    Ok(file)
}

fn busy(error: TryLockError) -> Error {
    match error {
        TryLockError::WouldBlock => Error::Busy,
        TryLockError::Error(_) => Error::Storage,
    }
}

fn lock_file(paths: &Paths, name: &str) -> Result<File, Error> {
    let path = paths.state.join(name);
    check_path(&path)?;
    let file = platform::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(|_| Error::Storage)?;
    check_file(&file.metadata().map_err(|_| Error::Storage)?)?;
    Ok(file)
}

fn sorted_hours(hours: &[u8]) -> Result<Vec<u8>, Error> {
    if hours.len() > HOURS.len() || hours.iter().any(|hour| !HOURS.contains(hour)) {
        return Err(Error::InvalidSettings);
    }
    let mut hours = hours.to_vec();
    hours.sort_unstable();
    if hours.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(Error::InvalidSettings);
    }
    Ok(hours)
}

pub(crate) fn safe_char(ch: char) -> bool {
    !ch.is_control()
        && !matches!(
            ch,
            '\u{061C}'
                | '\u{200E}'..='\u{200F}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
        )
}

pub(crate) fn safe_text(text: &str) -> bool {
    text.chars().all(safe_char)
}

pub(crate) fn normalize_url(raw: &str) -> Result<String, Error> {
    if !safe_text(raw) || raw.chars().any(char::is_whitespace) || raw.contains(['\\', '?', '#']) {
        return Err(Error::InvalidUrl);
    }
    let uri: Uri = raw.parse().map_err(|_| Error::InvalidUrl)?;
    let authority = uri.authority().ok_or(Error::InvalidUrl)?.as_str();
    let host = uri.host().ok_or(Error::InvalidUrl)?;
    let suffix = authority.strip_prefix(host).ok_or(Error::InvalidUrl)?;
    if host.is_empty()
        || authority.contains('@')
        || (!suffix.is_empty()
            && (uri.port_u16().is_none_or(|port| port == 0)
                || !suffix
                    .strip_prefix(':')
                    .is_some_and(|port| port.bytes().all(|byte| byte.is_ascii_digit()))))
    {
        return Err(Error::InvalidUrl);
    }
    if let Some(address) = host.strip_prefix('[')
        && address
            .strip_suffix(']')
            .is_none_or(|address| address.parse::<Ipv6Addr>().is_err())
    {
        return Err(Error::InvalidUrl);
    }
    match uri.scheme_str() {
        Some("https") => (),
        Some("http") if matches!(host, "127.0.0.1" | "[::1]") => (),
        _ => return Err(Error::InvalidUrl),
    }
    Ok(raw.trim_end_matches('/').to_owned())
}

pub(crate) fn write_settings(paths: &Paths, settings: &Settings) -> Result<(), Error> {
    write_json(&paths.config.join(SETTINGS_FILE), settings)
}

pub(crate) fn explicit_option<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::deserialize(deserializer)
}

pub(crate) fn read_json<T: DeserializeOwned>(
    path: &Path,
    invalid: Error,
) -> Result<Option<T>, Error> {
    if !check_path(path)? {
        return Ok(None);
    }
    let file = match platform::options().read(true).open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(Error::Storage),
    };
    let metadata = file.metadata().map_err(|_| Error::Storage)?;
    check_file(&metadata)?;
    if metadata.len() > MAX_FILE_BYTES as u64 {
        return Err(invalid);
    }
    let mut data = Vec::new();
    file.take(MAX_FILE_BYTES as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|_| Error::Storage)?;
    if data.len() > MAX_FILE_BYTES {
        return Err(invalid);
    }
    serde_json::from_slice(&data).map(Some).map_err(|_| invalid)
}

pub(crate) fn write_json(path: &Path, value: &impl Serialize) -> Result<(), Error> {
    let data = serde_json::to_vec(value).map_err(|_| Error::Storage)?;
    atomic_write(path, &data)
}

fn check_path(path: &Path) -> Result<bool, Error> {
    let parent = path.parent().ok_or(Error::Storage)?;
    platform::check_directory(&fs::symlink_metadata(parent).map_err(|_| Error::Storage)?)?;
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            check_file(&metadata)?;
            Ok(true)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(_) => Err(Error::Storage),
    }
}

fn check_file(metadata: &Metadata) -> Result<(), Error> {
    if !metadata.is_file() {
        return Err(Error::Storage);
    }
    platform::check_file(metadata)
}

pub(crate) fn atomic_write(path: &Path, data: &[u8]) -> Result<(), Error> {
    if data.len() > MAX_FILE_BYTES {
        return Err(Error::Storage);
    }
    check_path(path)?;
    let parent = path.parent().ok_or(Error::Storage)?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(Error::Storage)?;
    for counter in 0..=u64::MAX {
        let temporary = parent.join(format!(".{name}.{}.{counter}.tmp", process::id()));
        let mut file = match platform::options()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(_) => return Err(Error::Storage),
        };
        let result = file.write_all(data).and_then(|()| file.sync_all());
        drop(file);
        if result.and_then(|()| fs::rename(&temporary, path)).is_err() {
            let _ = fs::remove_file(temporary);
            return Err(Error::Storage);
        }
        #[cfg(unix)]
        File::open(parent)
            .and_then(|directory| directory.sync_all())
            .map_err(|_| Error::Storage)?;
        return Ok(());
    }
    Err(Error::Storage)
}

#[cfg(target_os = "linux")]
mod platform {
    use std::{
        env,
        os::unix::{
            ffi::OsStrExt,
            fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
        },
    };

    use super::*;

    pub(super) fn open() -> Result<Paths, Error> {
        let uid = effective_uid()?;
        let config = xdg_root("XDG_CONFIG_HOME");
        let state = xdg_root("XDG_STATE_HOME");
        let home = if config.is_none() || state.is_none() {
            effective_home(uid)?
        } else {
            PathBuf::new()
        };
        Ok(Paths {
            config: private_directory(config.unwrap_or_else(|| home.join(".config")), uid)?,
            state: private_directory(state.unwrap_or_else(|| home.join(".local/state")), uid)?,
        })
    }

    fn xdg_root(name: &str) -> Option<PathBuf> {
        env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    }

    fn effective_uid() -> Result<u32, Error> {
        let status = fs::read_to_string("/proc/thread-self/status").map_err(|_| Error::Storage)?;
        status
            .lines()
            .find_map(|line| line.strip_prefix("Uid:"))
            .and_then(|ids| ids.split_ascii_whitespace().nth(1))
            .and_then(|uid| uid.parse().ok())
            .ok_or(Error::Storage)
    }

    fn effective_home(uid: u32) -> Result<PathBuf, Error> {
        let output = process::Command::new(GETENT)
            .args(["passwd", &uid.to_string()])
            .output()
            .map_err(|_| Error::Storage)?;
        if !output.status.success() {
            return Err(Error::Storage);
        }
        let home = output
            .stdout
            .split(|byte| *byte == b':')
            .nth(5)
            .ok_or(Error::Storage)?;
        let home = PathBuf::from(std::ffi::OsStr::from_bytes(home));
        if !home.is_absolute() {
            return Err(Error::Storage);
        }
        Ok(home)
    }

    fn private_directory(root: PathBuf, uid: u32) -> Result<PathBuf, Error> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&root)
            .map_err(|_| Error::Storage)?;
        let root = root.canonicalize().map_err(|_| Error::Storage)?;
        for ancestor in root.ancestors() {
            let metadata = fs::symlink_metadata(ancestor).map_err(|_| Error::Storage)?;
            if !metadata.is_dir()
                || !matches!(metadata.uid(), 0) && metadata.uid() != uid
                || metadata.mode() & 0o022 != 0 && metadata.mode() & 0o1000 == 0
            {
                return Err(Error::Storage);
            }
        }
        let path = root.join("skinholder-cli");
        match fs::DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => (),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => (),
            Err(_) => return Err(Error::Storage),
        }
        check_directory(&fs::symlink_metadata(&path).map_err(|_| Error::Storage)?)?;
        Ok(path)
    }

    pub(super) fn check_directory(metadata: &Metadata) -> Result<(), Error> {
        if !metadata.is_dir() || metadata.uid() != effective_uid()? || metadata.mode() & 0o7077 != 0
        {
            return Err(Error::Storage);
        }
        Ok(())
    }

    pub(super) fn check_file(metadata: &Metadata) -> Result<(), Error> {
        if metadata.uid() != effective_uid()?
            || metadata.mode() & 0o7177 != 0
            || metadata.nlink() > 1
        {
            return Err(Error::Storage);
        }
        Ok(())
    }

    pub(super) fn options() -> OpenOptions {
        let mut options = OpenOptions::new();
        options.mode(0o600);
        options
    }
}

#[cfg(windows)]
mod platform {
    use std::{
        env,
        os::windows::{
            fs::{MetadataExt, OpenOptionsExt},
            process::CommandExt,
        },
    };

    use super::*;

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const NOT_ELEVATED: i32 = 2;

    const SECURE_DIRECTORY: &str = r#"
& {
    param([string] $Path)
    $ErrorActionPreference = 'Stop'
    $sidType = [Security.Principal.SecurityIdentifier]
    $admin = $sidType::new('S-1-5-32-544')
    $system = $sidType::new('S-1-5-18')
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = [Security.Principal.WindowsPrincipal]::new($identity)
    if (!$identity.IsSystem -and !$principal.IsInRole($admin)) { exit 2 }
    if ($identity.Owner -ne $admin -and $identity.Owner -ne $system) { exit 1 }
    $programData = [Environment]::GetFolderPath('CommonApplicationData')
    if ($Path -ine [IO.Path]::Combine($programData, 'SkinHolderCLI')) { exit 1 }
    for ($parent = [IO.DirectoryInfo]::new($programData); $null -ne $parent; $parent = $parent.Parent) {
        $attributes = [IO.File]::GetAttributes($parent.FullName)
        if ($attributes.HasFlag([IO.FileAttributes]::ReparsePoint)) { exit 1 }
    }
    $inherit = [Security.AccessControl.InheritanceFlags]'ContainerInherit, ObjectInherit'
    $security = [Security.AccessControl.DirectorySecurity]::new()
    $security.SetAccessRuleProtection($true, $false)
    $security.SetOwner($admin)
    foreach ($sid in @($admin, $system)) {
        $rule = [Security.AccessControl.FileSystemAccessRule]::new($sid, 'FullControl', $inherit, 'None', 'Allow')
        $security.AddAccessRule($rule)
    }
    $dir = [IO.Directory]::CreateDirectory($Path, $security)
    if ($dir.Attributes.HasFlag([IO.FileAttributes]::ReparsePoint)) { exit 1 }

    function Test-ProfileAcl($acl, [bool] $child) {
        $owner = $acl.GetOwner($sidType)
        if ($owner -ne $admin -and (!$child -or $owner -ne $system)) { return $false }
        if ($acl.AreAccessRulesProtected -eq $child) { return $false }
        $rules = $acl.GetAccessRules($true, $true, $sidType)
        if ($rules.Count -ne 2) { return $false }
        foreach ($sid in @($admin, $system)) {
            $matching = @($rules | Where-Object { $_.IdentityReference -eq $sid })
            if ($matching.Count -ne 1) { return $false }
            $rule = $matching[0]
            $flags = if ($child) { [Security.AccessControl.InheritanceFlags]::None } else { $inherit }
            if ($rule.IsInherited -ne $child -or $rule.InheritanceFlags -ne $flags -or
                $rule.PropagationFlags -ne 'None' -or $rule.AccessControlType -ne 'Allow' -or
                $rule.FileSystemRights -ne 'FullControl') { return $false }
        }
        return $true
    }

    if (!(Test-ProfileAcl ($dir.GetAccessControl()) $false)) { exit 1 }
    foreach ($child in $dir.EnumerateFileSystemInfos()) {
        try {
            $attributes = [IO.File]::GetAttributes($child.FullName)
            if ($attributes -band ([IO.FileAttributes]'Directory, ReparsePoint')) { exit 1 }
            if (!(Test-ProfileAcl ($child.GetAccessControl()) $true)) { exit 1 }
        } catch [IO.FileNotFoundException] {
            if ([IO.File]::Exists($child.FullName)) { exit 1 }
        }
    }
} $env:SKINHOLDER_CLI_PROFILE_PATH
"#;

    pub(super) fn open() -> Result<Paths, Error> {
        let path = absolute_env_path("ProgramData")?.join("SkinHolderCLI");
        let output = powershell(SECURE_DIRECTORY)?
            .env("SKINHOLDER_CLI_PROFILE_PATH", &path)
            .output()
            .map_err(|_| Error::Storage)?;
        match output.status.code() {
            Some(0) => (),
            Some(NOT_ELEVATED) => return Err(Error::Elevation),
            _ => return Err(Error::Storage),
        }
        check_directory(&fs::symlink_metadata(&path).map_err(|_| Error::Storage)?)?;
        Ok(Paths {
            config: path.clone(),
            state: path,
        })
    }

    pub(crate) fn powershell(script: &str) -> Result<process::Command, Error> {
        let program =
            absolute_env_path("SystemRoot")?.join("System32/WindowsPowerShell/v1.0/powershell.exe");
        let mut command = process::Command::new(program);
        command
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .creation_flags(CREATE_NO_WINDOW);
        Ok(command)
    }

    fn absolute_env_path(name: &str) -> Result<PathBuf, Error> {
        env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or(Error::Storage)
    }

    pub(super) fn check_directory(metadata: &Metadata) -> Result<(), Error> {
        if !metadata.is_dir() {
            return Err(Error::Storage);
        }
        check_file(metadata)
    }

    pub(super) fn check_file(metadata: &Metadata) -> Result<(), Error> {
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(Error::Storage);
        }
        Ok(())
    }

    pub(super) fn options() -> OpenOptions {
        let mut options = OpenOptions::new();
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        options
    }
}
