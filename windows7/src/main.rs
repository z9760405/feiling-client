// 在 Windows 上隱藏控制台視窗（release 模式）
#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

// The dioxus prelude contains a ton of common items used in dioxus apps. It's a good idea to import wherever you
// need dioxus
use dioxus::prelude::*;
use std::sync::atomic::{AtomicBool, Ordering};

use components::TitleBar;
use views::{Dashboard, DeviceInfo, Login, Notifications, SoftwareList, Toolbox, Update};

mod api;
mod background_runtime;
/// API 模組 - 管理 HTTP Client 和 Session
pub mod config;

/// 輕量檔案日誌模組
pub mod app_log;

/// MQTT 客戶端模組
pub mod mqtt;

/// 失敗上傳的本機持久佇列
mod outbox;
mod collection_schedule;
// Identical copy of desktop/shared/update_signature.rs; keep the two the same.
mod update_signature;
#[cfg(feature = "win7-lab")]
mod win7_acceptance;
#[cfg(feature = "win7-lab")]
mod win7_notification_acceptance;
#[cfg(all(windows, feature = "win7-compat"))]
#[allow(dead_code)]
#[path = "../../shared/update_health.rs"]
mod update_health;
#[cfg(all(windows, feature = "win7-compat"))]
mod win7_update_health;

/// 通知狀態模組
pub mod notification_state;

/// 產品名稱與路徑契約
pub mod product_contract;
mod privacy_setting;

#[cfg(target_os = "macos")]
mod macos_disk;
/// 系統資訊模組
mod system_info;

/// 磁碟健康偵測模組（SMART IOCTL）
mod disk_health;

/// WMI 原生查詢模組（取代 PowerShell 子進程）
mod wmi_native;

/// 軟體清單收集模組
mod software_info;

static HARDWARE_COMMAND_RUNNING: AtomicBool = AtomicBool::new(false);
static SOFTWARE_COMMAND_RUNNING: AtomicBool = AtomicBool::new(false);

struct CollectionCommandGuard(&'static AtomicBool);

impl CollectionCommandGuard {
    fn try_acquire(flag: &'static AtomicBool) -> Option<Self> {
        flag.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .ok()
            .map(|_| Self(flag))
    }
}

impl Drop for CollectionCommandGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// 自動更新客戶端模組
pub mod updater_client;

/// Windows 系統工具模組
mod windows_tools;

/// 開機自動啟動模組（Task Scheduler）
mod autostart;
mod quiet_relaunch;

/// macOS 系統權限管理模組（通知授權、開機啟動）
#[cfg(target_os = "macos")]
pub mod macos_permissions;

/// 系統托盤模組
#[cfg(feature = "desktop")]
mod tray;

/// Define a views module that contains the UI for all Layouts and Routes for our app.
mod components;
mod views;

/// 全局未讀通知數量 Context
#[derive(Clone, Copy)]
pub struct UnreadCountContext {
    pub count: Signal<i64>,
}

/// The Route enum is used to define the structure of internal routes in our app. All route enums need to derive
/// the [`Routable`] trait, which provides the necessary methods for the router to work.
///
/// Each variant represents a different URL pattern that can be matched by the router. If that pattern is matched,
/// the components for that route will be rendered.
#[derive(Debug, Clone, Routable, PartialEq)]
#[rustfmt::skip]
enum Route {
    // 登入頁面
    #[route("/login")]
    Login {},

    // 主控制台（預設首頁，登入後）
    #[route("/")]
    Dashboard {},

    // 軟體更新頁面
    #[route("/update")]
    Update {},

    // 通知中心頁面
    #[route("/notifications")]
    Notifications {},

    // 軟體清單頁面
    #[route("/software")]
    SoftwareList {},

    // 工具箱頁面
    #[route("/toolbox")]
    Toolbox {},

    // 詳細資訊頁面
    #[route("/device-info")]
    DeviceInfo {},

}

// Runtime assets are shipped beside the executable. Keep these as stable URLs
// so cargo-based cross builds do not depend on dx asset post-processing.
const FAVICON: &str = "/assets/favicon.ico";

// 內嵌 CSS 內容（解決 Windows 交叉編譯路徑問題）
const MAIN_CSS_CONTENT: &str = include_str!("../assets/styling/main.css");

// Tailwind CSS：將 dark mode 媒體查詢替換為永遠生效的 @media all
// 這樣 dark: 類別不依賴系統顏色設定，而是永遠套用深色樣式
fn tailwind_css_forced_dark() -> &'static str {
    use std::sync::OnceLock;
    static FORCED: OnceLock<String> = OnceLock::new();
    FORCED.get_or_init(|| {
        #[cfg(feature = "win7-compat")]
        let css = include_str!("../assets/tailwind.win7.css");
        #[cfg(not(feature = "win7-compat"))]
        let css = include_str!("../assets/tailwind.css");
        css.replace("@media (prefers-color-scheme: dark)", "@media all")
    })
}

