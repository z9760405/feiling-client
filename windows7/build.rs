//! Build script for the main application
//!
//! This script automatically compiles the updater and copies it to the output directory

use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let lab = env::var_os("CARGO_FEATURE_WIN7_LAB").is_some();
    if env::var("TARGET").as_deref() == Ok("x86_64-win7-windows-msvc")
        && env::var_os("CARGO_FEATURE_WIN7_COMPAT").is_none() {
        panic!("Win7 target requires permanent compatibility support");
    }
    for name in ["FEILING_WIN7_TEST_AUTHORIZATION", "FEILING_WIN7_TEST_CA_PEM", "FEILING_WIN7_FEED_URL", "FEILING_WIN7_TYPECHECK_ONLY"] {
        println!("cargo:rerun-if-env-changed={name}");
        if !lab && env::var_os(name).is_some() {
            panic!("Test-only environment variable in release candidate: {name}");
        }
    }
    if !lab && env::var("PROFILE").as_deref() == Ok("release")
        && env::var("API_BASE_URL").as_deref() != Ok("https://eis.feiling.com.tw") {
        panic!("Release candidate requires the production API origin");
    }
    println!("cargo:rerun-if-env-changed=API_BASE_URL");
    if env::var_os("CARGO_FEATURE_WIN7_LAB").is_some()
        && env::var("PROFILE").as_deref() == Ok("release")
        && env::var("API_BASE_URL").as_deref() != Ok("https://eis.feiling.com.tw")
    {
        panic!("Win7 acceptance release requires API_BASE_URL=https://eis.feiling.com.tw");
    }
    // Lab-only type checking. This must never be used to produce an installer.
    if env::var_os("FEILING_WIN7_TYPECHECK_ONLY").is_some() {
        println!("cargo:warning=Win7 lab typecheck only: resources and updater excluded");
        return;
    }
    // TARGET describes the produced binary. cfg(windows) describes the build
    // host and silently skips resources when cross-compiling from macOS.
    let target = env::var("TARGET").unwrap_or_default();
    if target.contains("windows") {
        let major = env::var("CARGO_PKG_VERSION_MAJOR").expect("Cargo major version");
        let minor = env::var("CARGO_PKG_VERSION_MINOR").expect("Cargo minor version");
        let patch = env::var("CARGO_PKG_VERSION_PATCH").expect("Cargo patch version");
        let definitions = [
            format!("VERSION_MAJOR={major}"),
            format!("VERSION_MINOR={minor}"),
            format!("VERSION_PATCH={patch}"),
            // llvm-rc (cross build) needs the quotes escaped; rc.exe on a Windows host takes them as they are.
            if cfg!(windows) {
                format!("VERSION_STRING=\"{major}.{minor}.{patch}.0\"")
            } else {
                format!("VERSION_STRING=\\\"{major}.{minor}.{patch}.0\\\"")
            },
        ];
        if let Err(error) = embed_resource::compile("app.rc", &definitions).manifest_required() {
            panic!("Failed to embed required Windows resources: {error}");
        }
    }
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=icons/icon.ico");

    // 只在 release build 時編譯 updater
    let profile = env::var("PROFILE").unwrap_or_default();

    // 獲取輸出目錄
    let out_dir = env::var("OUT_DIR").unwrap_or_default();
    let manifest_dir = env::var("CARGO_MANIFEST_DIR").unwrap_or_default();

    // Updater 源碼目錄
    let updater_dir = PathBuf::from(&manifest_dir).join("updater");
    let updater_target_root = env::var_os("FEILING_UPDATER_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| updater_dir.join("target"));

    // 檢查 updater 目錄是否存在
    if !updater_dir.exists() {
        println!("cargo:warning=Updater directory not found, skipping updater build");
        return;
    }

    // 設定重新編譯觸發條件
    println!("cargo:rerun-if-changed=updater/src/main.rs");
    println!("cargo:rerun-if-changed=updater/src/service_update.rs");
    println!("cargo:rerun-if-changed=updater/Recover-Service.ps1");
    println!("cargo:rerun-if-changed=updater/Cargo.toml");
    println!("cargo:rerun-if-changed=src/product_contract.rs");

    // 編譯 updater
    println!("cargo:warning=Building updater for {}...", target);

    let mut cmd = Command::new("cargo");
    cmd.current_dir(&updater_dir)
        .env("CARGO_TARGET_DIR", &updater_target_root)
        .arg("build");

    if profile == "release" {
        cmd.arg("--release");
    }

    // 如果有交叉編譯目標
    if !target.is_empty() {
        cmd.arg("--target").arg(&target);
    }

    let status = cmd.status();

    match status {
        Ok(s) if s.success() => {
            println!("cargo:warning=Updater built successfully");

            // 計算 updater 的輸出路徑
            let updater_target_dir = if !target.is_empty() {
                updater_target_root.join(&target)
            } else {
                updater_target_root
            };

            let updater_profile_dir = if profile == "release" {
                updater_target_dir.join("release")
            } else {
                updater_target_dir.join("debug")
            };

            // 確定 updater 執行檔名稱
            let updater_name = if target.contains("windows") {
                "updater.exe"
            } else {
                "updater"
            };

            let updater_src = updater_profile_dir.join(updater_name);

            // 複製到主程式的輸出目錄
            // OUT_DIR 是類似 target/debug/build/xxx/out 的目錄
            // 我們需要往上幾層找到 target/debug 或 target/release
            let mut target_dir = PathBuf::from(&out_dir);
            // 往上走到 target/{profile} 目錄
            for _ in 0..3 {
                target_dir = target_dir.parent().unwrap_or(&target_dir).to_path_buf();
            }

            let updater_dest = target_dir.join(updater_name);

            if updater_src.exists() {
                match std::fs::copy(&updater_src, &updater_dest) {
                    Ok(_) => {
                        println!("cargo:warning=Updater copied to {:?}", updater_dest);

                        // 在 Unix 系統上設置執行權限
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::PermissionsExt;
                            if let Ok(metadata) = std::fs::metadata(&updater_dest) {
                                let mut perms = metadata.permissions();
                                perms.set_mode(0o755);
                                let _ = std::fs::set_permissions(&updater_dest, perms);
                            }
                        }
                    }
                    Err(e) => fail_or_warn(&profile, format!("Failed to copy updater: {e}")),
                }
            } else {
                fail_or_warn(
                    &profile,
                    format!("Updater executable not found at {updater_src:?}"),
                );
            }
        }
        Ok(s) => fail_or_warn(&profile, format!("Updater build failed with status: {s}")),
        Err(e) => fail_or_warn(&profile, format!("Failed to run cargo for updater: {e}")),
    }
}

fn fail_or_warn(profile: &str, message: String) {
    if profile == "release" {
        panic!("{message}");
    }
    println!("cargo:warning={message}");
}
