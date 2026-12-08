//! 全局 HTTP Client 管理
//!
//! 提供統一的 API 請求接口，自動處理 session cookie

use super::session::SessionManager;
use crate::system_info::SystemInfo;
use reqwest::header::{HeaderMap, HeaderValue, COOKIE, SET_COOKIE};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use crate::config::API_BASE_URL;

#[cfg(test)]
#[path = "native_acceptance.rs"]
mod native_acceptance;

fn normalize_disk_alert_status(status: &str) -> Option<&'static str> {
    match status.trim() {
        "注意" | "警告" | "warning" => Some("warning"),
        "異常" | "critical" => Some("critical"),
        "預測故障" | "故障" | "Pred Fail" | "FAILED" | "failing" => Some("failing"),
        _ => None,
    }
}

#[cfg(test)]
mod disk_alert_tests {
    use super::normalize_disk_alert_status;

    #[test]
    fn converts_collector_statuses_to_the_api_contract() {
        assert_eq!(normalize_disk_alert_status("注意"), Some("warning"));
        assert_eq!(normalize_disk_alert_status("異常"), Some("critical"));
        assert_eq!(normalize_disk_alert_status("Pred Fail"), Some("failing"));
        assert_eq!(normalize_disk_alert_status("未知"), None);
    }
}

/// 全局 API Client 實例
pub static API_CLIENT: OnceLock<ApiClient> = OnceLock::new();
static HARDWARE_IDENTITY_REPORT_RUNNING: AtomicBool = AtomicBool::new(false);

/// API Client
pub struct ApiClient {
    #[cfg(feature = "win7-lab")]
    notification_fixture_url: Option<String>,
    /// HTTP Client
    pub(super) client: reqwest::Client,
    /// Session 管理器
    session: Arc<SessionManager>,
}

