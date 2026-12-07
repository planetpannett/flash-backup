//! Running as the Windows service ("FlashBackup.exe --service").

#[cfg(windows)]
mod imp {
    use std::ffi::OsString;
    use std::sync::mpsc;
    use std::time::Duration;

    use windows_service::service::{
        ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus, ServiceType,
    };
    use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
    use windows_service::{define_windows_service, service_dispatcher};

    use crate::util::SERVICE_NAME;

    define_windows_service!(ffi_service_main, service_main);

    pub fn run() -> Result<(), String> {
        service_dispatcher::start(SERVICE_NAME, ffi_service_main).map_err(|e| format!("This program runs as a Windows service: {e}"))
    }

    fn service_main(_args: Vec<OsString>) {
        if let Err(e) = run_service() {
            crate::log::error(&format!("The service stopped with an error: {e}"));
        }
    }

    enum Stop {
        Normal,
        Shutdown,
    }

    fn run_service() -> windows_service::Result<()> {
        let (tx, rx) = mpsc::channel::<Stop>();
        let handler = move |control| -> ServiceControlHandlerResult {
            match control {
                ServiceControl::Stop => {
                    let _ = tx.send(Stop::Normal);
                    ServiceControlHandlerResult::NoError
                }
                ServiceControl::Preshutdown | ServiceControl::Shutdown => {
                    let _ = tx.send(Stop::Shutdown);
                    ServiceControlHandlerResult::NoError
                }
                ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
                _ => ServiceControlHandlerResult::NotImplemented,
            }
        };
        let status = service_control_handler::register(SERVICE_NAME, handler)?;
        let set = |state: ServiceState, accept: ServiceControlAccept, wait: Duration, checkpoint: u32| {
            let _ = status.set_service_status(ServiceStatus {
                service_type: ServiceType::OWN_PROCESS,
                current_state: state,
                controls_accepted: accept,
                exit_code: ServiceExitCode::Win32(0),
                checkpoint,
                wait_hint: wait,
                process_id: None,
            });
        };
        set(ServiceState::StartPending, ServiceControlAccept::empty(), Duration::from_secs(30), 1);

        let engine = crate::engine::Engine::start("Service");
        crate::api::serve(engine.clone());
        set(ServiceState::Running, ServiceControlAccept::STOP | ServiceControlAccept::PRESHUTDOWN, Duration::default(), 0);

        let why = loop {
            match rx.recv_timeout(Duration::from_secs(10)) {
                Ok(s) => break s,
                Err(mpsc::RecvTimeoutError::Timeout) => crate::api::sync_status_page(&engine),
                Err(mpsc::RecvTimeoutError::Disconnected) => break Stop::Normal,
            }
        };
        match why {
            Stop::Shutdown => {
                // Keep telling Windows we're still busy while "at shutdown" tasks run.
                set(ServiceState::StopPending, ServiceControlAccept::empty(), Duration::from_secs(60), 1);
                let e2 = engine.clone();
                let worker = std::thread::spawn(move || e2.on_shutdown(Duration::from_secs(9 * 60)));
                let mut cp = 2;
                while !worker.is_finished() {
                    std::thread::sleep(Duration::from_secs(5));
                    set(ServiceState::StopPending, ServiceControlAccept::empty(), Duration::from_secs(60), cp);
                    cp += 1;
                }
            }
            Stop::Normal => {
                set(ServiceState::StopPending, ServiceControlAccept::empty(), Duration::from_secs(30), 1);
                engine.stop_all(Duration::from_secs(25));
            }
        }
        set(ServiceState::Stopped, ServiceControlAccept::empty(), Duration::default(), 0);
        Ok(())
    }
}

#[cfg(windows)]
pub use imp::run;

#[cfg(not(windows))]
pub fn run() -> Result<(), String> {
    Err("The service only runs on Windows.".into())
}