fn build_device_info_response(
    info: &system_info::SystemInfo,
    fields: &[String],
) -> serde_json::Value {
    let include_all = fields.is_empty();
    let include = |field: &str| include_all || fields.iter().any(|f| f.eq_ignore_ascii_case(field));
    let mut response = serde_json::Map::new();

    response.insert("status".to_string(), serde_json::json!("online"));
    response.insert(
        "collected_at".to_string(),
        serde_json::json!(chrono::Local::now().to_rfc3339()),
    );

    if include("cpu_id") {
        response.insert("cpu_id".to_string(), serde_json::json!(&info.cpu_id));
    }
    if include("hostname") {
        response.insert("hostname".to_string(), serde_json::json!(&info.hostname));
    }
    if include("os") {
        response.insert("os".to_string(), serde_json::json!(&info.os));
    }
    if include("cpu") || include("cpu_model") {
        response.insert("cpu_model".to_string(), serde_json::json!(&info.cpu_model));
        response.insert("cpu_cores".to_string(), serde_json::json!(info.cpu_cores));
    }
    if include("memory") {
        response.insert(
            "memory_total_gb".to_string(),
            serde_json::json!(info.memory_gb),
        );
        response.insert(
            "memory_total_slots".to_string(),
            serde_json::json!(info.memory_total_slots),
        );
        response.insert(
            "memory_used_slots".to_string(),
            serde_json::json!(info.memory_used_slots),
        );
    }
    if include("motherboard") {
        response.insert(
            "motherboard_vendor".to_string(),
            serde_json::json!(&info.motherboard_vendor),
        );
        response.insert(
            "motherboard_model".to_string(),
            serde_json::json!(&info.motherboard_model),
        );
        response.insert(
            "motherboard_serial".to_string(),
            serde_json::json!(&info.motherboard_id),
        );
    }
    if include("network") {
        response.insert(
            "mac_addresses".to_string(),
            serde_json::json!(&info.mac_addresses),
        );
        response.insert(
            "internal_ip".to_string(),
            serde_json::json!(&info.internal_ip),
        );
        response.insert(
            "external_ip".to_string(),
            serde_json::json!(&info.external_ip),
        );
    }
    if include("disks") {
        response.insert("disks".to_string(), serde_json::json!(&info.disks));
    }
    if include("graphics_card") {
        response.insert(
            "graphics_card".to_string(),
            serde_json::json!(&info.graphics_card),
        );
    }

    serde_json::Value::Object(response)
}

