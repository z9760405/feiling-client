//! 軟體清單收集模組
//!
//! 跨平台收集已安裝的軟體列表

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::process::Command;

/// 軟體資訊
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SoftwareInfo {
    /// 軟體名稱
    pub name: String,
    /// 軟體版本
    pub version: String,
    /// 發行商
    #[serde(skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
    /// 安裝日期
    #[serde(skip_serializing_if = "Option::is_none")]
    pub install_date: Option<String>,
    /// 安裝位置
    #[serde(skip_serializing_if = "Option::is_none")]
    pub install_location: Option<String>,
}

/// 軟體清單收集結果
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SoftwareList {
    #[serde(skip)]
    pub collection_owner: Option<String>,
    /// 收集時間戳記
    pub collected_at: String,
    /// 作業系統
    pub os_type: String,
    /// 軟體列表
    pub software: Vec<SoftwareInfo>,
    /// 總數
    pub total_count: usize,
}

/// 獲取軟體清單緩存文件路徑
pub fn get_software_cache_path() -> PathBuf {
    let mut path = crate::product_contract::local_data_dir();
    std::fs::create_dir_all(&path).ok();
    path.push("software_list.json");
    path
}

/// 收集已安裝的軟體列表
pub async fn collect_software_list() -> Result<SoftwareList, String> {
    let collection_owner = crate::api::API_CLIENT
        .get()
        .and_then(|client| client.network_owner());
    let software = if cfg!(target_os = "macos") {
        collect_macos_software().await?
    } else if cfg!(target_os = "windows") {
        collect_windows_software().await?
    } else {
        return Err("不支援的作業系統".to_string());
    };

    let total_count = software.len();
    let os_type = std::env::consts::OS.to_string();
    let collected_at = chrono::Local::now().to_rfc3339();

    let result = SoftwareList {
        collection_owner,
        collected_at,
        os_type,
        software,
        total_count,
    };

    // 保存到緩存文件
    let _ = save_software_cache(&result).await;

    Ok(result)
}

/// 保存軟體清單到緩存文件
async fn save_software_cache(software_list: &SoftwareList) -> Result<(), String> {
    let path = get_software_cache_path();
    let json =
        serde_json::to_string_pretty(software_list).map_err(|e| format!("序列化失敗: {}", e))?;

    tokio::fs::write(&path, json)
        .await
        .map_err(|e| format!("寫入文件失敗: {}", e))?;

    Ok(())
}

/// 從緩存文件讀取軟體清單
pub async fn load_software_cache() -> Result<SoftwareList, String> {
    let path = get_software_cache_path();

    if !path.exists() {
        return Err("緩存文件不存在".to_string());
    }

    let json = tokio::fs::read_to_string(&path)
        .await
        .map_err(|e| format!("讀取文件失敗: {}", e))?;

    let software_list: SoftwareList =
        serde_json::from_str(&json).map_err(|e| format!("解析 JSON 失敗: {}", e))?;

    Ok(software_list)
}

/// 檢查緩存是否在指定天數內
// pub async fn is_cache_valid(days: i64) -> bool {
//     match load_software_cache().await {
//         Ok(cache) => {
//             if let Ok(collected_time) = chrono::DateTime::parse_from_rfc3339(&cache.collected_at) {
//                 let now = chrono::Local::now();
//                 let duration = now.signed_duration_since(collected_time);
//                 duration.num_days() < days
//             } else {
//                 false
//             }
//         }
//         Err(_) => false,
//     }
// }

/// 收集 macOS 已安裝的軟體
#[cfg(target_os = "macos")]
async fn collect_macos_software() -> Result<Vec<SoftwareInfo>, String> {
    let mut software_list = Vec::new();

    // 方法 1: 從 /Applications 目錄收集
    if let Ok(entries) = std::fs::read_dir("/Applications") {
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str() {
                if name.ends_with(".app") {
                    let app_name = name.trim_end_matches(".app").to_string();

                    // 嘗試從 Info.plist 讀取版本資訊
                    let info_plist_path = entry.path().join("Contents/Info.plist");
                    let version = if info_plist_path.exists() {
                        extract_version_from_plist(&info_plist_path)
                    } else {
                        None
                    };

                    software_list.push(SoftwareInfo {
                        name: app_name,
                        version: version.unwrap_or_else(|| "未知".to_string()),
                        publisher: None,
                        install_date: None,
                        install_location: Some(entry.path().to_string_lossy().to_string()),
                    });
                }
            }
        }
    }

    // 方法 2: 使用 system_profiler 獲取更詳細的資訊
    let profiler_output = tokio::task::spawn_blocking(|| {
        Command::new("system_profiler")
            .args(["SPApplicationsDataType", "-json"])
            .output()
    })
    .await
    .map_err(|e| format!("system_profiler 執行工作失敗: {}", e))?;

    match profiler_output {
        Ok(output) if output.status.success() => {
            if let Ok(json_str) = String::from_utf8(output.stdout) {
                if let Ok(json) = serde_json::from_str::<serde_json::Value>(&json_str) {
                    if let Some(apps) = json["SPApplicationsDataType"].as_array() {
                        for app in apps {
                            let name = app["_name"].as_str().unwrap_or("Unknown").to_string();
                            let version = app["version"].as_str().unwrap_or("Unknown").to_string();
                            let install_location = app["path"].as_str().map(|s| s.to_string());

                            // 避免重複（檢查是否已經在列表中）
                            if !software_list.iter().any(|s| s.name == name) {
                                software_list.push(SoftwareInfo {
                                    name,
                                    version,
                                    publisher: None,
                                    install_date: None,
                                    install_location,
                                });
                            }
                        }
                    }
                }
            }
        }
        _ => {}
    }

    Ok(software_list)
}

