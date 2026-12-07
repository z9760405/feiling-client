use super::ApiClient;
use serde::{Deserialize, Serialize};

#[derive(Clone, Deserialize, Serialize)]
pub struct DeviceNote {
    pub note: String,
    pub revision: i64,
}

impl ApiClient {
    pub async fn device_note(&self, update: Option<&DeviceNote>) -> Result<DeviceNote, String> {
        if !self.is_logged_in() {
            return Err("請先登入".into());
        }
        let url = format!("{}/api/devices/self/note", crate::config::API_BASE_URL);
        let request = match update {
            Some(note) => self
                .client
                .patch(url)
                .json(&serde_json::json!({"note":note.note,"expected_revision":note.revision})),
            None => self.client.get(url),
        };
        let started = std::time::Instant::now();
        let response = request
            .headers(self.build_headers())
            .send()
            .await
            .map_err(|error| {
                // Never log headers, cookies or note content.
                crate::app_log::log(&format!(
                    "DeviceNote transport failed: write={} elapsed_ms={} timeout={} connect={} detail={:?}",
                    update.is_some(), started.elapsed().as_millis(), error.is_timeout(),
                    error.is_connect(), error.without_url()));
                "無法連接伺服器".to_string()
            })?;
        if response.status().as_u16() == 409 {
            return Err("備註已由其他人修改，請重新讀取後再編輯；目前輸入尚未儲存。".into());
        }
        if !response.status().is_success() {
            return Err(format!(
                "無法讀取或儲存備註（HTTP {}）",
                response.status().as_u16()
            ));
        }
        response.json().await.map_err(|_| "備註回應格式錯誤".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "explicit read-only current Mac pilot note probe"]
    async fn current_pilot_note_read_probe() {
        assert_eq!(std::env::var("EIS_PILOT_NOTE_PROBE").as_deref(), Ok("1"));
        assert_eq!(crate::config::API_BASE_URL, "https://eis.feiling.com.tw");
        let client = ApiClient::new();
        assert!(client.is_logged_in());
        for attempt in 1..=3 {
            let result = client.device_note(None).await;
            println!(
                "note attempt {attempt}: {}",
                if result.is_ok() { "ok" } else { "failed" }
            );
            assert!(result.is_ok());
        }
    }

    #[test]
    #[ignore = "explicit read-only current Mac pilot runtime-lifetime probe"]
    fn current_pilot_note_cross_runtime_probe() {
        assert_eq!(std::env::var("EIS_PILOT_NOTE_PROBE").as_deref(), Ok("1"));
        assert_eq!(crate::config::API_BASE_URL, "https://eis.feiling.com.tw");
        let client = ApiClient::new();
        assert!(client.is_logged_in());
        {
            let runtime = tokio::runtime::Runtime::new().unwrap();
            runtime.block_on(async {
                assert!(client.device_note(None).await.is_ok());
            });
        }
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            for attempt in 1..=3 {
                let result = client.device_note(None).await;
                println!(
                    "cross-runtime attempt {attempt}: {}",
                    if result.is_ok() { "ok" } else { "failed" }
                );
                assert!(result.is_ok());
            }
        });
    }
}
