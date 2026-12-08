//! MQTT 客戶端模組
//!
//! 處理與 MQTT Broker 的連線，接收來自後端的推播訊息

use rumqttc::{AsyncClient, Event, MqttOptions, Packet, QoS, SubscribeReasonCode, Transport};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::sync::{mpsc, Mutex, RwLock};

/// 全局 MQTT 客戶端實例
pub static MQTT_CLIENT: OnceLock<MqttClient> = OnceLock::new();

/// Set when the broker certificate was rejected because no trusted root for it is installed.
static BROKER_ROOT_MISSING: AtomicBool = AtomicBool::new(false);

/// Let's Encrypt's two roots (ISRG Root X1, valid to 2035-06-04, and ISRG Root X2, valid to 2040-09-17), DER.
/// The broker's certificate chains to them. They are trusted in addition to the roots the operating system
/// has installed, so a machine whose root store has not received them yet, and that cannot reach the
/// vendor's root update service, still connects. If the broker ever moves to another CA these do nothing
/// and the operating system's roots decide, as before.
const BUILT_IN_BROKER_ROOTS: [(&str, &[u8]); 2] = [
    ("ISRG Root X1", include_bytes!("../shared/broker-roots/isrg-root-x1.der")),
    ("ISRG Root X2", include_bytes!("../shared/broker-roots/isrg-root-x2.der")),
];

fn built_in_broker_roots(roots: &mut rumqttc::tokio_rustls::rustls::RootCertStore) -> usize {
    use rumqttc::tokio_rustls::rustls::pki_types::CertificateDer;
    BUILT_IN_BROKER_ROOTS
        .iter()
        .filter(|(_, der)| roots.add(CertificateDer::from(der.to_vec())).is_ok())
        .count()
}

/// Full certificate verification against the installed roots plus the built-in broker roots.
fn broker_tls_transport() -> Transport {
    use rumqttc::tokio_rustls::rustls::{ClientConfig, RootCertStore};
    let mut roots = RootCertStore::empty();
    match rustls_native_certs::load_native_certs() {
        // A root the platform store holds but rustls cannot parse is skipped, not fatal.
        Ok(installed) => {
            roots.add_parsable_certificates(installed);
        }
        Err(e) => crate::app_log::log(&format!("MQTT could not read the installed root certificates: {e}")),
    }
    if built_in_broker_roots(&mut roots) != BUILT_IN_BROKER_ROOTS.len() {
        crate::app_log::log("MQTT built-in broker root certificate could not be loaded");
    }
    let config = ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    Transport::tls_with_config(config.into())
}

/// Windows installs many public roots only on demand, the first time Windows itself validates a chain
/// that needs them. The MQTT client validates with rustls against the roots already installed, which
/// never triggers that download, so on a machine that has not met the broker's CA yet every MQTT
/// connection fails with UnknownIssuer. One TLS handshake through the Windows stack fixes it for good.
#[cfg(target_os = "windows")]
async fn let_windows_install_broker_root(host: &str, port: u16) {
    let Ok(client) = reqwest::Client::builder().timeout(Duration::from_secs(8)).build() else { return };
    // Only the handshake matters; the broker does not speak HTTP and the request itself fails.
    let _ = client.get(format!("https://{host}:{port}/")).send().await;
    crate::app_log::log("MQTT broker root certificate was missing; asked Windows to validate the broker certificate");
}

/// MQTT 訊息類型（與後端對應）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload")]
pub enum MqttMessage {
    /// 通知訊息
    Notification(NotificationPayload),
    /// 版本更新通知
    VersionUpdate(VersionUpdatePayload),
    /// 請求設備資訊
    DeviceInfoRequest(DeviceInfoRequestPayload),
    /// 強制登出
    ForceLogout(ForceLogoutPayload),
    /// 收集硬體資訊命令
    CollectHardware(CollectHardwarePayload),
    /// 請求設備心跳
    RequestHeartbeat(RequestHeartbeatPayload),
    /// 收集軟體清單命令
    CollectSoftware(CollectSoftwarePayload),
    /// 自訂訊息
    Custom(serde_json::Value),
}

