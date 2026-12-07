use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingUpload {
    #[serde(default)]
    pub owner: Option<String>,
    pub id: String,
    pub url: String,
    pub operation: String,
    pub body: serde_json::Value,
    pub created_at: String,
    pub attempts: u32,
    #[serde(default)]
    pub retry_after: Option<chrono::DateTime<chrono::Utc>>,
}

fn outbox_dir() -> PathBuf {
    crate::product_contract::local_data_dir()
        .join(crate::product_contract::STATE_DIR_NAME)
        .join("outbox")
}

fn entry_path(id: &str) -> PathBuf {
    outbox_dir().join(format!("{id}.json"))
}

pub fn enqueue(
    owner: &str,
    url: &str,
    operation: &str,
    body: &serde_json::Value,
) -> Result<String, String> {
    let dir = outbox_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let id = uuid::Uuid::new_v4().to_string();
    let entry = PendingUpload {
        owner: Some(owner.to_owned()),
        id: id.clone(),
        url: url.to_string(),
        operation: operation.to_string(),
        body: body.clone(),
        created_at: chrono::Utc::now().to_rfc3339(),
        attempts: 0,
        retry_after: None,
    };
    let bytes = serde_json::to_vec(&entry).map_err(|e| e.to_string())?;
    let final_path = entry_path(&id);
    let mut temp = tempfile::NamedTempFile::new_in(&dir).map_err(|e| e.to_string())?;
    use std::io::Write;
    temp.write_all(&bytes).map_err(|e| e.to_string())?;
    temp.as_file().sync_all().map_err(|e| e.to_string())?;
    temp.persist(&final_path).map_err(|e| e.to_string())?;
    Ok(id)
}

pub fn load() -> Vec<PendingUpload> {
    let Ok(entries) = std::fs::read_dir(outbox_dir()) else {
        return Vec::new();
    };
    let mut result: Vec<_> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                return None;
            }
            let value: PendingUpload = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
            if uuid::Uuid::parse_str(&value.id).is_err()
                || path.file_stem().and_then(|s| s.to_str()) != Some(value.id.as_str())
            {
                return None;
            }
            Some(value)
        })
        .collect();
    result.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    result
}

pub fn remove(id: &str) {
    let _ = std::fs::remove_file(entry_path(id));
}

pub fn increment_attempts(mut entry: PendingUpload) {
    entry.attempts = entry.attempts.saturating_add(1);
    entry.retry_after = Some(
        chrono::Utc::now()
            + chrono::Duration::seconds((30_i64 * 2_i64.pow(entry.attempts.min(7))).min(3600)),
    );
    if let Ok(bytes) = serde_json::to_vec(&entry) {
        if let Ok(mut temp) = tempfile::NamedTempFile::new_in(outbox_dir()) {
            use std::io::Write;
            if temp.write_all(&bytes).is_ok() && temp.as_file().sync_all().is_ok() {
                let _ = temp.persist(entry_path(&entry.id));
            }
        }
    }
}

pub fn ready(entry: &PendingUpload, now: chrono::DateTime<chrono::Utc>) -> bool {
    entry.retry_after.is_none_or(|at| at <= now)
}

/// Preserve rejected evidence outside the replay queue; never delete or replay as another owner.
pub fn quarantine(entry: &PendingUpload) -> Result<(), std::io::Error> {
    let dir = outbox_dir().join("rejected");
    std::fs::create_dir_all(&dir)?;
    std::fs::rename(
        entry_path(&entry.id),
        dir.join(format!("{}.json", entry.id)),
    )
}

#[derive(Debug, PartialEq)]
pub enum FailureAction {
    Stop,
    Quarantine,
    RetryLater,
}

pub fn failure_action(status: Option<u16>) -> FailureAction {
    match status {
        Some(401 | 403) => FailureAction::Stop,
        Some(400 | 404 | 405 | 410 | 413 | 415 | 422) => FailureAction::Quarantine,
        _ => FailureAction::RetryLater,
    }
}

pub fn eligible(entry: &PendingUpload, owner: &str, base_url: &str) -> bool {
    let path = match entry.operation.as_str() {
        "hardware-report" => "/api/device/hardware-report",
        "software-list" => "/api/device/software-list",
        "disk-alert" => "/api/device/disk-alert",
        _ => return false,
    };
    entry.owner.as_deref() == Some(owner) && entry.url == format!("{base_url}{path}")
}

#[cfg(test)]
mod tests {
    #[test]
    fn pending_upload_round_trip() {
        let value = super::PendingUpload {
            owner: Some("fixture-owner".into()),
            id: "test".to_string(),
            url: "https://example.test/report".to_string(),
            operation: "hardware-report".to_string(),
            body: serde_json::json!({"request_id": "abc"}),
            created_at: "2026-07-20T00:00:00Z".to_string(),
            attempts: 2,
            retry_after: None,
        };
        let json = serde_json::to_string(&value).unwrap();
        let decoded: super::PendingUpload = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.attempts, 2);
        assert_eq!(decoded.body["request_id"], "abc");
    }

    #[test]
    fn only_matching_owner_and_fixed_endpoint_can_replay() {
        let mut entry: super::PendingUpload = serde_json::from_value(serde_json::json!({
            "id":"test", "url":"https://example.test/api/device/hardware-report",
            "operation":"hardware-report", "body":{}, "created_at":"", "attempts":0
        }))
        .unwrap();
        assert!(!super::eligible(&entry, "A", "https://example.test"));
        entry.owner = Some("A".into());
        assert!(super::eligible(&entry, "A", "https://example.test"));
        assert!(!super::eligible(&entry, "B", "https://example.test"));
        entry.url = "https://other.test/api/device/hardware-report".into();
        assert!(!super::eligible(&entry, "A", "https://example.test"));
    }

    #[test]
    fn collection_ownership_is_not_part_of_inventory_or_software_cache() {
        let hardware = crate::system_info::SystemInfo {
            collection_owner: Some("private-local-digest".into()),
            ..Default::default()
        };
        let encoded = serde_json::to_value(&hardware).unwrap();
        assert!(encoded.get("collection_owner").is_none());
        let software = crate::software_info::SoftwareList {
            collection_owner: Some("private-local-digest".into()),
            collected_at: String::new(),
            os_type: "windows".into(),
            software: vec![],
            total_count: 0,
        };
        let encoded = serde_json::to_value(&software).unwrap();
        assert!(encoded.get("collection_owner").is_none());
        let cached: crate::software_info::SoftwareList = serde_json::from_value(encoded).unwrap();
        assert!(cached.collection_owner.is_none());
    }

    #[test]
    fn permanent_rejection_does_not_stop_queue_but_auth_failure_does() {
        use super::{failure_action, FailureAction::*};
        assert_eq!(failure_action(Some(400)), Quarantine);
        assert_eq!(failure_action(Some(422)), Quarantine);
        assert_eq!(failure_action(Some(401)), Stop);
        assert_eq!(failure_action(Some(403)), Stop);
        for status in [None, Some(408), Some(429), Some(500)] {
            assert_eq!(failure_action(status), RetryLater);
        }
    }
}
