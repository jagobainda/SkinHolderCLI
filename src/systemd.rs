use std::{
    env,
    fs::{self, OpenOptions},
    io::{ErrorKind, Write},
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        process::CommandExt,
    },
    path::{Component, Path, PathBuf},
    process::Command,
};

use crate::{
    config::{self, Error},
    service::{self, ServiceState, explain},
    stop::Stop,
};

const UNIT: &str = "skinholder-cli.service";
const UNIT_PATH: &str = "/etc/systemd/system/skinholder-cli.service";
const APP_DIR: &str = "skinholder-cli";
const NEEDS_ROOT: &str = "install y uninstall requieren root: ejecuta sudo skinholder-cli install desde la cuenta que usará el servicio";
const NEEDS_SUDO_USER: &str = "no se encontró una cuenta distinta de root que haya ejecutado sudo: entra con la cuenta que usará el servicio y ejecuta sudo skinholder-cli install";
const UNSAFE_EXECUTABLE: &str = "el ejecutable debe estar en una ruta de root sin escritura para otros usuarios, por ejemplo /usr/local/bin";
const FOREIGN_UNIT: &str =
    "ya existe otra unidad skinholder-cli.service: desinstálala antes de instalar";
const PARENT_IN_XDG: &str = "las rutas de configuración y estado no pueden contener ..: revisa XDG_CONFIG_HOME, XDG_STATE_HOME y HOME";
const UNSAFE_DIRS: &str = "los directorios skinholder-cli de configuración y estado deben ser directorios reales de la cuenta del servicio con permisos 0700";

#[derive(Debug, PartialEq, Eq)]
struct Account {
    name: String,
    uid: u32,
    gid: u32,
    home: PathBuf,
}

struct Unit {
    load: String,
    active: String,
    fragment: String,
    unmodified: bool,
}

pub(crate) fn run() -> Result<(), Error> {
    let stop = Stop::default();
    let handler = stop.clone();
    ctrlc::set_handler(move || handler.request()).map_err(|_| Error::Service)?;
    let paths = config::open()?;
    service::run_loop(&paths, &stop)
}

pub(crate) fn install() -> Result<(), Error> {
    require_root()?;
    let account = installer()?;
    let roots = [
        xdg_root("XDG_CONFIG_HOME").unwrap_or_else(|| account.home.join(".config")),
        xdg_root("XDG_STATE_HOME").unwrap_or_else(|| account.home.join(".local/state")),
    ];
    let executable = executable()?;
    let text = unit_text(&account, &roots, &executable)?;
    let current = read_unit()?;
    let unit = show()?;
    check_identity(&unit, current.as_deref(), &exec_start(&executable)?)?;
    if current.as_ref().is_some_and(|current| *current != text) {
        return Err(explain(FOREIGN_UNIT));
    }
    let dirs = roots.map(|root| root.join(APP_DIR));
    create_dirs(&account, &dirs)?;
    check_dirs(account.uid, &dirs)?;
    if current.is_none() {
        write_unit(&text)?;
    }
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", "--now", UNIT])
}

pub(crate) fn uninstall() -> Result<(), Error> {
    require_root()?;
    let current = read_unit()?;
    let unit = show()?;
    let loaded = unit.load != "not-found";
    if !loaded && current.is_none() {
        return Ok(());
    }
    check_identity(&unit, current.as_deref(), &exec_start(&executable()?)?)?;
    if loaded {
        systemctl(&["disable", "--now", UNIT])?;
    }
    fs::remove_file(UNIT_PATH).map_err(|_| Error::Service)?;
    systemctl(&["daemon-reload"])
}

pub(crate) fn status() -> ServiceState {
    match show() {
        Ok(unit) => state(&unit.load, &unit.active),
        Err(_) => ServiceState::Unknown,
    }
}

fn state(load: &str, active: &str) -> ServiceState {
    match (load, active) {
        ("not-found", _) => ServiceState::Absent,
        ("loaded", "active" | "reloading") => ServiceState::Running,
        ("loaded", _) => ServiceState::Stopped,
        _ => ServiceState::Unknown,
    }
}

fn require_root() -> Result<(), Error> {
    match fs::metadata("/proc/self") {
        Ok(metadata) if metadata.uid() == 0 => Ok(()),
        _ => Err(explain(NEEDS_ROOT)),
    }
}

fn installer() -> Result<Account, Error> {
    let (Ok(name), Ok(uid)) = (env::var("SUDO_USER"), env::var("SUDO_UID")) else {
        return Err(explain(NEEDS_SUDO_USER));
    };
    if !valid_name(&name) {
        return Err(explain(NEEDS_SUDO_USER));
    }
    let output = Command::new(config::GETENT)
        .args(["passwd", "--", &name])
        .output()
        .map_err(|_| Error::Service)?;
    if !output.status.success() {
        return Err(explain(NEEDS_SUDO_USER));
    }
    let entry = String::from_utf8(output.stdout).map_err(|_| Error::Service)?;
    parse_account(&entry, &name, &uid).ok_or_else(|| explain(NEEDS_SUDO_USER))
}

