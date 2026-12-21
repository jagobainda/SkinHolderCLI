use std::{
    env,
    ffi::OsString,
    fs,
    path::PathBuf,
    sync::{Arc, OnceLock},
    thread,
    time::{Duration, Instant},
};

use windows_service::{
    service::{
        Service, ServiceAccess, ServiceControl, ServiceControlAccept, ServiceErrorControl,
        ServiceExitCode, ServiceInfo, ServiceStartType, ServiceState as ScmState, ServiceStatus,
        ServiceType,
    },
    service_control_handler::{self, ServiceControlHandlerResult, ServiceStatusHandle},
    service_dispatcher,
    service_manager::{ServiceManager, ServiceManagerAccess},
};

use crate::{
    config::{self, Error},
    service::{self, ServiceState, explain},
    stop::Stop,
};

const NAME: &str = "SkinHolderCLI";
const DISPLAY_NAME: &str = "SkinHolder CLI";
const NOT_A_SERVICE: i32 = 1063;
const DOES_NOT_EXIST: i32 = 1060;
const NOT_ACTIVE: i32 = 1062;
const START_HINT: Duration = Duration::from_secs(30);
const STOP_HINT: Duration = Duration::from_secs(90);
const POLL: Duration = Duration::from_millis(250);
const NEEDS_ADMIN: &str =
    "install y uninstall requieren una consola de administrador y el ejecutable en Program Files";
const FOREIGN_SERVICE: &str =
    "ya existe otro servicio SkinHolderCLI: desinstálalo antes de instalar";

pub(crate) fn run() -> Result<(), Error> {
    match service_dispatcher::start(NAME, service_main) {
        Ok(()) => Ok(()),
        Err(error) if code(&error) == Some(NOT_A_SERVICE) => console(),
        Err(_) => Err(Error::Service),
    }
}

pub(crate) fn install() -> Result<(), Error> {
    let executable = executable()?;
    let manager = ServiceManager::local_computer(
        None::<&str>,
        ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
    )
    .map_err(|_| explain(NEEDS_ADMIN))?;
    config::open()?;
    let access = ServiceAccess::QUERY_CONFIG | ServiceAccess::QUERY_STATUS | ServiceAccess::START;
    let service = match manager.open_service(NAME, access) {
        Ok(service) => {
            let command = OsString::from(format!("\"{}\" run", executable.display()));
            let config = service.query_config().map_err(|_| Error::Service)?;
            if config.executable_path.as_os_str() != command {
                return Err(explain(FOREIGN_SERVICE));
            }
            service
        }
        Err(error) if code(&error) == Some(DOES_NOT_EXIST) => manager
            .create_service(&service_info(executable), access)
            .map_err(|_| Error::Service)?,
        Err(_) => return Err(Error::Service),
    };
    if current_state(&service)? != ScmState::Running {
        service.start::<&str>(&[]).map_err(|_| Error::Service)?;
    }
    wait_for(&service, ScmState::Running)
}

pub(crate) fn uninstall() -> Result<(), Error> {
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .map_err(|_| explain(NEEDS_ADMIN))?;
    let access = ServiceAccess::QUERY_STATUS | ServiceAccess::STOP | ServiceAccess::DELETE;
    let service = match manager.open_service(NAME, access) {
        Ok(service) => service,
        Err(error) if code(&error) == Some(DOES_NOT_EXIST) => return Ok(()),
        Err(_) => return Err(explain(NEEDS_ADMIN)),
    };
    if current_state(&service)? != ScmState::Stopped {
        match service.stop() {
            Ok(_) => {}
            Err(error) if code(&error) == Some(NOT_ACTIVE) => {}
            Err(_) => return Err(Error::Service),
        }
        wait_for(&service, ScmState::Stopped)?;
    }
    service.delete().map_err(|_| Error::Service)
}

pub(crate) fn status() -> ServiceState {
    let Ok(manager) = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
    else {
        return ServiceState::Unknown;
    };
    match manager.open_service(NAME, ServiceAccess::QUERY_STATUS) {
        Ok(service) => match current_state(&service) {
            Ok(ScmState::Running) => ServiceState::Running,
            Ok(_) => ServiceState::Stopped,
            Err(_) => ServiceState::Unknown,
        },
        Err(error) if code(&error) == Some(DOES_NOT_EXIST) => ServiceState::Absent,
        Err(_) => ServiceState::Unknown,
    }
}