fn main() {
    #[cfg(feature = "win7-lab")]
    if std::env::var("COMPUTERNAME").unwrap_or_default() != "USER-PC" {
        eprintln!("Win7 lab build: execution allowed only on USER-PC");
        return;
    }
    #[cfg(feature = "win7-lab")]
    if std::env::args().any(|arg| arg == "--win7-channel-download") {
        let result = tokio::runtime::Runtime::new().unwrap().block_on(async {
            let info = updater_client::version::check_for_updates().await?
                .ok_or_else(|| updater_client::UpdateError::VersionParse("No newer isolated version".into()))?;
            let downloaded = updater_client::download::download_update(&info, None).await?;
            Ok::<_, updater_client::UpdateError>(serde_json::json!({"version":info.latest_version,"path":downloaded.file_path,"size":downloaded.file_size}))
        });
        let (body, code) = match result {
            Ok(value) => (value, 0),
            Err(error) => (serde_json::json!({"error":error.to_string()}), 1),
        };
        let out = crate::product_contract::local_data_dir().join("win7-channel-result.json");
        std::fs::write(out, serde_json::to_vec(&body).unwrap()).unwrap();
        std::process::exit(code);
    }
    // Test builds only: the whole route the update page takes when the user presses "update"
    // (check, download, verify, lock the state folder, start the updater), without the click.
    #[cfg(feature = "win7-lab")]
    if std::env::args().any(|arg| arg == "--win7-channel-update") {
        let result = tokio::runtime::Runtime::new().unwrap().block_on(async {
            let info = updater_client::version::check_for_updates().await?
                .ok_or_else(|| updater_client::UpdateError::VersionParse("No newer isolated version".into()))?;
            let downloaded = updater_client::download::download_update(&info, None).await?;
            updater_client::launcher::launch_updater(&downloaded.file_path, &info.latest_version)?;
            Ok::<_, updater_client::UpdateError>(serde_json::json!({"version":info.latest_version,"updater_launched":true}))
        });
        let (body, code) = match result {
            Ok(value) => (value, 0),
            Err(error) => (serde_json::json!({"error":error.to_string()}), 1),
        };
        let out = crate::product_contract::local_data_dir().join("win7-channel-result.json");
        std::fs::write(out, serde_json::to_vec(&body).unwrap()).unwrap();
        std::process::exit(code);
    }
    #[cfg(feature = "win7-lab")]
    if std::env::args().any(|arg| arg == "--win7-acceptance") {
        win7_acceptance::run();
        return;
    }
    #[cfg(feature = "win7-lab")]
    if std::env::args().any(|arg| arg == "--win7-notification-acceptance") {
        win7_notification_acceptance::run();
        return;
    }
    if service_host::dispatch() { return; }
    if service_host::managed_ui() { app_log::log("Managed desktop attached; collection owned by Windows service"); }
    // 確保開機自動啟動已註冊（Windows Task Scheduler + 清理舊 Registry）
    if !product_contract::isolated_test_profile() {
        autostart::ensure_autostart();
    }

    // 偵測開機靜默啟動旗標（由 Windows autorun 登錄值傳入）
    let hidden_flag = std::env::args().any(|a| a == "--hidden");

    // 單例保護：綁定本地 TCP port；若失敗表示另一個 instance 正在執行，直接退出
    // _single_instance_lock 持有 listener，直到程序結束才釋放（自動解鎖）
    let instance_port = if product_contract::isolated_test_profile() {
        0
    } else {
        47315
    };
    let _single_instance_lock =
        match std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, instance_port)) {
            Ok(listener) => listener,
            Err(_) => {
                // 已有一份在執行。使用者自己開的（不是開機啟動）就請那一份把視窗顯示出來，
                // 否則在它隱藏於系統匣時，點捷徑會看起來像沒反應。
                if !hidden_flag && instance_port != 0 {
                    let _ = std::net::TcpStream::connect_timeout(
                        &std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, instance_port)),
                        std::time::Duration::from_secs(2),
                    );
                }
                return;
            }
        };
    // 任何連進來的連線都只代表「請顯示視窗」；不讀取任何內容。
    if instance_port != 0 {
        if let Ok(listener) = _single_instance_lock.try_clone() {
            std::thread::spawn(move || {
                for connection in listener.incoming() {
                    if connection.is_ok() {
                        tray::SHOULD_OPEN_WINDOW.store(true, std::sync::atomic::Ordering::SeqCst);
                    }
                }
            });
        }
    }
    // 自動更新後由更新程式重新啟動時也不顯示視窗（見 quiet_relaunch）。放在單例保護之後，
    // 這樣被擋下的第二個程序不會把紀錄吃掉。
    let start_hidden = quiet_relaunch::take() || hidden_flag;

    // macOS：在任何 UI 初始化之前先隱藏 Dock 圖示
    // 這必須是第一件事，否則 Dock 圖示會短暫出現
    #[cfg(target_os = "macos")]
    {
        tray::macos_hide_dock_icon();
    }

    // 只在這裡啟動一次 session 驗證與 MQTT 重連。UI 不等待此背景流程。
    let client = api::API_CLIENT.get_or_init(api::ApiClient::new);
    if client.is_logged_in() {
        background_runtime::spawn(async {
            let client = api::API_CLIENT.get().unwrap();
            client.try_reconnect_mqtt().await;
        });
    }

    // 桌面版：配置視窗和系統托盤
    #[cfg(feature = "desktop")]
    {
        use dioxus::desktop::{Config, WindowBuilder, WindowCloseBehaviour};

        // 初始化系統托盤（在主線程，啟動 Dioxus 之前）
        let _tray_icon = tray::init_tray().expect("無法初始化系統托盤");

        // 載入window icon (從PNG檔案，跨平台相容性更好)
        let icon_bytes = include_bytes!("../icons/window-icon.png");
        let icon_image = image::load_from_memory(icon_bytes)
            .expect("無法載入icon圖片")
            .to_rgba8();
        let (icon_width, icon_height) = icon_image.dimensions();
        let icon_rgba = icon_image.into_raw();
        let window_icon =
            dioxus::desktop::tao::window::Icon::from_rgba(icon_rgba, icon_width, icon_height)
                .expect("無法建立window icon");

        #[cfg(all(target_os = "windows", feature = "win7-compat"))]
        let window_icon = {
            use dioxus::desktop::tao::platform::windows::IconExtWindows;
            dioxus::desktop::tao::window::Icon::from_resource(1, Some(dioxus::desktop::tao::dpi::PhysicalSize::new(32, 32)))
                .expect("Win7 embedded window icon resource is missing")
        };

        // WebView2 user data 目錄：放到 %LOCALAPPDATA%\FeilingClient\WebView2
        // 避免裝在 C:\Program Files\ 時因寫入權限不足而崩潰
        let webview_data_dir =
            product_contract::local_data_dir().join(product_contract::WEBVIEW_DIR_NAME);

        let window = WindowBuilder::new()
                    .with_title(product_contract::PRODUCT_DISPLAY_NAME)
                    .with_resizable(true)
                    .with_decorations(false) // 移除原生 title bar，改用自訂 TitleBar 元件
                    .with_inner_size(dioxus::desktop::tao::dpi::LogicalSize::new(1200.0, 800.0))
                    .with_maximized(false)
                    .with_visible(!start_hidden) // --hidden 參數時開機不顯示視窗
                    .with_window_icon(Some(window_icon.clone()));
        #[cfg(all(target_os = "windows", feature = "win7-compat"))]
        let window = {
            use dioxus::desktop::tao::platform::windows::WindowBuilderExtWindows;
            // Tao sets ICON_SMALL separately from the taskbar's ICON_BIG.
            window.with_taskbar_icon(Some(window_icon))
        };
        let config = Config::new()
            .with_window(window)
            // 關鍵：設置關閉按鈕行為為「隱藏視窗」而不是「關閉應用」
            // 這樣按叉叉時視窗會隱藏，應用程式繼續在背景執行
            .with_close_behaviour(WindowCloseBehaviour::WindowHides)
            // WebView2 user data 放到用戶可寫的目錄（解決 Program Files 權限問題）
            .with_data_directory(webview_data_dir)
            // 強制深色背景，消除載入前的白色閃屏（slate-900 = #0f172a）
            .with_background_color((15, 23, 42, 255));

        // 啟動應用
        dioxus::LaunchBuilder::desktop()
            .with_cfg(config)
            .launch(App);

        // 確保 _tray_icon 在整個程序執行期間都存在
        drop(_tray_icon);
    }

    // 非桌面版（Web/Mobile）
    #[cfg(not(feature = "desktop"))]
    dioxus::launch(App);
}

