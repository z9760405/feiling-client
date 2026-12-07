//! 開機自動啟動模組
//!
//! Windows：使用 Task Scheduler（`/rl highest`）實現免 UAC 的管理員自啟動
//! macOS：委託 macos_permissions 模組處理

/// 確保開機自動啟動已註冊（Windows Task Scheduler）
///
/// 若排程任務不存在則建立，同時清理舊版 Registry Run Key
#[cfg(target_os = "windows")]
pub fn ensure_autostart() {
    std::thread::spawn(|| {
        // 1. 清理舊版 Registry Run Key（避免重複啟動 + UAC 彈窗）
        cleanup_registry_run_key();
        // 2. 每次以目前 exe 路徑覆寫固定名稱的任務。只檢查任務是否存在會
        // 留下舊版中文 exe 路徑，導致安裝成功後仍啟動舊程式。
        if let Err(e) = register_task() {
            eprintln!("自動啟動排程建立失敗: {}", e);
            if !task_exists() {
                if let Err(fallback_error) = register_current_user_run_key() {
                    eprintln!("自動啟動 fallback 建立失敗: {}", fallback_error);
                }
            }
        }
    });
}

#[cfg(not(target_os = "windows"))]
pub fn ensure_autostart() {
    // macOS/Linux: 不處理，macOS 有自己的 launchd 機制
}

#[cfg(target_os = "windows")]
const TASK_NAME: &str = "FeilingClientAutoStart";

#[cfg(target_os = "windows")]
fn task_exists() -> bool {
    std::process::Command::new(r"C:\Windows\System32\schtasks.exe")
        .args(["/Query", "/TN", TASK_NAME])
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

/// 建立 Task Scheduler 排程任務
#[cfg(target_os = "windows")]
fn register_task() -> Result<(), String> {
    use std::process::Command;

    let exe_path = std::env::current_exe().map_err(|e| format!("無法取得程式路徑: {}", e))?;

    let exe_str = exe_path.to_string_lossy();

    // schtasks /Create
    //   /TN  任務名稱
    //   /TR  執行指令（帶 --hidden 靜默啟動）
    //   /SC ONLOGON  登入時執行
    //   /RL HIGHEST  以最高權限執行（免 UAC）
    //   /F   強制覆蓋同名任務
    let output = Command::new(r"C:\Windows\System32\schtasks.exe")
        .args([
            "/Create",
            "/TN",
            TASK_NAME,
            "/TR",
            &format!("\"{}\" --hidden", exe_str),
            "/SC",
            "ONLOGON",
            "/RL",
            "HIGHEST",
            "/F",
        ])
        .output()
        .map_err(|e| format!("schtasks 執行失敗: {}", e))?;

    if output.status.success() {
        println!("已建立開機自動啟動排程: {}", TASK_NAME);
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(format!("schtasks 建立失敗: {}", stderr.trim()))
    }
}

/// 清理舊版 Registry Run Key
#[cfg(target_os = "windows")]
fn cleanup_registry_run_key() {
    use winreg::enums::*;
    use winreg::RegKey;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if let Ok(run_key) = hkcu.open_subkey_with_flags(
        r"Software\Microsoft\Windows\CurrentVersion\Run",
        KEY_READ | KEY_WRITE,
    ) {
        for value_name in ["FeilingClient", "斐嶺資訊客戶端", "feiling-client"] {
            if run_key.delete_value(value_name).is_ok() {
                println!("已清理舊版 Registry 自動啟動項: {value_name}");
            }
        }
    }
}

/// 非系統管理員無法建立 highest-privilege task 時，至少確保登入後會啟動。
#[cfg(target_os = "windows")]
fn register_current_user_run_key() -> Result<(), String> {
    use winreg::enums::*;
    use winreg::RegKey;

    let exe_path = std::env::current_exe().map_err(|e| format!("無法取得程式路徑: {e}"))?;
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (run_key, _) = hkcu
        .create_subkey(r"Software\Microsoft\Windows\CurrentVersion\Run")
        .map_err(|e| format!("無法開啟 Run Key: {e}"))?;
    run_key
        .set_value(
            "FeilingClient",
            &format!("\"{}\" --hidden", exe_path.to_string_lossy()),
        )
        .map_err(|e| format!("無法寫入 Run Key: {e}"))
}
