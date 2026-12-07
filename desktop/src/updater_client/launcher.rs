//! Updater 啟動模組
//!
//! 負責啟動獨立的 Updater 程式來執行實際的更新操作

use super::UpdateError;
use std::path::PathBuf;
#[cfg(not(target_os = "windows"))]
use std::process::Command;

#[cfg(target_os = "windows")]
fn launch_windows_updater_elevated(
    updater_path: &std::path::Path,
    update_package_path: &std::path::Path,
    install_dir: &std::path::Path,
    current_pid: u32,
    target_version: &str,
) -> Result<(), UpdateError> {
    if crate::service_host::is_service() {
        std::process::Command::new(updater_path)
            .arg("--update-package").arg(update_package_path)
            .arg("--target-path").arg(install_dir)
            .arg("--main-pid").arg(current_pid.to_string())
            .arg("--version").arg(target_version)
            .spawn().map_err(|e| UpdateError::LaunchFailed(e.to_string()))?;
        return Ok(());
    }
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

    fn wide(value: &std::ffi::OsStr) -> Vec<u16> {
        value.encode_wide().chain(std::iter::once(0)).collect()
    }

    let operation = wide(std::ffi::OsStr::new("runas"));
    let executable = wide(updater_path.as_os_str());
    let parameters = format!(
        "--update-package \"{}\" --target-path \"{}\" --main-pid {} --version \"{}\"",
        update_package_path.display(),
        install_dir.display(),
        current_pid,
        target_version
    );
    let parameters = wide(std::ffi::OsStr::new(&parameters));

    let result = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(operation.as_ptr()),
            PCWSTR(executable.as_ptr()),
            PCWSTR(parameters.as_ptr()),
            PCWSTR::null(),
            SW_HIDE,
        )
    };

    if result.0 as isize <= 32 {
        return Err(UpdateError::LaunchFailed(format!(
            "無法以系統管理員權限啟動 updater（ShellExecuteW={}）",
            result.0 as isize
        )));
    }

    Ok(())
}

/// 取得 Updater 執行檔路徑
///
/// 會依序在以下位置尋找 updater：
/// 1. 與主程式同目錄
/// 2. bin/ 子目錄（開發時 / 資源目錄）
/// 3. macOS: Contents/Resources/bin/
pub fn get_updater_path() -> Result<PathBuf, UpdateError> {
    let current_exe =
        std::env::current_exe().map_err(|e| UpdateError::Io(format!("無法取得程式路徑: {}", e)))?;

    let exe_dir = current_exe
        .parent()
        .ok_or_else(|| UpdateError::Io("無法取得程式目錄".to_string()))?;

    #[cfg(target_os = "windows")]
    let updater_name = crate::product_contract::WINDOWS_UPDATER_EXE;

    #[cfg(not(target_os = "windows"))]
    let updater_name = "updater";

    // 候選路徑列表
    let candidates = vec![
        // 1. 與主程式同目錄（標準部署位置）
        exe_dir.join(updater_name),
        // 2. bin/ 子目錄（開發時）
        exe_dir.join("bin").join(updater_name),
        #[cfg(target_os = "macos")]
        // 3. macOS: Contents/Resources/bin/（bundle 資源）
        exe_dir
            .parent()
            .and_then(|p| Some(p.join("Resources").join("bin").join(updater_name)))
            .unwrap_or_else(|| exe_dir.join(updater_name)),
    ];

    // 尋找存在的 updater
    for path in &candidates {
        if path.exists() {
            return Ok(path.clone());
        }
    }

    Err(UpdateError::LaunchFailed(format!(
        "找不到 updater 執行檔，請確認已正確安裝"
    )))
}

/// 取得應用程式安裝目錄
pub fn get_app_install_dir() -> Result<PathBuf, UpdateError> {
    let current_exe =
        std::env::current_exe().map_err(|e| UpdateError::Io(format!("無法取得程式路徑: {}", e)))?;

    #[cfg(target_os = "windows")]
    {
        // Windows: 主程式所在目錄
        current_exe
            .parent()
            .map(|p| p.to_path_buf())
            .ok_or_else(|| UpdateError::Io("無法取得程式目錄".to_string()))
    }

    #[cfg(target_os = "macos")]
    {
        // macOS: .app bundle 的路徑
        // 從 .app/Contents/MacOS/executable 往上找到 .app
        let mut path = current_exe.clone();
        for _ in 0..3 {
            if let Some(parent) = path.parent() {
                path = parent.to_path_buf();
            }
        }
        // 確認是 .app bundle
        if path.extension().and_then(|s| s.to_str()) == Some("app") {
            Ok(path)
        } else {
            // 如果不是 .app 結構，返回執行檔所在目錄
            current_exe
                .parent()
                .map(|p| p.to_path_buf())
                .ok_or_else(|| UpdateError::Io("無法取得程式目錄".to_string()))
        }
    }

    #[cfg(target_os = "linux")]
    {
        // Linux: 主程式所在目錄
        current_exe
            .parent()
            .map(|p| p.to_path_buf())
            .ok_or_else(|| UpdateError::Io("無法取得程式目錄".to_string()))
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        Err(UpdateError::UnsupportedPlatform)
    }
}

