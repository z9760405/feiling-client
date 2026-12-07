//! Windows SCM entry point; the desktop and the service share the collection workers.
pub fn managed() -> bool {
    #[cfg(target_os = "windows")]
    return crate::product_contract::service_profile().is_some();
    #[cfg(not(target_os = "windows"))]
    false
}

pub fn is_service() -> bool {
    cfg!(target_os = "windows") && std::env::args().any(|a| a == "--service")
}

pub fn managed_ui() -> bool { managed() && !is_service() }

pub fn dispatch() -> bool {
    #[cfg(target_os = "windows")]
    if is_service() {
        #[link(name = "kernel32")]
        extern "system" { fn SetErrorMode(mode: u32) -> u32; }
        // A service must exit on a fatal fault so SCM recovery can run, not wait for a dialog.
        unsafe { SetErrorMode(0x8003); }
        if let Err(error) = windows_service::service_dispatcher::start("FeilingClientService", ffi_main) {
            crate::app_log::log(&format!("Service dispatcher failed: {error}"));
            std::process::exit(1);
        }
        return true;
    }
    false
}

#[cfg(target_os = "windows")]
windows_service::define_windows_service!(ffi_main, service_main);

/// Why the WebView access helper did not succeed.
#[cfg(target_os = "windows")]
enum AccessFailure {
    /// The helper ran and refused the profile: stop, as before, so an update cannot commit.
    Rejected(String),
    /// The helper could not be started or did not finish in time (slow boot, busy antivirus).
    /// Nothing was decided, so the service must be retried rather than left stopped.
    Unobserved(String),
}

#[cfg(target_os = "windows")]
fn prepare_webview_access(mut still_starting: impl FnMut()) -> Result<(), AccessFailure> {
    use std::{io::Write, os::windows::process::CommandExt, process::{Command, Stdio}, time::{Duration, Instant}};
    let script = format!(
        "& {{ $ErrorActionPreference='Stop'; try {{\n{}\n{}\nEnsure-ServiceWebViewAccess\nexit 0\n}} catch {{ exit 1 }} }}\n\n",
        include_str!("../installer/msi-actions/webview-access.ps1"),
        include_str!("../installer/msi-actions/service-webview-access.ps1"),
    );
    let mut child = Command::new(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", "-"])
        .creation_flags(0x08000000)
        .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null())
        .spawn().map_err(|_| AccessFailure::Unobserved("WebView access helper could not start".into()))?;
    if child.stdin.take().unwrap().write_all(script.as_bytes()).is_err() {
        let _ = child.kill(); let _ = child.wait();
        return Err(AccessFailure::Unobserved("WebView access helper input failed".into()));
    }
    // PowerShell can take well over 20 seconds to start right after boot on a loaded machine.
    let started = Instant::now();
    let deadline = started + Duration::from_secs(60);
    let mut reported = 0;
    loop {
        match child.try_wait() {
            Ok(Some(code)) => return if code.success() { Ok(()) } else { Err(AccessFailure::Rejected("WebView access validation failed".into())) },
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(100));
                let elapsed = started.elapsed().as_secs() / 5;
                if elapsed > reported { reported = elapsed; still_starting(); }
            }
            _ => {
                let _ = child.kill(); let _ = child.wait();
                return Err(AccessFailure::Unobserved("WebView access helper timed out or could not be observed".into()));
            }
        }
    }
}

/// Opens the service's data folder itself and keeps it open without allowing deletion, so that the
/// folder cannot be renamed away (and another put in its place) between the check made by the
/// access helper and the end of this process. The folder lies inside the installing account's
/// AppData, where that account may otherwise rename any folder that nobody holds open.
#[cfg(target_os = "windows")]
fn hold_profile_folder() -> Option<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 0x1;
    const FILE_SHARE_WRITE: u32 = 0x2;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    // Read access (not attributes only): Windows applies the sharing rules only to opens that
    // ask for read, write or delete access.
    std::fs::OpenOptions::new().read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(crate::product_contract::local_data_dir()).ok()
}

