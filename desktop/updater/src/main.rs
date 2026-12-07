//! 斐嶺資訊客戶端自動更新程式
//!
//! 這是一個獨立的執行檔，負責：
//! 1. 等待主程式完全結束
//! 2. 備份舊版本（可選）
//! 3. 解壓縮並替換檔案
//! 4. 重新啟動主程式

use clap::Parser;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;
use sysinfo::{ProcessesToUpdate, System};
mod directory_transaction;
#[cfg(target_os = "macos")]
mod macos_transaction;
#[cfg(target_os = "macos")]
#[allow(dead_code)]
#[path = "../../shared/update_health.rs"]
mod update_health;

#[path = "../../src/product_contract.rs"]
mod product_contract;
#[cfg(target_os = "windows")]
mod service_update;

/// 斐嶺資訊客戶端更新程式
#[derive(Parser, Debug)]
#[command(author, version, about)]
struct Args {
    /// 更新包路徑
    #[arg(long)]
    update_package: PathBuf,

    /// 目標安裝路徑
    #[arg(long)]
    target_path: PathBuf,

    /// 主程式的 PID
    #[arg(long)]
    main_pid: u32,

    /// 目標版本號
    #[arg(long)]
    version: String,

    /// 是否備份舊版本
    #[arg(long, default_value = "true")]
    backup: bool,
}

fn main() {
    #[cfg(target_os = "macos")]
    if std::env::args().nth(1).as_deref() == Some("--recover-macos") {
        if let Err(e) = macos_transaction::recover_login() { eprintln!("macOS recovery deferred: {e}"); std::process::exit(1); }
        return;
    }
    let args = Args::parse();
    #[cfg(target_os = "macos")]
    {
        if let Err(e) = macos_transaction::run(&args) { eprintln!("macOS update failed: {e}"); std::process::exit(1); }
        return;
    }
    #[cfg(target_os = "windows")]
    if product_contract::service_profile().is_some() {
        match service_update::run(&args) {
            Ok(()) => return,
            Err(error) => { eprintln!("Service update failed: {error}"); std::process::exit(1); }
        }
    }

    println!("========================================");
    println!("  斐嶺資訊客戶端更新程式");
    println!("========================================");
    println!("更新包: {:?}", args.update_package);
    println!("目標路徑: {:?}", args.target_path);
    println!("主程式 PID: {}", args.main_pid);
    println!("目標版本: {}", args.version);
    println!("----------------------------------------");

    // 1. 等待主程式結束
    println!("[1/5] 等待主程式結束...");
    if !wait_for_process_exit(args.main_pid, 30) {
        eprintln!("錯誤: 主程式未在時限內結束");
        exit_with_error(1);
    }
    println!("      主程式已結束");

    // 2. 額外等待確保檔案解鎖
    println!("[2/5] 確認檔案可寫入...");
    std::thread::sleep(Duration::from_secs(1));

    #[cfg(target_os = "windows")]
    {
        let main_exe = args.target_path.join(product_contract::WINDOWS_MAIN_EXE);
        if main_exe.exists() && !wait_for_file_unlocked(&main_exe, 10) {
            eprintln!("錯誤: 無法寫入主程式檔案，可能仍被鎖定");
            exit_with_error(1);
        }
    }
    println!("      檔案可寫入");

    // 3. 備份舊版本（如果需要）
    if let Err(error) = directory_transaction::require_backup(args.backup, || backup_old_version(&args.target_path)) {
        eprintln!("Update aborted before replacement: {error}");
        exit_with_error(1);
    }

    // 4. 解壓縮並替換檔案
    println!("[4/5] 解壓縮更新包...");
    if let Err(e) = extract_and_replace(&args.update_package, &args.target_path) {
        eprintln!("錯誤: 更新失敗: {}", e);

        // 嘗試回滾
        println!("嘗試回滾...");
        if let Err(re) = rollback(&args.target_path) {
            eprintln!("回滾失敗: {}", re);
        }

        exit_with_error(1);
    }
    println!("      更新完成");

    // 4.5 清理舊名稱的 exe（重裝後統一為 FeilingClient.exe）
    #[cfg(target_os = "windows")]
    {
        for old_name in product_contract::LEGACY_WINDOWS_MAIN_EXES {
            let old_exe = args.target_path.join(old_name);
            if old_exe.exists() {
                match std::fs::remove_file(&old_exe) {
                    Ok(_) => println!("      已清理舊版執行檔: {}", old_name),
                    Err(e) => eprintln!("      警告: 無法刪除 {}: {}", old_name, e),
                }
            }
        }

        if let Err(e) = update_windows_display_version(&args.version) {
            eprintln!("      警告: 無法同步 Windows 顯示版本: {}", e);
        }
    }

    // 5. 清理並重啟主程式
    println!("[5/5] 啟動新版本...");
    if let Err(e) = cleanup_and_restart(&args.target_path, &args.update_package) {
        eprintln!("警告: 啟動失敗: {}", e);
        eprintln!("請手動啟動程式");
        exit_with_error(1);
    }

    println!("========================================");
    println!("  更新完成！");
    println!("========================================");
}

