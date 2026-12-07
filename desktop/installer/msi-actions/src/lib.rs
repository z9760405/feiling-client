#![cfg(windows)]
mod session_context;
use feiling_msi_migration::{dpapi::Dpapi, transaction::Transaction, verify_identity_login};
use serde::Deserialize;
use std::os::windows::process::CommandExt;
use std::{
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    ptr::null_mut,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    Security::Authorization::*,
    Security::*,
    System::{Memory::*, Threading::*},
};

const ROOT: &str = r"C:\ProgramData\FeilingClientMsi";
const ACTIONS: &[&str] = &[
    "MsiSnapshot",
    "MsiPrepareSession",
    "MsiApplyProfile",
    "MsiRestoreProfile",
    "MsiCheckHealth",
    "MsiCommitProfile",
];
const SCRIPT: &str = include_str!("../transaction.ps1");
const RECOVERY: &str = include_str!("../recover.ps1");
const WEBVIEW_ACCESS: &str = include_str!("../webview-access.ps1");
const BUILD: &str = include_str!("../../../service-build.json");

#[link(name = "msi")]
extern "system" {
    fn MsiGetPropertyW(handle: u32, name: *const u16, value: *mut u16, len: *mut u32) -> u32;
    fn MsiSetPropertyW(handle: u32, name: *const u16, value: *const u16) -> u32;
    fn MsiCreateRecord(count: u32) -> u32;
    fn MsiRecordSetStringW(record: u32, field: u32, value: *const u16) -> u32;
    fn MsiProcessMessage(handle: u32, kind: u32, record: u32) -> i32;
    fn MsiCloseHandle(handle: u32) -> u32;
}
fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}
fn failure() -> io::Error {
    io::Error::other("MSI profile transaction failed")
}
fn property(handle: u32, name: &str) -> io::Result<String> {
    let mut buffer = vec![0u16; 2048];
    let mut length = buffer.len() as u32;
    if unsafe {
        MsiGetPropertyW(
            handle,
            wide(name).as_ptr(),
            buffer.as_mut_ptr(),
            &mut length,
        )
    } != 0
    {
        return Err(failure());
    }
    String::from_utf16(&buffer[..length as usize]).map_err(|_| failure())
}
fn current_sid() -> io::Result<String> {
    unsafe {
        let mut token = null_mut();
        if OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut token) == 0
            && (GetLastError() != ERROR_NO_TOKEN
                || OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0)
        {
            return Err(failure());
        }
        let mut length = 0;
        GetTokenInformation(token, TokenUser, null_mut(), 0, &mut length);
        let memory = LocalAlloc(LMEM_FIXED, length as usize);
        if memory.is_null() {
            CloseHandle(token);
            return Err(failure());
        }
        let mut sid = null_mut();
        let ok = GetTokenInformation(token, TokenUser, memory, length, &mut length)
            != 0
            && ConvertSidToStringSidW((*(memory as *const TOKEN_USER)).User.Sid, &mut sid) != 0;
        CloseHandle(token);
        LocalFree(memory);
        if !ok {
            return Err(failure());
        }
        let mut size = 0;
        while *sid.add(size) != 0 {
            size += 1;
        }
        let value =
            String::from_utf16(std::slice::from_raw_parts(sid, size)).map_err(|_| failure());
        LocalFree(sid as _);
        value
    }
}
fn boundary(handle: u32, stage: &str, action: impl FnOnce() -> io::Result<()>) -> u32 {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(action)) {
        Ok(Ok(())) => 0,
        result => {
            // Never include credentials, captured child output, or serialized state.
            unsafe {
                let record = MsiCreateRecord(0);
                let diagnostic = match result {
                    Ok(Err(ref error)) => format!("Feiling MSI diagnostic: stage={stage}; kind={:?}; os={:?}", error.kind(), error.raw_os_error()),
                    _ => format!("Feiling MSI diagnostic: stage={stage}; panic"),
                };
                MsiRecordSetStringW(record, 0, wide(&diagnostic).as_ptr());
                MsiProcessMessage(handle, 0x04000000, record);
                MsiRecordSetStringW(record, 0, wide(&format!("Feiling service setup failed at {stage}. Existing identity will not be replaced. Review the protected MSI transaction journal.")).as_ptr());
                MsiProcessMessage(handle, 0x01000000, record);
                MsiCloseHandle(record);
            }
            1603
        }
    }
}
struct Context {
    id: String,
    sid: String,
    product: String,
    root: PathBuf,
}
impl Context {
    fn read(handle: u32) -> io::Result<Self> {
        let value = property(handle, "CustomActionData")?;
        let fields: Vec<_> = value.split('|').collect();
        if fields.len() != 3 { return Err(failure()); }
        let (id, sid, product) = (fields[0], fields[1], fields[2]);
        if product.len() != 38 || !product.starts_with('{') || !product.ends_with('}')
            || uuid::Uuid::parse_str(&product[1..37]).is_err() { return Err(failure()); }
        if uuid::Uuid::parse_str(id).is_err()
            || id.len() != 36
            || !sid.starts_with("S-1-5-21-")
            || !sid
                .bytes()
                .all(|b| b.is_ascii_digit() || b == b'-' || b == b'S')
        {
            return Err(failure());
        }
        Ok(Self {
            id: id.into(),
            sid: sid.into(),
            product: product.into(),
            root: Path::new(ROOT).join(id),
        })
    }
    fn state(&self) -> io::Result<State> {
        let bytes = std::fs::read(self.root.join("state.json"))?;
        let state: State = serde_json::from_slice(&bytes).map_err(|_| failure())?;
        if state.sid != self.sid
            || state.transaction != self.id
            || !Path::new(&state.profile).is_absolute()
            || Path::new(&state.profile)
                .file_name()
                .and_then(|s| s.to_str())
                != Some("FeilingClient")
        {
            return Err(failure());
        }
        Ok(state)
    }
    fn session(&self) -> io::Result<Transaction> {
        Transaction::resume_in_secured_root(
            &self.root.join("session-transaction"),
            &Path::new(&self.state()?.profile).join("session.json"),
        )
    }
    fn system(&self, phase: &str) -> io::Result<()> {
        if current_sid()? != "S-1-5-18" {
            return Err(failure());
        }
        let build: serde_json::Value = serde_json::from_str(BUILD).map_err(|_| failure())?;
        let build = build["build"].as_str().ok_or_else(failure)?;
        if !build
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-_".contains(&c))
        {
            return Err(failure());
        }
        // Script is embedded in the native MSI Binary table. No extracted .ps1,
        // caller-supplied script, nested installer, PATH lookup, or secret arguments.
        // -Command - is line-oriented: an unclosed input block can exit 0
        // without executing it. Submit one block and its terminating blank line.
        let recovery = format!("{WEBVIEW_ACCESS}\n{RECOVERY}").replace('\'', "''");
        let script = format!("& {{\n$Phase='{phase}';$Transaction='{}';$OriginalSid='{}';$ExpectedBuild='{build}';$NewProduct='{}';$RecoverySource='{recovery}';\n{WEBVIEW_ACCESS}\n{SCRIPT}\n}}\n\n", self.id, self.sid, self.product);
        let mut child = Command::new(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                "-",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()?;
        let input_result = child
            .stdin
            .take()
            .ok_or_else(failure)?
            .write_all(script.as_bytes());
        if input_result.is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(failure());
        }
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            if let Some(status) = child.try_wait()? {
                return if status.code() == Some(37) {
                    Ok(())
                } else {
                    Err(failure())
                };
            }
            if Instant::now() > deadline {
                let _ = child.kill();
                let _ = child.wait();
                return Err(failure());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}
#[derive(Deserialize)]
struct State {
    sid: String,
    transaction: String,
    profile: String,
}

#[no_mangle]
pub extern "system" fn MsiInitialize(handle: u32) -> u32 {
    boundary(handle, "initialize", || {
        let recovery_id = property(handle, "FEILING_MSI_RECOVERY_ID")?;
        if !recovery_id.is_empty() {
            if current_sid()? != "S-1-5-18" || recovery_id.len() != 36
                || uuid::Uuid::parse_str(&recovery_id).is_err() { return Err(failure()); }
            let root = Path::new(ROOT).join(&recovery_id);
            let state: State = serde_json::from_slice(&std::fs::read(root.join("state.json"))?)
                .map_err(|_| failure())?;
            if !state.sid.starts_with("S-1-5-21-")
                || !state.sid.bytes().all(|b| b.is_ascii_digit() || b == b'-' || b == b'S') { return Err(failure()); }
            let product = property(handle, "ProductCode")?;
            if product.len() != 38 || uuid::Uuid::parse_str(&product[1..37]).is_err() { return Err(failure()); }
            Context { id: recovery_id, sid: state.sid, product, root }.system("AuthorizeRecovery")?;
            if unsafe { MsiSetPropertyW(handle, wide("FEILING_INTERNAL_RECOVERY").as_ptr(), wide("1").as_ptr()) } != 0 { return Err(failure()); }
            return Ok(());
        }
        if !property(handle, "FEILING_INTERNAL_RECOVERY")?.is_empty() { return Err(failure()); }
        let sid = property(handle, "UserSID")?;
        let origin_sid = property(handle, "FEILING_ORIGIN_SID")?;
        if !origin_sid.is_empty() && origin_sid != sid {
            return Err(failure());
        }
        if sid != current_sid()? || !sid.starts_with("S-1-5-21-") {
            return Err(failure());
        }
        let product = property(handle, "ProductCode")?;
        let value = format!("{}|{sid}|{product}", uuid::Uuid::new_v4());
        for name in ACTIONS {
            if unsafe { MsiSetPropertyW(handle, wide(name).as_ptr(), wide(&value).as_ptr()) } != 0 {
                return Err(failure());
            }
        }
        Ok(())
    })
}
#[no_mangle]
pub extern "system" fn MsiSnapshot(handle: u32) -> u32 {
    boundary(handle, "snapshot", || {
        Context::read(handle)?.system("Snapshot")
    })
}
#[no_mangle]
pub extern "system" fn MsiPrepareSession(handle: u32) -> u32 {
    boundary(handle, "session preparation", || {
        let context = Context::read(handle)?;
        if current_sid()? != "S-1-5-18" {
            return Err(failure());
        }
        let state = context.state()?;
        session_context::prepare_session(
            &context.root.join("session-transaction"),
            &Path::new(&state.profile).join("session.json"),
            &context.sid,
        )
    })
}
#[no_mangle]
pub extern "system" fn MsiApplyProfile(handle: u32) -> u32 {
    boundary(handle, "profile application", || {
        let context = Context::read(handle)?;
        context.system("SecureProfile")?;
        context.session()?.apply(&Dpapi)?;
        context.system("ApplyMetadata")
    })
}
#[no_mangle]
pub extern "system" fn MsiRestoreProfile(handle: u32) -> u32 {
    boundary(handle, "profile rollback", || {
        let context = Context::read(handle)?;
        if !context.root.join("state.json").exists() {
            return Ok(());
        }
        context.system("StopForRollback")?;
        if context
            .root
            .join("session-transaction/prepared.json")
            .exists()
        {
            context.session()?.restore(&Dpapi)?;
        }
        context.system("RestoreMetadata")
    })
}
#[no_mangle]
pub extern "system" fn MsiCheckHealth(handle: u32) -> u32 {
    boundary(handle, "service health", || {
        let context = Context::read(handle)?;
        context.system("Health")?;
        let expected = std::fs::read(context.root.join("session-transaction/replacement.dpapi"))?;
        let current = std::fs::read(Path::new(&context.state()?.profile).join("session.json"))?;
        verify_identity_login(&expected, &current, &Dpapi).map_err(|_| failure())
    })
}
#[no_mangle]
pub extern "system" fn MsiCommitProfile(handle: u32) -> u32 {
    boundary(handle, "commit", || {
        let context = Context::read(handle)?;
        // Keep the session rollback journal usable even if MSI commit later fails.
        // Only the enclosing metadata journal is marked committed here.
        context.system("Commit")
    })
}