#[cfg(target_os = "windows")]
fn service_main(_: Vec<std::ffi::OsString>) {
    use windows_service::service::*;
    use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
    let (stop_tx, mut stop_rx) = tokio::sync::mpsc::channel(1);
    let status = match service_control_handler::register("FeilingClientService", move |control| {
        match control {
            ServiceControl::Stop | ServiceControl::Shutdown => {
                let _ = stop_tx.try_send(());
                ServiceControlHandlerResult::NoError
            }
            ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
            _ => ServiceControlHandlerResult::NotImplemented,
        }
    }) { Ok(status) => status, Err(_) => return };
    let report = |state, exit| status.set_service_status(ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: if state == ServiceState::Running { ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN } else { ServiceControlAccept::empty() },
        exit_code: ServiceExitCode::Win32(exit),
        checkpoint: 0,
        wait_hint: std::time::Duration::from_secs(30),
        process_id: None,
    });
    let _ = report(ServiceState::StartPending, 0);
    if !managed() {
        let _ = report(ServiceState::Stopped, 2);
        return;
    }
    // Held until the process ends; taken before the helper inspects the folder.
    let _profile_folder = hold_profile_folder();
    // ZIP updates bypass MSI. Repair only the original owner's browser cache
    // before advertising readiness, so a failed repair cannot commit the update.
    let mut checkpoint = 0;
    let access = prepare_webview_access(|| {
        checkpoint += 1;
        let _ = status.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: ServiceState::StartPending,
            controls_accepted: ServiceControlAccept::empty(),
            exit_code: ServiceExitCode::Win32(0),
            checkpoint,
            wait_hint: std::time::Duration::from_secs(30),
            process_id: None,
        });
    });
    match access {
        Ok(()) => {}
        Err(AccessFailure::Rejected(error)) => {
            crate::app_log::log(&error);
            let _ = report(ServiceState::Stopped, 5);
            return;
        }
        Err(AccessFailure::Unobserved(error)) => {
            crate::app_log::log(&format!("{error}; exiting so service recovery retries the start"));
            // A reported stop is not a failure to SCM and would leave the service down until the
            // next boot. Exiting without one runs the configured restart action after 60 seconds.
            std::process::exit(1);
        }
    }
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let local = tokio::task::LocalSet::new();
    let result: Result<(), String> = local.block_on(&runtime, async {
        use dioxus::prelude::*;
        // Only a guard against a second copy started by hand; the service manager already runs one
        // instance. Any signed-in account can take a loopback port first, so a taken port must not
        // keep the service from starting.
        let _lock = match std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 47316)) {
            Ok(listener) => Some(listener),
            Err(error) => { crate::app_log::log(&format!("Service instance port 47316 unavailable ({error}); continuing")); None }
        };
        let _client = crate::api::API_CLIENT.get_or_init(crate::api::ApiClient::new);
        let _notifications = crate::notification_state::init_notification_channel();
        let mut dom = VirtualDom::new(crate::BackgroundWorkers);
        dom.rebuild_in_place();
        let _ = report(ServiceState::Running, 0);
        let build: serde_json::Value = serde_json::from_str(include_str!("../service-build.json")).unwrap();
        crate::app_log::log(&format!("Service running: build={}", build["build"]));
        let ready = crate::product_contract::local_data_dir().join("service-ready.json");
        std::fs::write(&ready, serde_json::json!({"pid": std::process::id(), "version": env!("CARGO_PKG_VERSION"), "build":build["build"]}).to_string()).map_err(|e| e.to_string())?;
        // Other Windows accounts follow the service through a snapshot without secrets. Started
        // only after readiness is advertised, and never allowed to affect the service itself.
        crate::background_runtime::spawn(async {
            let _ = tokio::task::spawn_blocking(crate::status_publication::prepare).await;
            loop {
                let logged_in = crate::api::API_CLIENT.get().is_some_and(|client| client.is_logged_in());
                let connected = crate::mqtt::MQTT_CLIENT.get().is_some_and(|client| client.is_connected());
                crate::status_publication::publish(logged_in, connected);
                tokio::time::sleep(std::time::Duration::from_secs(15)).await;
            }
        });
        crate::background_runtime::spawn(async { crate::api::API_CLIENT.get().unwrap().try_reconnect_mqtt().await; });
        crate::background_runtime::spawn(async {
            let client = crate::api::API_CLIENT.get().unwrap();
            let mut owner = client.network_owner();
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                let latest = client.network_owner();
                if latest != owner {
                    crate::mqtt::disconnect_mqtt().await;
                    owner = latest;
                    if owner.is_some() { client.try_reconnect_mqtt().await; }
                }
            }
        });
        loop {
            tokio::select! {
                _ = stop_rx.recv() => break,
                _ = dom.wait_for_work() => { dom.render_immediate(&mut dioxus::dioxus_core::NoOpMutations); }
            }
        }
        let _ = report(ServiceState::StopPending, 0);
        let _ = std::fs::remove_file(ready);
        crate::status_publication::withdraw();
        // A reconnect attempt can hold the MQTT connection lock for a long time when the broker is
        // unreachable. Stopping must not wait for it: an update or recovery is waiting on this stop,
        // and the process exits right after, which ends any connection attempt anyway.
        if tokio::time::timeout(std::time::Duration::from_secs(5), crate::mqtt::disconnect_mqtt()).await.is_err() {
            crate::app_log::log("Service stop: MQTT disconnect still pending after 5 seconds; stopping anyway");
        }
        Ok(())
    });
    if let Err(error) = &result { crate::app_log::log(&format!("Service failed: {error}")); }
    let _ = report(ServiceState::Stopped, if result.is_ok() { 0 } else { 1 });
    // Background-runtime tasks and blocking WMI workers must not survive SCM stop.
    std::process::exit(if result.is_ok() { 0 } else { 1 });
}
