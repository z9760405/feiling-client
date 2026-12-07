//! A local UI readiness check, not an authentication or network availability check.
pub fn defer_pending_recovery() -> bool {
    // Only the updater-launched candidate participates in its active transaction.
    if std::env::var_os("FEILING_MACOS_HEALTH_TOKEN").is_some() { return false; }
    let Some(root) = dirs::data_local_dir() else { return false; };
    let path = root.join("FeilingClient/updates/macos-recovery/state.json");
    if !path.exists() { return false; }
    let done = std::fs::read(&path).ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .is_some_and(|s| s["schema"] == 1 && s["target"] == "/Applications/FeilingClient.app"
            && matches!(s["phase"].as_str(), Some("committed" | "recovered")));
    if !done {
        crate::app_log::log("Pending macOS update recovery; deferring normal startup until login recovery completes");
    }
    !done
}

pub async fn confirm() {
    let result = tokio::time::timeout(std::time::Duration::from_secs(120), async {
        let Some(mut probe) = crate::update_health::ClientProbe::from_env()? else { return Ok::<(), String>(()); };
        let _client = crate::api::API_CLIENT.get_or_init(crate::api::ApiClient::new);
        for round in 1..=2 {
            // JS executes in WebKit and replies through Dioxus IPC. Timers also work
            // for a hidden window; requestAnimationFrame may be throttled indefinitely.
            loop {
                let ready = dioxus::document::eval(r#"
                    await new Promise(resolve => setTimeout(resolve, 200));
                    return !!document.body && document.body.textContent.trim().length > 0
                        && !!document.querySelector('input, button');
                "#).join::<bool>().await.map_err(|e| format!("UI health probe failed: {e}"))?;
                if ready { break; }
                // A slow first mount is not a failed update; the parent deadline
                // still bounds the entire handshake, including these retries.
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
            let (returned, reply) = tokio::task::spawn_blocking(move || {
                let reply = probe.exchange(env!("CARGO_PKG_VERSION"), round);
                (probe, reply)
            }).await.map_err(|e| e.to_string())?;
            probe = returned;
            tokio::time::sleep(reply?).await;
        }
        Ok(())
    }).await;
    let reason = match result {
        Ok(Ok(())) => return,
        Ok(Err(reason)) => reason,
        Err(_) => "local UI readiness timed out".into(),
    };
    {
        crate::app_log::log(&format!("macOS update health was not acknowledged; exiting candidate for recovery: {reason}"));
        // The updater owns recovery. Exiting releases this candidate's executable
        // even if the updater was interrupted while waiting for the handshake.
        std::process::exit(78);
    }
}