impl ApiClient {
    #[cfg(feature = "win7-compat")]
    pub(crate) fn win7_preview_headers(&self) -> HeaderMap {
        let mut headers = self.build_headers();
        if let Some(cookie) = headers.get_mut(COOKIE) { cookie.set_sensitive(true); }
        headers
    }
    /// 創建新的 API Client
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .use_rustls_tls()
            .cookie_store(!crate::service_host::managed())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(30))
            .pool_idle_timeout(Duration::from_secs(90))
            .build()
            .expect("Failed to create HTTP client");

        Self {
            #[cfg(feature = "win7-lab")]
            notification_fixture_url: None,
            client,
            session: Arc::new(SessionManager::new()),
        }
    }

    #[cfg(feature = "win7-lab")]
    pub(crate) fn notification_fixture(address: std::net::SocketAddr, path: std::path::PathBuf) -> Self {
        assert!(address.ip().is_loopback());
        Self { notification_fixture_url: Some(format!("http://{address}")),
            client: reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(5)).build().unwrap(),
            session: Arc::new(SessionManager::empty_fixture(path)) }
    }

    fn notification_base_url(&self) -> &str {
        #[cfg(feature = "win7-lab")]
        if let Some(url) = &self.notification_fixture_url { return url; }
        API_BASE_URL
    }

    /// 構建帶有 session cookie 的請求 headers
    pub(super) fn build_headers(&self) -> HeaderMap {
        let mut headers = HeaderMap::new();

        if let Some(cookie) = self.session.get_cookie() {
            if let Ok(value) = HeaderValue::from_str(&cookie) {
                headers.insert(COOKIE, value);
            }
        }

        headers
    }

    /// 發送登入請求
    pub async fn login(
        &self,
        username: &str,
        password: &str,
        remember_me: bool,
    ) -> Result<LoginResponse, ApiError> {
        let login_started = std::time::Instant::now();
        // 登入關鍵路徑禁止 WMI、SMART、PowerShell 與外部 IP。完整硬體資訊在
        // session 建立後背景補報，避免問題設備每次登入固定卡 10-12 秒。
        let sys_info = SystemInfo::collect_dashboard_basic_cached();

        // device_id 是資產與 MQTT 的 canonical identity。歷史欄位 cpu_id 也送
        // 同一個穩定 UUID，不再讓登入或設備配對依賴 WMI/主機板序號。
        let device_id = self.session.get_or_create_device_id();

        // 設備名稱：主機名稱 + 作業系統
        // 關閉資料回報時不送電腦名稱，只送作業系統。
        let device_name = if crate::privacy_setting::inventory_reporting_enabled() {
            format!("{} ({})", sys_info.hostname, sys_info.os)
        } else {
            format!("未回報名稱 ({})", sys_info.os)
        };

        let response = self
            .client
            .post(format!("{}/login", API_BASE_URL))
            .form(&[
                ("username", username),
                ("password", password),
                ("remember_me", &remember_me.to_string()),
                ("device_type", "desktop"),
                ("device_id", &device_id),
                ("device_name", &device_name),
                ("cpu_id", &device_id),
                ("os_info", &sys_info.os),
                ("client_version", env!("CARGO_PKG_VERSION")),
            ])
            .send()
            .await
            .map_err(|e| ApiError::Network(e.to_string()))?;

        crate::app_log::log(&format!(
            "Login HTTP response received: elapsed_ms={}",
            login_started.elapsed().as_millis()
        ));

        let status = response.status();

        // 提取 Set-Cookie header 中的 session cookie
        let session_cookie =
            response
                .headers()
                .get_all(SET_COOKIE)
                .iter()
                .find_map(|cookie_value| {
                    let cookie_str = cookie_value.to_str().ok()?;
                    // 查找 eis-session cookie
                    if cookie_str.starts_with("eis-session=") {
                        // 提取 cookie 值（去掉屬性部分）
                        Some(cookie_str.split(';').next()?.to_string())
                    } else {
                        None
                    }
                });

        let response_text = response
            .text()
            .await
            .map_err(|e| ApiError::Parse(e.to_string()))?;

        if status.is_success() {
            let login_resp: LoginResponse =
                serde_json::from_str(&response_text).map_err(|e| ApiError::Parse(e.to_string()))?;

            if login_resp.success {
                // 保存實際的 session cookie
                if let Some(cookie) = session_cookie {
                    if let Err(error) = self.session.save_session(
                        cookie,
                        login_resp.name.clone(),
                        device_id.clone(),
                        remember_me,
                    ) {
                        crate::app_log::log(&format!("session persistence failed: {error}"));
                    }
                }

                // 保存 MQTT 連線資訊並啟動連線
                if let Some(ref mqtt_info) = login_resp.mqtt {
                    if let Err(error) = self.session.save_mqtt_info(
                        mqtt_info.token.clone(),
                        mqtt_info.host.clone(),
                        mqtt_info.port,
                    ) {
                        crate::app_log::log(&format!(
                            "MQTT credential persistence failed: {error}"
                        ));
                    }
                }

                Self::start_post_login_tasks();
            }

            Ok(login_resp)
        } else {
            let error_resp: LoginResponse =
                serde_json::from_str(&response_text).unwrap_or_else(|_| LoginResponse {
                    success: false,
                    message: None,
                    error: Some(format!("登入失敗 ({})", status)),
                    redirect: None,
                    name: None,
                    mqtt: None,
                });

            Ok(error_resp)
        }
    }

    fn start_post_login_tasks() {
        // MQTT 與硬體收集分開執行；任何一方卡住都不影響登入畫面切換。
        crate::background_runtime::spawn(async {
            let client = crate::api::API_CLIENT.get_or_init(crate::api::ApiClient::new);
            client.connect_mqtt_for_verified_session().await;
        });
    }

    fn start_hardware_identity_report(reason: &'static str) {
        if !crate::privacy_setting::inventory_reporting_enabled() {
            return;
        }
        let marker_path = crate::product_contract::local_data_dir()
            .join(crate::product_contract::STATE_DIR_NAME)
            .join(crate::product_contract::HARDWARE_IDENTITY_V2_MARKER);
        if marker_path.is_file() || HARDWARE_IDENTITY_REPORT_RUNNING.swap(true, Ordering::SeqCst) {
            return;
        }

        crate::background_runtime::spawn(async move {
            let started = std::time::Instant::now();
            let collection = tokio::task::spawn_blocking(SystemInfo::collect);
            match tokio::time::timeout(Duration::from_secs(60), collection).await {
                Ok(Ok(info)) => {
                    crate::app_log::log(&format!(
                        "Hardware identity collection completed: reason={} elapsed_ms={}",
                        reason,
                        started.elapsed().as_millis()
                    ));
                    let client = crate::api::API_CLIENT.get_or_init(crate::api::ApiClient::new);
                    if let Err(error) = client.submit_hardware_report(&info).await {
                        crate::app_log::log(&format!("Hardware identity upload failed: {error:?}"));
                    } else {
                        if let Some(parent) = marker_path.parent() {
                            let _ = std::fs::create_dir_all(parent);
                        }
                        let _ = std::fs::write(&marker_path, env!("CARGO_PKG_VERSION"));
                        crate::app_log::log("Hardware identity upload completed");
                    }
                }
                Ok(Err(error)) => crate::app_log::log(&format!(
                    "Hardware identity collection task failed: {error:?}"
                )),
                Err(_) => {
                    crate::app_log::log("Hardware identity collection timed out after 60 seconds")
                }
            }
            HARDWARE_IDENTITY_REPORT_RUNNING.store(false, Ordering::SeqCst);
        });
    }

    /// 發送登出請求
    pub async fn logout(&self) -> Result<(), ApiError> {
        // 先斷開 MQTT 連線
        crate::mqtt::disconnect_mqtt().await;

        let headers = self.build_headers();

        // 發送登出請求到後端
        let _ = self
            .client
            .post(format!("{}/logout", API_BASE_URL))
            .headers(headers)
            .send()
            .await;

        // 清除本地 session
        self.session.clear().map_err(ApiError::Storage)?;

        Ok(())
    }

    /// 檢查是否已登入（僅檢查本地存儲）
    pub fn is_logged_in(&self) -> bool {
        self.session.has_valid_session()
    }

    /// 向後端驗證 session 是否仍然有效
    /// 檢查響應中的 authenticated 字段（而不是 HTTP 狀態碼）
    /// 如果驗證成功且後端返回新的 MQTT token，會自動保存
    pub async fn verify_session(&self) -> bool {
        // 先檢查本地是否有 session
        if !self.is_logged_in() {
            return false;
        }

        let mut headers = self.build_headers();
        headers.insert(
            reqwest::header::HeaderName::from_static("x-feiling-client-version"),
            HeaderValue::from_static(env!("CARGO_PKG_VERSION")),
        );

        match self
            .client
            .get(format!("{}/api/auth/status", API_BASE_URL))
            .headers(headers)
            .send()
            .await
        {
            Ok(response) => {
                // 後端總是返回 200，需要檢查 JSON 中的 authenticated 字段
                match response.text().await {
                    Ok(text) => {
                        if let Ok(auth_status) = serde_json::from_str::<AuthStatusResponse>(&text) {
                            if !auth_status.authenticated {
                                // Session 已失效（例如：設備被移除），清除本地資料
                                let _ = self.session.clear();
                                let _ = crate::mqtt::disconnect_mqtt().await;
                                return false;
                            }

                            // 如果後端返回了新的 MQTT token，保存它
                            if let Some(ref mqtt_info) = auth_status.mqtt {
                                if let Err(error) = self.session.save_mqtt_info(
                                    mqtt_info.token.clone(),
                                    mqtt_info.host.clone(),
                                    mqtt_info.port,
                                ) {
                                    crate::app_log::log(&format!(
                                        "MQTT credential refresh persistence failed: {error}"
                                    ));
                                }
                            }

                            return true;
                        }
                        crate::app_log::log("Session verification response could not be parsed");
                    }
                    Err(error) => crate::app_log::log(&format!(
                        "Session verification response read failed: {error}"
                    )),
                }
                // 解析失敗，假設 session 仍有效
                true
            }
            Err(error) => {
                // 網路錯誤，先假設 session 仍有效（避免斷網就登出）
                crate::app_log::log(&format!(
                    "Session verification request failed; retaining local session: {error}"
                ));
                true
            }
        }
    }

    /// 獲取當前用戶名稱
    pub fn get_user_name(&self) -> Option<String> {
        self.session.get_user_name()
    }

    /// 檢查是否有保存的 MQTT 資訊
    pub fn has_mqtt_info(&self) -> bool {
        self.session.get_mqtt_info().is_some()
    }

    /// 嘗試使用保存的憑證重新連接 MQTT（用於應用重啟）
    /// 會先調用 verify_session 獲取新的 MQTT token，確保 token 有效
    pub async fn try_reconnect_mqtt(&self) {
        if crate::service_host::managed_ui() { return; }
        crate::app_log::log("MQTT reconnect started: verifying session");
        // 先驗證 session 並獲取新的 MQTT token
        if !self.verify_session().await {
            crate::app_log::log("MQTT reconnect aborted: session invalid");
            return;
        }

        self.connect_mqtt_for_verified_session().await;
    }

    pub(crate) async fn connect_mqtt_for_verified_session(&self) {
        if crate::service_host::managed_ui() { return; }
        Self::start_hardware_identity_report("verified-session");

        // 使用新獲取的 token 連接
        if let Some((token, host, port, device_id)) = self.session.get_mqtt_info() {
            match crate::mqtt::try_connect_mqtt(&host, port, &device_id, &token).await {
                Ok(()) => crate::app_log::log("MQTT reconnect completed"),
                Err(e) => crate::app_log::log(&format!("MQTT reconnect failed: {e}")),
            }
        } else {
            crate::app_log::log("MQTT reconnect aborted: cached connection info missing");
        }
    }

    /// 獲取用戶通知列表
    pub async fn get_notifications(
        &self,
        include_read: bool,
    ) -> Result<NotificationsResponse, ApiError> {
        let headers = self.build_headers();
        let url = format!(
            "{}/api/notifications?include_read={}&limit=100",
            self.notification_base_url(), include_read
        );

        let response = self
            .client
            .get(&url)
            .headers(headers)
            .send()
            .await
            .map_err(|e| ApiError::Network(e.to_string()))?;

        if !response.status().is_success() {
            return Err(ApiError::Network(format!("HTTP {}", response.status())));
        }

        let text = response
            .text()
            .await
            .map_err(|e| ApiError::Parse(e.to_string()))?;

        serde_json::from_str(&text).map_err(|e| ApiError::Parse(e.to_string()))
    }

    /// 標記通知為已讀
    pub async fn mark_notification_as_read(&self, notification_id: &str) -> Result<(), ApiError> {
        let headers = self.build_headers();
        let url = format!(
            "{}/api/notifications/{}/read",
            self.notification_base_url(), notification_id
        );

        let response = self
            .client
            .patch(&url)
            .headers(headers)
            .send()
            .await
            .map_err(|e| ApiError::Network(e.to_string()))?;

        if !response.status().is_success() {
            return Err(ApiError::Network(format!("HTTP {}", response.status())));
        }

        Ok(())
    }

    /// 標記所有通知為已讀
    pub async fn mark_all_notifications_as_read(&self) -> Result<(), ApiError> {
        let headers = self.build_headers();
        let url = format!("{}/api/notifications/read-all", self.notification_base_url());

        let response = self
            .client
            .patch(&url)
            .headers(headers)
            .send()
            .await
            .map_err(|e| ApiError::Network(e.to_string()))?;

        if !response.status().is_success() {
            return Err(ApiError::Network(format!("HTTP {}", response.status())));
        }

        Ok(())
    }

    /// 刪除通知
    pub async fn delete_notification(&self, notification_id: &str) -> Result<(), ApiError> {
        let headers = self.build_headers();
        let url = format!("{}/api/notifications/{}", self.notification_base_url(), notification_id);

        let response = self
            .client
            .delete(&url)
            .headers(headers)
            .send()
            .await
            .map_err(|e| ApiError::Network(e.to_string()))?;

        if !response.status().is_success() {
            return Err(ApiError::Network(format!("HTTP {}", response.status())));
        }

        Ok(())
    }

    /// 獲取硬體收集配置
    pub async fn get_collection_config(&self) -> Result<CollectionConfig, ApiError> {
        let headers = self.build_headers();
        let url = format!("{}/api/collection-config", API_BASE_URL);

        let response = self
            .client
            .get(&url)
            .headers(headers)
            .send()
            .await
            .map_err(|e| ApiError::Network(e.to_string()))?;

        if !response.status().is_success() {
            return Err(ApiError::Network(format!("HTTP {}", response.status())));
        }

        let config_response: CollectionConfigResponse = response
            .json()
            .await
            .map_err(|e| ApiError::Parse(e.to_string()))?;

        Ok(config_response.config)
    }

    /// 發送設備心跳
    ///
    /// 定期呼叫此方法報告設備存活狀態
    /// 返回下次心跳的建議間隔（秒）
    pub async fn send_heartbeat(&self) -> Result<i32, ApiError> {
        let headers = self.build_headers();
        let url = format!("{}/api/device/heartbeat", API_BASE_URL);

        // 取得 device_id 供後端 fallback 查詢
        let device_id = self.session.get_or_create_device_id();

        let response = self
            .client
            .post(&url)
            .headers(headers)
            .json(&serde_json::json!({
                // 後端以 (user_id, device_id) fallback 定位設備；心跳不需要觸發 WMI。
                "cpu_id": "",
                "device_id": device_id,
                "client_version": env!("CARGO_PKG_VERSION")
            }))
            .send()
            .await
            .map_err(|e| ApiError::Network(e.to_string()))?;

        if !response.status().is_success() {
            return Err(ApiError::Network(format!("HTTP {}", response.status())));
        }

        let text = response
            .text()
            .await
            .map_err(|e| ApiError::Parse(e.to_string()))?;

        #[derive(serde::Deserialize)]
        struct HeartbeatResponse {
            success: bool,
            next_interval_sec: i32,
        }

        let resp: HeartbeatResponse =
            serde_json::from_str(&text).map_err(|e| ApiError::Parse(e.to_string()))?;

        if resp.success {
            Ok(resp.next_interval_sec)
        } else {
            Err(ApiError::Network("心跳失敗".to_string()))
        }
    }

    /// 獲取保存的 CPU ID（用於心跳）
    #[allow(dead_code)]
    pub fn get_cpu_id(&self) -> Option<String> {
        Some(crate::system_info::SystemInfo::get_cpu_id())
    }

    /// 提交硬體報告
    pub async fn submit_hardware_report(
        &self,
        report: &crate::system_info::SystemInfo,
    ) -> Result<(), ApiError> {
        self.submit_hardware_report_for_request(report, None).await
    }

    pub async fn submit_hardware_report_for_request(
        &self,
        report: &crate::system_info::SystemInfo,
        request_id: Option<&str>,
    ) -> Result<(), ApiError> {
        let url = format!("{}/api/device/hardware-report", API_BASE_URL);

        // 轉換網卡資訊
        let mut network_interfaces: Vec<serde_json::Value> = report
            .mac_addresses
            .iter()
            .map(|mac| {
                serde_json::json!({
                    "name": mac.interface,
                    "mac": mac.mac,
                    "ip": ""
                })
            })
            .collect();

        if !report.network_interfaces.is_empty() {
            network_interfaces = report
                .network_interfaces
                .iter()
                .map(|nic| {
                    let value = serde_json::json!(nic);
                    #[cfg(feature = "win7-compat")]
                    let value = {
                        let mut value = value;
                        // Production validates link sources. Preserve adapter identity
                        // without mislabelling WMI as the modern NetAdapter collector.
                        if nic.link.source == "windows_wmi_legacy" {
                            value.as_object_mut().unwrap().remove("link");
                        }
                        value
                    };
                    value
                })
                .collect();
        }

        // 轉換硬碟資訊（包含可用空間 available_gb）
        let disks: Vec<serde_json::Value> = report
            .disks
            .iter()
            .map(|disk| {
                let mut health_diagnostics=disk.health_diagnostics.clone();
                if health_diagnostics.is_object() {
                    health_diagnostics["collection_context"]=serde_json::json!(if request_id.is_some() { "requested_hardware" } else { "scheduled_hardware" });
                }
                serde_json::json!({
                    "name": disk.name,
                    "model": disk.model,
                    "serial": disk.serial_number,
                    "size_gb": disk.total_gb,
                    "available_gb": disk.available_gb,
                    "disk_type": disk.disk_type,
                    "smart_status": disk.smart_status,
                    "health_diagnostics":health_diagnostics
                })
            })
            .collect();

        // 解析 OS 版本
        let os_parts: Vec<&str> = report.os.splitn(2, ' ').collect();
        let os_name = os_parts.first().unwrap_or(&"").to_string();
        let os_version = os_parts.get(1).unwrap_or(&"").to_string();

        let body = serde_json::json!({
            "cpu_id": report.cpu_id,
            "request_id": request_id,
            "collected_at": report.collected_at,
            "client_version": env!("CARGO_PKG_VERSION"),
            "cpu_model": report.cpu_model,
            "cpu_cores": report.cpu_cores,
            "hostname": report.hostname,
            "os_name": os_name,
            "os_version": os_version,
            "memory_total_gb": report.memory_gb,
            "memory_total_slots": report.memory_total_slots,
            "memory_used_slots": report.memory_used_slots,
            "motherboard_vendor": report.motherboard_vendor,
            "motherboard_model": report.motherboard_model,
            "motherboard_serial": report.motherboard_id,
            "network_interfaces": network_interfaces,
            "disks": disks,
            "graphics_card": report.graphics_card,
            "internal_ip": report.internal_ip,
            "external_ip": report.external_ip
        });

        self.post_json_with_retry(
            &url,
            &body,
            "hardware-report",
            report.collection_owner.as_deref(),
        )
        .await
    }

    /// 提交硬碟健康警報
    pub async fn submit_disk_alert(
        &self,
        cpu_id: &str,
        disk_name: &str,
        disk_model: &str,
        smart_status: &str,
        smart_details: Option<serde_json::Value>,
        collection_owner: Option<&str>,
    ) -> Result<(), ApiError> {
        let url = format!("{}/api/device/disk-alert", API_BASE_URL);

        let normalized_status = match normalize_disk_alert_status(smart_status) {
            Some(status) => status,
            None => {
                return Err(ApiError::Parse(format!(
                    "unsupported SMART alert status: {}",
                    smart_status.trim()
                )))
            }
        };

        // 舊資料模型尚無實體序號；名稱與型號可避免同一設備的多顆異常磁碟互相覆蓋。
        let disk_identity = smart_details.as_ref().and_then(|v| v["serial_number"].as_str())
            .and_then(crate::wmi_native::normalize_hardware_identifier)
            .unwrap_or_else(|| format!("{}|{}", disk_name.trim(), disk_model.trim()));

        let body = serde_json::json!({
            "cpu_id": cpu_id,
            "disk_name": disk_name,
            "disk_model": disk_model,
            "disk_serial": disk_identity,
            "smart_status": normalized_status,
            "smart_details": smart_details.unwrap_or(serde_json::json!({}))
        });

        self.post_json_with_retry(&url, &body, "disk-alert", collection_owner)
            .await
    }

    /// 上傳軟體清單
    pub async fn upload_software_list(
        &self,
        software_list: crate::software_info::SoftwareList,
    ) -> Result<(), ApiError> {
        self.upload_software_list_for_request(software_list, None)
            .await
    }

    pub async fn upload_software_list_for_request(
        &self,
        software_list: crate::software_info::SoftwareList,
        request_id: Option<&str>,
    ) -> Result<(), ApiError> {
        let url = format!("{}/api/device/software-list", API_BASE_URL);

        let body = serde_json::json!({
            // 後端會以登入 session 的 (user_id, device_id) 解析正式 cpu_id。
            "cpu_id": "",
            "request_id": request_id,
            "collected_at": software_list.collected_at,
            "os_type": software_list.os_type,
            "software": software_list.software,
            "total_count": software_list.total_count
        });

        self.post_json_with_retry(
            &url,
            &body,
            "software-list",
            software_list.collection_owner.as_deref(),
        )
        .await
    }

    pub async fn report_collection_status(
        &self,
        request_id: &str,
        status: &str,
        error_message: Option<&str>,
    ) -> Result<(), ApiError> {
        let url = format!("{}/api/device/collection-status", API_BASE_URL);
        let response = self
            .client
            .post(url)
            .headers(self.build_headers())
            .json(&serde_json::json!({
                "request_id": request_id,
                "status": status,
                "error_message": error_message,
                "client_version": env!("CARGO_PKG_VERSION")
            }))
            .send()
            .await
            .map_err(|e| ApiError::Network(e.to_string()))?;
        if response.status().is_success() {
            Ok(())
        } else {
            Err(ApiError::Network(format!("HTTP {}", response.status())))
        }
    }

    pub async fn flush_upload_outbox(&self) {
        static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let Ok(_guard) = LOCK.try_lock() else { return; };
        if !crate::privacy_setting::inventory_reporting_enabled() {
            crate::privacy_setting::discard_pending_uploads();
            return;
        }
        let started = std::time::Instant::now();
        let Some(owner) = self.network_owner() else {
            return;
        };
        let pending = crate::outbox::load();
        let retained = pending
            .iter()
            .filter(|entry| !crate::outbox::eligible(entry, &owner, API_BASE_URL))
            .count();
        if retained > 0 {
            crate::app_log::log(&format!("outbox entries retained without upload: count={retained}; identity or endpoint could not be verified"));
        }
        // Retain legacy/foreign entries without sending them under a new session.
        for entry in pending
            .into_iter()
            .filter(|entry| crate::outbox::eligible(entry, &owner, API_BASE_URL))
            .filter(|entry| crate::outbox::ready(entry, chrono::Utc::now()))
            .take(20)
        {
            if started.elapsed() >= Duration::from_secs(90) || self.network_owner().as_deref() != Some(&owner) {
                break;
            }
            match self
                .post_json_with_retry_inner(
                    &entry.url,
                    &entry.body,
                    &entry.operation,
                    false,
                    &owner,
                )
                .await
            {
                Ok(()) => {
                    crate::outbox::remove(&entry.id);
                    crate::app_log::log(&format!("outbox upload completed: id={}", entry.id));
                }
                Err(error) => {
                    crate::app_log::log(&format!(
                        "outbox upload retained: id={} error={error}",
                        entry.id
                    ));
                    let status = match error { ApiError::UploadStatus(code) => Some(code), _ => None };
                    match crate::outbox::failure_action(status) {
                        crate::outbox::FailureAction::Stop => break,
                        crate::outbox::FailureAction::Quarantine => {
                            if let Err(e) = crate::outbox::quarantine(&entry) {
                                crate::app_log::log(&format!("outbox quarantine failed: {e}"));
                                crate::outbox::increment_attempts(entry);
                            }
                        }
                        crate::outbox::FailureAction::RetryLater => crate::outbox::increment_attempts(entry),
                    }
                }
            }
        }
    }

    async fn post_json_with_retry(
        &self,
        url: &str,
        body: &serde_json::Value,
        operation: &str,
        collection_owner: Option<&str>,
    ) -> Result<(), ApiError> {
        let owner =
            collection_owner.ok_or_else(|| ApiError::Network("upload owner unavailable".into()))?;
        self.post_json_with_retry_inner(url, body, operation, true, owner)
            .await
    }

    async fn post_json_with_retry_inner(
        &self,
        url: &str,
        body: &serde_json::Value,
        operation: &str,
        enqueue_on_failure: bool,
        owner: &str,
    ) -> Result<(), ApiError> {
        const ATTEMPTS: u32 = 3;
        // Every inventory upload (hardware report, software list, disk alert) passes through here.
        if !crate::privacy_setting::inventory_reporting_enabled() {
            return Err(ApiError::Network("inventory reporting is turned off on this computer".into()));
        }
        let mut last_error = "request not attempted".to_string();
        let mut last_status = None;

        for attempt in 1..=ATTEMPTS {
            last_status = None;
            let headers = self.build_headers();
            if !self.upload_headers_match_owner(&headers, owner) {
                last_error = "upload owner changed".into();
                break;
            }
            match self
                .client
                .post(url)
                .headers(headers)
                .json(body)
                .send()
                .await
            {
                Ok(response) if response.status().is_success() => {
                    if operation == "hardware-report" {
                        let confirmed = response.json::<serde_json::Value>().await
                            .ok().is_some_and(|v| v["success"] == true);
                        if !confirmed {
                            last_error = "hardware receipt acknowledgement missing".into();
                            break;
                        }
                        crate::collection_schedule::record_ack(owner, body);
                    }
                    crate::app_log::log(&format!(
                        "{operation} upload completed: attempt={attempt}"
                    ));
                    return Ok(());
                }
                Ok(response) => {
                    let status = response.status();
                    last_status = Some(status.as_u16());
                    last_error = format!("HTTP {status}");
                    if status.is_client_error() && status != reqwest::StatusCode::TOO_MANY_REQUESTS
                        && status != reqwest::StatusCode::REQUEST_TIMEOUT
                    {
                        break;
                    }
                }
                Err(error) => last_error = error.to_string(),
            }

            crate::app_log::log(&format!(
                "{operation} upload attempt failed: attempt={attempt}/{ATTEMPTS} error={last_error}"
            ));
            if attempt < ATTEMPTS {
                tokio::time::sleep(Duration::from_secs(attempt as u64)).await;
            }
        }

        if enqueue_on_failure {
            match crate::outbox::enqueue(owner, url, operation, body) {
                Ok(id) => crate::app_log::log(&format!("{operation} saved to outbox: id={id}")),
                Err(error) => {
                    crate::app_log::log(&format!("{operation} outbox save failed: {error}"))
                }
            }
        }
        Err(last_status.map(ApiError::UploadStatus).unwrap_or(ApiError::Network(last_error)))
    }

    /// 獲取客戶合約狀態
    pub async fn get_customer_contract_status(
        &self,
    ) -> Result<CustomerContractStatusResponse, ApiError> {
        let headers = self.build_headers();

        let response = self
            .client
            .get(format!("{}/api/customer/contract-status", API_BASE_URL))
            .headers(headers)
            .send()
            .await
            .map_err(|e| ApiError::Network(e.to_string()))?;

        if !response.status().is_success() {
            return Err(ApiError::Network(format!("HTTP {}", response.status())));
        }

        let data: CustomerContractStatusResponse = response
            .json()
            .await
            .map_err(|e| ApiError::Parse(e.to_string()))?;

        Ok(data)
    }
}

