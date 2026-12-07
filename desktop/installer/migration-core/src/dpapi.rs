use crate::{Error, Protector};
use std::ptr::{null, null_mut};
use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};
use zeroize::{Zeroize, Zeroizing};

pub struct Dpapi;

fn transform(bytes: &[u8], protect: bool) -> Result<Vec<u8>, Error> {
    let error = || {
        if protect {
            Error::EncryptionFailed
        } else {
            Error::DecryptionFailed
        }
    };
    let length = u32::try_from(bytes.len()).map_err(|_| error())?;
    let input = CRYPT_INTEGER_BLOB {
        cbData: length,
        pbData: bytes.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    unsafe {
        let ok = if protect {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN | CRYPTPROTECT_LOCAL_MACHINE,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 {
            return Err(error());
        }
        if output.pbData.is_null() {
            return Err(error());
        }
        let buffer = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let result = buffer.to_vec();
        buffer.zeroize();
        LocalFree(output.pbData as _);
        Ok(result)
    }
}

impl Protector for Dpapi {
    fn decrypt(&self, bytes: &[u8]) -> Result<Zeroizing<Vec<u8>>, Error> {
        transform(bytes, false).map(Zeroizing::new)
    }
    fn encrypt_machine(&self, bytes: &[u8]) -> Result<Vec<u8>, Error> {
        transform(bytes, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{prepare, transaction::Transaction, verify_preserved};
    const SYNTHETIC: &[u8] = br#"{"device_id":"11111111-2222-4333-8444-555555555555","remember_me":true,"session_cookie":"not-a-real-login","mqtt_token":"not-a-real-token"}"#;

    fn current_user() -> Vec<u8> {
        let input = CRYPT_INTEGER_BLOB {
            cbData: SYNTHETIC.len() as u32,
            pbData: SYNTHETIC.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: null_mut(),
        };
        unsafe {
            assert_ne!(
                CryptProtectData(
                    &input,
                    null(),
                    null(),
                    null(),
                    null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut output
                ),
                0
            );
            let mut stored = b"FCS1".to_vec();
            stored.extend_from_slice(std::slice::from_raw_parts(
                output.pbData,
                output.cbData as usize,
            ));
            LocalFree(output.pbData as _);
            stored
        }
    }

    #[test]
    fn native_current_user_to_machine_preserves_synthetic_session() {
        let before = current_user();
        let after = prepare(&before, &Dpapi).unwrap();
        assert!(after.starts_with(b"FCS2"));
        assert!(!after
            .windows(b"not-a-real-login".len())
            .any(|b| b == b"not-a-real-login"));
        verify_preserved(&before, &after, &Dpapi).unwrap();
        assert_eq!(&*Dpapi.decrypt(&after[4..]).unwrap(), SYNTHETIC);
    }

    #[test]
    fn native_reopen_and_restore_preserves_original_ciphertext() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let target = root.join("synthetic-session.json");
        let transaction = root.join("transaction");
        let before = current_user();
        std::fs::write(&target, &before).unwrap();
        let tx = Transaction::begin_in_secured_root(&transaction, &target, &Dpapi).unwrap();
        tx.apply(&Dpapi).unwrap();
        drop(tx);
        let tx = Transaction::resume_in_secured_root(&transaction, &target).unwrap();
        tx.restore(&Dpapi).unwrap();
        assert_eq!(std::fs::read(target).unwrap(), before);
    }

    #[test]
    fn native_corrupt_ciphertext_is_not_accepted() {
        assert!(prepare(b"FCS1invalid-dpapi", &Dpapi).is_err());
        assert!(prepare(b"FCS2invalid-dpapi", &Dpapi).is_err());
    }
}