fn parse_account(entry: &str, name: &str, uid: &str) -> Option<Account> {
    let fields: Vec<&str> = entry.lines().next()?.split(':').collect();
    let [entry_name, _, entry_uid, gid, _, home, _] = fields[..] else {
        return None;
    };
    let account = Account {
        name: name.to_string(),
        uid: entry_uid.parse().ok()?,
        gid: gid.parse().ok()?,
        home: PathBuf::from(home),
    };
    let matches = entry_name == name && entry_uid == uid;
    (matches && account.uid != 0 && account.home.is_absolute()).then_some(account)
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

fn xdg_root(variable: &str) -> Option<PathBuf> {
    env::var_os(variable)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

fn executable() -> Result<PathBuf, Error> {
    let path = env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(|_| Error::Service)?;
    for ancestor in path.ancestors() {
        let metadata = fs::metadata(ancestor).map_err(|_| Error::Service)?;
        if metadata.uid() != 0 || metadata.mode() & 0o022 != 0 {
            return Err(explain(UNSAFE_EXECUTABLE));
        }
    }
    Ok(path)
}

fn unit_text(account: &Account, roots: &[PathBuf; 2], executable: &Path) -> Result<String, Error> {
    if roots
        .iter()
        .any(|root| root.components().any(|part| part == Component::ParentDir))
    {
        return Err(explain(PARENT_IN_XDG));
    }
    let [config_root, state_root] = roots;
    let home = quote(&format!("HOME={}", text(&account.home)?))?;
    let config_home = quote(&format!("XDG_CONFIG_HOME={}", text(config_root)?))?;
    let state_home = quote(&format!("XDG_STATE_HOME={}", text(state_root)?))?;
    let exec_start = exec_start(executable)?;
    let config_dir = quote(text(&config_root.join(APP_DIR))?)?;
    let state_dir = quote(text(&state_root.join(APP_DIR))?)?;
    Ok(format!(
        "[Unit]\n\
         Description=SkinHolder CLI price recorder\n\
         \n\
         [Service]\n\
         Type=simple\n\
         User={user}\n\
         Environment={home}\n\
         Environment={config_home}\n\
         Environment={state_home}\n\
         ExecStart={exec_start}\n\
         Restart=on-failure\n\
         RestartSec=30s\n\
         UMask=0077\n\
         NoNewPrivileges=yes\n\
         PrivateTmp=yes\n\
         ProtectSystem=strict\n\
         ReadWritePaths={config_dir} {state_dir}\n\
         \n\
         [Install]\n\
         WantedBy=multi-user.target\n",
        user = account.name,
    ))
}

fn exec_start(executable: &Path) -> Result<String, Error> {
    let exec = quote(text(executable)?)?.replace('$', "$$");
    Ok(format!("{exec} run"))
}

fn text(path: &Path) -> Result<&str, Error> {
    path.to_str().ok_or(Error::Service)
}

fn quote(value: &str) -> Result<String, Error> {
    if value.chars().any(char::is_control) {
        return Err(Error::Service);
    }
    let escaped = value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    Ok(format!("\"{escaped}\""))
}

fn read_unit() -> Result<Option<String>, Error> {
    let metadata = match fs::symlink_metadata(UNIT_PATH) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(Error::Service),
    };
    if !metadata.is_file() || metadata.uid() != 0 || metadata.mode() & 0o022 != 0 {
        return Err(explain(FOREIGN_UNIT));
    }
    fs::read_to_string(UNIT_PATH)
        .map(Some)
        .map_err(|error| match error.kind() {
            ErrorKind::InvalidData => explain(FOREIGN_UNIT),
            _ => Error::Service,
        })
}

fn check_identity(unit: &Unit, current: Option<&str>, exec_start: &str) -> Result<(), Error> {
    let foreign_loaded_unit = unit.load != "not-found"
        && (unit.load != "loaded"
            || unit.fragment != UNIT_PATH
            || !unit.unmodified
            || current.is_none());
    if foreign_loaded_unit || current.is_some_and(|text| !ours(text, exec_start)) {
        return Err(explain(FOREIGN_UNIT));
    }
    Ok(())
}

fn ours(text: &str, exec_start: &str) -> bool {
    let mut in_service = false;
    let mut found = false;
    for line in text.lines().map(str::trim_ascii) {
        if line.ends_with('\\') {
            return false;
        }
        if line.starts_with('[') {
            in_service = line == "[Service]";
        }
        if let Some((key, value)) = line.split_once('=')
            && key.trim_ascii_end() == "ExecStart"
        {
            if !in_service || found || value.trim_ascii_start() != exec_start {
                return false;
            }
            found = true;
        }
    }
    found
}

fn write_unit(text: &str) -> Result<(), Error> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(UNIT_PATH)
        .map_err(|_| Error::Service)?;
    file.write_all(text.as_bytes())
        .and_then(|()| file.set_permissions(fs::Permissions::from_mode(0o644)))
        .and_then(|()| file.sync_all())
        .map_err(|_| {
            let _ = fs::remove_file(UNIT_PATH);
            Error::Service
        })
}

