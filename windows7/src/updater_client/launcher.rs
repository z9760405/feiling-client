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
    #[cfg(all(windows, feature = "win7-lab"))]
    if std::env::var("COMPUTERNAME").unwrap_or_default().to_uppercase() != "USER-PC"
        || !semver::Version::parse(target_version).map(|v| v.pre.as_str().starts_with("win7.acceptance")).unwrap_or(false)
    { return Err(UpdateError::LaunchFailed("Invalid isolated update target".into())); }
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
        // The updater reads instructions from C:\ProgramData\FeilingClient; see the function.
        crate::product_contract::ensure_private_service_state_dir().map_err(|e| {
            UpdateError::LaunchFailed(format!(
                "更新已停止：{e}。請聯絡斐嶺資訊，或改用安裝檔更新。"
            ))
        })?;
        // Run outside Program Files so the updater can replace itself and a
        // rollback can replace the complete installation directory.
        //
        // The update file was downloaded and checked in the account's own data folder, which any
        // program of that account can write to without administrator rights. The updater does not
        // check anything itself, so what it is handed must not be replaceable after the check:
        // both files are copied into the administrators-only folder and the signature is checked
        // again on that copy.
        let (runner_path, staged_package) = stage_for_elevated_updater(
            &crate::product_contract::update_stage_dir(),
            update_package_path,
            &updater_path,
            |staged| crate::update_signature::verify_package(staged, "windows7", target_version),
        )?;

        launch_windows_updater_elevated(
            &runner_path,
            &staged_package,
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

/// Empties `stage`, copies the update file and the updater into it and checks the copy of the
/// update file with `verify`. Returns (updater copy, update file copy). Nothing is left in `stage`
/// when the check fails.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn stage_for_elevated_updater(
    stage: &std::path::Path,
    package: &std::path::Path,
    updater: &std::path::Path,
    verify: impl FnOnce(&std::path::Path) -> Result<(), String>,
) -> Result<(PathBuf, PathBuf), UpdateError> {
    if stage.exists() {
        std::fs::remove_dir_all(stage)
            .map_err(|e| UpdateError::Io(format!("無法清除更新暫存資料夾: {}", e)))?;
    }
    std::fs::create_dir_all(stage)
        .map_err(|e| UpdateError::Io(format!("無法建立更新暫存資料夾: {}", e)))?;
    let name = package
        .file_name()
        .ok_or_else(|| UpdateError::Io("更新檔路徑無效".to_string()))?;
    let staged_package = stage.join(name);
    let runner = stage.join(crate::product_contract::WINDOWS_UPDATER_RUNNER_EXE);
    let copied = std::fs::copy(package, &staged_package)
        .and_then(|_| std::fs::copy(updater, &runner))
        .map_err(|e| UpdateError::Io(format!("無法準備更新檔: {}", e)));
    let checked = copied.and_then(|_| {
        verify(&staged_package).map_err(|error| {
            UpdateError::LaunchFailed(format!("更新檔未通過發行者簽章驗證，已拒絕: {error}"))
        })
    });
    if let Err(error) = checked {
        let _ = std::fs::remove_dir_all(stage);
        return Err(error);
    }
    Ok((runner, staged_package))
}

/// 檢查 Updater 是否存在
pub fn is_updater_available() -> bool {
    get_updater_path().map(|p| p.exists()).unwrap_or(false)
}

