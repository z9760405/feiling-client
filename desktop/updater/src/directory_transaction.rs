use std::{fs, io, path::Path};

fn absent(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
        Ok(_) => Err(format!("Retained transaction requires review: {}", path.display())),
    }
}

fn directory(path: &Path) -> Result<(), String> {
    if !fs::symlink_metadata(path).map_err(|e| e.to_string())?.file_type().is_dir() {
        return Err(format!("Not a real directory: {}", path.display()));
    }
    Ok(())
}

pub fn require_backup(enabled: bool, backup: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    if !enabled { return Err("A verified backup is required".into()); }
    backup()
}

// Both directories remain on the installation filesystem. Never delete the live
// program before a replacement is ready; retained files block a second attempt.
pub fn replace(target: &Path, staged: &Path, held: &Path) -> Result<(), String> {
    replace_with(target, staged, held, |a, b| fs::rename(a, b))
}

fn replace_with(target: &Path, staged: &Path, held: &Path,
    mut rename: impl FnMut(&Path, &Path) -> io::Result<()>) -> Result<(), String> {
    directory(staged)?;
    absent(held)?;
    let had_target = match fs::symlink_metadata(target) {
        Ok(_) => { directory(target)?; true }
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => return Err(e.to_string()),
    };
    if had_target { rename(target, held).map_err(|e| e.to_string())?; }
    if let Err(e) = rename(staged, target) {
        if had_target {
            rename(held, target).map_err(|restore| format!(
                "Replacement failed: {e}; restore failed: {restore}; files retained at {} and {}",
                held.display(), staged.display()))?;
        }
        return Err(format!("Replacement failed; original preserved: {e}"));
    }
    Ok(())
}

pub fn verify_copy(source: &Path, copy: &Path) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    let a = fs::symlink_metadata(source).map_err(|e| e.to_string())?;
    let b = fs::symlink_metadata(copy).map_err(|e| e.to_string())?;
    if a.file_type() != b.file_type() { return Err("Backup file type mismatch".into()); }
    if a.file_type().is_symlink() {
        if fs::read_link(source).map_err(|e| e.to_string())? != fs::read_link(copy).map_err(|e| e.to_string())? {
            return Err("Backup symlink mismatch".into());
        }
    } else if a.is_dir() {
        let names = |p: &Path| -> Result<std::collections::BTreeSet<std::ffi::OsString>, String> {
            fs::read_dir(p).map_err(|e| e.to_string())?.map(|e| e.map(|e| e.file_name()).map_err(|e| e.to_string())).collect()
        };
        let children = names(source)?;
        if children != names(copy)? { return Err("Backup directory contents mismatch".into()); }
        for child in children { verify_copy(&source.join(&child), &copy.join(child))?; }
    } else if a.is_file() {
        let digest = |p: &Path| -> Result<_, String> {
            let mut input = fs::File::open(p).map_err(|e| e.to_string())?;
            let mut hash = Sha256::new();
            io::copy(&mut input, &mut hash).map_err(|e| e.to_string())?;
            Ok(hash.finalize())
        };
        if a.len() != b.len() || digest(source)? != digest(copy)? { return Err("Backup hash mismatch".into()); }
    } else { return Err("Unsupported backup file type".into()); }
    Ok(())
}

pub fn backup(target: &Path, copy: impl FnOnce(&Path, &Path) -> Result<(), String>) -> Result<(), String> {
    directory(target)?;
    for suffix in ["rollback-displaced", "update-displaced", "backup-previous", "backup-staging"] {
        absent(&target.with_extension(suffix))?;
    }
    let staged = target.with_extension("backup-staging");
    copy(target, &staged)?;
    verify_copy(target, &staged)?;
    replace(&target.with_extension("backup"), &staged, &target.with_extension("backup-previous"))
}