fn create_dirs(account: &Account, dirs: &[PathBuf; 2]) -> Result<(), Error> {
    let status = Command::new("mkdir")
        .args(["-p", "-m", "0700", "--"])
        .args(dirs)
        .current_dir("/")
        .uid(account.uid)
        .gid(account.gid)
        .status()
        .map_err(|_| Error::Storage)?;
    if status.success() {
        Ok(())
    } else {
        Err(Error::Storage)
    }
}

fn check_dirs(uid: u32, dirs: &[PathBuf; 2]) -> Result<(), Error> {
    for dir in dirs {
        let metadata = fs::symlink_metadata(dir).map_err(|_| Error::Storage)?;
        if !metadata.is_dir() || metadata.uid() != uid || metadata.mode() & 0o7077 != 0 {
            return Err(explain(UNSAFE_DIRS));
        }
    }
    Ok(())
}

fn show() -> Result<Unit, Error> {
    let output = Command::new("systemctl")
        .args([
            "show",
            "--all",
            "--property=LoadState,ActiveState,FragmentPath,NeedDaemonReload,DropInPaths",
            UNIT,
        ])
        .output()
        .map_err(|_| Error::Service)?;
    if !output.status.success() {
        return Err(Error::Service);
    }
    let text = String::from_utf8(output.stdout).map_err(|_| Error::Service)?;
    let value = |key: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
    };
    let unit = Unit {
        load: value("LoadState").unwrap_or_default().to_string(),
        active: value("ActiveState").unwrap_or_default().to_string(),
        fragment: value("FragmentPath").unwrap_or_default().to_string(),
        unmodified: value("NeedDaemonReload") == Some("no") && value("DropInPaths") == Some(""),
    };
    if unit.load.is_empty() {
        return Err(Error::Service);
    }
    Ok(unit)
}

fn systemctl(args: &[&str]) -> Result<(), Error> {
    let status = Command::new("systemctl")
        .args(args)
        .status()
        .map_err(|_| Error::Service)?;
    if status.success() {
        Ok(())
    } else {
        Err(Error::Service)
    }
}

