//! Persistent recovery for the isolated Windows legacy updater.
//! The backup is immutable; recovery can be retried after every directory move.
use std::{collections::BTreeMap, fs::{self, File, OpenOptions}, io::{Read, Write}, path::{Component, Path, PathBuf}};
use sha2::{Digest, Sha256};
type Result<T> = std::result::Result<T, String>;

pub struct Transaction { target: PathBuf, root: PathBuf, _lock: File }
impl Drop for Transaction {
    fn drop(&mut self) {
        // Explicit unlock avoids a short inherited-descriptor window while another
        // local test thread forks a child. Closing alone need not release that lock.
        let _ = self._lock.unlock();
    }
}

fn real(path: &Path) -> Result<()> {
    let m = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if m.file_type().is_symlink() { return Err("Symbolic links are not allowed".into()); }
    #[cfg(windows)] {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 { return Err("Reparse points are not allowed".into()); }
    }
    Ok(())
}
fn checked_parent(target: &Path) -> Result<PathBuf> {
    if !target.is_absolute() || target.file_name().is_none() || target.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("An absolute installation path without traversal is required".into());
    }
    let parent = target.parent().ok_or("Missing parent")?;
    for p in parent.ancestors() { real(p)?; }
    Ok(parent.to_path_buf())
}
fn sync_dir(path: &Path) -> Result<()> {
    #[cfg(unix)] File::open(path).and_then(|f| f.sync_all()).map_err(|e| e.to_string())?;
    // Windows rename durability must also be verified by actual guest reboot tests.
    #[cfg(not(unix))] let _ = path;
    Ok(())
}
fn durable_rename(from: &Path, to: &Path) -> Result<()> {
    #[cfg(windows)] {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        extern "system" { fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32; }
        let a: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
        let b: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
        if unsafe { MoveFileExW(a.as_ptr(), b.as_ptr(), 8) } == 0 { return Err(std::io::Error::last_os_error().to_string()); }
    }
    #[cfg(not(windows))] fs::rename(from, to).map_err(|e| e.to_string())?;
    sync_dir(from.parent().ok_or("Missing source parent")?)?;
    sync_dir(to.parent().ok_or("Missing destination parent")?)
}
fn flush_file(path: &Path) -> Result<()> {
    OpenOptions::new().write(true).open(path).and_then(|f| f.sync_all()).map_err(|e| e.to_string())
}
fn digest(path: &Path) -> Result<String> {
    real(path)?;
    let mut file = File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new(); let mut buf = [0u8; 65536];
    loop { let n = file.read(&mut buf).map_err(|e| e.to_string())?; if n == 0 { break; } hasher.update(&buf[..n]); }
    Ok(format!("{:x}", hasher.finalize()))
}
fn inventory(root: &Path) -> Result<BTreeMap<String, String>> {
    fn walk(root: &Path, path: &Path, out: &mut BTreeMap<String,String>) -> Result<()> {
        real(path)?;
        if path.is_dir() {
            for e in fs::read_dir(path).map_err(|e| e.to_string())? { walk(root, &e.map_err(|e| e.to_string())?.path(), out)?; }
        } else if path.is_file() {
            let rel = path.strip_prefix(root).map_err(|e| e.to_string())?.to_str().ok_or("Non-Unicode path")?.replace('\\', "/");
            if rel.contains(':') || rel.split('/').any(|v| v == ".." || v.is_empty()) { return Err("Unsafe backup filename".into()); }
            out.insert(rel, digest(path)?);
        } else { return Err("Unsupported filesystem entry".into()); }
        Ok(())
    }
    let mut out = BTreeMap::new(); walk(root, root, &mut out)?; Ok(out)
}
fn copy_tree(source: &Path, target: &Path) -> Result<()> {
    real(source)?;
    fs::create_dir(target).map_err(|e| e.to_string())?;
    for entry in fs::read_dir(source).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?; let src = entry.path(); let dst = target.join(entry.file_name());
        real(&src)?;
        if src.is_dir() { copy_tree(&src, &dst)?; }
        else if src.is_file() { fs::copy(&src, &dst).map_err(|e| e.to_string())?; flush_file(&dst)?; }
        else { return Err("Unsupported filesystem entry".into()); }
    }
    sync_dir(target)
}
fn publish(root: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    let tmp = root.join(format!("{name}.writing")); let final_path = root.join(name);
    if final_path.exists() { return Err("Journal record already exists".into()); }
    // A crash before rename leaves an uncommitted record, never a partial live record.
    if tmp.exists() { real(&tmp)?; fs::remove_file(&tmp).map_err(|e| e.to_string())?; }
    let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp).map_err(|e| e.to_string())?;
    f.write_all(bytes).and_then(|_| f.sync_all()).map_err(|e| e.to_string())?; drop(f);
    durable_rename(&tmp, &final_path)
}

