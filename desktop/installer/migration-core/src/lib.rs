//! Session handoff for MSI custom actions. No paths, logging, or identity creation.
//! The caller must stop writers, protect the staging ACL, durably back up the
//! original file and register rollback before installing the returned bytes.

use serde::Deserialize;
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

#[cfg(windows)]
pub mod dpapi;
pub mod transaction;
pub mod transition;

const LIMIT: usize = 1024 * 1024;

// Deliberately contains no OS/JSON error text, which could disclose credentials.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    InvalidEnvelope,
    InvalidSession,
    InvalidIdentity,
    DecryptionFailed,
    EncryptionFailed,
    VerificationFailed,
    IdentityChanged,
    LoginChanged,
}

pub trait Protector {
    fn decrypt(&self, bytes: &[u8]) -> Result<Zeroizing<Vec<u8>>, Error>;
    fn encrypt_machine(&self, bytes: &[u8]) -> Result<Vec<u8>, Error>;
}

// Deserialize the same fields as SessionData, but never reserialize it. Unknown
// fields and the original byte representation must survive a scope migration.
#[derive(Deserialize)]
struct Session {
    device_id: String,
    session_cookie: Option<String>,
    user_name: Option<String>,
    remember_me: bool,
    expires_at: Option<i64>,
    mqtt_token: Option<String>,
    mqtt_host: Option<String>,
    mqtt_port: Option<u16>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.device_id.zeroize();
        self.session_cookie.zeroize();
        self.user_name.zeroize();
        self.mqtt_token.zeroize();
        self.mqtt_host.zeroize();
    }
}

fn parse(plain: &[u8]) -> Result<Session, Error> {
    if plain.is_empty() || plain.len() > LIMIT {
        return Err(Error::InvalidSession);
    }
    let session: Session = serde_json::from_slice(plain).map_err(|_| Error::InvalidSession)?;
    let id = Uuid::parse_str(&session.device_id).map_err(|_| Error::InvalidIdentity)?;
    if id.is_nil() {
        return Err(Error::InvalidIdentity);
    }
    Ok(session)
}

fn decode(stored: &[u8], protector: &impl Protector) -> Result<Zeroizing<Vec<u8>>, Error> {
    if stored.is_empty() || stored.len() > LIMIT {
        return Err(Error::InvalidEnvelope);
    }
    if stored.starts_with(b"FCS1") || stored.starts_with(b"FCS2") {
        if stored.len() == 4 {
            return Err(Error::InvalidEnvelope);
        }
        protector.decrypt(&stored[4..])
    } else if stored.starts_with(b"FCS") {
        Err(Error::InvalidEnvelope)
    } else {
        // Legacy plaintext is accepted only if it validates as SessionData below.
        Ok(Zeroizing::new(stored.to_vec()))
    }
}

/// In-memory migration only. Errors must never become a fresh device fallback.
/// Output is machine-decryptable: protect it with SYSTEM/administrator-only ACLs,
/// and never send it via MSI properties, command lines, stdout or logs.
pub fn prepare(stored: &[u8], protector: &impl Protector) -> Result<Vec<u8>, Error> {
    let plain = decode(stored, protector)?;
    let _validated = parse(&plain)?;
    if stored.starts_with(b"FCS2") {
        return Ok(stored.to_vec());
    }
    let encrypted = protector.encrypt_machine(&plain)?;
    if encrypted.is_empty() || encrypted.len() > LIMIT - 4 {
        return Err(Error::EncryptionFailed);
    }
    let verified = protector.decrypt(&encrypted)?;
    if *verified != *plain {
        return Err(Error::VerificationFailed);
    }
    let mut result = Vec::with_capacity(encrypted.len() + 4);
    result.extend_from_slice(b"FCS2");
    result.extend_from_slice(&encrypted);
    Ok(result)
}

/// Compare decrypted data after a running service may have reserialized JSON.
/// This checks login/MQTT material as well as the identity; an expired login is
/// preserved, not renewed or silently cleared during installation.
pub fn verify_preserved(
    before: &[u8],
    after: &[u8],
    protector: &impl Protector,
) -> Result<(), Error> {
    compare(before, after, protector, true)
}

