//! Windows 系統工具模組 - 提供 Windows 特定的系統修復功能

#[cfg(target_os = "windows")]
use std::process::Command;
#[cfg(target_os = "windows")]
use winreg::enums::*;
#[cfg(target_os = "windows")]
use winreg::RegKey;

/// 執行「修復網路芳鄰」前顯示給使用者的說明。這個工具是把四項安全性設定調低，不是單純的修復。
pub const SMB_FIX_WARNING: &str = "這個工具會調低這台電腦的四項安全性設定，只建議在連不上舊型 NAS、分享資料夾或網路印表機時使用：\n\n\
・允許不需要密碼的來賓身分連線到網路分享\n\
・不再要求網路分享連線必須簽署\n\
・關閉列印連線的加強驗證\n\
・允許非系統管理員安裝印表機驅動程式\n\n\
執行前的設定會先記下來，之後可以用「還原網路芳鄰設定」改回去。";

#[cfg(target_os = "windows")]
const POWERSHELL: &str = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";
#[cfg(target_os = "windows")]
const BACKUP_KEY: &str = r"SOFTWARE\FeilingClient\ToolboxBackup\SmbFix";
#[cfg(target_os = "windows")]
const GUEST_KEY: &str = r"SOFTWARE\Policies\Microsoft\Windows\LanmanWorkstation";
#[cfg(target_os = "windows")]
const PRINT_KEY: &str = r"SYSTEM\CurrentControlSet\Control\Print";
#[cfg(target_os = "windows")]
const POINT_AND_PRINT_KEY: &str = r"SOFTWARE\Policies\Microsoft\Windows NT\Printers\PointAndPrint";
/// (登錄機碼, 值名稱)：修復會寫入、還原會改回的三個登錄值。
#[cfg(target_os = "windows")]
const SAVED_VALUES: [(&str, &str); 3] = [
    (GUEST_KEY, "AllowInsecureGuestAuth"),
    (PRINT_KEY, "RpcAuthnLevelPrivacyEnabled"),
    (POINT_AND_PRINT_KEY, "RestrictDriverInstallationToAdministrators"),
];
#[cfg(target_os = "windows")]
const SMB_SIGNING: &str = "RequireSecuritySignature";

/// 修復前的值如何記錄：原本沒有這個值記成 `absent`，有就記數字。
#[cfg(any(target_os = "windows", test))]
fn encode_saved(value: Option<u32>) -> String {
    value.map_or_else(|| "absent".to_string(), |v| v.to_string())
}

#[cfg(any(target_os = "windows", test))]
fn decode_saved(text: &str) -> Result<Option<u32>, String> {
    match text.trim() {
        "absent" => Ok(None),
        number => number
            .parse::<u32>()
            .map(Some)
            .map_err(|_| format!("修復前的紀錄無法辨識：{}", text)),
    }
}

/// 是否留有修復前的設定紀錄（有才顯示得出還原結果）。
#[cfg(target_os = "windows")]
pub fn smb_fix_backup_exists() -> bool {
    RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(BACKUP_KEY).is_ok()
}