/// 等待指定進程結束
fn wait_for_process_exit(pid: u32, timeout_secs: u64) -> bool {
    let start = std::time::Instant::now();
    let timeout = Duration::from_secs(timeout_secs);
    let target_pid = sysinfo::Pid::from_u32(pid);

    loop {
        let mut sys = System::new();
        // 只刷新特定進程
        sys.refresh_processes(ProcessesToUpdate::Some(&[target_pid]), true);

        // 檢查進程是否還存在
        if sys.process(target_pid).is_none() {
            return true;
        }

        if start.elapsed() > timeout {
            return false;
        }

        print!(".");
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// 等待檔案解鎖（Windows 專用）
#[cfg(target_os = "windows")]
fn wait_for_file_unlocked(path: &PathBuf, timeout_secs: u64) -> bool {
    let start = std::time::Instant::now();
    let timeout = Duration::from_secs(timeout_secs);

    loop {
        // 嘗試以獨占寫入模式開啟檔案
        if std::fs::OpenOptions::new().write(true).open(path).is_ok() {
            return true;
        }

        if start.elapsed() > timeout {
            return false;
        }

        std::thread::sleep(Duration::from_millis(500));
    }
}

/// 備份舊版本
fn backup_old_version(target_path: &PathBuf) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        if target_path.extension().and_then(|s| s.to_str()) != Some("app") {
            return Err("Expected an application bundle".into());
        }
        directory_transaction::backup(target_path, copy_macos_bundle)
    }

    #[cfg(not(target_os = "macos"))]
    {
        directory_transaction::backup(target_path, copy_directory_contents)
    }
}

fn copy_directory_contents(source: &std::path::Path, destination: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(destination).map_err(|e| e.to_string())?;
    for entry in std::fs::read_dir(source).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let source_path = entry.path();
        let destination_path = destination.join(entry.file_name());
        if source_path.is_dir() {
            copy_directory_contents(&source_path, &destination_path)?;
        } else {
            std::fs::copy(&source_path, &destination_path).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn copy_macos_bundle(source: &std::path::Path, destination: &std::path::Path) -> Result<(), String> {
    if destination.exists() {
        std::fs::remove_dir_all(destination).map_err(|e| e.to_string())?;
    }
    let status = Command::new("/usr/bin/ditto")
        .arg(source)
        .arg(destination)
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("ditto 複製失敗: {}", status))
    }
}

/// 解壓縮並替換檔案
fn extract_and_replace(package_path: &PathBuf, target_path: &PathBuf) -> Result<(), String> {
    // 根據副檔名決定解壓縮方式
    let extension = package_path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("");

    // 建立暫存解壓目錄
    let extract_dir = package_path.with_extension("extracted");
    if extract_dir.exists() {
        std::fs::remove_dir_all(&extract_dir).map_err(|e| e.to_string())?;
    }
    std::fs::create_dir_all(&extract_dir).map_err(|e| e.to_string())?;

    // 解壓縮
    if extension == "zip" {
        extract_zip(package_path, &extract_dir)?;
    } else if extension == "gz" || package_path.to_string_lossy().ends_with(".tar.gz") {
        extract_tar_gz(package_path, &extract_dir)?;
    } else {
        return Err(format!("不支援的壓縮格式: {}", extension));
    }

    // 複製檔案到目標目錄
    copy_extracted_files(&extract_dir, target_path)?;

    // 清理解壓目錄
    let _ = std::fs::remove_dir_all(&extract_dir);

    Ok(())
}

