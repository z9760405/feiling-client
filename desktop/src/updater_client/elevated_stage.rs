//! Where the updater and the update file are put before the updater is started with
//! administrator rights by a Client that is not running as the service (desktop mode).
//!
//! The update file is downloaded and its signature checked in the account's own data folder,
//! which any program of that account can write to without administrator rights. The updater
//! checks nothing itself, so what it is handed must not be replaceable after the check: both
//! files are copied into a folder only SYSTEM and Administrators can change, and the signature
//! is checked again on that copy. Same rule as the Windows 7 Client.
//!
//! Kept out of `product_contract.rs` on purpose: that file is also compiled into the updater.

use super::UpdateError;
use std::path::PathBuf;

#[cfg(target_os = "windows")]
const SERVICE_STATE_DIR: &str = r"C:\ProgramData\FeilingClient";

/// Inside `SERVICE_STATE_DIR`, so only administrators can change what is there between the
/// signature check and the moment the updater opens it.
#[cfg(target_os = "windows")]
pub fn update_stage_dir() -> PathBuf {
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

/// Makes `C:\ProgramData\FeilingClient` exist with rules that keep everyone but SYSTEM and
/// Administrators out. The installer creates it the same way when the Client becomes a service. A folder that is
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

/// Empties `stage`, copies the update file and the updater into it and checks the copy of the
/// update file with `verify`. Returns (updater copy, update file copy). Nothing is left in `stage`
/// when the check fails.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn stage_for_elevated_updater(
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

#[cfg(test)]
mod tests {
    use super::*;

    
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