impl Default for ApiClient {
    fn default() -> Self {
        Self::new()
    }
}

/// 登入響應
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoginResponse {
    pub success: bool,
    pub message: Option<String>,
    pub error: Option<String>,
    pub redirect: Option<String>,
    pub name: Option<String>,
    /// MQTT 連線資訊
    pub mqtt: Option<MqttInfo>,
}

/// 認證狀態響應
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthStatusResponse {
    pub authenticated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    /// MQTT 連線資訊（驗證成功時返回）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mqtt: Option<MqttInfo>,
}

/// MQTT 連線資訊
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MqttInfo {
    /// MQTT Token
    pub token: String,
    /// MQTT Broker 主機
    pub host: String,
    /// MQTT Broker 連接埠
    pub port: u16,
}

/// 通知列表響應
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationsResponse {
    pub notifications: Vec<NotificationItem>,
}

/// 通知項目
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationItem {
    pub notification_id: String,
    pub title: String,
    pub content: String,
    pub notification_type: String,
    pub created_at: String,
    pub is_read: bool,
}

/// 硬體收集配置響應
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollectionConfigResponse {
    pub success: bool,
    pub config: CollectionConfig,
}

/// 硬體收集配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollectionConfig {
    pub id: i32,
    pub config_name: String,
    pub collection_mode: String,
    pub interval_days: Option<i32>,
    pub interval_hours: Option<i32>,
    pub monthly_dates: Option<Vec<i32>>,
    pub monthly_hour: Option<i32>,
    pub scheduled_times: Option<serde_json::Value>,
    pub is_enabled: bool,
    pub use_hash_distribution: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// 客戶合約狀態響應
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomerContractStatusResponse {
    pub user_id: String,
    pub username: String,
    pub has_active_contract: bool,
    pub bindings: Vec<CustomerBindingInfo>,
}

/// 客戶綁定資訊
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomerBindingInfo {
    pub binding_id: i32,
    pub address_id: String,
    pub company_name: String,
    pub city_name: Option<String>,
    pub district_name: Option<String>,
    pub address: Option<String>,
    pub binding_status: String,
    pub contract_status: String,
    pub contract_end_date: Option<String>,
    pub responsible_engineer_name: Option<String>,
}

/// API 錯誤
#[derive(Debug, Clone)]
pub enum ApiError {
    UploadStatus(u16),
    /// 網路錯誤
    Network(String),
    /// 解析錯誤
    Parse(String),
    /// 儲存錯誤
    Storage(String),
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::UploadStatus(code) => write!(f, "HTTP {code}"),
            ApiError::Network(msg) => write!(f, "網路錯誤: {}", msg),
            ApiError::Parse(msg) => write!(f, "解析錯誤: {}", msg),
            ApiError::Storage(msg) => write!(f, "儲存錯誤: {}", msg),
        }
    }
}