/// 解壓 ZIP 檔案
fn extract_zip(zip_path: &PathBuf, extract_dir: &PathBuf) -> Result<(), String> {
    let file = std::fs::File::open(zip_path).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;

    for i in 0..archive.len() {
        let mut file = archive.by_index(i).map_err(|e| e.to_string())?;
        let outpath = extract_dir.join(file.mangled_name());

        if file.is_dir() {
            std::fs::create_dir_all(&outpath).map_err(|e| e.to_string())?;
        } else {
            if let Some(parent) = outpath.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let mut outfile = std::fs::File::create(&outpath).map_err(|e| e.to_string())?;
            std::io::copy(&mut file, &mut outfile).map_err(|e| e.to_string())?;
        }

        // 設置執行權限（Unix）
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Some(mode) = file.unix_mode() {
                std::fs::set_permissions(&outpath, std::fs::Permissions::from_mode(mode))
                    .map_err(|e| e.to_string())?;
            }
        }
    }

    Ok(())
}

/// 解壓 tar.gz 檔案
fn extract_tar_gz(tar_gz_path: &PathBuf, extract_dir: &PathBuf) -> Result<(), String> {
    let file = std::fs::File::open(tar_gz_path).map_err(|e| e.to_string())?;
    let gz_decoder = flate2::read::GzDecoder::new(file);
    let mut archive = tar::Archive::new(gz_decoder);

    archive.unpack(extract_dir).map_err(|e| e.to_string())?;

    Ok(())
}

/// 複製解壓後的檔案到目標目錄
fn copy_extracted_files(extract_dir: &PathBuf, target_path: &PathBuf) -> Result<(), String> {
    // 找出解壓後的根目錄（可能是直接檔案或包含一個子目錄）
    let entries: Vec<_> = std::fs::read_dir(extract_dir)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok())
        .collect();

    // 確定來源目錄
    let source_dir = if entries.len() == 1 && entries[0].path().is_dir() {
        // 如果只有一個子目錄，使用它
        entries[0].path()
    } else {
        // 否則使用解壓目錄本身
        extract_dir.clone()
    };

    #[cfg(target_os = "macos")]
    {
        // macOS: 如果目標是 .app bundle，需要特殊處理
        if target_path.extension().and_then(|s| s.to_str()) == Some("app") {
            println!("      macOS .app bundle 更新模式");

            // 找到解壓縮後的 .app（可能在子目錄中）
            let new_app_path = if source_dir.extension().and_then(|s| s.to_str()) == Some("app") {
                source_dir.clone()
            } else {
                // 在 source_dir 中尋找 .app
                let mut found_app = None;
                for entry in std::fs::read_dir(&source_dir).map_err(|e| e.to_string())? {
                    let entry = entry.map_err(|e| e.to_string())?;
                    let path = entry.path();
                    if path.is_dir()
                        && path.extension().and_then(|s| s.to_str()) == Some("app")
                    {
                        found_app = Some(path);
                        break;
                    }
                }
                found_app.ok_or_else(|| "無法在解壓縮檔案中找到 .app bundle".to_string())?
            };

            println!("      新 .app 位置: {:?}", new_app_path);
            println!("      目標位置: {:?}", target_path);

            // 建立暫存名稱（避免衝突）
            let temp_app = target_path.parent().unwrap().join(format!(
                "{}.tmp",
                target_path.file_name().unwrap().to_string_lossy()
            ));

            // 先複製新的 .app 到暫存位置
            println!("      複製新版本到暫存位置...");
            if temp_app.exists() {
                std::fs::remove_dir_all(&temp_app).map_err(|e| e.to_string())?;
            }
            copy_macos_bundle(&new_app_path, &temp_app)?;

            directory_transaction::verify_copy(&new_app_path, &temp_app)?;
            directory_transaction::replace(target_path, &temp_app, &target_path.with_extension("update-displaced"))?;

            println!("      macOS .app 更新完成");
            return Ok(());
        }
    }

    // Windows/Linux: 逐一複製檔案
    for entry in std::fs::read_dir(&source_dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let source_path = entry.path();
        let file_name = source_path.file_name().unwrap();
        let dest_path = target_path.join(file_name);

        // 跳過 updater 本身（避免更新時覆蓋正在運行的 updater）
        #[cfg(target_os = "windows")]
        let is_updater = file_name == product_contract::WINDOWS_UPDATER_EXE;
        #[cfg(not(target_os = "windows"))]
        let is_updater = file_name == "updater";

        if is_updater {
            println!("      跳過 updater（稍後處理）");
            continue;
        }

        if source_path.is_dir() {
            // 複製目錄
            if dest_path.exists() {
                std::fs::remove_dir_all(&dest_path).map_err(|e| e.to_string())?;
            }
            let options = fs_extra::dir::CopyOptions::new();
            fs_extra::dir::copy(&source_path, target_path, &options).map_err(|e| e.to_string())?;
        } else {
            // 複製檔案
            std::fs::copy(&source_path, &dest_path).map_err(|e| e.to_string())?;
        }
    }

    // 最後處理 updater（如果存在）
    #[cfg(target_os = "windows")]
    let updater_name = product_contract::WINDOWS_UPDATER_EXE;
    #[cfg(not(target_os = "windows"))]
    let updater_name = "updater";

    let source_updater = source_dir.join(updater_name);
    let dest_updater = target_path.join(updater_name);
    if source_updater.exists() {
        // 重命名舊的 updater
        let old_updater = target_path.join(format!("{}.old", updater_name));
        if dest_updater.exists() {
            if old_updater.exists() {
                let _ = std::fs::remove_file(&old_updater);
            }
            std::fs::rename(&dest_updater, &old_updater).map_err(|e| e.to_string())?;
        }

        // 複製新的 updater
        std::fs::copy(&source_updater, &dest_updater).map_err(|e| e.to_string())?;
        println!("      已更新 updater");
    }

    Ok(())
}