/// 從 macOS Info.plist 提取版本號
#[cfg(target_os = "macos")]
fn extract_version_from_plist(path: &PathBuf) -> Option<String> {
    match Command::new("defaults")
        .args([
            "read",
            &path.to_string_lossy(),
            "CFBundleShortVersionString",
        ])
        .output()
    {
        Ok(output) if output.status.success() => String::from_utf8(output.stdout)
            .ok()
            .map(|s| s.trim().to_string()),
        _ => None,
    }
}

/// 收集 Windows 已安裝的軟體
#[cfg(target_os = "windows")]
async fn collect_windows_software() -> Result<Vec<SoftwareInfo>, String> {
    #[cfg(feature = "win7-compat")]
    return tokio::task::spawn_blocking(collect_legacy_registry_software)
        .await
        .map_err(|e| format!("Registry collection task failed: {e}"))?;
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x08000000;

    let mut software_list = Vec::new();

    // 使用 PowerShell 從註冊表讀取已安裝軟體
    // 強制使用 UTF-8 編碼輸出
    let script = r#"
        [Console]::OutputEncoding = [System.Text.Encoding]::UTF8
        $OutputEncoding = [System.Text.Encoding]::UTF8
        chcp 65001 > $null
        $paths = @(
            'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*',
            'HKLM:\Software\Wow6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*',
            'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*',
            'HKCU:\Software\Wow6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*'
        )
        Get-ChildItem Registry::HKEY_USERS -ErrorAction SilentlyContinue |
            Where-Object { $_.PSChildName -match '^S-1-5-21-' } |
            ForEach-Object {
                $paths += "Registry::$($_.Name)\Software\Microsoft\Windows\CurrentVersion\Uninstall\*"
                $paths += "Registry::$($_.Name)\Software\Wow6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*"
            }
        $desktop = Get-ItemProperty -Path $paths -ErrorAction SilentlyContinue |
            Where-Object { $_.DisplayName -and $_.SystemComponent -ne 1 } |
            Select-Object DisplayName, DisplayVersion, Publisher, InstallDate, InstallLocation
        $storeApps = Get-AppxPackage -AllUsers -ErrorAction SilentlyContinue |
            Where-Object { -not $_.IsFramework -and $_.Name } |
            Select-Object @{Name='DisplayName';Expression={$_.Name}},
                          @{Name='DisplayVersion';Expression={$_.Version.ToString()}},
                          @{Name='Publisher';Expression={$_.PublisherId}},
                          @{Name='InstallDate';Expression={$null}},
                          @{Name='InstallLocation';Expression={$_.InstallLocation}}
        @($desktop) + @($storeApps) |
        ConvertTo-Json -Depth 3 -Compress
    "#;

    let output = tokio::task::spawn_blocking(move || {
        Command::new("powershell")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                script,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
    })
    .await
    .map_err(|e| format!("PowerShell 工作失敗: {e}"))?;

    match output {
        Ok(output) if output.status.success() => {
            // 嘗試多種編碼方式解析輸出
            let json_str = if let Ok(s) = String::from_utf8(output.stdout.clone()) {
                s
            } else {
                // 嘗試移除 BOM 和使用 lossy 轉換
                let stdout = &output.stdout;

                // 檢查是否有 UTF-16 LE BOM (FF FE)
                if stdout.len() >= 2 && stdout[0] == 0xFF && stdout[1] == 0xFE {
                    // 使用 UTF-16 LE 解碼
                    let utf16_data: Vec<u16> = stdout[2..]
                        .chunks_exact(2)
                        .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
                        .collect();
                    String::from_utf16_lossy(&utf16_data)
                } else {
                    // 使用 lossy UTF-8 轉換
                    String::from_utf8_lossy(&output.stdout).to_string()
                }
            };

            // PowerShell 可能返回單個對象或數組
            match serde_json::from_str::<serde_json::Value>(&json_str) {
                Ok(json) => {
                    let apps = if json.is_array() {
                        json.as_array().unwrap().clone()
                    } else {
                        vec![json]
                    };

                    let mut seen = std::collections::HashSet::new();
                    for app in apps {
                        let name = app["DisplayName"].as_str().unwrap_or("Unknown").to_string();
                        let version = app["DisplayVersion"]
                            .as_str()
                            .unwrap_or("Unknown")
                            .to_string();
                        let publisher = app["Publisher"].as_str().map(|s| s.to_string());
                        let install_date = app["InstallDate"].as_str().map(|s| s.to_string());
                        let install_location =
                            app["InstallLocation"].as_str().map(|s| s.to_string());

                        if name == "Unknown" {
                            continue;
                        }
                        let dedupe_key = format!(
                            "{}\u{0}{}\u{0}{}",
                            name.to_lowercase(),
                            version.to_lowercase(),
                            publisher.as_deref().unwrap_or("").to_lowercase()
                        );
                        if !seen.insert(dedupe_key) {
                            continue;
                        }

                        software_list.push(SoftwareInfo {
                            name,
                            version,
                            publisher,
                            install_date,
                            install_location,
                        });
                    }
                }
                Err(e) => {
                    return Err(format!("JSON 解析失敗: {}", e));
                }
            }
        }
        Err(e) => {
            return Err(format!("執行 PowerShell 失敗: {}", e));
        }
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!("PowerShell 命令執行失敗: {}", stderr));
        }
    }

    Ok(software_list)
}