/// 第一次修復前把現值記下來。已經有紀錄就不動：第二次執行時的「現值」是修復後的值，
/// 蓋過去會讓還原失去意義。
#[cfg(target_os = "windows")]
fn save_current_settings() -> Result<(), String> {
    if smb_fix_backup_exists() {
        return Ok(());
    }
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let mut saved: Vec<(&str, String)> = Vec::new();
    for (path, name) in SAVED_VALUES {
        let current = match hklm.open_subkey(path) {
            Ok(key) => match key.get_value::<u32, _>(name) {
                Ok(value) => Some(value),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(format!("無法讀取 {}：{}", name, e)),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(format!("無法讀取 {}：{}", name, e)),
        };
        saved.push((name, encode_saved(current)));
    }
    // 舊版 Windows 沒有這個指令，記成 unknown，還原時略過。
    let signing = run_powershell("(Get-SmbClientConfiguration).RequireSecuritySignature")
        .map(|out| out.trim().to_string())
        .ok()
        .filter(|out| out == "True" || out == "False")
        .unwrap_or_else(|| "unknown".to_string());
    saved.push((SMB_SIGNING, signing));

    // 全部讀完才建立紀錄；寫到一半失敗就整筆刪掉，不留半份。
    let (key, _) = hklm
        .create_subkey(BACKUP_KEY)
        .map_err(|e| format!("無法記錄修復前的設定：{}", e))?;
    for (name, value) in &saved {
        if let Err(e) = key.set_value(name, value) {
            let _ = hklm.delete_subkey_all(BACKUP_KEY);
            return Err(format!("無法記錄修復前的設定：{}", e));
        }
    }
    Ok(())
}

/// 把「修復網路芳鄰」改過的四項設定改回修復前的值。
#[cfg(target_os = "windows")]
pub async fn restore_smb_settings() -> Result<String, String> {
    tokio::task::spawn_blocking(|| {
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        let backup = hklm
            .open_subkey(BACKUP_KEY)
            .map_err(|_| "這台電腦沒有修復前的設定紀錄（沒有用這個版本執行過修復），沒有東西可以還原。".to_string())?;
        let mut failures: Vec<String> = Vec::new();
        for (path, name) in SAVED_VALUES {
            let outcome = backup
                .get_value::<String, _>(name)
                .map_err(|e| format!("讀不到紀錄：{}", e))
                .and_then(|text| decode_saved(&text))
                .and_then(|original| match original {
                    Some(value) => hklm
                        .create_subkey(path)
                        .and_then(|(key, _)| key.set_value(name, &value))
                        .map_err(|e| e.to_string()),
                    None => match hklm.open_subkey_with_flags(path, KEY_SET_VALUE) {
                        Ok(key) => match key.delete_value(name) {
                            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                            _ => Ok(()),
                        },
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                        Err(e) => Err(e.to_string()),
                    },
                });
            if let Err(e) = outcome {
                failures.push(format!("❌ {}：{}", name, e));
            }
        }
        match backup.get_value::<String, _>(SMB_SIGNING).as_deref() {
            Ok("True") => {
                if let Err(e) = run_powershell("Set-SmbClientConfiguration -RequireSecuritySignature $true -Force") {
                    failures.push(format!("❌ SMB 簽署：{}", e));
                }
            }
            Ok("False") => {
                if let Err(e) = run_powershell("Set-SmbClientConfiguration -RequireSecuritySignature $false -Force") {
                    failures.push(format!("❌ SMB 簽署：{}", e));
                }
            }
            _ => {}
        }
        if !failures.is_empty() {
            // 紀錄留著，排除原因後可以再按一次。
            return Err(format!(
                "有設定沒有改回去，請確認是否以系統管理員身分執行後再試一次：\n\n{}",
                failures.join("\n")
            ));
        }
        drop(backup);
        let _ = hklm.delete_subkey_all(BACKUP_KEY);
        Ok("✅ 已還原成修復前的設定。\n\n建議重新啟動電腦讓變更生效。".to_string())
    })
    .await
    .map_err(|e| format!("執行失敗: {}", e))?
}

/// 修復 Windows SMB 和列印安全性設定
///
/// 解決 Windows 24H2 更新後無法訪問網路芳鄰和列印機的問題
#[cfg(target_os = "windows")]
pub async fn fix_smb_settings() -> Result<String, String> {
    // 在獨立線程執行以避免阻塞 UI
    tokio::task::spawn_blocking(|| {
        // 記不下修復前的設定就不動手：之後會沒辦法還原。
        save_current_settings()?;

        let mut results: Vec<String> = Vec::new();

        // 1. 啟用不安全的來賓登入 (Insecure Guest Logon)
        match enable_insecure_guest_logon() {
            Ok(_) => results.push("✅ 已啟用不安全的來賓登入".to_string()),
            Err(e) => results.push(format!("❌ 來賓登入設定失敗: {}", e)),
        }

        // 2. 修改列印安全性設定
        match fix_print_security() {
            Ok(_) => results.push("✅ 已修改列印 RPC 與驅動安裝限制".to_string()),
            Err(e) => results.push(format!("❌ 列印設定失敗: {}", e)),
        }

        // 3. 關閉 SMB 簽署強制要求
        match disable_smb_signing() {
            Ok(_) => results.push("✅ 已關閉 SMB 簽署強制要求".to_string()),
            Err(e) => results.push(format!("⚠️ SMB 簽署設定: {}", e)),
        }

        // 組合結果訊息
        let message = if results.iter().all(|r| r.starts_with("✅")) {
            format!(
                "修復成功！\n\n{}\n\n⚠️ 建議重新啟動電腦以確保所有變更生效。\n要改回原本的設定，請按「還原網路芳鄰設定」。",
                results.join("\n")
            )
        } else {
            format!(
                "部分設定完成：\n\n{}\n\n💡 提示：請確認是否以「管理員身份」執行本程式。",
                results.join("\n")
            )
        };

        Ok(message)
    })
    .await
    .map_err(|e| format!("執行失敗: {}", e))?
}

/// 啟用不安全的來賓登入
#[cfg(target_os = "windows")]
fn enable_insecure_guest_logon() -> Result<(), String> {
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);

    let (key, _) = hklm
        .create_subkey(GUEST_KEY)
        .map_err(|e| format!("無法開啟註冊表: {}", e))?;

    key.set_value("AllowInsecureGuestAuth", &1u32)
        .map_err(|e| format!("無法寫入註冊表: {}", e))?;

    Ok(())
}

