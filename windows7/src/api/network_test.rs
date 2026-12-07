use super::ApiClient;
use serde_json::Value;
use sha2::{Digest, Sha256};
impl ApiClient {
    pub(super) fn upload_headers_match_owner(
        &self,
        headers: &reqwest::header::HeaderMap,
        owner: &str,
    ) -> bool {
        self.is_logged_in()
            && headers
                .get(reqwest::header::COOKIE)
                .map(|v| hex_digest(v.as_bytes()))
                .as_deref()
                == Some(owner)
    }
    pub fn network_owner(&self) -> Option<String> {
        if !self.is_logged_in() {
            return None;
        }
        self.build_headers()
            .get(reqwest::header::COOKIE)
            .map(|v| hex_digest(v.as_bytes()))
    }
    pub async fn network_post(
        &self,
        owner: &str,
        operation: &str,
        body: &Value,
    ) -> Result<(u16, Value), String> {
        let headers = self.build_headers();
        if !matches!(operation, "claim" | "result")
            || !self.is_logged_in()
            || headers
                .get(reqwest::header::COOKIE)
                .map(|v| hex_digest(v.as_bytes()))
                .as_deref()
                != Some(owner)
        {
            return Err("owner_changed".into());
        }
        let response = self
            .client
            .post(format!(
                "{}/api/devices/self/network-test/{operation}",
                crate::config::API_BASE_URL
            ))
            .headers(headers)
            .json(body)
            .send()
            .await
            .map_err(|_| "network_error")?;
        let status = response.status().as_u16();
        let value = response.json().await.unwrap_or(Value::Null);
        Ok((status, value))
    }
}
fn hex_digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