#[cfg(all(target_os = "windows", feature = "win7-compat"))]
fn collect_legacy_registry_software() -> Result<Vec<SoftwareInfo>, String> {
    use winreg::{enums::*, RegKey};
    let mut roots = vec![RegKey::predef(HKEY_LOCAL_MACHINE), RegKey::predef(HKEY_CURRENT_USER)];
    let users = RegKey::predef(HKEY_USERS);
    for sid in users.enum_keys().flatten().filter(|s| s.starts_with("S-1-5-21-") && !s.ends_with("_Classes")) {
        if let Ok(key) = users.open_subkey_with_flags(sid, KEY_READ) { roots.push(key); }
    }
    let mut apps = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut opened = 0;
    let mut unreadable = 0;
    for root in roots {
        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            let key = match root.open_subkey_with_flags(r"Software\Microsoft\Windows\CurrentVersion\Uninstall", KEY_READ | view) {
                Ok(key) => key,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => { unreadable += 1; continue; }
            };
            opened += 1;
            for name in key.enum_keys() {
                let name = match name { Ok(name) => name, Err(_) => { unreadable += 1; continue; } };
                let app = match key.open_subkey_with_flags(name, KEY_READ | view) {
                    Ok(app) => app, Err(_) => { unreadable += 1; continue; }
                };
                if app.get_value::<u32, _>("SystemComponent").unwrap_or(0) == 1 { continue; }
                let name = app.get_value::<String, _>("DisplayName").unwrap_or_default();
                let name = name.trim().to_string();
                if name.is_empty() { continue; }
                let version = app.get_value::<String, _>("DisplayVersion").unwrap_or_else(|_| "Unknown".into());
                let publisher = app.get_value::<String, _>("Publisher").ok();
                let identity = (name.to_lowercase(), version.to_lowercase(), publisher.as_deref().unwrap_or("").to_lowercase());
                if !seen.insert(identity) { continue; }
                apps.push(SoftwareInfo { name, version, publisher,
                    install_date: app.get_value("InstallDate").ok(),
                    install_location: app.get_value("InstallLocation").ok(),
                });
            }
        }
    }
    if opened == 0 || unreadable > 0 {
        return Err(format!("Registry inventory incomplete: opened={opened} unreadable={unreadable}"));
    }
    apps.sort_by_key(|app| app.name.to_lowercase());
    crate::app_log::log(&format!("Win7 registry software collection completed: count={}", apps.len()));
    Ok(apps)
}

/// 非 macOS 平台的佔位符
#[cfg(not(target_os = "macos"))]
async fn collect_macos_software() -> Result<Vec<SoftwareInfo>, String> {
    Err("不支援的平台".to_string())
}

/// 非 Windows 平台的佔位符
#[cfg(not(target_os = "windows"))]
async fn collect_windows_software() -> Result<Vec<SoftwareInfo>, String> {
    Err("不支援的平台".to_string())
}
