//! A monthly lease is claimed before testing; a session-bound receipt survives restarts.
use crate::api::{ApiClient, API_CLIENT};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{path::PathBuf, process::Stdio, time::Duration};

#[derive(Deserialize)]
struct Job {
    attempt_id: String,
    lease_token: String,
    lease_expires_at: chrono::DateTime<chrono::Utc>,
}
#[derive(Deserialize, Serialize)]
struct Pending {
    owner: String,
    expires_at: chrono::DateTime<chrono::Utc>,
    body: Value,
}
fn pending_path() -> PathBuf {
    crate::product_contract::local_data_dir()
        .join(crate::product_contract::STATE_DIR_NAME)
        .join("network-test-pending.json")
}
fn helper_path() -> Option<PathBuf> {
    let name = if cfg!(target_os = "windows") {
        "ndt7-client.exe"
    } else {
        "ndt7-client"
    };
    Some(std::env::current_exe().ok()?.parent()?.join(name))
}
fn persist(pending: &Pending) -> Result<(), String> {
    let path = pending_path();
    persist_at(&path, pending)
}
fn persist_at(path: &std::path::Path, pending: &Pending) -> Result<(), String> {
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|_| "state_directory")?;
    let bytes = serde_json::to_vec(pending).map_err(|_| "state_encode")?;
    // Replace only after the complete receipt is synced, retaining the old marker on failure.
    let mut file =
        tempfile::NamedTempFile::new_in(path.parent().unwrap()).map_err(|_| "state_write")?;
    std::io::Write::write_all(&mut file, &bytes).map_err(|_| "state_write")?;
    file.as_file().sync_all().map_err(|_| "state_sync")?;
    file.persist(path).map_err(|_| "state_replace")?;
    #[cfg(unix)]
    std::fs::File::open(path.parent().unwrap())
        .and_then(|directory| directory.sync_all())
        .map_err(|_| "state_sync")?;
    Ok(())
}
fn summary(bytes: &[u8]) -> Result<Value, String> {
    if bytes.len() > 262144 {
        return Err("oversized_output".into());
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "invalid_output")?;
    let value = text
        .lines()
        .filter_map(|s| serde_json::from_str::<Value>(s).ok())
        .find(|v| v.get("ServerFQDN").is_some())
        .ok_or("missing_summary")?;
    let speed = |direction: &str| -> Result<f64, String> {
        let pair = &value[direction]["Throughput"];
        if pair["Unit"].as_str() != Some("Mbit/s") {
            return Err("unknown_unit".into());
        }
        pair["Value"]
            .as_f64()
            .filter(|n| n.is_finite() && (0.0..=100000.0).contains(n))
            .ok_or("invalid_speed".into())
    };
    let host = value["ServerFQDN"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 253)
        .ok_or("missing_server")?;
    let latency = if value["Download"]["Latency"]["Unit"] == "ms" {
        value["Download"]["Latency"]["Value"]
            .as_f64()
            .filter(|n| n.is_finite() && (0.0..=60000.0).contains(n))
    } else {
        None
    };
    Ok(
        json!({"download_mbps":speed("Download")?,"upload_mbps":speed("Upload")?,"latency_ms":latency,"server_name":host,"measured_at":chrono::Utc::now()}),
    )
}
async fn measure(helper: PathBuf, owner: &str) -> Result<Value, String> {
    let mut command = tokio::process::Command::new(helper);
    command
        .args(["-format=json", "-quiet", "-timeout=45s"])
        .env_clear()
        .kill_on_drop(true)
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for key in ["SystemRoot", "WINDIR", "TEMP", "TMP", "HOME"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    #[cfg(target_os = "windows")]
    command.creation_flags(0x08000000);
    let child = command.spawn().map_err(|_| "helper_start")?;
    let output = child.wait_with_output();
    tokio::pin!(output);
    let deadline = tokio::time::sleep(Duration::from_secs(60));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            value=&mut output=>{
                let value=value.map_err(|_|"helper_wait")?;
                if !value.status.success(){return Err("test_failed".into());}
                return summary(&value.stdout);
            },
            _=&mut deadline=>return Err("test_timeout".into()),
            _=tokio::time::sleep(Duration::from_secs(1))=>{
                if API_CLIENT.get_or_init(ApiClient::new).network_owner().as_deref()!=Some(owner){return Err("owner_changed".into());}
            }
        }
    }
}
async fn send_pending(pending: &Pending) -> Result<(), String> {
    let client = API_CLIENT.get_or_init(ApiClient::new);
    if chrono::Utc::now() > pending.expires_at {
        std::fs::remove_file(pending_path()).map_err(|_| "state_remove")?;
        return Ok(());
    }
    if client.network_owner().as_deref() != Some(pending.owner.as_str()) {
        return Ok(());
    }
    match client
        .network_post(&pending.owner, "result", &pending.body)
        .await?
    {
        (200 | 409 | 404, _) => {
            std::fs::remove_file(pending_path()).map_err(|_| "state_remove".into())
        }
        _ => Err("receipt_pending".into()),
    }
}
pub async fn tick() -> Result<(), String> {
    if !crate::privacy_setting::inventory_reporting_enabled() {
        return Ok(());
    }
    if pending_path().exists() {
        let bytes = std::fs::read(pending_path()).map_err(|_| "state_read")?;
        let pending: Pending = serde_json::from_slice(&bytes).map_err(|_| "state_corrupt")?;
        return send_pending(&pending).await;
    }
    let client = API_CLIENT.get_or_init(ApiClient::new);
    let Some(owner) = client.network_owner() else {
        return Ok(());
    };
    let Some(helper) = helper_path().filter(|p| p.is_file()) else {
        return Ok(());
    };
    let (status, response) = client.network_post(&owner, "claim", &json!({})).await?;
    if status != 200 || response["job"].is_null() {
        return Ok(());
    }
    let job: Job = serde_json::from_value(response["job"].clone()).map_err(|_| "invalid_job")?;
    if job.lease_expires_at < chrono::Utc::now() + chrono::Duration::seconds(90) {
        return Err("short_lease".into());
    }
    if client.network_owner().as_deref() != Some(&owner) {
        return Ok(());
    }
    let mut pending = Pending {
        owner,
        expires_at: job.lease_expires_at,
        body: json!({"attempt_id":job.attempt_id,"lease_token":job.lease_token,"status":"failed","error_code":"client_interrupted"}),
    };
    persist(&pending)?;
    match measure(helper, &pending.owner).await {
        Ok(result) => {
            for (key, value) in result.as_object().unwrap() {
                pending.body[key] = value.clone();
            }
            pending.body["status"] = json!("succeeded");
            pending.body.as_object_mut().unwrap().remove("error_code");
        }
        Err(code) => pending.body["error_code"] = json!(code),
    }
    persist(&pending)?;
    send_pending(&pending).await
}
pub async fn run() {
    loop {
        let random = uuid::Uuid::new_v4().as_u128() as u64;
        tokio::time::sleep(Duration::from_secs(300 + random % 600)).await;
        if let Err(code) = tick().await {
            crate::app_log::log(&format!("network test: {code}"));
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    #[ignore = "Explicit real bandwidth test against localhost fixture only; run alone"]
    async fn real_network_tick_acceptance() {
        assert_eq!(std::env::var("EIS_REAL_NETWORK_ACCEPTANCE").as_deref(), Ok("1"));
        assert_eq!(crate::config::API_BASE_URL, "http://127.0.0.1:18097");
        assert!(helper_path().unwrap().is_file(), "Place packaged helper beside test executable");
        let profile = tempfile::tempdir().unwrap();
        std::env::set_var("FEILING_CLIENT_TEST_DATA_DIR", profile.path());
        let seed = json!({"device_id":"followup-fixture-003","remember_me":false});
        std::fs::write(profile.path().join("session.json"), serde_json::to_vec(&seed).unwrap()).unwrap();
        let client = API_CLIENT.get_or_init(ApiClient::new);
        assert!(client.login("followup_fixture_active_customer",
            "Followup-local-test-only-20260907!", true).await.unwrap().success);
        tick().await.unwrap();
        assert!(!pending_path().exists(), "Receipt was not acknowledged");
        let owner = client.network_owner().unwrap();
        let (status, body) = client.network_post(&owner, "claim", &json!({})).await.unwrap();
        assert_eq!(status, 200);
        assert!(body["job"].is_null(), "Device unexpectedly received another test");
        client.logout().await.unwrap();
        println!("Real tick returned; independently verify succeeded result and measured values in fixture DB");
    }

    #[test]
    fn pending_receipt_replaces_complete_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("pending.json");
        let mut receipt = Pending {
            owner: "session-digest".into(),
            expires_at: chrono::Utc::now(),
            body: json!({"status":"failed","error_code":"client_interrupted"}),
        };
        persist_at(&path, &receipt).unwrap();
        receipt.body = json!({"status":"succeeded","download_mbps":123.0});
        persist_at(&path, &receipt).unwrap();
        let stored: Pending = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(stored.body, receipt.body);
        assert_eq!(stored.owner, receipt.owner);
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }
    #[test]
    fn extracts_only_valid_complete_summary() {
        let bytes=br#"{"ServerFQDN":"ndt.example","ClientIP":"private","Download":{"Throughput":{"Value":100,"Unit":"Mbit/s"},"Latency":{"Value":5,"Unit":"ms"}},"Upload":{"Throughput":{"Value":20,"Unit":"Mbit/s"}}}"#;
        let result = summary(bytes).unwrap();
        assert_eq!(result["download_mbps"], 100.0);
        assert!(result.get("ClientIP").is_none());
        assert!(summary(br#"{"ServerFQDN":"x","Download":null,"Upload":null}"#).is_err());
    }
}
