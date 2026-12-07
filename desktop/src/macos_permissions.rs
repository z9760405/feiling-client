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
    // 登入時啟動不顯示主視窗；舊版寫的啟動項沒有這個參數，視為需要重寫。
    contents.contains(&expected) && contents.contains("<string>--hidden</string>")
}

/// 啟動項目前指向的程式路徑（ProgramArguments 的第一個字串）。
fn launch_agent_target(contents: &str) -> Option<PathBuf> {
    let arguments = contents.split("<key>ProgramArguments</key>").nth(1)?;
    let start = arguments.find("<string>")? + "<string>".len();
    let end = arguments[start..].find("</string>")? + start;
    let path = arguments[start..end]
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&");
    Some(PathBuf::from(path))
}

/// 這份程式是不是從「暫時的位置」執行：映像檔（/Volumes）、系統為未放行的 App 做的
/// 隨機唯讀副本（AppTranslocation）、下載資料夾、暫存資料夾。從這些地方執行的程式
/// 之後多半會不見，也不能自動更新。
fn runs_from_a_temporary_place(exe_path: &std::path::Path) -> bool {
    let path = exe_path.to_string_lossy();
    path.starts_with("/Volumes/")
        || path.contains("/AppTranslocation/")
        || path.starts_with("/private/var/folders/")
        || path.starts_with("/var/folders/")
        || path.starts_with("/private/tmp/")
        || path.starts_with("/tmp/")
        || dirs::home_dir().is_some_and(|home| exe_path.starts_with(home.join("Downloads")))
}

/// 要不要把登入啟動項（重新）寫成目前這份程式。
/// - 已經正確：不動。
/// - 從暫時的位置執行：不動。否則從映像檔或下載資料夾開過一次，開機啟動就會指到那裡，
///   蓋掉原本指向「應用程式」資料夾的設定。
/// - 其他情況（第一次執行、App 被搬到別處、舊版寫的沒有 `--hidden`）：寫。
fn should_write_launch_agent(exe_path: &std::path::Path, existing: Option<&str>) -> bool {
    let expected = format!("<string>{}</string>", xml_escape(&exe_path.to_string_lossy()));
    if existing.is_some_and(|contents| contents.contains(&expected) && contents.contains("<string>--hidden</string>")) {
        return false;
    }
    !runs_from_a_temporary_place(exe_path)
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
        <string>--hidden</string>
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
    let existing = std::fs::read_to_string(launch_agent_plist_path()).ok();
    if !should_write_launch_agent(&current_exe, existing.as_deref()) {
        crate::app_log::log(&format!(
            "Login item left as it is (running from a temporary place: {}); it points to {:?}",
            current_exe.display(),
            existing.as_deref().and_then(launch_agent_target)
        ));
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
    use super::{launch_agent_target, should_write_launch_agent, xml_escape};
    use std::path::Path;

    fn plist(exe: &str, hidden: bool) -> String {
        format!(
            "<dict><key>Label</key><string>com.feiling.customer-desktop-client</string><key>ProgramArguments</key><array><string>{}</string>{}</array></dict>",
            xml_escape(exe),
            if hidden { "<string>--hidden</string>" } else { "" }
        )
    }

    const INSTALLED: &str = "/Applications/FeilingClient.app/Contents/MacOS/FeilingClient";

    #[test]
    fn a_copy_run_from_a_disk_image_or_downloads_never_takes_over_the_login_item() {
        let existing = plist(INSTALLED, true);
        let downloads = dirs::home_dir().unwrap().join("Downloads/FeilingClient.app/Contents/MacOS/FeilingClient");
        for temporary in [
            Path::new("/Volumes/Feiling EIS Client/FeilingClient.app/Contents/MacOS/FeilingClient"),
            Path::new("/private/var/folders/9z/abc/T/AppTranslocation/1234/d/FeilingClient.app/Contents/MacOS/FeilingClient"),
            downloads.as_path(),
        ] {
            assert!(!should_write_launch_agent(temporary, Some(&existing)), "{temporary:?}");
            // 還沒有啟動項時也不建立：那份程式之後會不見。
            assert!(!should_write_launch_agent(temporary, None), "{temporary:?}");
        }
    }

    #[test]
    fn an_installed_copy_gets_a_login_item_and_repairs_an_outdated_one() {
        let installed = Path::new(INSTALLED);
        assert!(should_write_launch_agent(installed, None));
        assert!(!should_write_launch_agent(installed, Some(&plist(INSTALLED, true))));
        // 舊版寫的沒有 --hidden。
        assert!(should_write_launch_agent(installed, Some(&plist(INSTALLED, false))));
        // 曾被暫時位置的那份蓋掉，或 App 被搬到別處。
        assert!(should_write_launch_agent(installed, Some(&plist("/Volumes/Feiling EIS Client/FeilingClient.app/Contents/MacOS/FeilingClient", true))));
        let moved = dirs::home_dir().unwrap().join("Applications/FeilingClient.app/Contents/MacOS/FeilingClient");
        assert!(should_write_launch_agent(&moved, Some(&plist(INSTALLED, true))));
    }

    #[test]
    fn the_login_item_target_is_read_back_unescaped() {
        let exe = "/Applications/A&B.app/Contents/MacOS/FeilingClient";
        assert_eq!(launch_agent_target(&plist(exe, true)).unwrap(), Path::new(exe));
        assert!(launch_agent_target("<dict></dict>").is_none());
    }

    #[test]
    fn launch_agent_paths_are_xml_escaped() {
        assert_eq!(
            xml_escape("/Applications/A&B<'\".app"),
            r#"/Applications/A&amp;B&lt;&apos;&quot;.app"#
        );
    }
}
