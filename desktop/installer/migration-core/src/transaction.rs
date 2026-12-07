//! Session-only persistent transaction, not a complete MSI migration.
//! Caller owns service/writer quiescence and SYSTEM/admin-only ACL enforcement
//! on the root and target parent. This module never starts/stops a service or
//! changes the profile marker, registry, executable, or updater paths.
use crate::{prepare, verify_preserved, verify_identity_login, Protector};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};
use zeroize::Zeroizing;

fn invalid(message: &'static str) -> io::Error {
    io::Error::other(message)
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn checked(path: &Path) -> io::Result<()> {
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return Err(invalid("Non-canonical migration path"));
    }
    for part in path.ancestors() {
        match fs::symlink_metadata(part) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(invalid("Linked migration path"));
                }
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    if meta.file_attributes() & 0x400 != 0 {
                        return Err(invalid("Reparse migration path"));
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn read(path: &Path) -> io::Result<Vec<u8>> {
    checked(path)?;
    let file = File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(invalid("Expected regular migration file"));
    }
    let mut bytes = Vec::new();
    file.take((crate::LIMIT + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > crate::LIMIT {
        return Err(invalid("Oversized migration file"));
    }
    Ok(bytes)
}

fn sync_parent(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    File::open(path.parent().ok_or_else(|| invalid("Missing parent"))?)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    checked(path)?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    sync_parent(path)
}

fn replace(staged: &Path, target: &Path) -> io::Result<()> {
    checked(staged)?;
    checked(target)?;
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        };
        let from: Vec<u16> = staged.as_os_str().encode_wide().chain(Some(0)).collect();
        let to: Vec<u16> = target.as_os_str().encode_wide().chain(Some(0)).collect();
        if unsafe {
            MoveFileExW(
                from.as_ptr(),
                to.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    #[cfg(not(windows))]
    fs::rename(staged, target)?;
    sync_parent(target)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    schema: u8,
    target: PathBuf,
    before_hash: String,
    after_hash: String,
    backup_hash: String,
}

pub struct Transaction {
    root: PathBuf,
    journal: Journal,
    _lock: File,
}

impl Transaction {
    /// Only call after establishing trusted ACLs on root's parent and quiescing
    /// the old Client. A pre-existing transaction directory is never overwritten.
    pub fn begin_in_secured_root(
        root: &Path,
        target: &Path,
        protector: &impl Protector,
    ) -> io::Result<Self> {
        checked(root)?;
        checked(target)?;
        let before = Zeroizing::new(read(target)?);
        let after = prepare(&before, protector)
            .map_err(|_| invalid("Session migration validation failed"))?;
        // Even legacy plaintext backups are encrypted. No credentials in journal.
        let backup = protector
            .encrypt_machine(&before)
            .map_err(|_| invalid("Backup encryption failed"))?;
        if *protector
            .decrypt(&backup)
            .map_err(|_| invalid("Backup verification failed"))?
            != *before
        {
            return Err(invalid("Backup verification failed"));
        }
        let journal = Journal {
            schema: 1,
            target: target.to_owned(),
            before_hash: digest(&before),
            after_hash: digest(&after),
            backup_hash: digest(&backup),
        };
        fs::create_dir(root)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(root, fs::Permissions::from_mode(0o700))?;
        }
        sync_parent(root)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(root.join("lock"))?;
        lock.try_lock_exclusive()?;
        write_new(&root.join("original.dpapi"), &backup)?;
        write_new(&root.join("replacement.dpapi"), &after)?;
        write_new(
            &root.join("prepared.json"),
            &serde_json::to_vec(&journal).map_err(|_| invalid("Journal serialization failed"))?,
        )?;
        Ok(Self {
            root: root.to_owned(),
            journal,
            _lock: lock,
        })
    }

    /// Reopen after interruption. The expected target comes from validated MSI
    /// profile selection, never from an untrusted journal alone.
    pub fn resume_in_secured_root(root: &Path, expected_target: &Path) -> io::Result<Self> {
        checked(root)?;
        checked(expected_target)?;
        checked(&root.join("lock"))?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .open(root.join("lock"))?;
        lock.try_lock_exclusive()?;
        let journal: Journal = serde_json::from_slice(&read(&root.join("prepared.json"))?)
            .map_err(|_| invalid("Invalid migration journal"))?;
        if journal.schema != 1 || journal.target != expected_target {
            return Err(invalid("Journal target mismatch"));
        }
        Ok(Self {
            root: root.to_owned(),
            journal,
            _lock: lock,
        })
    }

    fn originals(&self, protector: &impl Protector) -> io::Result<Zeroizing<Vec<u8>>> {
        let backup = read(&self.root.join("original.dpapi"))?;
        if digest(&backup) != self.journal.backup_hash {
            return Err(invalid("Backup integrity failed"));
        }
        let before = protector
            .decrypt(&backup)
            .map_err(|_| invalid("Backup decryption failed"))?;
        if digest(&before) != self.journal.before_hash {
            return Err(invalid("Original session integrity failed"));
        }
        Ok(before)
    }

    fn replacement(&self, protector: &impl Protector) -> io::Result<Vec<u8>> {
        let after = read(&self.root.join("replacement.dpapi"))?;
        if digest(&after) != self.journal.after_hash || !after.starts_with(b"FCS2") {
            return Err(invalid("Replacement integrity failed"));
        }
        // Prepared in the user's context and verified byte-for-byte there.
        // SYSTEM must validate the machine-encrypted equivalent, not attempt to
        // decrypt the original CurrentUser ciphertext again.
        verify_preserved(&after, &after, protector)
            .map_err(|_| invalid("Replacement session invalid"))?;
        Ok(after)
    }

    fn finished(&self) -> io::Result<bool> {
        for name in ["committed", "restored"] {
            let path = self.root.join(name);
            checked(&path)?;
            match fs::symlink_metadata(&path) {
                Ok(_) => {
                    if read(&path)? != b"1" {
                        return Err(invalid("Invalid terminal marker"));
                    }
                    return Ok(true);
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        Ok(false)
    }

    pub fn apply(&self, protector: &impl Protector) -> io::Result<()> {
        if self.finished()? {
            return Err(invalid("Transaction already finished"));
        }
        let _before = self.originals(protector)?;
        let after = self.replacement(protector)?;
        let current = Zeroizing::new(read(&self.journal.target)?);
        if digest(&current) == self.journal.after_hash {
            return Ok(());
        }
        if digest(&current) != self.journal.before_hash {
            return Err(invalid("Session changed after snapshot"));
        }
        self.swap(&after)
    }

    fn swap(&self, bytes: &[u8]) -> io::Result<()> {
        let staged = self.journal.target.with_file_name("session.msi-staged");
        // Reuse only our exact staged data after an interrupted write; never
        // delete an unrelated/partial file merely to make a retry succeed.
        match fs::symlink_metadata(&staged) {
            Ok(_) => {
                if read(&staged)? != bytes {
                    return Err(invalid("Staged session needs inspection"));
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => write_new(&staged, bytes)?,
            Err(e) => return Err(e),
        }
        replace(&staged, &self.journal.target)
    }

    /// Called only after MSI has stopped the replacement service/UI. Keep backup
    /// and journal even after restoration so interruption remains diagnosable.
    pub fn restore(&self, protector: &impl Protector) -> io::Result<()> {
        if self.finished()? {
            return Err(invalid("Transaction already finished"));
        }
        let before = self.originals(protector)?;
        let current = Zeroizing::new(read(&self.journal.target)?);
        if digest(&current) != self.journal.before_hash {
            let expected = self.replacement(protector)?;
            verify_identity_login(&expected, &current, protector)
                .map_err(|_| invalid("Live session changed; manual recovery required"))?;
            self.swap(&before)?;
        }
        if digest(&read(&self.journal.target)?) != self.journal.before_hash {
            return Err(invalid("Restoration verification failed"));
        }
        write_new(&self.root.join("restored"), b"1")
    }

    /// Caller must separately verify new service PID/build and MSI transaction
    /// success. This validates session preservation only, not service health.
    pub fn commit_after_health_check(&self, protector: &impl Protector) -> io::Result<()> {
        if self.finished()? {
            return Err(invalid("Transaction already finished"));
        }
        let _before = self.originals(protector)?;
        let expected = self.replacement(protector)?;
        let current = Zeroizing::new(read(&self.journal.target)?);
        if !current.starts_with(b"FCS2") {
            return Err(invalid("Session was not migrated"));
        }
        verify_identity_login(&expected, &current, protector)
            .map_err(|_| invalid("Installed identity/login mismatch"))?;
        write_new(&self.root.join("committed"), b"1")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Fake;
    impl Protector for Fake {
        fn decrypt(&self, b: &[u8]) -> Result<Zeroizing<Vec<u8>>, crate::Error> {
            if !b.starts_with(b"fake:") {
                return Err(crate::Error::DecryptionFailed);
            }
            Ok(Zeroizing::new(b[5..].to_vec()))
        }
        fn encrypt_machine(&self, b: &[u8]) -> Result<Vec<u8>, crate::Error> {
            Ok([b"fake:".as_slice(), b].concat())
        }
    }
    const DATA: &[u8] = br#"{"device_id":"11111111-2222-4333-8444-555555555555","session_cookie":"synthetic","remember_me":true}"#;
    struct Scoped {
        system: bool,
    }
    impl Protector for Scoped {
        fn decrypt(&self, bytes: &[u8]) -> Result<Zeroizing<Vec<u8>>, crate::Error> {
            if let Some(plain) = bytes.strip_prefix(b"user:") {
                if self.system {
                    return Err(crate::Error::DecryptionFailed);
                }
                return Ok(Zeroizing::new(plain.to_vec()));
            }
            Fake.decrypt(bytes)
        }
        fn encrypt_machine(&self, bytes: &[u8]) -> Result<Vec<u8>, crate::Error> {
            Fake.encrypt_machine(bytes)
        }
    }
    #[test]
    fn system_restores_user_ciphertext_without_decrypting_user_scope() {
        let (_dir, session, root) = fixture();
        let before = [b"FCS1user:".as_slice(), DATA].concat();
        fs::write(&session, &before).unwrap();
        drop(
            Transaction::begin_in_secured_root(&root, &session, &Scoped { system: false }).unwrap(),
        );
        let tx = Transaction::resume_in_secured_root(&root, &session).unwrap();
        tx.apply(&Scoped { system: true }).unwrap();
        tx.restore(&Scoped { system: true }).unwrap();
        assert_eq!(fs::read(session).unwrap(), before);
    }
    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let canonical = dir.path().canonicalize().unwrap();
        let session = canonical.join("session.json");
        let root = canonical.join("transaction");
        fs::write(&session, DATA).unwrap();
        (dir, session, root)
    }
    #[test]
    fn prepare_does_not_mutate_live_session() {
        let (_dir, session, root) = fixture();
        let _tx = Transaction::begin_in_secured_root(&root, &session, &Fake).unwrap();
        assert_eq!(fs::read(session).unwrap(), DATA);
        assert!(
            !String::from_utf8(read(&root.join("prepared.json")).unwrap())
                .unwrap()
                .contains("synthetic")
        );
    }
    #[test]
    fn lock_prevents_parallel_transaction() {
        let (_dir, session, root) = fixture();
        let _tx = Transaction::begin_in_secured_root(&root, &session, &Fake).unwrap();
        assert!(Transaction::resume_in_secured_root(&root, &session).is_err());
        assert!(Transaction::begin_in_secured_root(&root, &session, &Fake).is_err());
    }
    #[test]
    fn interruption_after_apply_restores_exact_original_bytes() {
        let (_dir, session, root) = fixture();
        let tx = Transaction::begin_in_secured_root(&root, &session, &Fake).unwrap();
        tx.apply(&Fake).unwrap();
        drop(tx);
        let tx = Transaction::resume_in_secured_root(&root, &session).unwrap();
        tx.restore(&Fake).unwrap();
        assert_eq!(fs::read(session).unwrap(), DATA);
        assert!(root.join("original.dpapi").exists());
    }
    #[test]
    fn interruption_before_apply_is_safe() {
        let (_dir, session, root) = fixture();
        drop(Transaction::begin_in_secured_root(&root, &session, &Fake).unwrap());
        let tx = Transaction::resume_in_secured_root(&root, &session).unwrap();
        tx.restore(&Fake).unwrap();
        assert_eq!(fs::read(session).unwrap(), DATA);
    }
    #[test]
    fn corrupted_backup_blocks_apply_and_restore() {
        let (_dir, session, root) = fixture();
        let tx = Transaction::begin_in_secured_root(&root, &session, &Fake).unwrap();
        fs::write(root.join("original.dpapi"), b"bad").unwrap();
        assert!(tx.apply(&Fake).is_err());
        assert!(tx.restore(&Fake).is_err());
        assert_eq!(fs::read(session).unwrap(), DATA);
    }
    #[test]
    fn corrupted_replacement_leaves_original_intact() {
        let (_dir, session, root) = fixture();
        let tx = Transaction::begin_in_secured_root(&root, &session, &Fake).unwrap();
        fs::write(root.join("replacement.dpapi"), b"bad").unwrap();
        assert!(tx.apply(&Fake).is_err());
        assert_eq!(fs::read(session).unwrap(), DATA);
    }
    #[test]
    fn concurrent_writer_is_not_overwritten() {
        let (_dir, session, root) = fixture();
        let tx = Transaction::begin_in_secured_root(&root, &session, &Fake).unwrap();
        fs::write(&session, b"changed").unwrap();
        assert!(tx.apply(&Fake).is_err());
        assert!(tx.restore(&Fake).is_err());
        assert_eq!(fs::read(session).unwrap(), b"changed");
    }
    #[test]
    fn committed_transaction_cannot_restore_or_apply() {
        let (_dir, session, root) = fixture();
        let tx = Transaction::begin_in_secured_root(&root, &session, &Fake).unwrap();
        assert!(tx.commit_after_health_check(&Fake).is_err());
        tx.apply(&Fake).unwrap();
        tx.apply(&Fake).unwrap();
        tx.commit_after_health_check(&Fake).unwrap();
        assert!(tx.restore(&Fake).is_err());
        assert!(tx.apply(&Fake).is_err());
    }
    #[test]
    fn changed_target_is_rejected_on_resume() {
        let (_dir, session, root) = fixture();
        drop(Transaction::begin_in_secured_root(&root, &session, &Fake).unwrap());
        assert!(
            Transaction::resume_in_secured_root(&root, &session.with_file_name("other")).is_err()
        );
    }
    #[test]
    fn incomplete_journal_does_not_touch_session() {
        let (_dir, session, root) = fixture();
        drop(Transaction::begin_in_secured_root(&root, &session, &Fake).unwrap());
        fs::write(root.join("prepared.json"), b"{").unwrap();
        assert!(Transaction::resume_in_secured_root(&root, &session).is_err());
        assert_eq!(fs::read(session).unwrap(), DATA);
    }
    #[test]
    fn partial_staging_is_preserved_for_inspection() {
        let (_dir, session, root) = fixture();
        let tx = Transaction::begin_in_secured_root(&root, &session, &Fake).unwrap();
        fs::write(session.with_file_name("session.msi-staged"), b"partial").unwrap();
        assert!(tx.apply(&Fake).is_err());
        assert_eq!(fs::read(session).unwrap(), DATA);
    }
    #[test]
    fn complete_staging_can_resume() {
        let (_dir, session, root) = fixture();
        let tx = Transaction::begin_in_secured_root(&root, &session, &Fake).unwrap();
        fs::copy(
            root.join("replacement.dpapi"),
            session.with_file_name("session.msi-staged"),
        )
        .unwrap();
        tx.apply(&Fake).unwrap();
        tx.restore(&Fake).unwrap();
        assert_eq!(fs::read(session).unwrap(), DATA);
    }
    #[cfg(unix)]
    #[test]
    fn symlink_target_rejected() {
        let (_dir, session, root) = fixture();
        let link = session.with_file_name("link");
        std::os::unix::fs::symlink(&session, &link).unwrap();
        assert!(Transaction::begin_in_secured_root(&root, &link, &Fake).is_err());
    }
}