/// 啟動 Updater 程式
///
/// # Arguments
/// * `update_package_path` - 下載的更新包路徑
/// * `target_version` - 目標版本號
///
/// # Returns
/// * `Ok(())` - Updater 啟動成功（主程式應該在此後關閉自己）
pub fn launch_updater(
    update_package_path: &PathBuf,
    target_version: &str,
) -> Result<(), UpdateError> {
    let updater_path = get_updater_path()?;

    // 檢查 updater 是否存在
    if !updater_path.exists() {
        return Err(UpdateError::LaunchFailed(format!(
            "Updater 不存在: {:?}",
            updater_path
        )));
    }

    let install_dir = get_app_install_dir()?;
    let current_pid = std::process::id();

    #[cfg(target_os = "windows")]
    {
        // Run outside Program Files so the updater can replace itself and a
        // rollback can replace the complete installation directory.
        let (runner_path, package_path) = if crate::service_host::is_service() {
            // The service's own data folder is private to SYSTEM and Administrators.
            let runner_dir = crate::product_contract::local_data_dir()
                .join(crate::product_contract::UPDATES_DIR_NAME);
            std::fs::create_dir_all(&runner_dir)
                .map_err(|e| UpdateError::Io(format!("無法建立 updater 暫存目錄: {}", e)))?;
            let runner_path = runner_dir.join(crate::product_contract::WINDOWS_UPDATER_RUNNER_EXE);
            if runner_path.exists() {
                std::fs::remove_file(&runner_path)
                    .map_err(|e| UpdateError::Io(format!("無法清除舊 updater runner: {}", e)))?;
            }
            std::fs::copy(&updater_path, &runner_path)
                .map_err(|e| UpdateError::Io(format!("無法建立 updater runner: {}", e)))?;
            (runner_path, update_package_path.clone())
        } else {
            // Desktop mode: the download folder belongs to the signed-in account, and any program
            // of that account could swap the files after the signature check. See elevated_stage.
            super::elevated_stage::ensure_private_service_state_dir().map_err(|e| {
                UpdateError::LaunchFailed(format!(
                    "更新已停止：{e}。請聯絡斐嶺資訊，或改用安裝檔更新。"
                ))
            })?;
            let staged = super::elevated_stage::stage_for_elevated_updater(
                &super::elevated_stage::update_stage_dir(),
                update_package_path,
                &updater_path,
                |staged| crate::update_signature::verify_package(staged, super::current_platform(), target_version),
            )?;
            // The updater removes the copy it was given; the download itself is no longer needed.
            let _ = std::fs::remove_file(update_package_path);
            staged
        };

        launch_windows_updater_elevated(
            &runner_path,
            &package_path,
            &install_dir,
            current_pid,
            target_version,
        )?;
    }

    #[cfg(not(target_os = "windows"))]
    {
        Command::new(&updater_path)
            .arg("--update-package")
            .arg(update_package_path)
            .arg("--target-path")
            .arg(&install_dir)
            .arg("--main-pid")
            .arg(current_pid.to_string())
            .arg("--version")
            .arg(target_version)
            .spawn()
            .map_err(|e| UpdateError::LaunchFailed(e.to_string()))?;
    }

    Ok(())
}

/// 檢查 Updater 是否存在
pub fn is_updater_available() -> bool {
    get_updater_path().map(|p| p.exists()).unwrap_or(false)
}

/// A missing updater must not bypass backup and recovery protections.
#[cfg(target_os = "macos")]
pub async fn perform_macos_self_update(
    _update_package_path: &std::path::PathBuf,
    _target_version: &str,
) -> Result<(), UpdateError> {
    Err(UpdateError::LaunchFailed(
        "更新元件遺失，已停止更新以保留原程式與登入資料。請由工程師修復安裝後重試。".into(),
    ))
}

/// 執行更新流程（下載 + 啟動 Updater + 關閉主程式）
///
/// 這是一個便捷函數，會執行完整的更新流程
/// 注意：此函數成功後會關閉應用程式
pub async fn perform_update(
    version_info: &super::VersionInfo,
    progress_callback: Option<Box<dyn Fn(super::download::DownloadProgress) + Send>>,
) -> Result<(), UpdateError> {
    use tokio::sync::mpsc;

    // 1. 設置進度回報
    let (tx, mut rx) = mpsc::channel(100);

    // 如果有回調，在背景處理進度
    if let Some(callback) = progress_callback {
        tokio::spawn(async move {
            while let Some(progress) = rx.recv().await {
                callback(progress);
            }
        });
    }

    // 2. 下載更新包
    let download_result = super::download::download_update(version_info, Some(tx)).await?;

    // 3. 啟動 Updater
    launch_updater(&download_result.file_path, &version_info.latest_version)?;

    // 4. 給 Updater 一點時間啟動
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;

    // 5. 關閉主程式
    // 注意：這裡不直接 exit，讓呼叫者決定如何處理
    // std::process::exit(0);

    Ok(())
}
