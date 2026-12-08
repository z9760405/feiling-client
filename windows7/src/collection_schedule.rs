//! Local delivery receipts, scoped to the authenticated session and Taiwan month.
//! A queued upload is not a receipt. Historical replay cannot acknowledge a new month.
use chrono::{DateTime, FixedOffset, Timelike, Utc};
use sha2::{Digest, Sha256};

pub fn month(at: DateTime<Utc>) -> String {
    at.with_timezone(&FixedOffset::east_opt(8 * 3600).unwrap())
        .format("%Y-%m")
        .to_string()
}

fn receipt_path(owner: &str, at: DateTime<Utc>) -> std::path::PathBuf {
    crate::product_contract::local_data_dir()
        .join(crate::product_contract::STATE_DIR_NAME)
        .join("collection_receipts")
        .join(format!("{:x}", Sha256::digest(owner.as_bytes())))
        .join(format!("{}.json", month(at)))
}

pub fn acknowledged(owner: &str, at: DateTime<Utc>) -> bool {
    last_collection(owner, at).is_some()
}

fn last_collection(owner: &str, at: DateTime<Utc>) -> Option<DateTime<Utc>> {
    std::fs::read(receipt_path(owner, at))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .filter(|v| {
            v["month"] == month(at)
                && v["delivered_at"]
                    .as_str()
                    .and_then(|s| s.parse::<DateTime<Utc>>().ok())
                    .is_some()
        })
        .and_then(|v| {
            v["collected_at"]
                .as_str()
                .and_then(|s| s.parse::<DateTime<Utc>>().ok())
        })
        .filter(|t| month(*t) == month(at) && *t <= Utc::now())
}

pub fn record_ack(owner: &str, body: &serde_json::Value) {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let Ok(_guard) = LOCK.lock() else {
        return;
    };
    let Some(at) = body["collected_at"]
        .as_str()
        .and_then(|s| s.parse::<DateTime<Utc>>().ok())
    else {
        return;
    };
    if at > Utc::now() {
        return;
    }
    if last_collection(owner, at).is_some_and(|previous| previous >= at) {
        return;
    }
    let path = receipt_path(owner, at);
    let parent = path.parent().unwrap();
    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        std::fs::create_dir_all(parent)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        use std::io::Write;
        temp.write_all(&serde_json::to_vec(&serde_json::json!({
            "month":month(at),"collected_at":at,"delivered_at":Utc::now()
        }))?)?;
        temp.as_file().sync_all()?;
        temp.persist(&path)?;
        Ok(())
    })();
    if let Err(e) = result {
        crate::app_log::log(&format!("collection receipt persistence failed: {e}"));
    }
}

fn pending_month(entry: &crate::outbox::PendingUpload, owner: &str, at: DateTime<Utc>) -> bool {
    crate::outbox::eligible(entry, owner, crate::config::API_BASE_URL)
        && entry.operation == "hardware-report"
        && entry.body["collected_at"]
            .as_str()
            .and_then(|s| s.parse::<DateTime<Utc>>().ok())
            .is_some_and(|t| month(t) == month(at))
}

fn due(
    config: &crate::api::CollectionConfig,
    now: DateTime<Utc>,
    received: bool,
    pending: bool,
    cpu: &str,
    collected_today: bool,
) -> bool {
    if !config.is_enabled || pending {
        return false;
    }
    if !received {
        return true;
    }
    if collected_today || config.collection_mode != "interval" {
        return false;
    }
    let (Some(days), Some(hour)) = (config.interval_days, config.interval_hours) else {
        return false;
    };
    if days <= 0 || !(0..24).contains(&hour) {
        return false;
    }
    let local = now.with_timezone(&FixedOffset::east_opt(28800).unwrap());
    let offset = if config.use_hash_distribution {
        cpu.bytes().fold(0u32, |a, b| a.wrapping_add(b as u32)) % days as u32
    } else {
        0
    };
    let elapsed =
        (local.date_naive() - chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap()).num_days();
    (elapsed - offset as i64).rem_euclid(days as i64) == 0 && local.hour() >= hour as u32
}

pub fn start() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| crate::background_runtime::spawn(run()));
}