/// 通知訊息內容
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationPayload {
    pub title: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
}

/// 版本更新通知內容
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VersionUpdatePayload {
    pub version: String,
    pub download_url: String,
    pub release_notes: String,
    pub is_mandatory: bool,
}

/// 請求設備資訊內容
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceInfoRequestPayload {
    pub request_id: String,
    pub fields: Vec<String>,
}

/// 強制登出內容
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ForceLogoutPayload {
    pub reason: String,
}

/// 收集硬體資訊命令
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollectHardwarePayload {
    pub cpu_id: String,
    pub timestamp: String,
    #[serde(default)]
    pub request_id: Option<String>,
}

/// 請求心跳命令
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RequestHeartbeatPayload {
    pub cpu_id: String,
    pub timestamp: String,
}

/// 收集軟體清單命令
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollectSoftwarePayload {
    pub cpu_id: String,
    pub timestamp: String,
    #[serde(default)]
    pub request_id: Option<String>,
}

/// MQTT 客戶端
pub struct MqttClient {
    /// 內部客戶端
    client: RwLock<Option<AsyncClient>>,
    /// 設備 ID
    device_id: RwLock<Option<String>>,
    /// 是否已連線（使用 Arc 以便在 tokio::spawn 中共享）
    connected: Arc<AtomicBool>,
    /// 序列化 connect/disconnect，避免相同 client_id 的連線互相踢除
    connection_lock: Mutex<()>,
    /// 每次連線遞增；舊 event loop 不得修改新連線狀態
    generation: Arc<AtomicU64>,
    /// 訊息發送器（用於 EventLoop 發送訊息給 UI）
    message_sender: RwLock<mpsc::Sender<MqttMessage>>,
    /// 訊息接收器（用於 UI 訂閱）
    message_receiver: RwLock<Option<mpsc::Receiver<MqttMessage>>>,
}