pub fn rollback(target: &Path) -> Result<(), String> {
    replace(target, &target.with_extension("backup"), &target.with_extension("rollback-displaced"))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, std::path::PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("FeilingClient.app");
        for (p, bytes) in [(&target, b"current".as_slice()), (&target.with_extension("backup"), b"old".as_slice())] {
            fs::create_dir(p).unwrap(); fs::write(p.join("program"), bytes).unwrap();
        }
        (root, target)
    }
    fn content(p: &Path) -> String { fs::read_to_string(p.join("program")).unwrap() }
    #[test]
    fn backup_failure_and_disabled_backup_block_update() {
        let mut replaced = false;
        assert!(require_backup(true, || Err("disk full".into())).and_then(|_| { replaced = true; Ok(()) }).is_err());
        assert!(!replaced);
        assert!(require_backup(false, || panic!("must not run")).is_err());
    }
    #[test]
    fn partial_backup_keeps_previous_backup_and_live_program() {
        let (_r,t) = fixture();
        assert!(backup(&t, |_, p| { fs::create_dir(p).unwrap(); Err("disk full".into()) }).is_err());
        assert_eq!(content(&t), "current"); assert_eq!(content(&t.with_extension("backup")), "old");
    }
    #[test]
    fn corrupt_copy_cannot_replace_backup() {
        let (_r,t) = fixture();
        assert!(backup(&t, |_,p| { fs::create_dir(p).unwrap(); fs::write(p.join("program"), b"corrupt").unwrap(); Ok(()) }).is_err());
        assert_eq!(content(&t.with_extension("backup")), "old");
    }
    #[test]
    fn successful_backup_retains_previous_generation() {
        let (_r,t) = fixture();
        backup(&t, |a,b| { fs::create_dir(b).unwrap(); fs::copy(a.join("program"), b.join("program")).unwrap(); Ok(()) }).unwrap();
        assert_eq!(content(&t.with_extension("backup")), "current");
        assert_eq!(content(&t.with_extension("backup-previous")), "old");
        assert!(backup(&t, |_,_| panic!("must not overwrite retained generations")).is_err());
    }
    #[test]
    fn successful_restore_preserves_rejected_program() {
        let (_r,t) = fixture(); rollback(&t).unwrap();
        assert_eq!(content(&t), "old"); assert_eq!(content(&t.with_extension("rollback-displaced")), "current");
    }
    #[test]
    fn locked_target_is_untouched() {
        let (_r,t) = fixture();
        assert!(replace_with(&t, &t.with_extension("backup"), &t.with_extension("held"), |_,_| Err(io::ErrorKind::PermissionDenied.into())).is_err());
        assert_eq!(content(&t), "current"); assert_eq!(content(&t.with_extension("backup")), "old");
    }
    #[test]
    fn failed_rename_restores_live_path() {
        let (_r,t) = fixture(); let mut n = 0;
        assert!(replace_with(&t, &t.with_extension("backup"), &t.with_extension("held"), |a,b| {
            n += 1; if n == 2 { Err(io::ErrorKind::PermissionDenied.into()) } else { fs::rename(a,b) }
        }).is_err());
        assert_eq!(content(&t), "current"); assert_eq!(content(&t.with_extension("backup")), "old");
    }
    #[test]
    fn double_failure_retains_both_copies() {
        let (_r,t) = fixture(); let mut n = 0;
        assert!(replace_with(&t, &t.with_extension("backup"), &t.with_extension("held"), |a,b| {
            n += 1; if n > 1 { Err(io::ErrorKind::PermissionDenied.into()) } else { fs::rename(a,b) }
        }).is_err());
        assert_eq!(content(&t.with_extension("held")), "current"); assert_eq!(content(&t.with_extension("backup")), "old");
    }
    #[test]
    fn missing_backup_preserves_live_program() {
        let (_r,t) = fixture(); fs::remove_dir_all(t.with_extension("backup")).unwrap();
        assert!(rollback(&t).is_err()); assert_eq!(content(&t), "current");
    }
}