/// App is the main component of our app. Components are the building blocks of dioxus apps. Each component is a function
/// that takes some props and returns an Element. In this case, App takes no props because it is the root of our app.
///
/// Components should be annotated with `#[component]` to support props, better error messages, and autocomplete
#[component]
fn App() -> Element {
    #[cfg(all(windows, feature = "win7-compat"))]
    use_future(|| win7_update_health::confirm());
    // 創建全局未讀通知數量 signal
    let mut unread_count = use_signal(|| notification_state::get_unread_count());

    // 提供 context 給所有子組件
    use_context_provider(|| UnreadCountContext {
        count: unread_count,
    });

    // 初始化通知事件通道（必須在任何訂閱之前）
    let _init_receiver = notification_state::init_notification_channel();

    use_effect(move || {
        spawn(async move {
            let client = api::API_CLIENT.get_or_init(api::ApiClient::new);
            let mut logged_in = client.is_logged_in();
            let mut seen: std::collections::HashSet<String> = notification_state::service_events().into_iter().map(|e| e.0).collect();
            let mut refresh_at = std::time::Instant::now() - std::time::Duration::from_secs(30);
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                unread_count.set(notification_state::get_unread_count());
                if service_host::managed_ui() {
                    let events = notification_state::service_events();
                    for (id, event) in &events {
                        if !seen.contains(id) {
                            if let notification_state::NotificationEvent::NewNotification { title, message } = event {
                                notification_state::show_native_notification(title, message);
                            }
                            notification_state::send_event(event.clone());
                        }
                    }
                    seen = events.into_iter().map(|e| e.0).collect();
                    if refresh_at.elapsed().as_secs() >= 30 && client.is_logged_in() {
                        if let Ok(response) = client.get_notifications(false).await {
                            let count = response.notifications.iter().filter(|n| !n.is_read).count() as i64;
                            notification_state::set_unread_count(count);
                            unread_count.set(count);
                        }
                        refresh_at = std::time::Instant::now();
                    }
                    let current = client.is_logged_in();
                    if logged_in && !current {
                        notification_state::send_event(notification_state::NotificationEvent::ForceLogout { reason: "設備登入狀態已變更".into() });
                    }
                    logged_in = current;
                }
            }
        });
    });


    // macOS：啟動時自動請求通知授權，並設定開機啟動（只做一次）
    #[cfg(target_os = "macos")]
    use_effect(move || {
        if product_contract::isolated_test_profile() {
            return;
        }
        spawn(async move {
            // 等待 2 秒，讓 UI 完全顯示後再彈出系統對話框
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;

            // 請求通知授權（已授權/已拒絕時系統自動不再彈窗）
            crate::macos_permissions::request_notification_permission().await;

            // 開機啟動：首次安裝時自動啟用（之後不再重複）
            crate::macos_permissions::setup_launch_at_login_once();
        });
    });


    // 桌面版：監聽托盤事件
    #[cfg(feature = "desktop")]
    {
        use dioxus::desktop::{use_window, use_wry_event_handler};

        let window = use_window();

        // macOS: 在組件初始化時立即隱藏 Dock（在窗口顯示之前）
        #[cfg(target_os = "macos")]
        {
            tray::macos_hide_dock_icon();
        }

        // 不是隱藏啟動時，視窗一開始就顯示：比螢幕大就最大化。
        {
            let window = window.clone();
            use_hook(move || {
                if window.is_visible() {
                    fit_window_to_screen(&window.window);
                }
            });
        }

        // 另一個程序要求顯示視窗時（見單例保護），事件循環可能正閒置，由這裡定時查看。
        {
            let window = window.clone();
            use_future(move || {
                let window = window.clone();
                async move {
                    loop {
                        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                        if tray::check_should_open_window() {
                            window.set_visible(true);
                            fit_window_to_screen(&window.window);
                            window.set_focus();
                        }
                    }
                }
            });
        }

        // 使用 wry 事件處理器來處理托盤事件（在主事件循環中）
        use_wry_event_handler(move |_event, _target| {
            // macOS: 在每個事件循環中確保 Dock 保持隱藏
            #[cfg(target_os = "macos")]
            tray::macos_hide_dock_icon();

            // 每次事件循環都處理托盤事件
            tray::process_tray_events();

            // 檢查並執行托盤操作
            if tray::check_should_exit() {
                std::process::exit(0);
            }

            if tray::check_should_open_window() {
                window.set_visible(true);
                fit_window_to_screen(&window.window);
                window.set_focus();
            }

            if tray::check_should_check_update() {
                window.set_visible(true);
                fit_window_to_screen(&window.window);
                window.set_focus();
            }

            // 注意：不再需要監聽 CloseRequested 來隱藏 Dock
            // 因為 Dock 始終保持隱藏狀態
        });
    }

    rsx! {
        document::Link { rel: "icon", href: FAVICON }

        head {
            // 強制深色模式：scrollbar、input、select 等原生元件跟著深色走
            meta { name: "color-scheme", content: "dark" }
            style { dangerous_inner_html: MAIN_CSS_CONTENT }
            style { dangerous_inner_html: tailwind_css_forced_dark() }
        }

        // 自訂 Title Bar（46px），取代原生 OS 標題列
        TitleBar {}
        if !service_host::managed_ui() {
            BackgroundWorkers {}
        }

        // 主內容區（各 view 使用 h-[calc(100vh-46px)] 剛好填滿剩餘空間）
        Router::<Route> {}
    }
}
mod network_links;
mod service_host;