impl Transaction {
    fn open(target: &Path) -> Result<Self> {
        checked_parent(target)?;
        let lock_path = target.with_extension("legacy-update.lock");
        if lock_path.exists() { real(&lock_path)?; }
        let lock = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(lock_path).map_err(|e| e.to_string())?;
        lock.try_lock().map_err(|e| format!("Updater/recovery is busy: {e}"))?;
        let root = target.with_extension("legacy-recovery");
        if root.exists() { real(&root)?; }
        Ok(Self { target: target.into(), root, _lock: lock })
    }
    pub fn begin(target: &Path) -> Result<Self> {
        let tx = Self::open(target)?;
        real(target)?;
        if tx.root.exists() { tx.archive_completed()?; }
        // Never prune the active recovery journal or an unverified archive. A
        // cleanup failure must not erase recovery evidence or the live program.
        if let Err(error) = tx.prune_history(5, 512 * 1024 * 1024, 30 * 86400) {
            eprintln!("History retention deferred: {error}");
        }
        fs::create_dir(&tx.root).map_err(|e| e.to_string())?;
        let before = inventory(target)?;
        if before.is_empty() { return Err("Empty installation cannot be backed up".into()); }
        copy_tree(target, &tx.root.join("backup"))?;
        if inventory(target)? != before || inventory(&tx.root.join("backup"))? != before { return Err("Backup verification failed; installation changed or copy is incomplete".into()); }
        let record = serde_json::json!({"schema":1,"target":target.to_str().ok_or("Non-Unicode target")?,"files":before});
        publish(&tx.root, "prepared.json", &serde_json::to_vec(&record).map_err(|e| e.to_string())?)?;
        Ok(tx)
    }
    fn files(&self) -> Result<BTreeMap<String,String>> {
        self.files_at(&self.root)
    }
    fn files_at(&self, root: &Path) -> Result<BTreeMap<String,String>> {
        real(&root.join("prepared.json"))?;
        let raw = fs::read(root.join("prepared.json")).map_err(|e| e.to_string())?;
        let v: serde_json::Value = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
        if v["schema"] != 1 || v["target"].as_str() != self.target.to_str() { return Err("Invalid transaction identity".into()); }
        let files: BTreeMap<String,String> = serde_json::from_value(v["files"].clone()).map_err(|e| e.to_string())?;
        if files.is_empty() || files.iter().any(|(name, hash)| name.contains(':') || name.contains('\\') || name.split('/').any(|c| c.is_empty() || c == "." || c == "..") || hash.len() != 64 || !hash.bytes().all(|c| c.is_ascii_hexdigit())) {
            return Err("Invalid backup manifest".into());
        }
        if inventory(&root.join("backup"))? != files { return Err("Backup hash mismatch; no installation files changed".into()); }
        Ok(files)
    }
    pub fn commit_healthy(&self, pid: u32, version: &str) -> Result<()> {
        #[cfg(all(windows, feature = "recovery-fault-tests"))]
        {
            let control = Path::new(r"C:\Program Files\FeilingClient.legacy-acceptance-control");
            if control.exists() {
                real(control)?;
                if std::env::var("COMPUTERNAME").unwrap_or_default().to_uppercase() != "USER-PC"
                    || fs::read(control).map_err(|e| e.to_string())? != b"WIN7_ACCEPTANCE_AFTER_HEALTH" {
                    return Err("Invalid health acceptance control".into());
                }
                publish(&self.root, "acceptance-after-health", b"1")?;
                while control.exists() { std::thread::sleep(std::time::Duration::from_millis(100)); }
            }
        }
        let receipt = serde_json::json!({"schema":1,"pid":pid,"version":version,"probes":2,"scope":"local-ui","utc_unix_seconds":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e| e.to_string())?.as_secs()});
        publish(&self.root, "health-verified.json", &serde_json::to_vec(&receipt).map_err(|e| e.to_string())?)?;
        self.commit()
    }
    pub fn record_health_failure(&self, version: &str, reason: &str) -> Result<()> {
        let record = serde_json::json!({"schema":1,"version":version,"reason":reason,"scope":"local-ui"});
        publish(&self.root, "health-failed.json", &serde_json::to_vec(&record).map_err(|e| e.to_string())?)
    }
    pub fn commit(&self) -> Result<()> {
        self.files()?;
        let installed = inventory(&self.target)?;
        if installed.is_empty() { return Err("Cannot commit an empty installation".into()); }
        publish(&self.root, "installed.json", &serde_json::to_vec(&installed).map_err(|e| e.to_string())?)?;
        publish(&self.root, "committed", b"1")
    }
    fn archive_completed(&self) -> Result<()> {
        let before = self.files()?;
        let committed = self.root.join("committed");
        let recovered = self.root.join("recovered");
        if committed.exists() == recovered.exists() {
            return Err("Pending or conflicting recovery state; preserving all evidence".into());
        }
        let marker = if committed.exists() { &committed } else { &recovered };
        real(marker)?;
        if fs::read(marker).map_err(|e| e.to_string())? != b"1" {
            return Err("Invalid completion marker; manual review required".into());
        }
        let expected = if committed.exists() {
            let receipt = self.root.join("installed.json");
            real(&receipt)?;
            serde_json::from_slice::<BTreeMap<String,String>>(&fs::read(receipt).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?
        } else { before };
        if inventory(&self.target)? != expected {
            return Err("Completed installation changed; preserving recovery evidence".into());
        }
        // Keep backups intact. Only move a verified terminal transaction while holding
        // the same exclusive lock used by the independent recovery process.
        let history = self.target.with_extension("legacy-history");
        if history.exists() { real(&history)?; } else { fs::create_dir(&history).map_err(|e| e.to_string())?; }
        let name = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e| e.to_string())?.as_nanos().to_string();
        let destination = history.join(name);
        if destination.exists() { return Err("History name collision".into()); }
        durable_rename(&self.root, &destination)
    }
    fn prune_history(&self, max_count: usize, max_bytes: u64, max_age_seconds: u64) -> Result<()> {
        let history = self.target.with_extension("legacy-history");
        if !history.exists() { return Ok(()); }
        real(&history)?;
        fn bytes(path: &Path) -> Result<u64> {
            real(path)?;
            if path.is_file() { return fs::metadata(path).map(|m|m.len()).map_err(|e|e.to_string()); }
            let mut size=0u64;
            for entry in fs::read_dir(path).map_err(|e|e.to_string())? {
                size=size.checked_add(bytes(&entry.map_err(|e|e.to_string())?.path())?).ok_or("History size overflow")?;
            }
            Ok(size)
        }
        let mut entries=Vec::new();
        for entry in fs::read_dir(&history).map_err(|e|e.to_string())? {
            let path=entry.map_err(|e|e.to_string())?.path(); real(&path)?;
            let stamp=path.file_name().and_then(|s|s.to_str()).ok_or("Invalid history name")?.parse::<u128>().map_err(|_|"Unrecognized history entry; preserving all archives")?;
            // Reuse manifest and hash validation under the owning transaction lock.
            {
                self.files_at(&path)?;
                let c=path.join("committed");let r=path.join("recovered");
                if c.exists()==r.exists(){return Err("Nonterminal history entry".into());}
                let marker=if c.exists(){c}else{r};real(&marker)?;
                if fs::read(marker).map_err(|e|e.to_string())?!=b"1" {return Err("Invalid history marker".into());}
                if path.join("committed").exists(){
                    real(&path.join("installed.json"))?;
                    let receipt:BTreeMap<String,String>=serde_json::from_slice(&fs::read(path.join("installed.json")).map_err(|e|e.to_string())?).map_err(|e|e.to_string())?;
                    if receipt.is_empty(){return Err("Empty installed receipt".into());}
                }
                inventory(&path)?; // Reject links anywhere, not just backup files.
            }
            entries.push((stamp,path.clone(),bytes(&path)?));
        }
        entries.sort_by_key(|e|std::cmp::Reverse(e.0));
        let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e|e.to_string())?.as_nanos();
        let mut count=entries.len();let mut total=entries.iter().try_fold(0u64,|n,e|n.checked_add(e.2).ok_or("History size overflow"))?;
        // Protect the two most recent verified archives regardless of age/budget.
        for (index,(stamp,path,size)) in entries.iter().enumerate().rev() {
            if index<2 {continue;}
            let expired=now.saturating_sub(*stamp)>u128::from(max_age_seconds)*1_000_000_000;
            if count>max_count.max(2) || total>max_bytes || expired {
                fs::remove_dir_all(path).map_err(|e|format!("History cleanup incomplete; evidence retained for review: {e}"))?;
                count-=1;total-=size;
            }
        }
        if total>max_bytes { eprintln!("History exceeds budget; retaining last two verified backups ({total} bytes)"); }
        Ok(())
    }
    pub fn recover(target: &Path) -> Result<()> { Self::open(target)?.restore(|_| Ok(())) }
    pub fn restore_pending(&self) -> Result<()> { self.restore(|_| Ok(())) }
    pub fn acceptance_checkpoint(&self) -> Result<()> {
        #[cfg(all(windows, feature = "recovery-fault-tests"))] {
            let control = Path::new(r"C:\Program Files\FeilingClient.legacy-acceptance-control");
            if control.exists() {
                real(control)?;
                if std::env::var("COMPUTERNAME").unwrap_or_default().to_uppercase() == "USER-PC"
                    && fs::read(control).map_err(|e| e.to_string())? == b"WIN7_ACCEPTANCE_AFTER_HEALTH" { return Ok(()); }
                if std::env::var("COMPUTERNAME").unwrap_or_default().to_uppercase() != "USER-PC"
                    || fs::read(control).map_err(|e| e.to_string())? != b"WIN7_ACCEPTANCE_AFTER_REPLACE" {
                    return Err("Invalid isolated acceptance control".into());
                }
                publish(&self.root, "acceptance-after-replace", b"1")?;
                while control.exists() { std::thread::sleep(std::time::Duration::from_millis(100)); }
            }
        }
        Ok(())
    }
    fn restore(&self, mut checkpoint: impl FnMut(&str) -> Result<()>) -> Result<()> {
        if !self.root.exists() { return Ok(()); }
        if self.root.join("committed").exists() {
            if fs::read(self.root.join("committed")).map_err(|e| e.to_string())? != b"1" { return Err("Invalid commit marker".into()); }
            return Ok(());
        }
        let files = self.files()?;
        if self.root.join("recovered").exists() {
            if inventory(&self.target)? != files { return Err("Recovered installation changed; manual review required".into()); }
            return Ok(());
        }
        let stage = self.root.join("restore-stage"); let held = self.root.join("displaced");
        if self.target.exists() && inventory(&self.target)? == files {
            return publish(&self.root, "recovered", b"1");
        }
        if !stage.exists() { copy_tree(&self.root.join("backup"), &stage)?; }
        else if inventory(&stage)? != files {
            // Only this private, incomplete staging tree is discarded, never target/backup.
            real(&stage)?; fs::remove_dir_all(&stage).map_err(|e| e.to_string())?;
            copy_tree(&self.root.join("backup"), &stage)?;
        }
        if inventory(&stage)? != files { return Err("Restore stage verification failed".into()); }
        checkpoint("staged")?;
        if self.target.exists() {
            if held.exists() { return Err("Both target and displaced exist with unexpected content; preserving both".into()); }
            real(&self.target)?;
            durable_rename(&self.target, &held)?;
        }
        checkpoint("displaced")?;
        durable_rename(&stage, &self.target)?;
        checkpoint("restored")?;
        if inventory(&self.target)? != files { return Err("Restored files failed verification".into()); }
        publish(&self.root, "recovered", b"1")
    }

    #[cfg(windows)]
    pub fn register_boot_recovery(&self) -> Result<()> {
        #[cfg(feature = "win7-lab")]
        if std::env::var("COMPUTERNAME").unwrap_or_default().to_uppercase() != "USER-PC" { return Err("Recovery registration restricted to the authorized Win7 VM".into()); }
        if self.target != Path::new(r"C:\Program Files\FeilingClient") { return Err("Boot recovery restricted to canonical installation".into()); }
        let helper = self.root.join("recovery.exe");
        fs::copy(std::env::current_exe().map_err(|e| e.to_string())?, &helper).map_err(|e| e.to_string())?;
        flush_file(&helper)?;
        let script = self.root.join("Register-Recovery.ps1");
        fs::write(&script, include_bytes!("../Register-LegacyRecovery.ps1")).map_err(|e| e.to_string())?;
        flush_file(&script)?;
        let result = std::process::Command::new(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"]).arg(&script).output().map_err(|e| e.to_string())?;
        if !registration_verified(result.status.success(), &result.stdout, &result.stderr) { return Err(format!("Boot recovery registration not verified: {}", String::from_utf8_lossy(&result.stderr))); }
        Ok(())
    }
}

