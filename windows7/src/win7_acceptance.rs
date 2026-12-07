//! Explicit guest-only acceptance using the client's real transport, without login/logout.
use crate::api::{ApiClient, device_note::DeviceNote};

pub fn run() {
    let dir = crate::product_contract::local_data_dir().join("win7-acceptance-20261023");
    if std::fs::create_dir(&dir).is_err() { return; }
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let results = runtime.block_on(async {
        let client = ApiClient::new();
        if !client.is_logged_in() || client.get_cpu_id().as_deref() != Some("932d4e0d-5678-4f6e-9fc5-a988a907a82b") {
            return serde_json::json!({"error":"guest identity/login guard failed"});
        }
        let schedule = crate::collection_schedule::acceptance_cases();
        let notifications = match client.get_notifications(true).await {
            Ok(r) => serde_json::json!({"read_ok":true,"count":r.notifications.len()}),
            Err(_) => serde_json::json!({"read_ok":false}),
        };
        let config_ok = client.get_collection_config().await.is_ok();
        let note = match client.device_note(None).await {
            Err(e) => serde_json::json!({"read_ok":false,"error":e}),
            Ok(original) => {
                let backup = dir.join("original-note.json");
                if std::fs::write(&backup,serde_json::to_vec(&original).unwrap()).is_err() {
                    return serde_json::json!({"error":"note backup failed; no write attempted"});
                }
                let test = DeviceNote { note:"Win7 acceptance \u{4e2d}\u{6587} '_- !@#$% <text>".into(),revision:original.revision };
                let saved = client.device_note(Some(&test)).await;
                let readback = client.device_note(None).await;
                let roundtrip = saved.is_ok() && readback.as_ref().is_ok_and(|v| v.note == test.note);
                let stale_rejected = if roundtrip {
                    client.device_note(Some(&test)).await.err().is_some_and(|e| e.contains("\u{5099}\u{8a3b}\u{5df2}\u{7531}\u{5176}\u{4ed6}\u{4eba}\u{4fee}\u{6539}"))
                } else { false };
                // Restore only our own value, with its current revision; never overwrite a concurrent edit.
                let restored = match client.device_note(None).await {
                    Ok(current) if current.note == test.note => {
                        client.device_note(Some(&DeviceNote {note:original.note.clone(),revision:current.revision})).await.is_ok()
                            && client.device_note(None).await.is_ok_and(|v|v.note==original.note)
                    },
                    Ok(current) if current.note == original.note => true,
                    _ => false,
                };
                if restored { let _ = std::fs::remove_file(backup); }
                serde_json::json!({"roundtrip":roundtrip,"stale_revision_rejected":stale_rejected,"original_restored":restored})
            }
        };
        serde_json::json!({"note":note,"notifications":notifications,"collection_config_read":config_ok,
            "schedule_cases":schedule,"identity_unchanged":client.get_cpu_id().as_deref()==Some("932d4e0d-5678-4f6e-9fc5-a988a907a82b")})
    });
    let _ = std::fs::write(dir.join("result.json"),serde_json::to_vec_pretty(&results).unwrap());
}