#[component]
fn BackgroundWorkers() -> Element {
    let mut unread_count = use_signal(|| notification_state::get_unread_count());
    // 啟動全局 MQTT 監聽器（只啟動一次）
    use_effect(move || {
        if !notification_state::is_mqtt_listener_started() {
            notification_state::set_mqtt_listener_started();

            spawn(async move {
                // 持續嘗試直到 MQTT 客戶端就緒（用戶登入後才會有）
                loop {
                    tokio::time::sleep(std::time::Duration::from_millis(2000)).await;

                    if let Some(mqtt_client) = mqtt::MQTT_CLIENT.get() {
                        if mqtt_client.is_connected() {
                            if let Some(mut receiver) = mqtt_client.take_message_receiver().await {
                                // 連線監控由頂層 watchdog 任務統一負責（見下方 use_effect），
                                // 不在此巢狀啟動，避免首次連線失敗時永遠沒有 watchdog。
                                while let Some(msg) = receiver.recv().await {
                                    match msg {
                                        mqtt::MqttMessage::Notification(payload) => {
                                            // 顯示系統原生通知（在獨立線程中執行，不阻塞）
                                            notification_state::show_native_notification(
                                                &payload.title,
                                                &payload.message,
                                            );

                                            // 增加未讀數量（原子操作）
                                            notification_state::increment_unread_count();
                                            let new_count = notification_state::get_unread_count();

                                            // 更新 signal（會自動觸發 UI 更新）
                                            unread_count.set(new_count);

                                            // 發送事件通知所有訂閱者（通知頁面會收到此事件並重新載入列表）
                                            notification_state::send_event(
                                                notification_state::NotificationEvent::NewNotification {
                                                    title: payload.title.clone(),
                                                    message: payload.message.clone(),
                                                },
                                            );
                                        }
                                        mqtt::MqttMessage::DeviceInfoRequest(payload) => {
                                            spawn(async move {
                                                let started = std::time::Instant::now();
                                                crate::app_log::log(&format!(
                                                    "DeviceInfoRequest received: request_id={}",
                                                    payload.request_id
                                                ));
                                                if !crate::privacy_setting::inventory_reporting_enabled() {
                                                    crate::app_log::log("DeviceInfoRequest not answered: inventory reporting is turned off on this computer");
                                                    return;
                                                }
                                                // 一次只跑一份盤點：每份都會開數個 PowerShell，
                                                // 連續的要求不能疊加起來拖垮這台電腦。
                                                let Some(_running) = InventoryRun::begin() else {
                                                    crate::app_log::log(&format!(
                                                        "DeviceInfoRequest refused, a collection is already running: request_id={}",
                                                        payload.request_id
                                                    ));
                                                    if let Some(mqtt_client) = mqtt::MQTT_CLIENT.get() {
                                                        let _ = mqtt_client
                                                            .send_device_info_response(
                                                                &payload.request_id,
                                                                serde_json::json!({
                                                                    "status": "error",
                                                                    "error": "a collection is already running"
                                                                }),
                                                            )
                                                            .await;
                                                    }
                                                    return;
                                                };
                                                let collection = tokio::task::spawn_blocking(move || {
                                                    let _running = _running;
                                                    system_info::SystemInfo::collect()
                                                });
                                                let response = match tokio::time::timeout(
                                                    std::time::Duration::from_secs(60),
                                                    collection,
                                                )
                                                .await
                                                {
                                                    Ok(Ok(info)) => build_device_info_response(
                                                        &info,
                                                        &payload.fields,
                                                    ),
                                                    Ok(Err(error)) => serde_json::json!({
                                                        "status": "error",
                                                        "error": format!("collection task failed: {error}")
                                                    }),
                                                    Err(_) => serde_json::json!({
                                                        "status": "error",
                                                        "error": "collection timed out after 60 seconds"
                                                    }),
                                                };

                                                if let Some(mqtt_client) = mqtt::MQTT_CLIENT.get() {
                                                    match mqtt_client
                                                        .send_device_info_response(
                                                            &payload.request_id,
                                                            response,
                                                        )
                                                        .await
                                                    {
                                                        Ok(()) => crate::app_log::log(&format!(
                                                            "DeviceInfoResponse queued: request_id={} elapsed_ms={}",
                                                            payload.request_id,
                                                            started.elapsed().as_millis()
                                                        )),
                                                        Err(error) => crate::app_log::log(&format!(
                                                            "DeviceInfoResponse failed: request_id={} error={error}",
                                                            payload.request_id
                                                        )),
                                                    }
                                                }
                                            });
                                        }
                                        mqtt::MqttMessage::CollectHardware(payload) => {
                                            spawn(async move {
                                                if !crate::privacy_setting::inventory_reporting_enabled() {
                                                    crate::app_log::log("CollectHardware refused: inventory reporting is turned off on this computer");
                                                    if let Some(id) = payload.request_id.as_deref() {
                                                        let _ = api::API_CLIENT
                                                            .get_or_init(api::ApiClient::new)
                                                            .report_collection_status(id, "failed", Some("使用者已關閉資料回報"))
                                                            .await;
                                                    }
                                                    return;
                                                }
                                                let Some(guard) =
                                                    CollectionCommandGuard::try_acquire(
                                                        &HARDWARE_COMMAND_RUNNING,
                                                    )
                                                else {
                                                    crate::app_log::log("CollectHardware ignored: collection already running");
                                                    return;
                                                };
                                                let request_id = payload.request_id.clone();
                                                let client = api::API_CLIENT
                                                    .get_or_init(api::ApiClient::new);
                                                if let Some(id) = request_id.as_deref() {
                                                    let _ = client
                                                        .report_collection_status(
                                                            id,
                                                            "acknowledged",
                                                            None,
                                                        )
                                                        .await;
                                                    let _ = client
                                                        .report_collection_status(
                                                            id,
                                                            "collecting",
                                                            None,
                                                        )
                                                        .await;
                                                }
                                                let started = std::time::Instant::now();
                                                crate::app_log::log(&format!(
                                                    "CollectHardware received: requested_cpu_id={} timestamp={}",
                                                    payload.cpu_id, payload.timestamp
                                                ));
                                                let mut collection = tokio::task::spawn_blocking(
                                                    system_info::SystemInfo::collect,
                                                );
                                                let sys_info = match tokio::time::timeout(
                                                    std::time::Duration::from_secs(60),
                                                    &mut collection,
                                                )
                                                .await
                                                {
                                                    Ok(Ok(info)) => info,
                                                    Ok(Err(e)) => {
                                                        let error =
                                                            format!("collection task failed: {e}");
                                                        crate::app_log::log(&format!(
                                                            "CollectHardware: collect failed: {:?}",
                                                            e
                                                        ));
                                                        if let Some(id) = request_id.as_deref() {
                                                            let _ = client
                                                                .report_collection_status(
                                                                    id,
                                                                    "failed",
                                                                    Some(&error),
                                                                )
                                                                .await;
                                                        }
                                                        return;
                                                    }
                                                    Err(_) => {
                                                        crate::app_log::log("CollectHardware: collection timed out after 60 seconds");
                                                        if let Some(id) = request_id.as_deref() {
                                                            let _ = client
                                                                .report_collection_status(
                                                                    id,
                                                                    "failed",
                                                                    Some("collection timed out after 60 seconds"),
                                                                )
                                                                .await;
                                                        }
                                                        // spawn_blocking cannot be cancelled. Keep the guard until
                                                        // the WMI worker actually exits so duplicate work cannot pile up.
                                                        spawn(async move {
                                                            let _ = collection.await;
                                                            drop(guard);
                                                        });
                                                        return;
                                                    }
                                                };
                                                if let Err(e) = client
                                                    .submit_hardware_report_for_request(
                                                        &sys_info,
                                                        request_id.as_deref(),
                                                    )
                                                    .await
                                                {
                                                    crate::app_log::log(&format!(
                                                        "CollectHardware: upload failed: {:?}",
                                                        e
                                                    ));
                                                    if let Some(id) = request_id.as_deref() {
                                                        let _ = client
                                                            .report_collection_status(
                                                                id,
                                                                "upload_pending",
                                                                Some(&e.to_string()),
                                                            )
                                                            .await;
                                                    }
                                                } else {
                                                    crate::app_log::log(&format!(
                                                        "CollectHardware completed: elapsed_ms={}",
                                                        started.elapsed().as_millis()
                                                    ));
                                                }
                                            });
                                        }
                                        mqtt::MqttMessage::RequestHeartbeat(_payload) => {
                                            // 立即發送心跳
                                            spawn(async move {
                                                let client = api::API_CLIENT
                                                    .get_or_init(api::ApiClient::new);
                                                let _ = client.send_heartbeat().await;
                                            });
                                        }
                                        mqtt::MqttMessage::ForceLogout(payload) => {
                                            // 顯示系統通知
                                            notification_state::show_native_notification(
                                                "強制登出",
                                                &payload.reason,
                                            );

                                            // 登出
                                            let client =
                                                api::API_CLIENT.get_or_init(api::ApiClient::new);
                                            let _ = client.logout().await;

                                            // 發送強制登出事件（各頁面會處理導航）
                                            notification_state::send_event(
                                                notification_state::NotificationEvent::ForceLogout {
                                                    reason: payload.reason,
                                                },
                                            );
                                        }
                                        mqtt::MqttMessage::CollectSoftware(payload) => {
                                            spawn(async move {
                                                if !crate::privacy_setting::inventory_reporting_enabled() {
                                                    crate::app_log::log("CollectSoftware refused: inventory reporting is turned off on this computer");
                                                    if let Some(id) = payload.request_id.as_deref() {
                                                        let _ = api::API_CLIENT
                                                            .get_or_init(api::ApiClient::new)
                                                            .report_collection_status(id, "failed", Some("使用者已關閉資料回報"))
                                                            .await;
                                                    }
                                                    return;
                                                }
                                                let Some(_guard) =
                                                    CollectionCommandGuard::try_acquire(
                                                        &SOFTWARE_COMMAND_RUNNING,
                                                    )
                                                else {
                                                    crate::app_log::log("CollectSoftware ignored: collection already running");
                                                    return;
                                                };
                                                let request_id = payload.request_id.clone();
                                                let client = api::API_CLIENT
                                                    .get_or_init(api::ApiClient::new);
                                                if let Some(id) = request_id.as_deref() {
                                                    let _ = client
                                                        .report_collection_status(
                                                            id,
                                                            "acknowledged",
                                                            None,
                                                        )
                                                        .await;
                                                    let _ = client
                                                        .report_collection_status(
                                                            id,
                                                            "collecting",
                                                            None,
                                                        )
                                                        .await;
                                                }
                                                let started = std::time::Instant::now();
                                                crate::app_log::log(&format!(
                                                    "CollectSoftware received: requested_cpu_id={} timestamp={}",
                                                    payload.cpu_id, payload.timestamp
                                                ));
                                                match tokio::time::timeout(
                                                    std::time::Duration::from_secs(45),
                                                    software_info::collect_software_list(),
                                                )
                                                .await
                                                {
                                                    Ok(Ok(software_list)) => {
                                                        if let Err(e) = client
                                                            .upload_software_list_for_request(
                                                                software_list,
                                                                request_id.as_deref(),
                                                            )
                                                            .await
                                                        {
                                                            crate::app_log::log(&format!(
                                                                "CollectSoftware: upload failed: {:?}",
                                                                e
                                                            ));
                                                            if let Some(id) = request_id.as_deref()
                                                            {
                                                                let _ = client
                                                                    .report_collection_status(
                                                                        id,
                                                                        "upload_pending",
                                                                        Some(&e.to_string()),
                                                                    )
                                                                    .await;
                                                            }
                                                        } else {
                                                            crate::app_log::log(&format!(
                                                                "CollectSoftware completed: elapsed_ms={}",
                                                                started.elapsed().as_millis()
                                                            ));
                                                        }
                                                    }
                                                    Ok(Err(error)) => {
                                                        crate::app_log::log(&format!(
                                                            "CollectSoftware: collect failed: {error}"
                                                        ));
                                                        if let Some(id) = request_id.as_deref() {
                                                            let _ = client
                                                                .report_collection_status(
                                                                    id,
                                                                    "failed",
                                                                    Some(&error),
                                                                )
                                                                .await;
                                                        }
                                                    }
                                                    Err(_) => {
                                                        crate::app_log::log(
                                                            "CollectSoftware: collection timed out after 45 seconds"
                                                        );
                                                        if let Some(id) = request_id.as_deref() {
                                                            let _ = client
                                                                .report_collection_status(
                                                                    id,
                                                                    "failed",
                                                                    Some("collection timed out after 45 seconds"),
                                                                )
                                                                .await;
                                                        }
                                                    }
                                                }
                                            });
                                        }
                                        _ => {}
                                    }
                                }
                            }
                        }
                    }
                }
            });
        }
    });

    // 自主 HTTP 心跳：不依賴 MQTT，確保 last_heartbeat_at 反映真實在線狀態。
    use_future(|| crate::network_test::run());
    // 之前改為「僅由 MQTT RequestHeartbeat 觸發」，一旦 MQTT 斷線就永遠不再心跳，
    // 導致管理端全機隊顯示離線、收集請求被離線閘門擋下。
    use_effect(move || {
        spawn(async move {
            const OK_INTERVAL_SECS: u64 = 300; // 心跳成功後的正常間隔
            const RETRY_INTERVAL_SECS: u64 = 30; // 未登入 / 心跳失敗時的重試間隔
            loop {
                let client = api::API_CLIENT.get_or_init(api::ApiClient::new);
                let wait = if client.is_logged_in() {
                    match client.send_heartbeat().await {
                        Ok(_) => {
                            client.flush_upload_outbox().await;
                            OK_INTERVAL_SECS
                        }
                        Err(e) => {
                            crate::app_log::log(&format!("heartbeat failed: {:?}", e));
                            RETRY_INTERVAL_SECS
                        }
                    }
                } else {
                    // 尚未登入：短間隔輪詢，讓登入後 ~30 秒內就送出第一次心跳並顯示上線，
                    // 而非等一次失敗後才在 5 分鐘後重試。
                    RETRY_INTERVAL_SECS
                };
                tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
            }
        });
    });

    // 頂層 MQTT 連線 watchdog：登入中但未連線時持續重連。
    // 獨立於訊息處理迴圈，即使首次連線失敗也會不斷重試（開機搶在網路就緒前的常見情況）。
    use_effect(move || {
        spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                let client = api::API_CLIENT.get_or_init(api::ApiClient::new);
                if !client.is_logged_in() {
                    continue;
                }
                let connected = mqtt::MQTT_CLIENT
                    .get()
                    .map(|c| c.is_connected())
                    .unwrap_or(false);
                if !connected {
                    crate::app_log::log("MQTT disconnected, attempting reconnect");
                    client.try_reconnect_mqtt().await;
                }
            }
        });
    });

    // The process-lifetime worker retries configuration outages and missed months.
    use_effect(move || {
        crate::collection_schedule::start();
    });

    // 啟動硬碟健康檢查任務（每天中午 12:00）
    use_effect(move || {
        spawn(async move {
            // 等待用戶登入
            loop {
                let client = api::API_CLIENT.get_or_init(api::ApiClient::new);
                if client.is_logged_in() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            }

            // 紀錄今天是否已檢查過
            let mut last_check_date: Option<String> = None;

            loop {
                use chrono::{Utc, FixedOffset, Timelike};

                let now = Utc::now().with_timezone(&FixedOffset::east_opt(28800).unwrap());
                let today = now.format("%Y-%m-%d").to_string();
                let current_hour = now.hour();

                // 每天中午 12:00 ~ 12:59 檢查一次
                // 關閉資料回報時不做每日硬碟檢查，也就不會送出硬碟警示。
                let is_noon = current_hour >= 12 && crate::privacy_setting::inventory_reporting_enabled();
                let client = api::API_CLIENT.get_or_init(api::ApiClient::new);
                let owner = client.network_owner();
                let check_key = owner.as_ref().map(|s| format!("{s}:{today}"));
                let already_checked_today = check_key.is_none() || last_check_date == check_key;

                if is_noon && !already_checked_today {
                    // 使用 spawn_blocking 在獨立線程中收集系統資訊（避免阻塞）
                    let sys_info =
                        match tokio::task::spawn_blocking(system_info::SystemInfo::collect).await {
                            Ok(info) => info,
                            Err(_) => {
                                // 等待 1 小時後重試
                                tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
                                continue;
                            }
                        };

                    let cpu_id = sys_info.cpu_id.clone();

                    // 檢查每顆硬碟的 SMART 狀態
                    let client = api::API_CLIENT.get_or_init(api::ApiClient::new);
                    let mut all_alerts_submitted = true;

                    for disk in &sys_info.disks {
                        // 只有明確的健康警告才送警報；讀取能力不足不代表磁碟故障。
                        let is_abnormal = matches!(
                            disk.smart_status.as_str(),
                            "注意" | "異常" | "預測故障" | "故障" | "Pred Fail" | "FAILED"
                        );

                        if is_abnormal {
                            let mut health_diagnostics=disk.health_diagnostics.clone();
                            if health_diagnostics.is_object() {
                                health_diagnostics["collection_context"]=serde_json::json!("daily_noon");
                            }
                            // 提交警報到後端
                            let smart_details = serde_json::json!({
                                "disk_type": disk.disk_type,
                                "serial_number": disk.serial_number,
                                "total_gb": disk.total_gb,
                                "available_gb": disk.available_gb,
                                "file_system": disk.file_system,
                                "mount_point": disk.mount_point
                                ,"health_diagnostics":health_diagnostics
                            });

                            if let Err(error) = client
                                .submit_disk_alert(
                                    &cpu_id,
                                    &disk.name,
                                    &disk.model,
                                    &disk.smart_status,
                                    Some(smart_details),
                                    sys_info.collection_owner.as_deref(),
                                )
                                .await
                            {
                                all_alerts_submitted = false;
                                crate::app_log::log(&format!(
                                    "disk alert upload failed: disk={} status={} error={}",
                                    disk.name, disk.smart_status, error
                                ));
                            }
                        }
                    }

                    // 回報失敗時保留未完成狀態，下一輪會再次嘗試。
                    if all_alerts_submitted {
                        last_check_date = check_key;
                    }
                }

                // 每 30 分鐘檢查一次時間
                tokio::time::sleep(std::time::Duration::from_secs(30 * 60)).await;

                // 檢查是否仍然登入
                let client = api::API_CLIENT.get_or_init(api::ApiClient::new);
                if !client.is_logged_in() {
                    loop {
                        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                        if client.is_logged_in() {
                            break;
                        }
                    }
                }
            }
        });
    });

    // 啟動時自動檢查並安裝更新（靜默在背景執行）
    use_effect(move || {
        if cfg!(target_os = "windows") || product_contract::isolated_test_profile() {
            return;
        }
        spawn(async move {
            // 等待 5 秒，讓 UI 完全載入後再檢查
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;

            // 靜默檢查更新；有錯誤或無更新則直接跳過
            let info = match updater_client::version::check_for_updates().await {
                Ok(Some(info)) => info,
                Ok(None) => return,
                Err(error) => {
                    app_log::log(&format!("automatic update check failed: {error}"));
                    return;
                }
            };

            // 靜默下載（不回報進度）
            let download_result = match updater_client::download::download_update(&info, None).await
            {
                Ok(result) => result,
                Err(error) => {
                    app_log::log(&format!("automatic update download failed: {error}"));
                    return;
                }
            };

            // 下載完成，顯示系統通知後立即安裝
            notification_state::show_native_notification(
                "軟體更新",
                &format!("版本 {} 已下載完成，即將重新啟動...", info.latest_version),
            );
            tokio::time::sleep(std::time::Duration::from_millis(1500)).await;

            // macOS：若 updater 不存在（舊版 bootstrap），直接在主程式內自更新
            #[cfg(target_os = "macos")]
            if !updater_client::launcher::is_updater_available() {
                if updater_client::launcher::perform_macos_self_update(
                    &download_result.file_path,
                    &info.latest_version,
                )
                .await
                .is_ok()
                {
                    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                    std::process::exit(0);
                }
                return;
            }

            // 其他平台（或 macOS updater 存在）：啟動 updater 並退出
            // 這次更新不是使用者按的，更新完重新啟動時不要把視窗帶出來。
            if !service_host::is_service() { quiet_relaunch::request(); }
            match updater_client::launcher::launch_updater(
                &download_result.file_path,
                &info.latest_version,
            ) {
                Ok(()) => {
                    app_log::log(&format!(
                        "automatic updater launched: target_version={}",
                        info.latest_version
                    ));
                    if service_host::is_service() { return; }
                    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                    std::process::exit(0);
                }
                Err(error) => {
                    quiet_relaunch::cancel();
                    app_log::log(&format!("automatic updater launch failed: {error}"));
                }
            }
        });
    });
    rsx! {}
}
mod network_test;

