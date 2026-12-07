//! 全局通知狀態管理
//!
//! 管理未讀通知數量，供 Sidebar 和其他組件使用

use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::OnceLock;
use tokio::sync::broadcast;

/// Debug 日誌函數（no-op）
#[allow(dead_code)]
pub fn debug_log(msg: &str) {
    let _ = msg;
}

/// 全局未讀通知計數器
static UNREAD_COUNT: OnceLock<AtomicI64> = OnceLock::new();

/// 通知更新廣播發送器（使用 broadcast 支持多個訂閱者）
static NOTIFICATION_SENDER: OnceLock<broadcast::Sender<NotificationEvent>> = OnceLock::new();

/// MQTT 監聽器是否已啟動
static MQTT_LISTENER_STARTED: AtomicBool = AtomicBool::new(false);

/// 通知事件類型
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum NotificationEvent {
    /// 收到新通知
    NewNotification { title: String, message: String },
    /// 未讀數量變更
    UnreadCountChanged(i64),
    /// 強制登出
    ForceLogout { reason: String },
}

/// 初始化通知廣播通道
pub fn init_notification_channel() -> broadcast::Receiver<NotificationEvent> {
    let sender = NOTIFICATION_SENDER.get_or_init(|| {
        let (tx, _rx) = broadcast::channel(100);
        tx
    });
    sender.subscribe()
}

/// 獲取通知事件訂閱器
pub fn subscribe_notifications() -> Option<broadcast::Receiver<NotificationEvent>> {
    NOTIFICATION_SENDER.get().map(|s| s.subscribe())
}

/// 發送通知事件
pub fn send_event(event: NotificationEvent) {
    if crate::service_host::is_service() {
        static EVENT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = EVENT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut events = service_events();
        events.push((uuid::Uuid::new_v4().to_string(), event.clone()));
        if events.len() > 64 { events.drain(..events.len()-64); }
        let path = crate::product_contract::local_data_dir().join("service-events.json");
        let result = (|| -> Result<(), Box<dyn std::error::Error>> {
            use std::io::Write;
            let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
            tmp.write_all(&serde_json::to_vec(&events)?)?;
            tmp.persist(path)?;
            Ok(())
        })();
        if let Err(error) = result { crate::app_log::log(&format!("Service event persistence failed: {error}")); }
    }
    if let Some(sender) = NOTIFICATION_SENDER.get() {
        let _ = sender.send(event);
    }
}

pub fn service_events() -> Vec<(String, NotificationEvent)> {
    std::fs::read(crate::product_contract::local_data_dir().join("service-events.json"))
        .ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// 檢查 MQTT 監聽器是否已啟動
pub fn is_mqtt_listener_started() -> bool {
    MQTT_LISTENER_STARTED.load(Ordering::SeqCst)
}

/// 標記 MQTT 監聽器已啟動
pub fn set_mqtt_listener_started() {
    MQTT_LISTENER_STARTED.store(true, Ordering::SeqCst);
}

/// 獲取未讀通知計數器實例
fn get_counter() -> &'static AtomicI64 {
    UNREAD_COUNT.get_or_init(|| AtomicI64::new(0))
}

/// 獲取當前未讀通知數量
pub fn get_unread_count() -> i64 {
    get_counter().load(Ordering::SeqCst)
}

/// 設置未讀通知數量
pub fn set_unread_count(count: i64) {
    get_counter().store(count, Ordering::SeqCst);
    send_event(NotificationEvent::UnreadCountChanged(count));
}

/// 增加未讀通知數量
pub fn increment_unread_count() {
    let new_count = get_counter().fetch_add(1, Ordering::SeqCst) + 1;
    send_event(NotificationEvent::UnreadCountChanged(new_count));
}

/// 減少未讀通知數量
pub fn decrement_unread_count() {
    let counter = get_counter();
    let current = counter.load(Ordering::SeqCst);
    if current > 0 {
        let new_count = counter.fetch_sub(1, Ordering::SeqCst) - 1;
        send_event(NotificationEvent::UnreadCountChanged(new_count));
    }
}

/// 清空未讀通知數量
pub fn clear_unread_count() {
    get_counter().store(0, Ordering::SeqCst);
    send_event(NotificationEvent::UnreadCountChanged(0));
}

/// 顯示系統原生通知（在獨立線程執行以避免阻塞）
pub fn show_native_notification(title: &str, body: &str) {
    if crate::service_host::is_service() { return; }
    let title = title.to_string();
    let body = body.to_string();

    // 在獨立線程中顯示通知，避免阻塞 UI
    std::thread::spawn(move || {
        #[cfg(target_os = "macos")]
        {
            use mac_notification_sys::{send_notification, set_application};

            // 直接使用我們在 Info.plist 中定義的 bundle identifier
            let bundle = "com.feiling.customer-desktop-client".to_string();

            // 設置應用程式
            if set_application(&bundle).is_ok() {
                // 發送通知
                let _ = send_notification(&title, None, &body, None);
            }
        }

        #[cfg(all(target_os = "windows", not(feature = "win7-compat")))]
        {
            // 使用Windows原生Toast API
            use windows::{
                Data::Xml::Dom::XmlDocument,
                UI::Notifications::{
                    ToastNotification, ToastNotificationManager, ToastTemplateType,
                },
            };

            let _ = (|| -> windows::core::Result<()> {
                // 獲取模板
                let _template =
                    ToastNotificationManager::GetTemplateContent(ToastTemplateType::ToastText02)?;

                // 創建XML文檔
                let xml_doc = XmlDocument::new()?;

                // 構建XML內容，設置應用程式顯示名稱
                let toast_xml = format!(
                    r#"<toast launch="app-defined-string">
                        <visual>
                            <binding template="ToastText02">
                                <text id="1">{}</text>
                                <text id="2">{}</text>
                            </binding>
                        </visual>
                    </toast>"#,
                    title
                        .replace("&", "&amp;")
                        .replace("<", "&lt;")
                        .replace(">", "&gt;"),
                    body.replace("&", "&amp;")
                        .replace("<", "&lt;")
                        .replace(">", "&gt;")
                );

                xml_doc.LoadXml(&toast_xml.into())?;

                // 創建通知
                let toast = ToastNotification::CreateToastNotification(&xml_doc)?;

                let notifier = ToastNotificationManager::CreateToastNotifierWithId(
                    &crate::product_contract::PRODUCT_DISPLAY_NAME.into(),
                )?;
                notifier.Show(&toast)?;

                Ok(())
            })();
        }

        #[cfg(all(target_os = "windows", feature = "win7-compat"))]
        {
            let _ = (&title, &body);
            crate::app_log::log("Win7 lab: desktop toast unavailable; in-app notifications retained");
        }

        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            // Linux 或其他系統
            let _ = notify_rust::Notification::new()
                .summary(&title)
                .body(&body)
                .appname(crate::product_contract::PRODUCT_DISPLAY_NAME)
                .timeout(notify_rust::Timeout::Milliseconds(5000))
                .show();
        }
    });
}
