//! Filesystem work stays SYSTEM. Only legacy user-scope DPAPI runs under the
//! unique logged-on user whose SID matches the validated MSI transaction.
use super::{current_sid, failure};
use feiling_msi_migration::{dpapi::Dpapi, transaction::Transaction, Error, Protector};
use std::{io::{self, Read}, marker::PhantomData, path::Path, ptr::null_mut, rc::Rc};
use windows_sys::Win32::{Foundation::*, Security::*, System::{RemoteDesktop::*, Threading::SetThreadToken}};
use zeroize::Zeroizing;

struct UserToken { handle: HANDLE, _thread_bound: PhantomData<Rc<()>> }
impl Drop for UserToken {
    fn drop(&mut self) { unsafe { CloseHandle(self.handle); } }
}
struct RestoreSystem;
impl Drop for RestoreSystem {
    fn drop(&mut self) {
        // Never return to MSI with the wrong identity, including on unwind.
        if unsafe { RevertToSelf() } == 0 { std::process::abort(); }
    }
}
impl UserToken {
    fn as_user<T>(&self, action: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        if current_sid()? != "S-1-5-18" { return Err(failure()); }
        if unsafe { SetThreadToken(null_mut(), self.handle) } == 0 { return Err(io::Error::last_os_error()); }
        let _restore = RestoreSystem;
        action()
    }
    fn interactive(expected_sid: &str) -> io::Result<Self> {
        if current_sid()? != "S-1-5-18" || !expected_sid.starts_with("S-1-5-21-") { return Err(failure()); }
        let mut sessions = null_mut();
        let mut count = 0;
        if unsafe { WTSEnumerateSessionsW(WTS_CURRENT_SERVER_HANDLE, 0, 1, &mut sessions, &mut count) } == 0 { return Err(io::Error::last_os_error()); }
        // Copy IDs before fallible token operations, freeing the WTS allocation.
        let ids: Vec<_> = if count == 0 { Vec::new() } else {
            unsafe { std::slice::from_raw_parts(sessions, count as usize) }
                .iter().filter(|s| s.SessionId != 0).map(|s| s.SessionId).collect()
        };
        unsafe { WTSFreeMemory(sessions as _); }
        let mut matched = None;
        for id in ids {
            let mut primary = null_mut();
            if unsafe { WTSQueryUserToken(id, &mut primary) } == 0 { continue; }
            let mut handle = null_mut();
            let ok = unsafe { DuplicateTokenEx(primary, TOKEN_QUERY | TOKEN_IMPERSONATE, null_mut(), SecurityImpersonation, TokenImpersonation, &mut handle) };
            let error = io::Error::last_os_error();
            unsafe { CloseHandle(primary); }
            if ok == 0 { return Err(error); }
            let token = Self { handle, _thread_bound: PhantomData };
            if token.as_user(current_sid)? == expected_sid {
                if matched.is_some() { return Err(failure()); }
                matched = Some(token);
            }
        }
        matched.ok_or_else(failure)
    }
}
impl Protector for UserToken {
    fn decrypt(&self, bytes: &[u8]) -> Result<Zeroizing<Vec<u8>>, Error> {
        self.as_user(|| Dpapi.decrypt(bytes).map_err(|_| failure())).map_err(|_| Error::DecryptionFailed)
    }
    fn encrypt_machine(&self, bytes: &[u8]) -> Result<Vec<u8>, Error> {
        if current_sid().ok().as_deref() != Some("S-1-5-18") { return Err(Error::EncryptionFailed); }
        Dpapi.encrypt_machine(bytes)
    }
}

pub(super) fn prepare_session(root: &Path, target: &Path, expected_sid: &str) -> io::Result<()> {
    if current_sid()? != "S-1-5-18" { return Err(failure()); }
    let mut header = [0; 4];
    std::fs::File::open(target)?.read_exact(&mut header)?;
    if header == *b"FCS1" {
        let user = UserToken::interactive(expected_sid)?;
        Transaction::begin_in_secured_root(root, target, &user)?;
    } else {
        // FCS2 and validated legacy plaintext need no desktop token. Invalid
        // envelopes still fail closed in the migration core.
        Transaction::begin_in_secured_root(root, target, &Dpapi)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf, process::Command};
    #[test]
    #[ignore = "requires isolated SYSTEM task and matching logged-on test user"]
    fn system_files_and_user_dpapi_preserve_identity_and_restore() {
        assert_eq!(current_sid().unwrap(), "S-1-5-18");
        let sid = std::env::var("FEILING_TEST_SID").unwrap();
        let user = UserToken::interactive(&sid).unwrap();
        let root = PathBuf::from(r"C:\ProgramData").join(format!("FeilingMsiTokenTest-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        assert!(Command::new("C:\\Windows\\System32\\icacls.exe").arg(&root)
            .args(["/inheritance:r", "/grant:r", "*S-1-5-18:(OI)(CI)F", "*S-1-5-32-544:(OI)(CI)F"]).status().unwrap().success());
        user.as_user(|| {
            assert_eq!(current_sid()?, sid);
            assert_eq!(fs::write(root.join("denied"), b"synthetic").unwrap_err().kind(), io::ErrorKind::PermissionDenied);
            Ok(())
        }).unwrap();
        let plain = br#"{"device_id":"11111111-2222-4333-8444-555555555555","remember_me":true,"session_cookie":"synthetic-cookie"}"#;
        let user_blob = user.as_user(|| Ok(user_encrypt(plain))).unwrap();
        let target = root.join("session.json");
        fs::write(&target, &user_blob).unwrap();
        prepare_session(&root.join("transaction"), &target, &sid).unwrap();
        let tx = Transaction::resume_in_secured_root(&root.join("transaction"), &target).unwrap();
        tx.apply(&user).unwrap();
        assert!(fs::read(&target).unwrap().starts_with(b"FCS2"));
        prepare_session(&root.join("machine"), &target, "S-1-5-21-0-0-0-999").unwrap();
        tx.restore(&Dpapi).unwrap();
        assert_eq!(fs::read(&target).unwrap(), user_blob);
        drop(tx);
        assert!(prepare_session(&root.join("wrong-user"), &target, "S-1-5-21-0-0-0-999").is_err());
        assert!(!root.join("wrong-user").exists());
        assert_eq!(fs::read(&target).unwrap(), user_blob);
        assert!(user.decrypt(b"invalid").is_err());
        assert_eq!(current_sid().unwrap(), "S-1-5-18");
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _: io::Result<()> = user.as_user(|| panic!("synthetic unwind"));
        }));
        assert!(panic.is_err());
        assert_eq!(current_sid().unwrap(), "S-1-5-18");
        fs::remove_dir_all(root).unwrap();
    }
    fn user_encrypt(plain: &[u8]) -> Vec<u8> {
        use windows_sys::Win32::Security::Cryptography::*;
        let input = CRYPT_INTEGER_BLOB { cbData: plain.len() as _, pbData: plain.as_ptr() as _ };
        let mut output: CRYPT_INTEGER_BLOB = unsafe { std::mem::zeroed() };
        unsafe {
            assert_ne!(CryptProtectData(&input, std::ptr::null(), std::ptr::null(), null_mut(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut output), 0);
            let mut result = b"FCS1".to_vec();
            result.extend_from_slice(std::slice::from_raw_parts(output.pbData, output.cbData as usize));
            LocalFree(output.pbData as _);
            result
        }
    }
}
