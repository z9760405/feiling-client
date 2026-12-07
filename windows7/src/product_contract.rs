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
const SERVICE_STATE_DIR: &str = r"C:\ProgramData\FeilingClient";

#[cfg(target_os = "windows")]
pub fn service_profile() -> Option<std::path::PathBuf> {
    // Written only by the elevated migration installer; never accept an environment override.
    let path = std::path::Path::new(SERVICE_STATE_DIR).join("service-profile.txt");
    let value = std::fs::read_to_string(path).ok()?;
    let profile = std::path::PathBuf::from(value.trim());
    if !profile.is_absolute() { return None; }
    // The marker's folder is one any account may create while it does not exist yet, so the file
    // alone proves nothing. A service installation records the same path in a registry key only
    // administrators can write; without that the marker is ignored. The Windows 7 package installs
    // no service, so here the answer is normally "no" and a planted marker changes nothing.
    let registered = registered_service_profile()?;
    let same = |a: &str, b: &str| a.trim().trim_end_matches('\\').eq_ignore_ascii_case(b.trim().trim_end_matches('\\'));
    if same(&registered, value.trim()) { Some(profile) } else { None }
}

/// `ProfilePath` under `HKLM\SOFTWARE\FeilingClient\Service`, read without a registry crate.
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

/// Owner and access rules of a folder only SYSTEM and Administrators can change.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
/// Where a verified update file and the updater's working copy are put before the updater is
/// started with administrator rights. Inside `SERVICE_STATE_DIR`, so only administrators can
/// change what is there between the signature check and the moment the updater opens it.
pub fn update_stage_dir() -> std::path::PathBuf {
    std::path::Path::new(SERVICE_STATE_DIR).join("update-stage")
}

const PRIVATE_DIR_SDDL: &str = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";

/// True when `sddl` (owner and access rules, as Windows prints them) describes a folder that
/// SYSTEM or Administrators own, that inherits nothing, and that grants access to nobody else.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn sddl_is_private(sddl: &str) -> bool {
    let Some(rest) = sddl.strip_prefix("O:") else { return false };
    let Some((owner, rules)) = rest.split_once("D:") else { return false };
    if !matches!(owner, "BA" | "SY") { return false; }
    let (flags, entries) = match rules.find('(') {
        Some(at) => rules.split_at(at),
        None => return false,
    };
    if !flags.contains('P') { return false; }
    let mut count = 0;
    for entry in entries.split_inclusive(')') {
        let Some(body) = entry.strip_prefix('(').and_then(|e| e.strip_suffix(')')) else { return false };
        let fields: Vec<&str> = body.split(';').collect();
        if fields.len() != 6 || fields[0] != "A" || !matches!(fields[5], "BA" | "SY") { return false; }
        count += 1;
    }
    count > 0
}