/// Runtime auth/status legitimately rotates MQTT credentials on reconnect.
/// Installation health must preserve the login and UUID, not freeze MQTT tokens.
pub fn verify_identity_login(before: &[u8], after: &[u8], protector: &impl Protector) -> Result<(), Error> {
    compare(before, after, protector, false)
}

fn compare(before: &[u8], after: &[u8], protector: &impl Protector, include_mqtt: bool) -> Result<(), Error> {
    let before_plain = decode(before, protector)?;
    let after_plain = decode(after, protector)?;
    let before = parse(&before_plain)?;
    let after = parse(&after_plain)?;
    if before.device_id != after.device_id {
        return Err(Error::IdentityChanged);
    }
    if before.session_cookie != after.session_cookie
        || before.user_name != after.user_name
        || before.remember_me != after.remember_me
        || before.expires_at != after.expires_at
        || (include_mqtt && (before.mqtt_token != after.mqtt_token
        || before.mqtt_host != after.mqtt_host
        || before.mqtt_port != after.mqtt_port))
    {
        return Err(Error::LoginChanged);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const SAMPLE: &[u8] = br#"{"device_id":"11111111-2222-4333-8444-555555555555","session_cookie":"synthetic-cookie","user_name":"test_user","remember_me":true,"expires_at":1,"mqtt_token":"synthetic-mqtt","mqtt_host":"mqtt.example.invalid","mqtt_port":8883,"future_field":{"preserve":true}}"#;
    // NOT encryption. Only a deterministic fake for local failure-path tests.
    struct Fake {
        decrypt_fail: bool,
        encrypt_fail: bool,
        corrupt: bool,
    }
    impl Protector for Fake {
        fn decrypt(&self, bytes: &[u8]) -> Result<Zeroizing<Vec<u8>>, Error> {
            if self.decrypt_fail {
                return Err(Error::DecryptionFailed);
            }
            if !bytes.starts_with(b"fake:") {
                return Err(Error::DecryptionFailed);
            }
            Ok(Zeroizing::new(bytes[5..].to_vec()))
        }
        fn encrypt_machine(&self, bytes: &[u8]) -> Result<Vec<u8>, Error> {
            if self.encrypt_fail {
                return Err(Error::EncryptionFailed);
            }
            let mut out = b"fake:".to_vec();
            out.extend_from_slice(bytes);
            if self.corrupt {
                out.push(b' ');
            }
            Ok(out)
        }
    }
    fn crypto() -> Fake {
        Fake {
            decrypt_fail: false,
            encrypt_fail: false,
            corrupt: false,
        }
    }
    fn user(data: &[u8]) -> Vec<u8> {
        [b"FCS1fake:".as_slice(), data].concat()
    }
    #[test]
    fn runtime_refresh_only_allows_mqtt_changes() {
        let refreshed = String::from_utf8(SAMPLE.to_vec()).unwrap().replace("synthetic-mqtt", "renewed-mqtt");
        verify_identity_login(SAMPLE, refreshed.as_bytes(), &crypto()).unwrap();
        assert_eq!(verify_preserved(SAMPLE, refreshed.as_bytes(), &crypto()), Err(Error::LoginChanged));
        let changed_login = refreshed.replace("synthetic-cookie", "different-cookie");
        assert_eq!(verify_identity_login(SAMPLE, changed_login.as_bytes(), &crypto()), Err(Error::LoginChanged));
    }

    #[test]
    fn migrates_without_changing_any_json_byte() {
        for source in [SAMPLE.to_vec(), user(SAMPLE)] {
            let result = prepare(&source, &crypto()).unwrap();
            assert_eq!(&result[9..], SAMPLE);
            verify_preserved(&source, &result, &crypto()).unwrap();
        }
    }
    #[test]
    fn machine_session_is_idempotent() {
        let first = prepare(SAMPLE, &crypto()).unwrap();
        let second = prepare(
            &first,
            &Fake {
                encrypt_fail: true,
                ..crypto()
            },
        )
        .unwrap();
        assert_eq!(first, second);
    }
    #[test]
    fn wrong_user_decryption_does_not_create_identity() {
        assert_eq!(
            prepare(
                &user(SAMPLE),
                &Fake {
                    decrypt_fail: true,
                    ..crypto()
                }
            ),
            Err(Error::DecryptionFailed)
        );
    }
    #[test]
    fn encryption_failure_is_fatal() {
        assert_eq!(
            prepare(
                SAMPLE,
                &Fake {
                    encrypt_fail: true,
                    ..crypto()
                }
            ),
            Err(Error::EncryptionFailed)
        );
    }
    #[test]
    fn verifies_encryption_roundtrip() {
        assert_eq!(
            prepare(
                SAMPLE,
                &Fake {
                    corrupt: true,
                    ..crypto()
                }
            ),
            Err(Error::VerificationFailed)
        );
    }
    #[test]
    fn malformed_or_missing_data_never_becomes_fresh_install() {
        for data in [
            b"".as_slice(),
            b"FCS1",
            b"FCS2",
            b"FCS3bad",
            b"null",
            b"{}",
            b"{broken",
            b"[]",
        ] {
            assert!(prepare(data, &crypto()).is_err());
        }
        assert!(prepare(&vec![b' '; LIMIT + 1], &crypto()).is_err());
    }
    #[test]
    fn rejects_nil_or_invalid_identity() {
        for id in ["", "Unknown", "00000000-0000-0000-0000-000000000000"] {
            let data = String::from_utf8(SAMPLE.to_vec())
                .unwrap()
                .replace("11111111-2222-4333-8444-555555555555", id);
            assert_eq!(
                prepare(data.as_bytes(), &crypto()),
                Err(Error::InvalidIdentity)
            );
        }
    }
    #[test]
    fn rejects_duplicate_identity_field() {
        let data = String::from_utf8(SAMPLE.to_vec()).unwrap().replace(
            "{\"device_id\":",
            "{\"device_id\":\"11111111-2222-4333-8444-555555555555\",\"device_id\":",
        );
        assert_eq!(
            prepare(data.as_bytes(), &crypto()),
            Err(Error::InvalidSession)
        );
    }
    #[test]
    fn refuses_changed_identity_after_installation() {
        let data = String::from_utf8(SAMPLE.to_vec()).unwrap().replace(
            "11111111-2222-4333-8444-555555555555",
            "22222222-2222-4333-8444-555555555555",
        );
        assert_eq!(
            verify_preserved(SAMPLE, data.as_bytes(), &crypto()),
            Err(Error::IdentityChanged)
        );
    }
    #[test]
    fn refuses_changed_or_removed_credentials() {
        for (from, to) in [
            ("synthetic-cookie", "different"),
            ("synthetic-mqtt", "different"),
            ("8883", "1883"),
            ("true", "false"),
            ("\"expires_at\":1", "\"expires_at\":null"),
        ] {
            let data = String::from_utf8(SAMPLE.to_vec())
                .unwrap()
                .replace(from, to);
            assert_eq!(
                verify_preserved(SAMPLE, data.as_bytes(), &crypto()),
                Err(Error::LoginChanged)
            );
        }
    }
    #[test]
    fn accepts_logged_out_identity_without_inventing_login() {
        let data = br#"{"device_id":"11111111-2222-4333-8444-555555555555","remember_me":false}"#;
        let migrated = prepare(data, &crypto()).unwrap();
        verify_preserved(data, &migrated, &crypto()).unwrap();
    }
    #[test]
    fn malformed_field_types_are_rejected() {
        for (from, to) in [
            ("8883", "99999"),
            ("\"synthetic-cookie\"", "15"),
            ("\"remember_me\":true", "\"remember_me\":null"),
        ] {
            let data = String::from_utf8(SAMPLE.to_vec())
                .unwrap()
                .replace(from, to);
            assert_eq!(
                prepare(data.as_bytes(), &crypto()),
                Err(Error::InvalidSession)
            );
        }
    }
}