fn registration_verified(success: bool, stdout: &[u8], stderr: &[u8]) -> bool {
    success && stderr.is_empty() && String::from_utf8_lossy(stdout).lines().any(|s| s.trim() == "FEILING_LEGACY_RECOVERY_REGISTERED_V1")
}

#[cfg(test)]
mod tests {
    use super::*;
    fn histories(target: &Path) -> Vec<PathBuf> {
        fs::read_dir(target.with_extension("legacy-history")).unwrap().map(|e|e.unwrap().path()).collect()
    }
    fn populate_history(target: &Path, count: usize) {
        for i in 0..=count {
            let tx=Transaction::begin(target).unwrap();
            fs::write(target.join("FeilingClient.exe"),format!("version-{i}")).unwrap();
            tx.commit().unwrap();
        }
    }
    #[test] fn retention_bounds_history_and_preserves_identity() {
        let(d,t)=fixture();populate_history(&t,8);
        assert_eq!(histories(&t).len(),5);
        assert_eq!(fs::read(d.path().join("session.json")).unwrap(),b"identity-preserved");
        let tx=Transaction::open(&t).unwrap();
        tx.prune_history(0,0,0).unwrap();
        assert_eq!(histories(&t).len(),2);
        assert!(tx.root.join("committed").exists());
        assert!(Transaction::open(&t).is_err());
    }
    #[test] fn corrupt_history_prevents_all_deletions() {
        let(_d,t)=fixture();populate_history(&t,4);let history=histories(&t);
        fs::write(history[0].join("backup/FeilingClient.exe"),b"corrupt").unwrap();
        let tx=Transaction::open(&t).unwrap();assert!(tx.prune_history(2,0,0).is_err());
        assert_eq!(histories(&t).len(),4);
    }
    #[test] fn old_archives_expire_but_newest_two_survive() {
        let(_d,t)=fixture();populate_history(&t,4);let mut paths=histories(&t);paths.sort();
        let history=t.with_extension("legacy-history");
        for(i,path)in paths.iter().enumerate(){fs::rename(path,history.join((i+1).to_string())).unwrap();}
        let tx=Transaction::open(&t).unwrap();tx.prune_history(100,u64::MAX,30*86400).unwrap();
        assert!(!history.join("1").exists());assert!(!history.join("2").exists());
        assert!(history.join("3").exists());assert!(history.join("4").exists());
    }
    #[test] fn partially_deleted_archive_is_preserved_for_review() {
        let(_d,t)=fixture();populate_history(&t,4);let paths=histories(&t);
        fs::remove_file(paths[0].join("prepared.json")).unwrap();
        let tx=Transaction::open(&t).unwrap();assert!(tx.prune_history(2,0,0).is_err());
        assert_eq!(histories(&t).len(),4);assert!(tx.root.join("backup").exists());
    }
    #[test] fn pending_and_unknown_history_preserved() {
        let(_d,t)=fixture();populate_history(&t,3);
        let unknown=t.with_extension("legacy-history").join("manual-review");fs::create_dir(&unknown).unwrap();
        let tx=Transaction::open(&t).unwrap();assert!(tx.prune_history(2,0,0).is_err());assert!(unknown.exists());
        fs::remove_dir(&unknown).unwrap();
        let first=histories(&t)[0].clone();fs::remove_file(first.join("committed")).unwrap();
        assert!(tx.prune_history(2,0,0).is_err());assert_eq!(histories(&t).len(),3);
    }
    #[cfg(unix)]
    #[test] fn history_symlink_never_followed() {
        let(d,t)=fixture();populate_history(&t,3);let outside=d.path().join("outside");fs::create_dir(&outside).unwrap();fs::write(outside.join("keep"),b"keep").unwrap();
        std::os::unix::fs::symlink(&outside,histories(&t)[0].join("redirect")).unwrap();
        let tx=Transaction::open(&t).unwrap();assert!(tx.prune_history(2,0,0).is_err());
        assert_eq!(fs::read(outside.join("keep")).unwrap(),b"keep");assert_eq!(histories(&t).len(),3);
    }
    #[test] fn ps2_zero_exit_without_registration_is_rejected() {
        assert!(!registration_verified(true, b"", b"Script execution is disabled"));
        assert!(!registration_verified(true, b"", b""));
        assert!(!registration_verified(false, b"FEILING_LEGACY_RECOVERY_REGISTERED_V1", b""));
        assert!(registration_verified(true, b"FEILING_LEGACY_RECOVERY_REGISTERED_V1\r\n", b""));
    }
    fn fixture() -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir_in(fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap(); let t = d.path().join("FeilingClient"); fs::create_dir(&t).unwrap();
        fs::write(t.join("FeilingClient.exe"), "old").unwrap();
        fs::write(t.join("updater.exe"), "old updater").unwrap();
        fs::write(d.path().join("session.json"), "identity-preserved").unwrap();
        fs::write(d.path().join("device-uuid"), "unchanged-uuid").unwrap(); (d,t)
    }
    #[test] fn retry_each_interruption_boundary() {
        for boundary in ["staged", "displaced", "restored"] {
            let (d,t) = fixture(); let tx = Transaction::begin(&t).unwrap();
            fs::write(t.join("FeilingClient.exe"), "partially updated").unwrap();
            assert!(tx.restore(|step| if step == boundary { Err("simulated termination".into()) } else { Ok(()) }).is_err());
            drop(tx); Transaction::recover(&t).unwrap(); Transaction::recover(&t).unwrap();
            assert_eq!(fs::read_to_string(t.join("FeilingClient.exe")).unwrap(), "old");
            assert_eq!(fs::read_to_string(d.path().join("session.json")).unwrap(), "identity-preserved");
            assert_eq!(fs::read_to_string(d.path().join("device-uuid")).unwrap(), "unchanged-uuid");
        }
    }
    #[test] fn before_replacement_recovery_is_noop() { let (_d,t)=fixture(); drop(Transaction::begin(&t).unwrap()); Transaction::recover(&t).unwrap(); assert_eq!(fs::read_to_string(t.join("FeilingClient.exe")).unwrap(),"old"); }
    #[test] fn committed_update_is_not_rolled_back() { let (_d,t)=fixture(); let tx=Transaction::begin(&t).unwrap(); fs::write(t.join("FeilingClient.exe"),"new").unwrap(); tx.commit().unwrap(); drop(tx); Transaction::recover(&t).unwrap(); assert_eq!(fs::read_to_string(t.join("FeilingClient.exe")).unwrap(),"new"); }
    #[test] fn corrupt_backup_cannot_touch_target() { let (_d,t)=fixture(); let tx=Transaction::begin(&t).unwrap(); fs::write(tx.root.join("backup/updater.exe"),"bad").unwrap(); drop(tx); assert!(Transaction::recover(&t).is_err()); assert_eq!(fs::read_to_string(t.join("FeilingClient.exe")).unwrap(),"old"); }
    #[test] fn truncated_journal_is_rejected() { let (_d,t)=fixture(); let tx=Transaction::begin(&t).unwrap(); fs::write(tx.root.join("prepared.json"),"{").unwrap(); drop(tx); assert!(Transaction::recover(&t).is_err()); assert!(t.join("FeilingClient.exe").exists()); }
    #[test] fn live_update_lock_blocks_recovery() { let (_d,t)=fixture(); let tx=Transaction::begin(&t).unwrap(); assert!(Transaction::recover(&t).is_err()); drop(tx); Transaction::recover(&t).unwrap(); }
    #[test] fn explicit_drop_unlocks_even_with_duplicated_descriptor() {
        let (_d,t)=fixture(); let tx=Transaction::begin(&t).unwrap();
        let inherited = tx._lock.try_clone().unwrap();
        drop(tx);
        Transaction::recover(&t).unwrap();
        drop(inherited);
    }
    #[test] fn retained_transaction_blocks_next_update() { let (_d,t)=fixture(); drop(Transaction::begin(&t).unwrap()); assert!(Transaction::begin(&t).is_err()); }
    #[test] fn committed_transaction_allows_next_update_and_retains_backup() {
        let (_d,t)=fixture(); let tx=Transaction::begin(&t).unwrap();
        fs::write(t.join("FeilingClient.exe"), "new").unwrap(); tx.commit().unwrap(); drop(tx);
        let next=Transaction::begin(&t).unwrap();
        assert_eq!(fs::read_to_string(next.root.join("backup/FeilingClient.exe")).unwrap(), "new");
        let archive=fs::read_dir(t.with_extension("legacy-history")).unwrap().next().unwrap().unwrap().path();
        assert_eq!(fs::read_to_string(archive.join("backup/FeilingClient.exe")).unwrap(), "old");
    }
    #[test] fn recovered_transaction_allows_next_update() {
        let (_d,t)=fixture(); drop(Transaction::begin(&t).unwrap()); Transaction::recover(&t).unwrap();
        assert!(Transaction::begin(&t).is_ok());
    }
    #[test] fn changed_committed_target_blocks_archiving() {
        let (_d,t)=fixture(); let tx=Transaction::begin(&t).unwrap(); tx.commit().unwrap(); drop(tx);
        fs::write(t.join("FeilingClient.exe"), "unexpected").unwrap();
        assert!(Transaction::begin(&t).is_err()); assert!(t.with_extension("legacy-recovery").exists());
    }
    #[test] fn invalid_recovered_marker_blocks_archiving() {
        let (_d,t)=fixture(); let tx=Transaction::begin(&t).unwrap();
        fs::write(tx.root.join("recovered"), b"bad").unwrap(); drop(tx);
        assert!(Transaction::begin(&t).is_err());
    }
    #[test] fn incomplete_restore_stage_is_rebuilt() { let (_d,t)=fixture(); let tx=Transaction::begin(&t).unwrap(); fs::write(t.join("FeilingClient.exe"),"new").unwrap(); fs::create_dir(tx.root.join("restore-stage")).unwrap(); fs::write(tx.root.join("restore-stage/partial"),"partial").unwrap(); drop(tx); Transaction::recover(&t).unwrap(); assert_eq!(fs::read_to_string(t.join("FeilingClient.exe")).unwrap(),"old"); }

    #[test]
    #[ignore = "Only launched by the disposable-directory process test"]
    fn process_worker() {
        let root = PathBuf::from(std::env::var_os("FEILING_RECOVERY_TEST_ROOT").expect("fixture required"));
        assert!(root.starts_with(fs::canonicalize(std::env::temp_dir()).unwrap()));
        let t = root.join("FeilingClient");
        let mode = std::env::var("FEILING_RECOVERY_TEST_MODE").unwrap();
        if mode == "recover" { Transaction::recover(&t).unwrap(); return; }
        let tx = Transaction::begin(&t).unwrap();
        let pause = || -> Result<()> {
            fs::write(root.join("ready"), b"ready").unwrap();
            loop { std::thread::sleep(std::time::Duration::from_millis(50)); }
        };
        if mode == "prepared" { pause().unwrap(); }
        fs::write(t.join("FeilingClient.exe"), b"partial update").unwrap();
        if mode == "updating" { pause().unwrap(); }
        tx.restore(|step| if step == mode { pause() } else { Ok(()) }).unwrap();
    }

    #[test]
    fn killed_process_releases_lock_and_new_process_recovers() {
        use std::{process::{Command, Stdio}, time::{Duration, Instant}};
        for mode in ["prepared", "updating", "staged", "displaced", "restored"] {
            let (d,t)=fixture();
            let command = |mode: &str| {
                let mut c = Command::new(std::env::current_exe().unwrap());
                c.args(["--ignored", "--exact", "legacy_transaction::tests::process_worker"])
                    .env("FEILING_RECOVERY_TEST_ROOT", d.path()).env("FEILING_RECOVERY_TEST_MODE", mode)
                    .stdout(Stdio::null()).stderr(Stdio::null()); c
            };
            let mut child = command(mode).spawn().unwrap();
            let deadline = Instant::now() + Duration::from_secs(15);
            while !d.path().join("ready").exists() && Instant::now() < deadline {
                if child.try_wait().unwrap().is_some() { break; }
                std::thread::sleep(Duration::from_millis(20));
            }
            let ready=d.path().join("ready").exists();
            let _=child.kill(); child.wait().unwrap();
            assert!(ready, "Child did not reach {mode}");
            assert!(command("recover").status().unwrap().success(), "Recovery failed at {mode}");
            assert_eq!(fs::read_to_string(t.join("FeilingClient.exe")).unwrap(), "old");
            assert_eq!(fs::read_to_string(d.path().join("session.json")).unwrap(), "identity-preserved");
            assert_eq!(fs::read_to_string(d.path().join("device-uuid")).unwrap(), "unchanged-uuid");
        }
    }
}