/// 修改列印安全性設定
#[cfg(target_os = "windows")]
fn fix_print_security() -> Result<(), String> {
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);

    // 修改 RPC 認證等級
    let (print_key, _) = hklm
        .create_subkey(PRINT_KEY)
        .map_err(|e| format!("無法開啟列印設定: {}", e))?;

    print_key
        .set_value("RpcAuthnLevelPrivacyEnabled", &0u32)
        .map_err(|e| format!("無法設定 RPC 認證: {}", e))?;

    // 修改驅動安裝權限
    let (pnp_key, _) = hklm
        .create_subkey(POINT_AND_PRINT_KEY)
        .map_err(|e| format!("無法開啟 PointAndPrint 設定: {}", e))?;

    pnp_key
        .set_value("RestrictDriverInstallationToAdministrators", &0u32)
        .map_err(|e| format!("無法設定驅動安裝權限: {}", e))?;

    Ok(())
}

/// 關閉 SMB 簽署強制要求
#[cfg(target_os = "windows")]
fn disable_smb_signing() -> Result<(), String> {
    run_powershell("Set-SmbClientConfiguration -RequireSecuritySignature $false -Force").map(|_| ())
}

/// 執行一行 PowerShell，回傳標準輸出。
#[cfg(target_os = "windows")]
fn run_powershell(command: &str) -> Result<String, String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x08000000;

    let output = Command::new(POWERSHELL)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            command,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("無法執行 PowerShell: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "PowerShell 命令失敗，請確認是否以管理員權限執行。錯誤: {}",
            stderr
        ));
    }

    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_values_round_trip() {
        for value in [None, Some(0), Some(1), Some(u32::MAX)] {
            assert_eq!(decode_saved(&encode_saved(value)), Ok(value));
        }
        assert_eq!(decode_saved(" absent\r\n"), Ok(None));
    }

    #[test]
    fn a_damaged_record_is_not_guessed_at() {
        for bad in ["", "True", "-1", "4294967296", "0x1"] {
            assert!(decode_saved(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_warning_names_every_setting_that_is_lowered() {
        for word in ["來賓", "簽署", "列印", "驅動程式", "還原網路芳鄰設定"] {
            assert!(SMB_FIX_WARNING.contains(word), "{word}");
        }
    }
}
