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
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let local = tokio::task::LocalSet::new();
    let result: Result<(), String> = local.block_on(&runtime, async {
        use dioxus::prelude::*;
        let _lock = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 47316)).map_err(|e| e.to_string())?;
        let _client = crate::api::API_CLIENT.get_or_init(crate::api::ApiClient::new);
        let _notifications = crate::notification_state::init_notification_channel();
        let mut dom = VirtualDom::new(crate::BackgroundWorkers);
        dom.rebuild_in_place();
        let _ = report(ServiceState::Running, 0);
        let build: serde_json::Value = serde_json::from_str(include_str!("../service-build.json")).unwrap();
        crate::app_log::log(&format!("Service running: build={}", build["build"]));
        let ready = crate::product_contract::local_data_dir().join("service-ready.json");
        std::fs::write(&ready, serde_json::json!({"pid": std::process::id(), "version": env!("CARGO_PKG_VERSION"), "build":build["build"]}).to_string()).map_err(|e| e.to_string())?;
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
        crate::mqtt::disconnect_mqtt().await;
        Ok(())
    });
    if let Err(error) = &result { crate::app_log::log(&format!("Service failed: {error}")); }
    let _ = report(ServiceState::Stopped, if result.is_ok() { 0 } else { 1 });
    // Background-runtime tasks and blocking WMI workers must not survive SCM stop.
    std::process::exit(if result.is_ok() { 0 } else { 1 });
}
