use crate::legacy_transaction::Transaction;
use std::{fs, os::windows::fs::OpenOptionsExt, path::PathBuf};

fn fixture() -> (tempfile::TempDir, PathBuf) {
    assert_eq!(std::env::var("COMPUTERNAME").unwrap().to_uppercase(), "USER-PC");
    let d = tempfile::tempdir_in(fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
    let target = d.path().join("FeilingClient");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("FeilingClient.exe"), b"old").unwrap();
    fs::write(d.path().join("session.json"), b"fixture-identity").unwrap();
    (d, target)
}

#[test]
fn locked_source_aborts_backup_and_preserves_current() {
    let (d, t) = fixture();
    let locked = fs::OpenOptions::new().read(true).share_mode(0).open(t.join("FeilingClient.exe")).unwrap();
    assert!(Transaction::begin(&t).is_err());
    assert!(!t.with_extension("legacy-recovery").join("prepared.json").exists());
    drop(locked);
    assert_eq!(fs::read(t.join("FeilingClient.exe")).unwrap(), b"old");
    assert_eq!(fs::read(d.path().join("session.json")).unwrap(), b"fixture-identity");
}

#[test]
fn no_delete_share_blocks_restore_then_retry_succeeds() {
    let (d, t) = fixture();
    let tx = Transaction::begin(&t).unwrap();
    fs::write(t.join("FeilingClient.exe"), b"new").unwrap();
    // Allow inventory reads but deny directory/file replacement while held.
    let locked = fs::OpenOptions::new().read(true).share_mode(1).open(t.join("FeilingClient.exe")).unwrap();
    for _ in 0..3 {
        assert!(tx.restore_pending().is_err());
        assert_eq!(fs::read(t.join("FeilingClient.exe")).unwrap(), b"new");
        assert_eq!(fs::read(t.with_extension("legacy-recovery").join("backup/FeilingClient.exe")).unwrap(), b"old");
        assert!(!t.with_extension("legacy-recovery").join("recovered").exists());
    }
    drop(locked); drop(tx);
    Transaction::recover(&t).unwrap();
    Transaction::recover(&t).unwrap();
    assert_eq!(fs::read(t.join("FeilingClient.exe")).unwrap(), b"old");
    assert_eq!(fs::read(d.path().join("session.json")).unwrap(), b"fixture-identity");
}

#[test]
fn zero_filled_journal_is_rejected_without_destroying_evidence() {
    let (_d, t) = fixture();
    let tx = Transaction::begin(&t).unwrap();
    fs::write(t.join("FeilingClient.exe"), b"new").unwrap();
    let root = t.with_extension("legacy-recovery");
    fs::write(root.join("prepared.json"), [0u8; 128]).unwrap();
    drop(tx);
    assert!(Transaction::recover(&t).is_err());
    assert_eq!(fs::read(t.join("FeilingClient.exe")).unwrap(), b"new");
    assert_eq!(fs::read(root.join("backup/FeilingClient.exe")).unwrap(), b"old");
    assert_eq!(fs::read(root.join("prepared.json")).unwrap(), [0u8; 128]);
    assert!(!root.join("recovered").exists());
}