/// 盤點執行中的標記；放掉（包含盤點執行緒結束或中途失敗）就解除。
struct InventoryRun;
static INVENTORY_RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
impl InventoryRun {
    fn begin() -> Option<Self> {
        INVENTORY_RUNNING
            .compare_exchange(false, true, std::sync::atomic::Ordering::SeqCst, std::sync::atomic::Ordering::SeqCst)
            .ok()
            .map(|_| InventoryRun)
    }
}
impl Drop for InventoryRun {
    fn drop(&mut self) { INVENTORY_RUNNING.store(false, std::sync::atomic::Ordering::SeqCst); }
}

#[cfg(test)]
mod inventory_run_tests {
    #[test]
    fn only_one_inventory_runs_at_a_time_and_the_next_may_start_after_it_ends() {
        let first = super::InventoryRun::begin().expect("first run starts");
        assert!(super::InventoryRun::begin().is_none());
        // 盤點在另一個執行緒上跑完（或失敗）才解除。
        std::thread::spawn(move || { let _held = first; }).join().unwrap();
        assert!(super::InventoryRun::begin().is_some());
    }
}

/// 視窗比螢幕大時（例如 1366×768、1024×768）改成最大化，否則視窗下緣會被工作列蓋住，
/// 頁面最下面的按鈕按不到。只在視窗已顯示時呼叫。
#[cfg(all(feature = "desktop", target_os = "windows"))]
fn fit_window_to_screen(window: &dioxus::desktop::tao::window::Window) {
    if window.is_maximized() {
        return;
    }
    let Some(monitor) = window.current_monitor() else { return };
    let (screen, size) = (monitor.size(), window.outer_size());
    if window_exceeds_screen(size.width, size.height, screen.width, screen.height, monitor.scale_factor()) {
        window.set_maximized(true);
    }
}
#[cfg(all(feature = "desktop", not(target_os = "windows")))]
fn fit_window_to_screen(_window: &dioxus::desktop::tao::window::Window) {}