#[cfg(test)]
mod tests {
    use std::{
        env,
        fs::{self, DirBuilder},
        os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt, symlink},
        path::{Path, PathBuf},
        process,
    };

    use super::{
        Account, ServiceState, check_dirs, exec_start, ours, parse_account, quote, state,
        unit_text, valid_name,
    };

    fn account() -> Account {
        Account {
            name: "runner".to_string(),
            uid: 1001,
            gid: 118,
            home: PathBuf::from("/home/runner"),
        }
    }

    #[test]
    fn parses_the_matching_non_root_account() {
        let entry = "runner:x:1001:118:,,,:/home/runner:/bin/bash\n";

        assert_eq!(parse_account(entry, "runner", "1001"), Some(account()));
        assert_eq!(parse_account(entry, "runner", "1002"), None);
        assert_eq!(parse_account(entry, "other", "1001"), None);
        assert_eq!(
            parse_account("root:x:0:0:root:/root:/bin/bash", "root", "0"),
            None
        );
        assert_eq!(
            parse_account("bad:x:1001:118::relative:/bin/sh", "bad", "1001"),
            None
        );
        assert_eq!(parse_account("runner:x:1001", "runner", "1001"), None);
    }

    #[test]
    fn sudo_user_must_be_a_plain_non_empty_name_before_getent() {
        for name in ["runner", "a.b-c_1"] {
            assert!(valid_name(name), "{name}");
        }
        for name in ["", "-s", "-x", "a b", "a:b", "a/b", "ñ"] {
            assert!(!valid_name(name), "{name}");
        }
    }

    #[test]
    fn unit_rejects_parent_components() {
        let executable = Path::new("/usr/local/bin/skinholder-cli");
        for roots in [
            [
                PathBuf::from("/home/runner/a/../config"),
                PathBuf::from("/home/runner/.local/state"),
            ],
            [
                PathBuf::from("/home/runner/.config"),
                PathBuf::from("/home/runner/state/.."),
            ],
        ] {
            assert!(
                unit_text(&account(), &roots, executable).is_err(),
                "{roots:?}"
            );
        }
    }

    #[test]
    fn created_directories_must_be_private_real_directories_of_the_account() {
        let root = env::temp_dir().join(format!("skinholder-systemd-{}", process::id()));
        let private = root.join("private");
        let open = root.join("open");
        let link = root.join("link");
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&private)
            .unwrap();
        DirBuilder::new().mode(0o700).create(&open).unwrap();
        fs::set_permissions(&open, fs::Permissions::from_mode(0o755)).unwrap();
        symlink(&private, &link).unwrap();
        let uid = fs::metadata(&private).unwrap().uid();

        let accepted = check_dirs(uid, &[private.clone(), private.clone()]);
        let foreign = check_dirs(uid + 1, &[private.clone(), private.clone()]);
        let readable = check_dirs(uid, &[private.clone(), open]);
        let symlinked = check_dirs(uid, &[link, private]);
        fs::remove_dir_all(&root).unwrap();

        assert!(accepted.is_ok());
        assert!(foreign.is_err());
        assert!(readable.is_err());
        assert!(symlinked.is_err());
    }

    #[test]
    fn unit_freezes_paths_and_hardens_the_service() {
        let roots = [
            PathBuf::from("/home/runner/.config"),
            PathBuf::from("/home/runner/.local/state"),
        ];

        let text = unit_text(
            &account(),
            &roots,
            Path::new("/usr/local/bin/skinholder-cli"),
        )
        .unwrap();

        assert_eq!(
            text,
            "[Unit]\n\
             Description=SkinHolder CLI price recorder\n\
             \n\
             [Service]\n\
             Type=simple\n\
             User=runner\n\
             Environment=\"HOME=/home/runner\"\n\
             Environment=\"XDG_CONFIG_HOME=/home/runner/.config\"\n\
             Environment=\"XDG_STATE_HOME=/home/runner/.local/state\"\n\
             ExecStart=\"/usr/local/bin/skinholder-cli\" run\n\
             Restart=on-failure\n\
             RestartSec=30s\n\
             UMask=0077\n\
             NoNewPrivileges=yes\n\
             PrivateTmp=yes\n\
             ProtectSystem=strict\n\
             ReadWritePaths=\"/home/runner/.config/skinholder-cli\" \"/home/runner/.local/state/skinholder-cli\"\n\
             \n\
             [Install]\n\
             WantedBy=multi-user.target\n"
        );
    }

    #[test]
    fn existing_unit_must_run_the_installed_executable() {
        let account = account();
        let roots = [
            account.home.join(".config"),
            account.home.join(".local/state"),
        ];
        let executable = Path::new("/usr/local/bin/skinholder-cli");
        let expected = exec_start(executable).unwrap();
        let installed = unit_text(&account, &roots, executable).unwrap();
        let foreign = unit_text(&account, &roots, Path::new("/usr/local/bin/other")).unwrap();

        assert!(ours(&installed, &expected));
        assert!(!ours(&foreign, &expected));
        assert!(!ours(&installed.replace("[Service]", "[Unit]"), &expected));
        assert!(!ours(
            &format!("{installed}\n[Service]\nExecStart=\n"),
            &expected
        ));
        assert!(!ours(
            &installed.replace("ExecStart=", "Description=\\\nExecStart="),
            &expected
        ));
    }

    #[test]
    fn unit_values_escape_specifiers_quotes_and_variables() {
        let roots = [
            PathBuf::from("/srv/a %h/config"),
            PathBuf::from("/srv/b\"c/state"),
        ];

        let text = unit_text(&account(), &roots, Path::new("/opt/$bin/skinholder-cli")).unwrap();

        assert!(text.contains("Environment=\"XDG_CONFIG_HOME=/srv/a %%h/config\"\n"));
        assert!(text.contains("Environment=\"XDG_STATE_HOME=/srv/b\\\"c/state\"\n"));
        assert!(text.contains("ExecStart=\"/opt/$$bin/skinholder-cli\" run\n"));
    }

    #[test]
    fn rejects_control_characters() {
        assert!(quote("/home/x\n[Service]").is_err());
        assert!(quote("/home/x\ty").is_err());
        assert_eq!(quote("/a\\b").unwrap(), "\"/a\\\\b\"");
    }

    #[test]
    fn maps_systemd_states() {
        assert_eq!(state("not-found", "inactive"), ServiceState::Absent);
        assert_eq!(state("loaded", "active"), ServiceState::Running);
        assert_eq!(state("loaded", "inactive"), ServiceState::Stopped);
        assert_eq!(state("loaded", "failed"), ServiceState::Stopped);
        assert_eq!(state("masked", "inactive"), ServiceState::Unknown);
        assert_eq!(state("", ""), ServiceState::Unknown);
    }
}
