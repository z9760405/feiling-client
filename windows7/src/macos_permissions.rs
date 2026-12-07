//! macOS 系統權限管理
//!
//! - 通知授權：使用 UNUserNotificationCenter（現代 API，需要用戶同意）
//! - 開機啟動：透過 LaunchAgent plist（~/Library/LaunchAgents/）

use std::path::PathBuf;

// ─── 通知授權 ───────────────────────────────────────────────────────────────

/// 請求通知授權。
/// - 尚未決定 → 彈出系統授權對話框
/// - 已授權 / 已拒絕 → 靜默結束（不再彈窗）
pub async fn request_notification_permission() {
    let (tx, rx) = tokio::sync::oneshot::channel::<bool>();
    let tx = std::sync::Arc::new(std::sync::Mutex::new(Some(tx)));

    std::thread::spawn(move || {
        unsafe {
            use block2::RcBlock;
            use objc2::runtime::Bool;
            use objc2_foundation::NSError;
            use objc2_user_notifications::{UNAuthorizationOptions, UNUserNotificationCenter};

            let center = UNUserNotificationCenter::currentNotificationCenter();

            // Badge=1, Sound=2, Alert=4
            let options = UNAuthorizationOptions::UNAuthorizationOptionBadge
                | UNAuthorizationOptions::UNAuthorizationOptionSound
                | UNAuthorizationOptions::UNAuthorizationOptionAlert;

            let tx_clone = tx.clone();
            let block: RcBlock<dyn Fn(Bool, *mut NSError)> =
                RcBlock::new(move |granted: Bool, _error: *mut NSError| {
                    if let Ok(mut guard) = tx_clone.lock() {
                        if let Some(sender) = guard.take() {
                            let _ = sender.send(granted.as_bool());
                        }
                    }
                });

            center.requestAuthorizationWithOptions_completionHandler(options, &*block);
        }
    });

    // 等待系統回傳結果（用戶點擊授權對話框後）
    let _ = rx.await;
}

// ─── 開機啟動（LaunchAgent）────────────────────────────────────────────────

const LAUNCH_AGENT_LABEL: &str = "com.feiling.customer-desktop-client";

/// LaunchAgent plist 的路徑
fn launch_agent_plist_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_default()
        .join("Library")
        .join("LaunchAgents")
        .join(format!("{}.plist", LAUNCH_AGENT_LABEL))
}

fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn launch_agent_points_to(exe_path: &std::path::Path) -> bool {
    let Ok(contents) = std::fs::read_to_string(launch_agent_plist_path()) else {
        return false;
    };
    let expected = format!(
        "<string>{}</string>",
        xml_escape(&exe_path.to_string_lossy())
    );
    contents.contains(&expected)
}

/// 是否已啟用開機啟動（plist 檔案存在即視為啟用）
pub fn is_launch_at_login_enabled() -> bool {
    launch_agent_plist_path().exists()
}

/// 啟用開機啟動：寫入 LaunchAgent plist 並載入
pub fn enable_launch_at_login() -> Result<(), String> {
    let exe_path = std::env::current_exe().map_err(|e| format!("無法取得程式路徑: {}", e))?;

    let plist_path = launch_agent_plist_path();

    // 確保 LaunchAgents 目錄存在
    if let Some(dir) = plist_path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("建立目錄失敗: {}", e))?;
    }

    if plist_path.exists() {
        let _ = std::process::Command::new("launchctl")
            .args(["unload", plist_path.to_str().unwrap_or("")])
            .output();
    }

    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{label}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{exe}</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <false/>
    <key>LimitLoadToSessionType</key>
    <string>Aqua</string>
</dict>
</plist>"#,
        label = LAUNCH_AGENT_LABEL,
        exe = xml_escape(&exe_path.to_string_lossy())
    );

    std::fs::write(&plist_path, plist).map_err(|e| format!("寫入 plist 失敗: {}", e))?;

    // 立即載入（讓 launchd 知道這個 agent）
    let _ = std::process::Command::new("launchctl")
        .args(["load", "-w", plist_path.to_str().unwrap_or("")])
        .output();

    Ok(())
}

/// 停用開機啟動：卸載並刪除 LaunchAgent plist
pub fn disable_launch_at_login() -> Result<(), String> {
    let plist_path = launch_agent_plist_path();

    if plist_path.exists() {
        let _ = std::process::Command::new("launchctl")
            .args(["unload", "-w", plist_path.to_str().unwrap_or("")])
            .output();

        std::fs::remove_file(&plist_path).map_err(|e| format!("刪除 plist 失敗: {}", e))?;
    }

    Ok(())
}

/// 首次執行標記檔路徑
fn first_run_flag_path() -> PathBuf {
    crate::product_contract::local_data_dir()
        .join(crate::product_contract::STATE_DIR_NAME)
        .join(".launch_login_configured")
}

/// 首次執行時啟用開機啟動；程式路徑變更時修復既有 LaunchAgent。
pub fn setup_launch_at_login_once() {
    let flag = first_run_flag_path();
    let current_exe = match std::env::current_exe() {
        Ok(path) => path,
        Err(_) => return,
    };
    if flag.exists() && is_launch_at_login_enabled() && launch_agent_points_to(&current_exe) {
        return;
    }

    if enable_launch_at_login().is_err() {
        return;
    }

    // 寫入標記，確保只做一次
    if let Some(dir) = flag.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&flag, "configured");
}

#[cfg(test)]
mod tests {
    use super::xml_escape;

    #[test]
    fn launch_agent_paths_are_xml_escaped() {
        assert_eq!(
            xml_escape("/Applications/A&B<'\".app"),
            r#"/Applications/A&amp;B&lt;&apos;&quot;.app"#
        );
    }
}