/// macOS 自更新（當 updater 不存在時的備用方案）
///
/// 直接在主程式內替換 .app bundle：
/// 1. 用 tar 解壓 tar.gz 到暫存目錄
/// 2. 找到新的 .app
/// 3. 用 shell script 在主程式退出後替換並重啟
#[cfg(target_os = "macos")]
pub async fn perform_macos_self_update(
    update_package_path: &std::path::PathBuf,
    _target_version: &str,
) -> Result<(), UpdateError> {
    use std::process::Command;

    // 1. 建立暫存解壓目錄
    let extract_dir = crate::product_contract::local_data_dir()
        .join(crate::product_contract::UPDATES_DIR_NAME)
        .join("extracted");
    if extract_dir.exists() {
        std::fs::remove_dir_all(&extract_dir)
            .map_err(|e| UpdateError::Io(format!("清理暫存目錄失敗: {}", e)))?;
    }
    std::fs::create_dir_all(&extract_dir)
        .map_err(|e| UpdateError::Io(format!("建立暫存目錄失敗: {}", e)))?;

    // 2. 使用系統 tar 解壓
    let status = Command::new("tar")
        .args([
            "-xzf",
            update_package_path.to_str().unwrap_or(""),
            "-C",
            extract_dir.to_str().unwrap_or(""),
        ])
        .status()
        .map_err(|e| UpdateError::Io(format!("tar 執行失敗: {}", e)))?;

    if !status.success() {
        return Err(UpdateError::Io("tar 解壓縮失敗".to_string()));
    }

    // 3. 在解壓目錄中找到 .app bundle
    let new_app = std::fs::read_dir(&extract_dir)
        .map_err(|e| UpdateError::Io(e.to_string()))?
        .filter_map(|e| e.ok())
        .find(|e| e.path().is_dir() && e.path().extension().and_then(|s| s.to_str()) == Some("app"))
        .map(|e| e.path())
        .ok_or_else(|| UpdateError::Io("解壓縮後找不到 .app bundle".to_string()))?;

    // 4. 取得目前 .app 的安裝路徑
    let install_dir = get_app_install_dir()?;

    // 5. ad-hoc 簽名新 .app
    let _ = Command::new("codesign")
        .args(["--force", "--deep", "--sign", "-"])
        .arg(&new_app)
        .status();

    // 6. 建立 shell script，在主程式退出後替換 .app 並重啟
    let script = format!(
        r#"#!/bin/bash
sleep 2
/bin/rm -rf "{dest}"
/bin/mv "{src}" "{dest}"
/usr/bin/xattr -cr "{dest}" 2>/dev/null || true
sleep 0.8
/usr/bin/open -n "{dest}"
/bin/rm -- "$0"
"#,
        dest = install_dir.to_string_lossy(),
        src = new_app.to_string_lossy(),
    );

    let script_path = crate::product_contract::local_data_dir()
        .join(crate::product_contract::UPDATES_DIR_NAME)
        .join("apply-update.sh");
    std::fs::write(&script_path, &script)
        .map_err(|e| UpdateError::Io(format!("寫入更新腳本失敗: {}", e)))?;

    Command::new("/bin/chmod")
        .args(["+x", script_path.to_str().unwrap_or("")])
        .status()
        .map_err(|e| UpdateError::Io(format!("chmod 失敗: {}", e)))?;

    // 用 nohup 確保 bash script 在主程式退出後繼續執行
    let script_str = script_path.to_str().unwrap_or("").to_string();
    Command::new("/bin/bash")
        .args([
            "-c",
            &format!(
                "nohup /bin/bash '{}' </dev/null >/dev/null 2>&1 &",
                script_str
            ),
        ])
        .spawn()
        .map_err(|e| UpdateError::LaunchFailed(format!("啟動更新腳本失敗: {}", e)))?;

    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("feiling-stage-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let (package, updater, stage) = (root.join("feiling-client-9.9.9.zip"), root.join("updater.exe"), root.join("stage"));
        std::fs::write(&package, b"package bytes").unwrap();
        std::fs::write(&updater, b"updater bytes").unwrap();
        (root, package, updater, stage)
    }

    #[test]
    fn the_updater_is_handed_copies_that_were_checked_where_they_now_are() {
        let (root, package, updater, stage) = fixture("ok");
        // 上一次留下的東西會被清掉。
        std::fs::create_dir_all(stage.join("feiling-client-9.9.8.extracted")).unwrap();
        let mut checked = None;
        let (runner, staged) = stage_for_elevated_updater(&stage, &package, &updater, |path| {
            checked = Some((path.to_path_buf(), std::fs::read(path).unwrap()));
            Ok(())
        }).unwrap();
        assert_eq!(staged, stage.join("feiling-client-9.9.9.zip"));
        assert_eq!(runner, stage.join(crate::product_contract::WINDOWS_UPDATER_RUNNER_EXE));
        assert_eq!(checked.unwrap(), (staged.clone(), b"package bytes".to_vec()));
        assert_eq!(std::fs::read(&runner).unwrap(), b"updater bytes");
        assert!(!stage.join("feiling-client-9.9.8.extracted").exists());
        // 之後再動原本下載資料夾裡的檔，交給更新程式的那一份不受影響。
        std::fs::write(&package, b"swapped after the check").unwrap();
        assert_eq!(std::fs::read(&staged).unwrap(), b"package bytes");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_copy_that_fails_the_check_is_not_left_behind() {
        let (root, package, updater, stage) = fixture("refused");
        let result = stage_for_elevated_updater(&stage, &package, &updater, |_| Err("no publisher signature".into()));
        assert!(matches!(result, Err(UpdateError::LaunchFailed(_))));
        assert!(!stage.exists());
        std::fs::remove_dir_all(root).unwrap();
    }
}