impl MqttClient {
    /// 創建新的 MQTT 客戶端
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel(100);
        Self {
            client: RwLock::new(None),
            device_id: RwLock::new(None),
            connected: Arc::new(AtomicBool::new(false)),
            connection_lock: Mutex::new(()),
            generation: Arc::new(AtomicU64::new(0)),
            message_sender: RwLock::new(tx),
            message_receiver: RwLock::new(Some(rx)),
        }
    }

    /// 重置訊息通道（在重新連接前調用）
    async fn reset_message_channel(&self) -> mpsc::Sender<MqttMessage> {
        let (tx, rx) = mpsc::channel(100);
        {
            let mut sender_guard = self.message_sender.write().await;
            *sender_guard = tx.clone();
        }
        {
            let mut receiver_guard = self.message_receiver.write().await;
            *receiver_guard = Some(rx);
        }
        tx
    }

    /// 連接到 MQTT Broker
    pub async fn connect(
        &self,
        host: &str,
        port: u16,
        device_id: &str,
        token: &str,
    ) -> Result<(), MqttError> {
        let _connection_guard = self.connection_lock.lock().await;

        // watchdog 與登入流程可能同時要求重連；已有健康連線時直接沿用。
        if self.connected.load(Ordering::SeqCst) {
            crate::app_log::log("MQTT connect skipped: already connected");
            return Ok(());
        }

        #[cfg(target_os = "windows")]
        if port == 8883 && BROKER_ROOT_MISSING.swap(false, Ordering::SeqCst) {
            let_windows_install_broker_root(host, port).await;
        }

        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.connected.store(false, Ordering::SeqCst);

        // 清理前一個尚未完全退出的 client。generation 已先遞增，舊 event loop
        // 即使稍後才收到錯誤，也不能再把本次連線標成離線。
        if let Some(old_client) = self.client.write().await.take() {
            let _ = old_client.disconnect().await;
        }

        // 重置訊息通道，確保每次連接都有新的 sender/receiver
        let message_tx = self.reset_message_channel().await;

        // 配置 MQTT 連線選項
        let client_id = format!("feiling_desktop_{}", device_id);
        let mut mqtt_options = MqttOptions::new(&client_id, host, port);
        mqtt_options.set_keep_alive(Duration::from_secs(30));
        // Keep the MQTT session so QoS1 commands published during short disconnects
        // are delivered after the client reconnects with the same client_id.
        mqtt_options.set_clean_session(false);
        if port == 8883 {
            mqtt_options.set_transport(broker_tls_transport());
        }
        // 使用 device_id 作為 username，token 作為 password
        mqtt_options.set_credentials(device_id, token);

        let (client, mut eventloop) = AsyncClient::new(mqtt_options, 100);
        crate::app_log::log(&format!(
            "MQTT connecting: host={host} port={port} device_id={device_id} generation={generation}"
        ));

        // 保存客戶端和設備 ID
        {
            let mut client_guard = self.client.write().await;
            *client_guard = Some(client.clone());
        }
        {
            let mut device_id_guard = self.device_id.write().await;
            *device_id_guard = Some(device_id.to_string());
        }

        // 在背景啟動 EventLoop
        let connected_flag = Arc::clone(&self.connected);
        let generation_counter = Arc::clone(&self.generation);
        let subscriptions_ready = Arc::new(AtomicBool::new(false));
        let subscriptions_ready_for_loop = Arc::clone(&subscriptions_ready);
        let subscription_failed = Arc::new(AtomicBool::new(false));
        let subscription_failed_for_loop = Arc::clone(&subscription_failed);
        let message_tx_clone = message_tx.clone();
        let client_for_eventloop = client.clone();
        let device_id_for_sub = device_id.to_string();

        // 使用獨立 thread 來處理 MQTT EventLoop，確保 runtime 不會隨 connect() 呼叫者退出而被 drop
        std::thread::spawn(move || {
            let rt =
                tokio::runtime::Runtime::new().expect("Failed to create MQTT EventLoop runtime");
            rt.block_on(async move {
                let mut connection_established = false;
                let subscription_acks = AtomicUsize::new(0);

                loop {
                    if generation_counter.load(Ordering::SeqCst) != generation {
                        break;
                    }

                    match eventloop.poll().await {
                        Ok(Event::Incoming(Packet::ConnAck(connack))) => {
                            if generation_counter.load(Ordering::SeqCst) != generation {
                                break;
                            }
                            connection_established = true;
                            connected_flag.store(true, Ordering::SeqCst);
                            crate::app_log::log(&format!(
                                "MQTT ConnAck: generation={generation} session_present={}",
                                connack.session_present
                            ));

                            let device_topic = format!("device/{}/#", device_id_for_sub);
                            if let Err(e) = client_for_eventloop
                                .subscribe(&device_topic, QoS::AtLeastOnce)
                                .await
                            {
                                crate::app_log::log(&format!(
                                    "MQTT subscribe enqueue failed: topic={device_topic} error={e}"
                                ));
                            } else {
                                crate::app_log::log(&format!(
                                    "MQTT subscribe queued: topic={device_topic}"
                                ));
                            }
                            if let Err(e) = client_for_eventloop
                                .subscribe("broadcast/#", QoS::AtLeastOnce)
                                .await
                            {
                                crate::app_log::log(&format!(
                                    "MQTT subscribe enqueue failed: topic=broadcast/# error={e}"
                                ));
                            } else {
                                crate::app_log::log("MQTT subscribe queued: topic=broadcast/#");
                            }
                        }
                        Ok(Event::Incoming(Packet::SubAck(suback))) => {
                            if suback
                                .return_codes
                                .iter()
                                .any(|code| matches!(code, SubscribeReasonCode::Failure))
                            {
                                subscription_failed_for_loop.store(true, Ordering::SeqCst);
                                connected_flag.store(false, Ordering::SeqCst);
                                crate::app_log::log(&format!(
                                    "MQTT subscription rejected: generation={generation} ack={suback:?}"
                                ));
                                break;
                            }
                            let count = subscription_acks.fetch_add(1, Ordering::SeqCst) + 1;
                            crate::app_log::log(&format!(
                                "MQTT SubAck: generation={generation} count={count} ack={suback:?}"
                            ));
                            if count >= 2 {
                                subscriptions_ready_for_loop.store(true, Ordering::SeqCst);
                            }
                        }
                        Ok(Event::Incoming(Packet::Publish(publish))) => {
                            let payload = publish.payload.to_vec();
                            if let Ok(msg) = serde_json::from_slice::<MqttMessage>(&payload) {
                                let _ = message_tx_clone.send(msg).await;
                            }
                        }
                        Ok(Event::Incoming(Packet::Disconnect)) => {
                            if generation_counter.load(Ordering::SeqCst) == generation {
                                connected_flag.store(false, Ordering::SeqCst);
                            }
                            crate::app_log::log(&format!(
                                "MQTT broker disconnected: generation={generation}"
                            ));
                            break;
                        }
                        Ok(_) => {}
                        Err(e) => {
                            if generation_counter.load(Ordering::SeqCst) == generation {
                                connected_flag.store(false, Ordering::SeqCst);
                            }
                            if e.to_string().contains("UnknownIssuer") {
                                BROKER_ROOT_MISSING.store(true, Ordering::SeqCst);
                            }
                            crate::app_log::log(&format!(
                                "MQTT eventloop error: generation={generation} error={e}"
                            ));
                            break;
                        }
                    }
                }
                if connection_established {
                    crate::app_log::log(&format!(
                        "MQTT eventloop stopped: generation={generation}"
                    ));
                }
            }); // end rt.block_on
        }); // end std::thread::spawn

        // TLS proxy and EMQX HTTP authorization may take longer immediately
        // after a backend restart. Login is already complete in parallel, so
        // allow the MQTT handshake up to 30 seconds without blocking the UI.
        for _ in 0..300 {
            if subscription_failed.load(Ordering::SeqCst) {
                break;
            }
            if subscriptions_ready.load(Ordering::SeqCst) {
                crate::app_log::log(&format!(
                    "MQTT ready: generation={generation} subscriptions=2"
                ));
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }

        if !subscriptions_ready.load(Ordering::SeqCst) {
            if self.generation.load(Ordering::SeqCst) == generation {
                self.generation.fetch_add(1, Ordering::SeqCst);
                self.connected.store(false, Ordering::SeqCst);
                if let Some(client) = self.client.write().await.take() {
                    let _ = client.disconnect().await;
                }
            }
            if subscription_failed.load(Ordering::SeqCst) {
                return Err(MqttError::SubscribeError(
                    "broker 拒絕 device 或 broadcast topic 訂閱".to_string(),
                ));
            }
            crate::app_log::log(&format!(
                "MQTT connection timeout: host={host} port={port} generation={generation}"
            ));
            return Err(MqttError::ConnectionError("連線或訂閱確認超時".to_string()));
        }

        Ok(())
    }

    /// 斷開連線
    pub async fn disconnect(&self) {
        let _connection_guard = self.connection_lock.lock().await;
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.connected.store(false, Ordering::SeqCst);

        let mut client_guard = self.client.write().await;
        if let Some(client) = client_guard.take() {
            let _ = client.disconnect().await;
        }
        crate::app_log::log("MQTT disconnected by client");
    }

    /// 檢查是否已連線
    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }

    /// 取得訊息接收器（只能取一次）
    pub async fn take_message_receiver(&self) -> Option<mpsc::Receiver<MqttMessage>> {
        let mut receiver_guard = self.message_receiver.write().await;
        receiver_guard.take()
    }

    /// 發送設備資訊回應（用於回應後端的 DeviceInfoRequest）
    pub async fn send_device_info_response(
        &self,
        request_id: &str,
        info: serde_json::Value,
    ) -> Result<(), MqttError> {
        if !crate::privacy_setting::inventory_reporting_enabled() {
            return Err(MqttError::NotConnected);
        }
        let client_guard = self.client.read().await;
        let client = client_guard.as_ref().ok_or(MqttError::NotConnected)?;

        let device_id_guard = self.device_id.read().await;
        let device_id = device_id_guard.as_ref().ok_or(MqttError::NotConnected)?;

        let topic = format!("device/{}/response", device_id);
        let payload = serde_json::json!({
            "type": "DeviceInfoResponse",
            "payload": {
                "request_id": request_id,
                "info": info
            }
        });

        let payload_bytes = serde_json::to_vec(&payload)
            .map_err(|e| MqttError::SerializationError(e.to_string()))?;

        client
            .publish(&topic, QoS::AtLeastOnce, false, payload_bytes)
            .await
            .map_err(|e| MqttError::PublishError(e.to_string()))?;

        Ok(())
    }
}

