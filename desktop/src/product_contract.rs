//! Stable names and paths shared by the client, installer, and updater.
//!
//! These values are an on-disk compatibility contract. Changing one requires
//! an explicit migration because older updaters and installed clients use them.

pub const PRODUCT_DISPLAY_NAME: &str = "Feiling EIS Client";
pub const WINDOWS_INSTALL_DIR_NAME: &str = "FeilingClient";
pub const WINDOWS_MAIN_EXE: &str = "FeilingClient.exe";
pub const WINDOWS_UPDATER_EXE: &str = "updater.exe";
pub const WINDOWS_UPDATER_RUNNER_EXE: &str = "updater-runner.exe";
pub const MACOS_APP_BUNDLE: &str = "FeilingClient.app";
pub const MACOS_MAIN_EXE: &str = "FeilingClient";
pub const DATA_DIR_NAME: &str = "FeilingClient";
pub const LOGS_DIR_NAME: &str = "logs";
pub const STATE_DIR_NAME: &str = "state";
pub const UPDATES_DIR_NAME: &str = "updates";
pub const WEBVIEW_DIR_NAME: &str = "WebView2";
pub const HARDWARE_IDENTITY_V2_MARKER: &str = "hardware_identity_v2_uploaded";

pub const LEGACY_DATA_DIR_NAMES: &[&str] = &["feiling-customer-desktop", "feiling-client"];
pub const LEGACY_WINDOWS_MAIN_EXES: &[&str] = &["斐嶺資訊客戶端.exe", "feiling-client.exe"];

pub fn isolated_test_profile() -> bool {
    #[cfg(any(debug_assertions, test))]
    return std::env::var_os("FEILING_CLIENT_TEST_DATA_DIR").is_some_and(|path| !path.is_empty());
    #[cfg(not(any(debug_assertions, test)))]
    false
}

pub fn local_data_dir() -> std::path::PathBuf {
    #[cfg(target_os = "windows")]
    if let Some(profile) = service_profile() { return profile; }
    #[cfg(any(debug_assertions, test))]
    if let Some(path) = std::env::var_os("FEILING_CLIENT_TEST_DATA_DIR") {
        return std::path::PathBuf::from(path);
    }
    dirs::data_local_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join(DATA_DIR_NAME)
}

#[cfg(target_os = "windows")]
pub fn service_profile() -> Option<std::path::PathBuf> {
    // Written only by the elevated migration installer; never accept an environment override.
    let path = std::path::Path::new(r"C:\ProgramData\FeilingClient\service-profile.txt");
    let value = std::fs::read_to_string(path).ok()?;
    let profile = std::path::PathBuf::from(value.trim());
    if !profile.is_absolute() { return None; }
    // The marker's folder is one any account may create while it does not exist yet, so the file
    // alone proves nothing. The installer records the same path in a registry key only
    // administrators can write, and the service refuses to start unless the two agree
    // (service-webview-access.ps1). Apply the same rule here.
    let registered = registered_service_profile()?;
    let same = |a: &str, b: &str| a.trim().trim_end_matches('\\').eq_ignore_ascii_case(b.trim().trim_end_matches('\\'));
    if same(&registered, value.trim()) { Some(profile) } else { None }
}

/// `ProfilePath` under `HKLM\SOFTWARE\FeilingClient\Service`, read without a registry crate because
/// this file is also compiled into the updater.
#[cfg(target_os = "windows")]
fn registered_service_profile() -> Option<String> {
    #[link(name = "advapi32")]
    extern "system" {
        fn RegGetValueW(key: isize, subkey: *const u16, value: *const u16, flags: u32, kind: *mut u32, data: *mut u8, size: *mut u32) -> i32;
    }
    const HKEY_LOCAL_MACHINE: isize = 0x8000_0002u32 as i32 as isize;
    const RRF_RT_REG_SZ_OR_EXPAND_SZ: u32 = 0x2 | 0x4;
    let wide = |text: &str| text.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (subkey, value) = (wide(r"SOFTWARE\FeilingClient\Service"), wide("ProfilePath"));
    let mut buffer = vec![0u16; 2048];
    let mut size = (buffer.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ_OR_EXPAND_SZ,
            std::ptr::null_mut(), buffer.as_mut_ptr().cast(), &mut size)
    };
    if status != 0 { return None; }
    let length = ((size as usize) / 2).min(buffer.len());
    let text = String::from_utf16(&buffer[..length]).ok()?;
    Some(text.trim_end_matches('\0').to_string())
}