/// 工作列以 56 邏輯像素估計（Windows 11 為 48，Windows 7/10 為 40）。
#[cfg(any(test, all(feature = "desktop", target_os = "windows")))]
fn window_exceeds_screen(width: u32, height: u32, screen_width: u32, screen_height: u32, scale: f64) -> bool {
    let taskbar = (56.0 * scale).round() as u32;
    width > screen_width || height.saturating_add(taskbar) > screen_height
}

#[cfg(test)]
mod window_fit_tests {
    use super::window_exceeds_screen;

    #[test]
    fn default_window_is_maximized_only_on_small_screens() {
        // 1200×800 的視窗在 1024×768、1366×768、1280×800 都放不下（含工作列）。
        assert!(window_exceeds_screen(1044, 788, 1024, 768, 1.0));
        assert!(window_exceeds_screen(1200, 800, 1366, 768, 1.0));
        assert!(window_exceeds_screen(1200, 800, 1280, 800, 1.0));
        // 1920×1080 放得下；150% 縮放的 1920×1080（視窗實體 1800×1200）放不下。
        assert!(!window_exceeds_screen(1200, 800, 1920, 1080, 1.0));
        assert!(window_exceeds_screen(1800, 1200, 1920, 1080, 1.5));
        assert!(!window_exceeds_screen(1200, 800, 1600, 900, 1.0));
    }
}