fn console() -> Result<(), Error> {
    let stop = Stop::default();
    let handler = stop.clone();
    ctrlc::set_handler(move || handler.request()).map_err(|_| Error::Service)?;
    let paths = config::open()?;
    service::run_loop(&paths, &stop)
}

extern "system" fn service_main(_argc: u32, _argv: *mut *mut u16) {
    host();
}

fn host() {
    let stop = Stop::default();
    let shared: Arc<OnceLock<ServiceStatusHandle>> = Arc::default();
    let control_stop = stop.clone();
    let control_handle = Arc::clone(&shared);
    let registered = service_control_handler::register(NAME, move |control| match control {
        ServiceControl::Stop => {
            control_stop.request();
            if let Some(handle) = control_handle.get() {
                report(handle, ScmState::StopPending, 1, STOP_HINT);
            }
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    });
    let Ok(handle) = registered else {
        return;
    };
    let _ = shared.set(handle);
    report(&handle, ScmState::StartPending, 1, START_HINT);
    let result = config::open().and_then(|paths| {
        if !stop.requested() {
            report(&handle, ScmState::Running, 0, Duration::ZERO);
        }
        service::run_loop(&paths, &stop)
    });
    let exit_code = match result {
        Ok(()) => ServiceExitCode::NO_ERROR,
        Err(_) => ServiceExitCode::ServiceSpecific(1),
    };
    set_status(&handle, ScmState::Stopped, 0, Duration::ZERO, exit_code);
}

fn report(handle: &ServiceStatusHandle, state: ScmState, checkpoint: u32, wait_hint: Duration) {
    set_status(
        handle,
        state,
        checkpoint,
        wait_hint,
        ServiceExitCode::NO_ERROR,
    );
}

fn set_status(
    handle: &ServiceStatusHandle,
    state: ScmState,
    checkpoint: u32,
    wait_hint: Duration,
    exit_code: ServiceExitCode,
) {
    let controls_accepted = if state == ScmState::Running {
        ServiceControlAccept::STOP
    } else {
        ServiceControlAccept::empty()
    };
    let _ = handle.set_service_status(ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted,
        exit_code,
        checkpoint,
        wait_hint,
        process_id: None,
    });
}

fn service_info(executable: PathBuf) -> ServiceInfo {
    ServiceInfo {
        name: NAME.into(),
        display_name: DISPLAY_NAME.into(),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: executable,
        launch_arguments: vec!["run".into()],
        dependencies: Vec::new(),
        account_name: None,
        account_password: None,
    }
}

fn executable() -> Result<PathBuf, Error> {
    let path = env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(|_| Error::Service)?;
    let root = env::var_os("ProgramFiles")
        .and_then(|root| fs::canonicalize(root).ok())
        .ok_or(Error::Service)?;
    if !path.starts_with(&root) {
        return Err(explain(NEEDS_ADMIN));
    }
    let text = path.to_str().ok_or(Error::Service)?;
    let plain = text
        .strip_prefix(r"\\?\")
        .filter(|rest| rest.as_bytes().get(1) == Some(&b':'))
        .unwrap_or(text);
    Ok(PathBuf::from(plain))
}

fn current_state(service: &Service) -> Result<ScmState, Error> {
    service
        .query_status()
        .map(|status| status.current_state)
        .map_err(|_| Error::Service)
}

fn wait_for(service: &Service, target: ScmState) -> Result<(), Error> {
    let deadline = Instant::now() + STOP_HINT;
    loop {
        let state = current_state(service)?;
        if state == target {
            return Ok(());
        }
        if state == ScmState::Stopped || Instant::now() >= deadline {
            return Err(Error::Service);
        }
        thread::sleep(POLL);
    }
}

fn code(error: &windows_service::Error) -> Option<i32> {
    match error {
        windows_service::Error::Winapi(error) => error.raw_os_error(),
        _ => None,
    }
}