/// 回滾到備份版本
fn rollback(target_path: &PathBuf) -> Result<(), String> {
    directory_transaction::rollback(target_path)
}

/// 清理並重啟主程式
fn cleanup_and_restart(target_path: &PathBuf, package_path: &PathBuf) -> Result<(), String> {
    // 刪除更新包
    let _ = std::fs::remove_file(package_path);

    #[cfg(target_os = "windows")]
    {
        let old_updater = target_path.join(format!(
            "{}.old",
            product_contract::WINDOWS_UPDATER_EXE
        ));
        if old_updater.exists() {
            std::fs::remove_file(old_updater).map_err(|e| e.to_string())?;
        }
    }

    // 刪除備份（可選，保留以便出問題時手動恢復）
    // let backup_path = target_path.with_extension("backup");
    // let _ = std::fs::remove_dir_all(&backup_path);

    // 啟動主程式
    #[cfg(target_os = "windows")]
    {
        // 統一使用 FeilingClient.exe（與 MSI 安裝名稱一致）
        let main_exe = target_path.join(product_contract::WINDOWS_MAIN_EXE);
        Command::new(&main_exe).spawn().map_err(|e| e.to_string())?;
    }

    #[cfg(target_os = "macos")]
    {
        // macOS: 使用 open 命令啟動 .app
        if target_path.extension().and_then(|s| s.to_str()) == Some("app") {
            // 清除 quarantine 屬性（避免 Gatekeeper 擋新版本）
            let _ = Command::new("/usr/bin/xattr")
                .args(["-cr", target_path.to_str().unwrap_or("")])
                .status();

            // 稍等 Launch Services 識別新 .app
            std::thread::sleep(Duration::from_millis(800));

            // 用 -n 強制開啟新 instance（避免 Launch Services 快取問題）
            Command::new("/usr/bin/open")
                .arg("-n")
                .arg(target_path)
                .spawn()
                .map_err(|e| e.to_string())?;
        } else {
            // 直接執行
            let main_exe = target_path.join(product_contract::MACOS_MAIN_EXE);
            Command::new(&main_exe).spawn().map_err(|e| e.to_string())?;
        }
    }

    #[cfg(target_os = "linux")]
    {
        let main_exe = target_path.join("斐嶺資訊客戶端工具");
        Command::new(&main_exe).spawn().map_err(|e| e.to_string())?;
    }

    Ok(())
}

