//! Same-account desktop-to-service handoff; absent on direct MSI installations.
#[cfg(windows)]
pub fn start() -> bool {
    use sha2::{Digest, Sha256};
    use std::{fs, path::Path};
    if crate::service_host::managed()
        || std::env::args().any(|a| a == "--skip-transition")
    {
        return false;
    }
    let install = Path::new(r"C:\Program Files\FeilingClient");
    if std::env::current_exe().ok().as_deref() != Some(&install.join("FeilingClient.exe")) {
        return false;
    }
    let controller = install.join(r"transition\controller.ps1");
    let Ok(bytes) = fs::read(&controller) else { return false };
    let expected = include_bytes!("../installer/desktop-transition/controller.ps1");
    if Sha256::digest(&bytes) != Sha256::digest(expected) {
        crate::app_log::log("Transition controller mismatch; desktop retained");
        return false;
    }
    let profile = crate::product_contract::local_data_dir();
    let attempt = profile.join("transition-0736.attempted");
    if attempt.exists() {
        return false;
    }
    let Ok(sid) = current_sid() else {
        crate::app_log::log("Transition identity unavailable; desktop retained");
        return false;
    };
    if !valid_sid(&sid) { return false; }
    // Check identity before the catch block too: never launch the desktop in an
    // alternate administrator's profile when a credential prompt changes SID.
    let command = format!(
        "if ([Security.Principal.WindowsIdentity]::GetCurrent().User.Value -ne '{sid}') {{ exit 5 }}; try {{ & 'C:\\Program Files\\FeilingClient\\transition\\controller.ps1' -ParentPid {} -OriginSid '{sid}' }} catch {{ Add-Content -LiteralPath (Join-Path $env:LOCALAPPDATA 'FeilingClient\\logs\\client.log') -Value ([DateTime]::UtcNow.ToString('o')+' Transition stopped; desktop retained. ErrorId='+$_.FullyQualifiedErrorId) -ErrorAction SilentlyContinue; Start-Process 'C:\\Program Files\\FeilingClient\\FeilingClient.exe' -ArgumentList '--skip-transition'; exit 1 }}",
        std::process::id(),
    );
    match elevate(&command) {
        Ok(true) => true,
        Ok(false) => { crate::app_log::log("Transition consent cancelled; desktop retained"); false }
        Err(_) => { crate::app_log::log("Transition launcher failed; desktop retained"); false }
    }
}

fn valid_sid(sid: &str) -> bool {
    sid.starts_with("S-1-5-21-")
        && sid.len() < 184
        && sid[2..].split('-').all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(windows)]
fn current_sid() -> std::io::Result<String> {
    use std::{ffi::c_void, ptr::null_mut};
    #[link(name = "advapi32")]
    extern "system" {
        fn OpenProcessToken(process: *mut c_void, access: u32, token: *mut *mut c_void) -> i32;
        fn GetTokenInformation(token: *mut c_void, class: u32, data: *mut c_void, size: u32, needed: *mut u32) -> i32;
        fn ConvertSidToStringSidW(sid: *mut c_void, text: *mut *mut u16) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn LocalFree(handle: *mut c_void) -> *mut c_void;
    }
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(GetCurrentProcess(), 8, &mut token) == 0 { return Err(std::io::Error::last_os_error()); }
        let mut needed = 0;
        GetTokenInformation(token, 1, null_mut(), 0, &mut needed);
        let mut data = vec![0usize; (needed as usize).div_ceil(std::mem::size_of::<usize>())];
        let ok = GetTokenInformation(token, 1, data.as_mut_ptr().cast(), needed, &mut needed);
        let error = std::io::Error::last_os_error();
        CloseHandle(token);
        if ok == 0 || data.is_empty() { return Err(error); }
        let mut text = null_mut();
        if ConvertSidToStringSidW(data[0] as *mut c_void, &mut text) == 0 { return Err(std::io::Error::last_os_error()); }
        let mut len = 0;
        while *text.add(len) != 0 { len += 1; }
        let result = String::from_utf16(std::slice::from_raw_parts(text, len));
        LocalFree(text.cast());
        result.map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
    }
}

#[cfg(windows)]
fn elevate(command: &str) -> std::io::Result<bool> {
    use windows::{core::PCWSTR, Win32::{Foundation::CloseHandle, UI::{Shell::{ShellExecuteExW, SHELLEXECUTEINFOW, SEE_MASK_NOCLOSEPROCESS, SEE_MASK_NOASYNC}, WindowsAndMessaging::SW_HIDE}}};
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
    let verb = wide("runas");
    let exe = wide(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe");
    let args = wide(&format!("-NoProfile -NonInteractive -ExecutionPolicy Bypass -Command \"{command}\""));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: PCWSTR(verb.as_ptr()), lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: PCWSTR(args.as_ptr()), nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe {
        if ShellExecuteExW(&mut info).is_err() {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() == Some(1223) { return Ok(false); }
            return Err(error);
        }
        if !info.hProcess.is_invalid() { let _ = CloseHandle(info.hProcess); }
    }
    Ok(true)
}

#[cfg(not(windows))]
pub fn start() -> bool { false }

#[cfg(test)]
mod tests {
    use super::valid_sid;
    #[test]
    fn origin_sid_cannot_inject_powershell() {
        assert!(valid_sid("S-1-5-21-138510086-1010517518-2651336755-1001"));
        for sid in ["S-1-5-18", "S-1-5-21-", "S-1-5-21-1'", "S-1-5-21-1;exit", "S-1-5-21-1\n"] {
            assert!(!valid_sid(sid));
        }
    }
}