pub fn migrate_legacy_file(file_name: &str, canonical_path: &std::path::Path) {
    if isolated_test_profile() {
        return;
    }
    if canonical_path.exists() {
        return;
    }

    let Some(base_dir) = dirs::data_local_dir() else {
        return;
    };

    for legacy_dir in LEGACY_DATA_DIR_NAMES {
        let source = base_dir.join(legacy_dir).join(file_name);
        if !source.is_file() {
            continue;
        }

        if let Some(parent) = canonical_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if std::fs::copy(&source, canonical_path).is_ok() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DATA_DIR_NAME, MACOS_APP_BUNDLE, MACOS_MAIN_EXE, PRODUCT_DISPLAY_NAME, UPDATES_DIR_NAME,
        WINDOWS_INSTALL_DIR_NAME, WINDOWS_MAIN_EXE, WINDOWS_UPDATER_EXE,
        WINDOWS_UPDATER_RUNNER_EXE,
    };

    #[test]
    fn packaging_files_follow_the_product_contract() {
        let wix = include_str!("../wix/main-cross.wxs");
        let mac_build = include_str!("../build-windows-on-macos.sh");
        let windows_build = include_str!("../build-windows.ps1");

        for content in [wix, mac_build, windows_build] {
            assert!(content.contains(WINDOWS_MAIN_EXE));
            assert!(content.contains(WINDOWS_UPDATER_EXE));
        }
        assert!(wix.contains(WINDOWS_INSTALL_DIR_NAME));
        assert!(wix.contains("<MajorUpgrade"));
        assert!(!wix.contains("<RemoveExistingProducts"));
    }

    #[test]
    fn updater_paths_follow_the_product_contract() {
        let launcher = include_str!("updater_client/launcher.rs");
        let download = include_str!("updater_client/download.rs");
        let updater = include_str!("../updater/src/main.rs");

        assert!(launcher.contains("product_contract::local_data_dir()"));
        assert!(launcher.contains("product_contract::UPDATES_DIR_NAME"));
        assert!(launcher.contains("product_contract::WINDOWS_UPDATER_RUNNER_EXE"));
        assert!(launcher.contains("ShellExecuteW"));
        assert!(launcher.contains("\"runas\""));
        assert!(download.contains("product_contract::local_data_dir()"));
        assert!(download.contains("product_contract::UPDATES_DIR_NAME"));
        assert!(updater.contains("product_contract::WINDOWS_MAIN_EXE"));
        assert!(updater.contains("product_contract::WINDOWS_UPDATER_EXE"));

        assert_eq!(WINDOWS_INSTALL_DIR_NAME, "FeilingClient");
        assert_eq!(WINDOWS_MAIN_EXE, "FeilingClient.exe");
        assert_eq!(WINDOWS_UPDATER_EXE, "updater.exe");
        assert_eq!(WINDOWS_UPDATER_RUNNER_EXE, "updater-runner.exe");
        assert_eq!(DATA_DIR_NAME, "FeilingClient");
        assert_eq!(UPDATES_DIR_NAME, "updates");
        assert_eq!(MACOS_APP_BUNDLE, "FeilingClient.app");
        assert_eq!(MACOS_MAIN_EXE, "FeilingClient");

        let macos_plist = include_str!("../assets/macos/Info.plist");
        assert!(macos_plist.contains(PRODUCT_DISPLAY_NAME));
        assert!(macos_plist.contains(MACOS_MAIN_EXE));
    }

    #[test]
    fn manual_update_does_not_race_download_against_progress_channel_shutdown() {
        let update_view = include_str!("views/update.rs");

        assert!(update_view.contains("download_update(&info, Some(tx)).await"));
        assert!(!update_view.contains("進度監聽意外結束"));
        assert!(!update_view.contains("result = download_future => result"));
    }

    #[test]
    fn login_preserves_username_and_password_characters() {
        let login_view = include_str!("views/login.rs");
        let api_client = include_str!("api/client.rs");

        assert!(login_view.contains("username.set(preserve_login_input(evt.value()))"));
        assert!(login_view.contains("password.set(preserve_login_input(evt.value()))"));
        assert!(!login_view.contains("sanitize_login_input"));
        assert!(!login_view.contains("[A-Za-z0-9]*"));
        assert!(api_client.contains("(\"username\", username)"));
        assert!(api_client.contains("(\"password\", password)"));
        assert!(!api_client.contains("username.trim()"));
        assert!(!api_client.contains("password.trim()"));
    }

    #[test]
    fn windows_resources_and_runtime_assets_are_packaged_portably() {
        let build_script = include_str!("../build.rs");
        let resource_script = include_str!("../app.rc");
        let ui_sources = [
            include_str!("main.rs"),
            include_str!("views/dashboard.rs"),
            include_str!("views/login.rs"),
            include_str!("views/device_info.rs"),
            include_str!("views/update.rs"),
        ];

        assert!(build_script.contains("target.contains(\"windows\")"));
        assert!(!build_script.contains("#[cfg(windows)]"));
        assert!(resource_script.contains("ICON \"icons/icon.ico\""));
        assert!(resource_script.contains("VERSIONINFO"));
        assert!(build_script.contains("CARGO_PKG_VERSION"));

        for source in &ui_sources {
            assert!(!source.contains("asset!("));
        }
        assert!(ui_sources
            .iter()
            .any(|source| source.contains("/assets/favicon.ico")));
        assert!(ui_sources
            .iter()
            .any(|source| source.contains("/assets/feiling_logo.png")));
        assert!(ui_sources
            .iter()
            .any(|source| source.contains("/assets/line_offical_qrcode.png")));
    }
}
