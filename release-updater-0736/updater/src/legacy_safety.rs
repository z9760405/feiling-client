use std::{fs, io, path::Path};

pub fn require_backup(enabled: bool, backup: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    if !enabled { return Err("A successful backup is required".into()); }
    backup()
}

pub fn rollback(target: &Path) -> Result<(), String> {
    rollback_with(target, |from, to| fs::rename(from, to))
}

pub fn ensure_no_pending_recovery(target: &Path) -> Result<(), String> {
    match fs::symlink_metadata(target.with_extension("rollback-displaced")) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
        Ok(_) => Err("Retained recovery files require review before another update".into()),
    }
}

fn rollback_with(target: &Path, mut rename: impl FnMut(&Path, &Path) -> io::Result<()>) -> Result<(), String> {
    let backup = target.with_extension("backup");
    let held = target.with_extension("rollback-displaced");
    let metadata = fs::symlink_metadata(&backup).map_err(|e| format!("Backup unavailable: {e}"))?;
    if !metadata.file_type().is_dir() { return Err("Backup must be a real directory".into()); }
    if fs::symlink_metadata(&held).is_ok() {
        return Err(format!("Previous recovery directory exists: {}", held.display()));
    }
    let had_target = match fs::symlink_metadata(target) {
        Ok(m) if m.file_type().is_dir() => true,
        Ok(_) => return Err("Target must be a real directory".into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => return Err(e.to_string()),
    };
    if had_target { rename(target, &held).map_err(|e| format!("Cannot preserve current installation: {e}"))?; }
    if let Err(error) = rename(&backup, target) {
        if had_target {
            if let Err(restore) = rename(&held, target) {
                return Err(format!("Restore failed: {error}; current files preserved at {}; restoring original path failed: {restore}; backup remains at {}", held.display(), backup.display()));
            }
        }
        return Err(format!("Restore failed without deleting installation or backup: {error}"));
    }
    // Retain displaced files for diagnosis; never delete them during recovery.
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, path::PathBuf, sync::atomic::{AtomicU64, Ordering}};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!("feiling-safety-{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
            fs::create_dir(&root).unwrap();
            let target = root.join("FeilingClient");
            for (dir, value) in [(&target, "current"), (&target.with_extension("backup"), "old")] {
                fs::create_dir(dir).unwrap();
                fs::write(dir.join("program"), value).unwrap();
                fs::write(dir.join("session"), "unchanged-identity").unwrap();
            }
            Self(root)
        }
        fn target(&self) -> PathBuf { self.0.join("FeilingClient") }
    }
    impl Drop for Fixture { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }
    fn value(path: &Path) -> String { fs::read_to_string(path.join("program")).unwrap() }
    #[test]
    fn backup_failure_never_reaches_replacement() {
        let replaced = Cell::new(false);
        let result = require_backup(true, || Err("disk full".into())).and_then(|_| { replaced.set(true); Ok(()) });
        assert!(result.is_err()); assert!(!replaced.get());
    }
    #[test]
    fn disabled_backup_is_rejected() { assert!(require_backup(false, || panic!("must not run")).is_err()); }
    #[test]
    fn successful_backup_permits_replacement() { assert!(require_backup(true, || Ok(())).is_ok()); }
    #[test]
    fn successful_restore_retains_both_versions_and_identity() {
        let f = Fixture::new(); let t = f.target(); rollback(&t).unwrap();
        assert_eq!(value(&t), "old"); assert_eq!(value(&t.with_extension("rollback-displaced")), "current");
        assert_eq!(fs::read_to_string(t.join("session")).unwrap(), "unchanged-identity");
    }
    #[test]
    fn locked_target_is_untouched() {
        let f = Fixture::new(); let t = f.target();
        assert!(rollback_with(&t, |_, _| Err(io::Error::from(io::ErrorKind::PermissionDenied))).is_err());
        assert_eq!(value(&t), "current"); assert_eq!(value(&t.with_extension("backup")), "old");
    }
    #[test]
    fn failed_backup_move_restores_current_path() {
        let f = Fixture::new(); let t = f.target(); let mut n = 0;
        assert!(rollback_with(&t, |a, b| { n += 1; if n == 2 { Err(io::Error::from(io::ErrorKind::PermissionDenied)) } else { fs::rename(a,b) } }).is_err());
        assert_eq!(value(&t), "current"); assert_eq!(value(&t.with_extension("backup")), "old");
    }
    #[test]
    fn double_failure_preserves_files_for_manual_recovery() {
        let f = Fixture::new(); let t = f.target(); let mut n = 0;
        assert!(rollback_with(&t, |a,b| { n += 1; if n > 1 { Err(io::Error::from(io::ErrorKind::PermissionDenied)) } else { fs::rename(a,b) } }).is_err());
        assert_eq!(value(&t.with_extension("rollback-displaced")), "current");
        assert_eq!(value(&t.with_extension("backup")), "old");
    }
    #[test]
    fn existing_recovery_directory_is_never_overwritten() {
        let f = Fixture::new(); let t = f.target(); fs::create_dir(t.with_extension("rollback-displaced")).unwrap();
        assert!(ensure_no_pending_recovery(&t).is_err());
        assert!(rollback(&t).is_err()); assert_eq!(value(&t), "current");
    }
    #[test]
    fn missing_backup_leaves_target_intact() {
        let f = Fixture::new(); let t = f.target(); fs::remove_dir_all(t.with_extension("backup")).unwrap();
        assert!(rollback(&t).is_err()); assert_eq!(value(&t), "current");
    }
}