/// The shipped updater decides how to apply an update from files under `C:\ProgramData\FeilingClient`
/// and runs a recovery script it finds there. Nothing creates that folder on Windows 7, so any
/// account could, and then steer the elevated updater. Before the updater is started, make the
/// folder exist with rules that keep everyone but SYSTEM and Administrators out. A folder that is
/// already there and is not private was made by someone else: refuse, do not try to repair it,
/// because whoever made it may still hold it open.
#[cfg(target_os = "windows")]
pub fn ensure_private_service_state_dir() -> Result<(), String> {
    use std::ffi::c_void;
    #[repr(C)]
    struct SecurityAttributes { length: u32, descriptor: *mut c_void, inherit: i32 }
    #[link(name = "kernel32")]
    extern "system" {
        fn CreateDirectoryW(path: *const u16, attributes: *const SecurityAttributes) -> i32;
        fn GetLastError() -> u32;
        fn GetFileAttributesW(path: *const u16) -> u32;
        fn LocalFree(memory: *mut c_void) -> *mut c_void;
    }
    #[link(name = "advapi32")]
    extern "system" {
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(text: *const u16, revision: u32, descriptor: *mut *mut c_void, size: *mut u32) -> i32;
        fn ConvertSecurityDescriptorToStringSecurityDescriptorW(descriptor: *mut c_void, revision: u32, information: u32, text: *mut *mut u16, length: *mut u32) -> i32;
        fn GetNamedSecurityInfoW(name: *const u16, kind: u32, information: u32, owner: *mut *mut c_void, group: *mut *mut c_void, dacl: *mut *mut c_void, sacl: *mut *mut c_void, descriptor: *mut *mut c_void) -> u32;
    }
    const ERROR_ALREADY_EXISTS: u32 = 183;
    const SE_FILE_OBJECT: u32 = 1;
    const OWNER_AND_DACL: u32 = 0x1 | 0x4;
    const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    const SDDL_REVISION_1: u32 = 1;
    let wide = |text: &str| text.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let path = wide(SERVICE_STATE_DIR);
    unsafe {
        let mut descriptor: *mut c_void = std::ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(wide(PRIVATE_DIR_SDDL).as_ptr(), SDDL_REVISION_1, &mut descriptor, std::ptr::null_mut()) == 0 {
            return Err(format!("cannot build folder rules (error {})", GetLastError()));
        }
        let attributes = SecurityAttributes { length: std::mem::size_of::<SecurityAttributes>() as u32, descriptor, inherit: 0 };
        let created = CreateDirectoryW(path.as_ptr(), &attributes);
        let error = GetLastError();
        LocalFree(descriptor);
        if created != 0 { return Ok(()); }
        if error != ERROR_ALREADY_EXISTS {
            return Err(format!("cannot create {SERVICE_STATE_DIR} (error {error})"));
        }
        let found = GetFileAttributesW(path.as_ptr());
        if found == u32::MAX || found & FILE_ATTRIBUTE_DIRECTORY == 0 || found & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(format!("{SERVICE_STATE_DIR} is not an ordinary folder"));
        }
        let mut existing: *mut c_void = std::ptr::null_mut();
        let status = GetNamedSecurityInfoW(path.as_ptr(), SE_FILE_OBJECT, OWNER_AND_DACL, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), &mut existing);
        if status != 0 { return Err(format!("cannot read the rules of {SERVICE_STATE_DIR} (error {status})")); }
        let mut text: *mut u16 = std::ptr::null_mut();
        let mut length: u32 = 0;
        let converted = ConvertSecurityDescriptorToStringSecurityDescriptorW(existing, SDDL_REVISION_1, OWNER_AND_DACL, &mut text, &mut length);
        let error = GetLastError();
        LocalFree(existing);
        if converted == 0 { return Err(format!("cannot read the rules of {SERVICE_STATE_DIR} (error {error})")); }
        let mut end = 0usize;
        while *text.add(end) != 0 { end += 1; }
        let sddl = String::from_utf16_lossy(std::slice::from_raw_parts(text, end));
        LocalFree(text.cast());
        if sddl_is_private(&sddl) { Ok(()) } else { Err(format!("{SERVICE_STATE_DIR} was created by another account")) }
    }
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
        let updater = include_str!("../../release-updater-0736/updater/src/main.rs");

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

#[cfg(test)]
mod private_dir_tests {
    use super::{sddl_is_private, PRIVATE_DIR_SDDL};

    #[test]
    fn the_rules_this_client_writes_are_recognised() {
        assert!(sddl_is_private(PRIVATE_DIR_SDDL));
        assert!(sddl_is_private("O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"));
        assert!(sddl_is_private("O:SYD:P(A;OICI;FA;;;BA)"));
    }

    #[test]
    fn a_folder_made_by_someone_else_is_not_private() {
        for sddl in [
            // What a folder made under C:\ProgramData gets by default: inherited, users may add files.
            "O:BAD:AI(A;OICIID;FA;;;SY)(A;OICIID;FA;;;BA)(A;OICIIOID;GA;;;CO)(A;OICIID;0x1200a9;;;BU)(A;CIID;DCLCRPCR;;;BU)",
            // Owned by an ordinary account, even with tidy-looking rules.
            "O:S-1-5-21-1-2-3-1001D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)",
            // Private except for one extra account.
            "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;S-1-5-21-1-2-3-1001)",
            "O:BAD:P(A;OICI;FA;;;SY)(A;;0x1301bf;;;AU)",
            // Not protected from inheritance.
            "O:BAD:(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)",
            // No rules at all, or nothing parseable.
            "O:BAD:P",
            "O:BA",
            "",
            "D:P(A;OICI;FA;;;SY)",
        ] {
            assert!(!sddl_is_private(sddl), "{sddl}");
        }
    }
}
