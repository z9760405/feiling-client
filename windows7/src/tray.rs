//! 系統托盤模組
//!
//! 提供系統托盤功能，支援：
//! - 托盤圖示
//! - 右鍵選單（結束程式、檢查更新、開啟主視窗）
//! - 左鍵點擊顯示 CPU 和記憶體使用率小視窗

use std::sync::atomic::{AtomicBool, Ordering};
use tray_icon::{
    menu::{Menu, MenuEvent, MenuItem},
    TrayIcon, TrayIconBuilder, TrayIconEvent,
};

/// 全局事件標誌
pub static SHOULD_EXIT: AtomicBool = AtomicBool::new(false);
pub static SHOULD_OPEN_WINDOW: AtomicBool = AtomicBool::new(false);
pub static SHOULD_CHECK_UPDATE: AtomicBool = AtomicBool::new(false);

/// 托盤選單 ID
const MENU_ID_EXIT: &str = "exit";
const MENU_ID_CHECK_UPDATE: &str = "check_update";
const MENU_ID_OPEN_WINDOW: &str = "open_window";

/// 初始化系統托盤（在主線程調用，啟動 Dioxus 之前）
pub fn init_tray() -> Result<TrayIcon, Box<dyn std::error::Error>> {
    // 創建選單項目
    let menu_open = MenuItem::with_id(MENU_ID_OPEN_WINDOW, "開啟主視窗", true, None);
    let menu_check_update = MenuItem::with_id(MENU_ID_CHECK_UPDATE, "檢查更新", true, None);
    let menu_exit = MenuItem::with_id(MENU_ID_EXIT, "結束程式", true, None);

    // 創建選單
    let menu = Menu::new();
    menu.append(&menu_open)?;
    menu.append(&menu_check_update)?;
    menu.append(&menu_exit)?;

    // 創建托盤圖示
    let icon = create_tray_icon();

    // 創建托盤
    let tray_icon = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip(crate::product_contract::PRODUCT_DISPLAY_NAME)
        .with_icon(icon)
        // 左鍵點擊顯示選單（與右鍵相同）
        .with_menu_on_left_click(true)
        .build()?;

    // 設置全局選單事件處理器
    MenuEvent::set_event_handler(Some(|event: MenuEvent| {
        let id = event.id.0.as_str();

        if id == MENU_ID_EXIT {
            SHOULD_EXIT.store(true, Ordering::SeqCst);
        } else if id == MENU_ID_OPEN_WINDOW {
            SHOULD_OPEN_WINDOW.store(true, Ordering::SeqCst);
        } else if id == MENU_ID_CHECK_UPDATE {
            SHOULD_CHECK_UPDATE.store(true, Ordering::SeqCst);
        }
    }));

    // 設置托盤圖示事件處理器（忽略左鍵點擊，防止觸發其他行為）
    TrayIconEvent::set_event_handler(Some(|_event: TrayIconEvent| {
        // 忽略所有托盤圖示事件（左鍵點擊等）
        // 只讓選單事件通過 MenuEvent 處理
    }));

    Ok(tray_icon)
}

/// 檢查並處理托盤事件
/// 注意：事件現在通過 set_event_handler 處理，此函數保留為空以維持 API 相容性
pub fn process_tray_events() {
    // 事件已通過 MenuEvent::set_event_handler 處理
    // 此函數不再需要做任何事情
}

/// 檢查並重置「開啟視窗」標誌
pub fn check_should_open_window() -> bool {
    SHOULD_OPEN_WINDOW.swap(false, Ordering::SeqCst)
}

/// 檢查並重置「檢查更新」標誌
pub fn check_should_check_update() -> bool {
    SHOULD_CHECK_UPDATE.swap(false, Ordering::SeqCst)
}

/// 檢查是否應該退出
pub fn check_should_exit() -> bool {
    SHOULD_EXIT.load(Ordering::SeqCst)
}

/// 創建托盤圖示
fn create_tray_icon() -> tray_icon::Icon {
    #[cfg(all(target_os = "windows", feature = "win7-compat"))]
    return tray_icon::Icon::from_resource(1, Some((16, 16)))
        .expect("Win7 embedded tray icon resource is missing");
    // 載入真實的icon圖片（使用PNG格式，跨平台相容性更好）
    let icon_bytes = include_bytes!("../icons/tray-icon.png");
    let icon_image = image::load_from_memory(icon_bytes)
        .expect("無法載入托盤icon圖片")
        .to_rgba8();

    let (width, height) = icon_image.dimensions();
    let rgba = icon_image.into_raw();

    tray_icon::Icon::from_rgba(rgba, width, height).expect("Failed to create tray icon")
}

/// macOS：設置 Dock 圖示是否可見
/// - visible = true: 顯示在 Dock 中（正常應用模式）
/// - visible = false: 從 Dock 隱藏（純菜單欄應用模式）
/// 隱藏 macOS Dock 圖示（應在應用啟動的最早時機調用）
#[cfg(target_os = "macos")]
pub fn macos_hide_dock_icon() {
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
    use objc2_foundation::MainThreadMarker;

    // 獲取主線程標記（我們已經在主線程上）
    let mtm = unsafe { MainThreadMarker::new_unchecked() };
    let app = NSApplication::sharedApplication(mtm);

    // Accessory: 不顯示在 Dock 中，但可以有視窗和菜單欄圖示
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
}