impl Default for MqttClient {
    fn default() -> Self {
        Self::new()
    }
}

/// MQTT 錯誤類型
#[derive(Debug, Clone)]
pub enum MqttError {
    /// 未連線
    NotConnected,
    /// 連線錯誤
    ConnectionError(String),
    /// 訂閱錯誤
    SubscribeError(String),
    /// 發布錯誤
    PublishError(String),
    /// 序列化錯誤
    SerializationError(String),
}

impl std::fmt::Display for MqttError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MqttError::NotConnected => write!(f, "MQTT 未連線"),
            MqttError::ConnectionError(msg) => write!(f, "MQTT 連線錯誤: {}", msg),
            MqttError::SubscribeError(msg) => write!(f, "MQTT 訂閱錯誤: {}", msg),
            MqttError::PublishError(msg) => write!(f, "MQTT 發布錯誤: {}", msg),
            MqttError::SerializationError(msg) => write!(f, "MQTT 序列化錯誤: {}", msg),
        }
    }
}

/// 初始化全局 MQTT 客戶端
pub fn init_mqtt_client() -> &'static MqttClient {
    MQTT_CLIENT.get_or_init(MqttClient::new)
}

/// 嘗試使用保存的憑證連接 MQTT
pub async fn try_connect_mqtt(
    host: &str,
    port: u16,
    device_id: &str,
    token: &str,
) -> Result<(), MqttError> {
    let client = init_mqtt_client();
    client.connect(host, port, device_id, token).await
}

