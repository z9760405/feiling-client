//! 全局設定
//!
//! 所有 URL / 環境設定的唯一來源。
//!
//! 編譯時環境變數：
//!   API_BASE_URL   後端 API 根 URL
//!                  local:      http://127.0.0.1:8000（預設）
//!                  production: https://eis.feiling.com.tw
//!
//! MQTT host / port 由後端登入回應動態提供，不需在此設定。
//! （後端 configuration/production.yaml 的 mqtt.client_host 控制）

/// 後端 API 根 URL
///
/// 透過編譯時環境變數 `API_BASE_URL` 設定：
/// ```bash
/// API_BASE_URL=https://eis.feiling.com.tw cargo build --release
/// ```
pub const API_BASE_URL: &str = match option_env!("API_BASE_URL") {
    Some(url) => url,
    None => "http://127.0.0.1:8000",
};