async fn run() {
    let mut last_daily: Option<(String, chrono::NaiveDate)> = None;
    let mut last_attempt: Option<(String, std::time::Instant)> = None;
    loop {
        let client = crate::api::API_CLIENT.get_or_init(crate::api::ApiClient::new);
        if !crate::privacy_setting::inventory_reporting_enabled() {
            tokio::time::sleep(std::time::Duration::from_secs(300)).await;
            continue;
        }
        if let Some(owner) = client.network_owner() {
            // Fetch again after outages/configuration changes; never terminate the worker.
            if let Ok(config) = client.get_collection_config().await {
                let now = Utc::now();
                let today = now
                    .with_timezone(&FixedOffset::east_opt(28800).unwrap())
                    .date_naive();
                let pending = crate::outbox::load()
                    .iter()
                    .any(|e| pending_month(e, &owner, now));
                let cpu = crate::system_info::SystemInfo::collect_dashboard_basic_cached().cpu_id;
                let cooling_down = last_attempt
                    .as_ref()
                    .is_some_and(|(who, at)| who == &owner && at.elapsed().as_secs() < 3600);
                let received_today = last_collection(&owner, now).is_some_and(|at| {
                    at.with_timezone(&FixedOffset::east_opt(28800).unwrap())
                        .date_naive()
                        == today
                });
                if !cooling_down
                    && due(
                        &config,
                        now,
                        acknowledged(&owner, now),
                        pending,
                        &cpu,
                        received_today || last_daily.as_ref() == Some(&(owner.clone(), today)),
                    )
                {
                    last_attempt = Some((owner.clone(), std::time::Instant::now()));
                    if let Ok(info) =
                        tokio::task::spawn_blocking(crate::system_info::SystemInfo::collect).await
                    {
                        if info.collection_owner.as_deref() == Some(&owner)
                            && client.submit_hardware_report(&info).await.is_ok()
                        {
                            last_daily = Some((owner, today));
                        }
                    }
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_secs(300)).await;
    }
}

#[cfg(feature = "win7-lab")]
pub fn acceptance_cases() -> Vec<(&'static str, bool)> {
    let mut config: crate::api::CollectionConfig = serde_json::from_value(serde_json::json!({
        "id":1,"config_name":"lab","collection_mode":"monthly","monthly_dates":[1],
        "monthly_hour":12,"is_enabled":true,"use_hash_distribution":false,"created_at":"","updated_at":""
    })).unwrap();
    let noon = "2026-09-15T04:00:00Z".parse().unwrap();
    let mut cases = vec![
        ("missing_month_catches_up", due(&config,noon,false,false,"lab",false)),
        ("received_month_not_duplicated", !due(&config,noon,true,false,"lab",false)),
        ("pending_upload_not_duplicated", !due(&config,noon,false,true,"lab",false)),
        ("taiwan_month_boundary", month("2026-09-30T15:59:59Z".parse().unwrap()) == "2026-09"
            && month("2026-09-30T16:00:00Z".parse().unwrap()) == "2026-10"),
        ("receipt_owner_isolation", receipt_path("lab-a",noon) != receipt_path("lab-b",noon)),
    ];
    config.is_enabled=false;
    cases.push(("disabled_no_collection", !due(&config,noon,false,false,"lab",false)));
    config.is_enabled=true;
    config.collection_mode="interval".into();
    config.interval_days=Some(1); config.interval_hours=Some(12);
    cases.push(("interval_before_noon", !due(&config,"2026-09-15T03:59:59Z".parse().unwrap(),true,false,"lab",false)));
    cases.push(("interval_at_noon", due(&config,noon,true,false,"lab",false)));
    cases.push(("same_day_not_duplicated", !due(&config,noon,true,false,"lab",true)));
    cases
}

#[cfg(test)]
mod tests {
    use super::*;
    fn config() -> crate::api::CollectionConfig {
        serde_json::from_value(serde_json::json!({"id":1,"config_name":"default","collection_mode":"monthly","monthly_dates":[1],"monthly_hour":12,"is_enabled":true,"use_hash_distribution":true,"created_at":"","updated_at":""})).unwrap()
    }
    #[test]
    fn missed_day_startup_and_noon_catch_up_without_duplicate_queue() {
        let at = "2026-09-15T04:00:00Z".parse().unwrap();
        assert!(due(&config(), at, false, false, "cpu", false));
        assert!(!due(&config(), at, true, false, "cpu", false));
        assert!(!due(&config(), at, false, true, "cpu", false));
        let mut disabled = config();
        disabled.is_enabled = false;
        assert!(!due(&disabled, at, false, false, "cpu", false));
    }
    #[test]
    fn month_is_taiwan_not_machine_timezone_and_scopes_do_not_overlap() {
        let before = "2026-09-30T15:59:59Z".parse().unwrap();
        let after = "2026-09-30T16:00:00Z".parse().unwrap();
        assert_eq!(month(before), "2026-09");
        assert_eq!(month(after), "2026-10");
        assert_ne!(receipt_path("A", after), receipt_path("B", after));
        assert_ne!(receipt_path("A", before), receipt_path("A", after));
    }
}