/// 斷開 MQTT 連線
pub async fn disconnect_mqtt() {
    if let Some(client) = MQTT_CLIENT.get() {
        client.disconnect().await;
    }
}

#[cfg(test)]
mod broker_root_tests {
    use super::*;
    use rumqttc::tokio_rustls::rustls::{ClientConfig, RootCertStore};

    #[test]
    fn both_built_in_broker_roots_load() {
        let mut roots = RootCertStore::empty();
        assert_eq!(built_in_broker_roots(&mut roots), 2);
        assert_eq!(roots.len(), 2);
    }

    /// Handshake with the production broker trusting ONLY the built-in roots (nothing from this machine's
    /// store). Opens a TLS connection and closes it; sends no MQTT packet. Run with `--ignored`.
    #[tokio::test]
    #[ignore]
    async fn production_broker_verifies_with_only_the_built_in_roots() {
        use rumqttc::tokio_rustls::rustls::pki_types::ServerName;
        let mut roots = RootCertStore::empty();
        assert_eq!(built_in_broker_roots(&mut roots), 2);
        let config = ClientConfig::builder().with_root_certificates(roots).with_no_client_auth();
        let connector = rumqttc::tokio_rustls::TlsConnector::from(Arc::new(config));
        let tcp = tokio::net::TcpStream::connect(("mqtt.feiling.com.tw", 8883)).await.expect("tcp");
        let name = ServerName::try_from("mqtt.feiling.com.tw").unwrap();
        connector.connect(name, tcp).await.expect("certificate verified with built-in roots only");

        // And a store with no roots at all must be refused, so the check above means something.
        let empty = ClientConfig::builder().with_root_certificates(RootCertStore::empty()).with_no_client_auth();
        let connector = rumqttc::tokio_rustls::TlsConnector::from(Arc::new(empty));
        let tcp = tokio::net::TcpStream::connect(("mqtt.feiling.com.tw", 8883)).await.expect("tcp");
        let name = ServerName::try_from("mqtt.feiling.com.tw").unwrap();
        let refused = connector.connect(name, tcp).await.expect_err("must be refused without roots");
        assert!(refused.to_string().contains("UnknownIssuer"), "{refused}");
    }
}