#[cfg(target_os = "windows")]
fn update_windows_display_version(version: &str) -> Result<(), String> {
    const UNINSTALL_ROOTS: [&str; 2] = [
        r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        r"HKLM\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
    ];

    let mut updated = false;
    for root in UNINSTALL_ROOTS {
        let output = Command::new(r"C:\Windows\System32\reg.exe")
            .args([
                "query",
                root,
                "/s",
                "/f",
                product_contract::PRODUCT_DISPLAY_NAME,
                "/d",
                "/e",
            ])
            .output()
            .map_err(|e| e.to_string())?;

        if !output.status.success() {
            continue;
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        for key in stdout.lines().map(str::trim).filter(|line| {
            line.starts_with("HKEY_LOCAL_MACHINE\\") && line.contains("\\Uninstall\\")
        }) {
            let status = Command::new(r"C:\Windows\System32\reg.exe")
                .args([
                    "add",
                    key,
                    "/v",
                    "DisplayVersion",
                    "/t",
                    "REG_SZ",
                    "/d",
                    version,
                    "/f",
                ])
                .status()
                .map_err(|e| e.to_string())?;
            if status.success() {
                updated = true;
            }
        }
    }

    if updated {
        println!("      Windows 顯示版本已同步為 {}", version);
        Ok(())
    } else {
        Err("找不到 Feiling EIS Client 的解除安裝登錄項目".to_string())
    }
}

/// 等待按鍵後退出
fn exit_with_error(code: i32) {
    std::process::exit(code);
}

#[cfg(all(test, target_os = "macos"))]
mod acceptance_tests {
    use super::*;

    #[test]
    fn isolated_macos_bundle_replace_restore_preserves_external_identity() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("FeilingClient.app");
        let extracted = root.path().join("extracted");
        let candidate = extracted.join("FeilingClient.app");
        let binary = "Contents/MacOS/FeilingClient";
        for (app, value) in [(&target, b"old".as_slice()), (&candidate, b"new".as_slice())] {
            std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
            std::fs::write(app.join(binary), value).unwrap();
            std::fs::write(app.join("Contents/MacOS/updater"), b"updater").unwrap();
        }
        let session = root.path().join("session.json");
        std::fs::write(&session, b"opaque-test-identity-and-login").unwrap();
        backup_old_version(&target).unwrap();
        copy_extracted_files(&extracted, &target).unwrap();
        assert_eq!(std::fs::read(target.join(binary)).unwrap(), b"new");
        assert_eq!(std::fs::read(target.with_extension("update-displaced").join(binary)).unwrap(), b"old");
        rollback(&target).unwrap();
        assert_eq!(std::fs::read(target.join(binary)).unwrap(), b"old");
        assert_eq!(std::fs::read(target.with_extension("rollback-displaced").join(binary)).unwrap(), b"new");
        assert_eq!(std::fs::read(session).unwrap(), b"opaque-test-identity-and-login");
        assert!(backup_old_version(&target).is_err());
    }

    fn digest(path: &std::path::Path) -> String {
        let output = Command::new("/usr/bin/shasum")
            .args(["-a", "256"]).arg(path).output().unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap()
            .split_whitespace().next().unwrap().to_owned()
    }

    #[test]
    #[ignore = "Requires separately pinned candidate package/main hashes; isolated bundle only"]
    fn macos_release_candidate_replace_and_rollback() {
        let package_hash = std::env::var("EIS_MAC_ACCEPTANCE_PACKAGE_SHA256").unwrap();
        let main_hash = std::env::var("EIS_MAC_ACCEPTANCE_MAIN_SHA256").unwrap();
        for hash in [&package_hash, &main_hash] {
            assert_eq!(hash.len(), 64);
            assert!(hash.bytes().all(|c| c.is_ascii_hexdigit()));
        }
        package_replace_and_rollback(&package_hash, &main_hash);
    }

    #[test]
    #[ignore = "Explicit local package acceptance; never launches or changes installed app"]
    fn macos_final_package_replace_and_rollback() {
        package_replace_and_rollback(
            "92c733afbe41d15f04b15b519eb5347599671ff3316689176e8ed7f69904d462",
            "33fa3f28d0f74432aaa1e44aa2685c5c19a9def14c3b54044206b54de7320b69");
    }

    #[test]
    #[ignore = "Explicit universal candidate acceptance; no installed app changes"]
    fn macos_universal_package_replace_and_rollback() {
        package_replace_and_rollback(
            "f40bc2b196b3e740dc0d57bb654a024b9292724d7ac4bbff475776aabce0bea2",
            "f222c7733a36d6e79b71ea8d0084823ced0492f8e2a70679a49178fa4d1b60f1");
    }

    #[test]
    #[ignore = "Explicit 20260908 runtime-fix candidate acceptance; no installed app changes"]
    fn macos_runtime_fix_package_replace_and_rollback() {
        package_replace_and_rollback(
            "db0f42aa50d73be30e7defc5725d8309c4098902bfb5aedb36e311fcf44e3ca5",
            "16c835daf50548f365c3ba86b426aa007d4444d69de8342526c773ff5a703834");
    }

    #[test]
    #[ignore = "Explicit monthly candidate acceptance; no installed app changes"]
    fn macos_monthly_package_replace_and_rollback() {
        package_replace_and_rollback(
            "5967cd4e96e1cfccee7f0aa85a676cafdd4b732bc0438cee66dd718f9dc37746",
            "0d5b3f6ad2f413e6b51635d02e092f8f7216547ee38d1d5ddb7a24d432c29d44");
    }

    fn package_replace_and_rollback(package_hash: &str, main_hash: &str) {
        let package = PathBuf::from(std::env::var("EIS_MAC_ACCEPTANCE_PACKAGE").unwrap());
        assert_eq!(digest(&package), package_hash);
        let root = std::env::temp_dir().join(format!("feiling updater acceptance {} {}",
            std::process::id(), std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&root).unwrap();
        let installed = PathBuf::from("/Applications/FeilingClient.app");
        let target = root.join("FeilingClient.app");
        let main = PathBuf::from("Contents/MacOS").join(product_contract::MACOS_MAIN_EXE);
        let original_hash = digest(&installed.join(&main));
        copy_macos_bundle(&installed, &target).unwrap();
        let local_package = root.join("candidate.tar.gz");
        std::fs::copy(&package, &local_package).unwrap();
        backup_old_version(&target).unwrap();
        assert_eq!(digest(&target.with_extension("backup").join(&main)), original_hash);
        extract_and_replace(&local_package, &target).unwrap();
        assert_eq!(digest(&target.join(&main)), main_hash);
        assert!(Command::new("/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict"]).arg(&target)
            .status().unwrap().success());
        rollback(&target).unwrap();
        assert_eq!(digest(&target.join(&main)), original_hash);
        assert!(Command::new("/usr/bin/diff").arg("-qr")
            .arg(&installed).arg(&target).status().unwrap().success());

        // Retention intentionally blocks a new transaction. Cleanup here is
        // limited to this disposable fixture, not an installed application.
        assert!(backup_old_version(&target).is_err());
        std::fs::remove_dir_all(target.with_extension("update-displaced")).unwrap();
        std::fs::remove_dir_all(target.with_extension("rollback-displaced")).unwrap();
        backup_old_version(&target).unwrap();
        let invalid = root.join("invalid.tar.gz");
        std::fs::write(&invalid, b"invalid archive").unwrap();
        assert!(extract_and_replace(&invalid, &target).is_err());
        rollback(&target).unwrap();
        assert_eq!(digest(&target.join(&main)), original_hash);
        assert!(Command::new("/usr/bin/diff").arg("-qr")
            .arg(&installed).arg(&target).status().unwrap().success());
        assert_eq!(digest(&installed.join(&main)), original_hash);
        std::fs::remove_dir_all(root).unwrap();
    }
}
