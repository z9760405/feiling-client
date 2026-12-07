//! Opt-in native transport test against the disposable localhost fixture only.
use super::*;
use crate::api::{device_note::DeviceNote, session::SessionData};

#[tokio::test]
#[ignore = "Requires localhost fixture and EIS_LOCAL_ACCEPTANCE=1; run alone"]
async fn native_login_note_and_session_acceptance() {
    assert_eq!(std::env::var("EIS_LOCAL_ACCEPTANCE").as_deref(), Ok("1"));
    assert_eq!(API_BASE_URL, "http://127.0.0.1:18097");
    let profile = tempfile::tempdir().unwrap();
    std::env::set_var("FEILING_CLIENT_TEST_DATA_DIR", profile.path());
    // Seed the test identity before construction, preventing legacy-profile migration.
    let seed = SessionData {
        device_id: "followup-fixture-003".into(),
        ..Default::default()
    };
    std::fs::write(
        profile.path().join("session.json"),
        serde_json::to_vec(&seed).unwrap(),
    )
    .unwrap();
    let client = API_CLIENT.get_or_init(ApiClient::new);
    let started = std::time::Instant::now();
    let login = client
        .login(
            "followup_fixture_active_customer",
            "Followup-local-test-only-20260907!",
            true,
        )
        .await
        .unwrap();
    assert!(login.success, "Fixture login rejected");
    println!("native_login_elapsed_ms={}", started.elapsed().as_millis());
    assert!(client.is_logged_in());
    assert!(client.send_heartbeat().await.is_ok());
    let stored = std::fs::read(profile.path().join("session.json")).unwrap();
    assert!(stored.starts_with(b"FCS1"));
    let reloaded = ApiClient::new();
    assert!(reloaded.is_logged_in());
    let hardware = tokio::time::timeout(
        Duration::from_secs(60),
        tokio::task::spawn_blocking(SystemInfo::collect),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(hardware.collection_owner, client.network_owner());
    client.submit_hardware_report(&hardware).await.unwrap();
    let receipt_owner = client.network_owner().unwrap();
    assert!(crate::collection_schedule::acknowledged(&receipt_owner, chrono::Utc::now()));
    assert!(!crate::collection_schedule::acknowledged("different-session", chrono::Utc::now()));
    let url = format!("{API_BASE_URL}/api/device/hardware-report");
    let bad = crate::outbox::enqueue(&receipt_owner, &url, "hardware-report",
        &serde_json::json!({"cpu_id":hardware.cpu_id,"cpu_cores":"not-a-number"})).unwrap();
    let historical = chrono::Utc::now() - chrono::Duration::days(65);
    let good = crate::outbox::enqueue(&receipt_owner, &url, "hardware-report",
        &serde_json::json!({"cpu_id":hardware.cpu_id,"hostname":"FOLLOWUP FIXTURE replay",
            "collected_at":historical})).unwrap();
    client.flush_upload_outbox().await;
    assert!(!crate::outbox::load().iter().any(|e| e.id == bad || e.id == good));
    assert!(profile.path().join("state/outbox/rejected").join(format!("{bad}.json")).is_file());
    assert!(crate::collection_schedule::acknowledged(&receipt_owner, historical));
    crate::collection_schedule::record_ack("historical-only", &serde_json::json!({"collected_at":historical}));
    assert!(crate::collection_schedule::acknowledged("historical-only", historical));
    assert!(!crate::collection_schedule::acknowledged("historical-only", chrono::Utc::now()));
    println!("permanent_rejection_isolated_and_next_receipt_delivered=PASS");
    client
        .upload_software_list_for_request(
            crate::software_info::SoftwareList {
                collection_owner: client.network_owner(),
                collected_at: chrono::Utc::now().to_rfc3339(),
                os_type: std::env::consts::OS.into(),
                software: vec![],
                total_count: 0,
            },
            None,
        )
        .await
        .unwrap();
    println!("owned_hardware_and_software_upload=PASS");
    let original = client.device_note(None).await.unwrap();
    let note = DeviceNote {
        note: "\u{5099}\u{8a3b} '_- ; DROP TABLE customer_devices; -- <script>fixture</script>"
            .into(),
        revision: original.revision,
    };
    let saved = client.device_note(Some(&note)).await.unwrap();
    assert_eq!(saved.note, note.note);
    assert_eq!(reloaded.device_note(None).await.unwrap().note, note.note);
    let stale = DeviceNote {
        note: "stale edit".into(),
        revision: original.revision,
    };
    assert!(client.device_note(Some(&stale)).await.is_err());
    client
        .device_note(Some(&DeviceNote {
            note: original.note,
            revision: saved.revision,
        }))
        .await
        .unwrap();
    let owner = client.network_owner().unwrap();
    let (status, value) = client
        .network_post(&owner, "claim", &serde_json::json!({}))
        .await
        .unwrap();
    assert_eq!(status, 200);
    assert!(value.get("job").is_some());
    if let Some(job) = value.get("job").filter(|v| !v.is_null()) {
        let receipt = serde_json::json!({"attempt_id":job["attempt_id"],"lease_token":job["lease_token"],"status":"failed","error_code":"acceptance_no_bandwidth_test"});
        assert_eq!(
            client
                .network_post(&owner, "result", &receipt)
                .await
                .unwrap()
                .0,
            200
        );
    }
    client.logout().await.unwrap();
    assert!(!client.is_logged_in());
    assert!(!ApiClient::new().is_logged_in());
    assert!(client
        .network_post(&owner, "claim", &serde_json::json!({}))
        .await
        .is_err());
    assert!(client.device_note(None).await.is_err());

    let pending_id = crate::outbox::enqueue(
        &owner,
        &format!("{API_BASE_URL}/api/device/hardware-report"),
        "hardware-report",
        &serde_json::json!({"fixture_old_owner":true}),
    )
    .unwrap();
    client
        .login(
            "followup_fixture_active_customer",
            "Followup-local-test-only-20260907!",
            true,
        )
        .await
        .unwrap();
    assert!(client.is_logged_in());
    assert_ne!(client.network_owner().as_deref(), Some(owner.as_str()));
    client.flush_upload_outbox().await;
    let pending = crate::outbox::load()
        .into_iter()
        .find(|entry| entry.id == pending_id)
        .unwrap();
    assert_eq!(
        pending.attempts, 0,
        "foreign-session data must not even attempt upload"
    );
    assert_eq!(pending.owner.as_deref(), Some(owner.as_str()));
    assert!(client
        .post_json_with_retry_inner(
            &format!("{API_BASE_URL}/api/device/hardware-report"),
            &serde_json::json!({}),
            "hardware-report",
            false,
            &owner,
        )
        .await
        .is_err());
    client.logout().await.unwrap();
    println!("outbox_old_session_retained_without_transmission=PASS");
    println!("native_note_revision_ownership_session_persistence=PASS");
}
