//! User-session recovery. No elevated service and no profile/session migration.
use std::{collections::BTreeMap, fs, io::Write, os::unix::{fs::PermissionsExt, io::AsRawFd}, path::{Path, PathBuf}, process::Command};
use sha2::{Digest, Sha256};
type Result<T> = std::result::Result<T, String>;
type Inventory = BTreeMap<String, String>;
pub struct Transaction { root: PathBuf, target: PathBuf, state: serde_json::Value, _lock: fs::File }
impl Drop for Transaction {
    fn drop(&mut self) {
        // Explicit unlock prevents another concurrently spawned child's transient
        // inherited descriptor from extending our lock past transaction completion.
        unsafe extern "C" { fn flock(fd:i32,operation:i32)->i32; }
        unsafe { flock(self._lock.as_raw_fd(),8); }
    }
}

fn real(path: &Path) -> Result<()> {
    if !path.is_absolute() || path.components().any(|c| matches!(c,std::path::Component::ParentDir)) { return Err("Unsafe recovery path".into()); }
    let mut p=Some(path);
    while let Some(at)=p {
        if let Ok(m)=fs::symlink_metadata(at) { if m.file_type().is_symlink() { return Err("Recovery ancestor is a symlink".into()); } }
        p=at.parent();
    }
    Ok(())
}
fn inventory(root: &Path) -> Result<Inventory> {
    fn walk(root: &Path,p: &Path,out: &mut Inventory) -> Result<()> {
        let m=fs::symlink_metadata(p).map_err(|e|e.to_string())?;
        let name=p.strip_prefix(root).map_err(|e|e.to_string())?.to_str().ok_or("Non-UTF8 bundle path")?.to_owned();
        let value=if m.file_type().is_symlink() { format!("link:{}",fs::read_link(p).map_err(|e|e.to_string())?.to_str().ok_or("Non-UTF8 link")?) }
        else if m.is_dir() { for entry in fs::read_dir(p).map_err(|e|e.to_string())? { walk(root,&entry.map_err(|e|e.to_string())?.path(),out)?; } format!("dir:{:o}",m.permissions().mode()&0o777) }
        else if m.is_file() { let mut h=Sha256::new();std::io::copy(&mut fs::File::open(p).map_err(|e|e.to_string())?,&mut h).map_err(|e|e.to_string())?;format!("file:{:o}:{:x}",m.permissions().mode()&0o777,h.finalize()) }
        else { return Err("Special file in application bundle".into()); };
        out.insert(name,value);Ok(())
    }
    real(root)?;let mut out=Inventory::new();walk(root,root,&mut out)?;Ok(out)
}
fn write_state(root: &Path,state: &serde_json::Value) -> Result<()> {
    let mut temp=tempfile::NamedTempFile::new_in(root).map_err(|e|e.to_string())?;
    temp.write_all(&serde_json::to_vec(state).map_err(|e|e.to_string())?).map_err(|e|e.to_string())?;
    temp.as_file().sync_all().map_err(|e|e.to_string())?;
    temp.persist(root.join("state.json")).map_err(|e|e.to_string())?;
    fs::File::open(root).and_then(|f|f.sync_all()).map_err(|e|e.to_string())
}
fn copy(source: &Path,dest: &Path) -> Result<()> {
    real(source)?;real(dest)?;
    if dest.exists(){return Err("Recovery staging already exists".into());}
    let status=Command::new("/usr/bin/ditto").arg(source).arg(dest).status().map_err(|e|e.to_string())?;
    if !status.success(){return Err("Recovery copy failed".into());}
    crate::directory_transaction::verify_copy(source,dest)?;
    // Ensure payload bytes are flushed before publishing a durable state.
    fn sync(p: &Path) -> Result<()> {let m=fs::symlink_metadata(p).map_err(|e|e.to_string())?;if m.is_dir(){for e in fs::read_dir(p).map_err(|e|e.to_string())?{sync(&e.map_err(|e|e.to_string())?.path())?;}}if !m.file_type().is_symlink(){fs::File::open(p).and_then(|f|f.sync_all()).map_err(|e|e.to_string())?;}Ok(())}
    sync(dest)
}
impl Transaction {
    fn open(root: &Path,target: &Path) -> Result<Self> {
        real(root)?;real(target)?;
        fs::create_dir_all(root).map_err(|e|e.to_string())?;
        fs::set_permissions(root,fs::Permissions::from_mode(0o700)).map_err(|e|e.to_string())?;
        real(&root.join("lock"))?;real(&root.join("state.json"))?;
        let lock=fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(root.join("lock")).map_err(|e|e.to_string())?;
        unsafe extern "C" { fn flock(fd:i32,operation:i32)->i32; }
        if unsafe{flock(lock.as_raw_fd(),2|4)} != 0 {return Err("Update/recovery already running".into());}
        let state=if root.join("state.json").exists(){serde_json::from_slice(&fs::read(root.join("state.json")).map_err(|e|e.to_string())?).map_err(|e|e.to_string())?}else{serde_json::Value::Null};
        if !state.is_null() && (state["schema"]!=1 || state["target"].as_str()!=target.to_str()){return Err("Foreign recovery journal".into());}
        Ok(Self{root:root.to_owned(),target:target.to_owned(),state,_lock:lock})
    }
    pub fn begin(root: &Path,target: &Path,version: &str) -> Result<Self> {
        let mut tx=Self::open(root,target)?;
        tx.prepare(version)?;
        Ok(tx)
    }
    fn prepare(&mut self,version:&str)->Result<()> {
        let tx=self;
        let root=&tx.root;let target=&tx.target;
        if !tx.state.is_null(){
            if !matches!(tx.state["phase"].as_str(),Some("committed"|"recovered")){return Err("Pending recovery must finish before another update".into());}
            tx.cleanup()?;
        }
        for suffix in ["backup-staging","backup-previous","update-displaced","rollback-displaced","restore-stage"] {if target.with_extension(suffix).exists(){return Err("Unowned retained bundle requires review".into());}}
        let old=inventory(target)?;
        tx.state=serde_json::json!({"schema":1,"target":target,"version":version,"phase":"preparing","old":old});
        write_state(root,&tx.state)?;
        crate::directory_transaction::backup(target,copy)?;
        if inventory(&target.with_extension("backup"))? != old {return Err("Backup inventory mismatch".into());}
        tx.state["phase"]="ready".into();write_state(root,&tx.state)
    }
    pub fn updating(&mut self)->Result<()> {self.state["phase"]="updating".into();write_state(&self.root,&self.state)}
    pub fn commit(&mut self)->Result<()> {
        self.state["new"]=serde_json::to_value(inventory(&self.target)?).map_err(|e|e.to_string())?;
        self.state["phase"]="committed".into();write_state(&self.root,&self.state)
    }
    pub fn recover(root:&Path,target:&Path)->Result<()> {
        let mut tx=Self::open(root,target)?;
        tx.restore()
    }
    fn restore(&mut self)->Result<()> {
        let tx=self;
        let root=&tx.root;let target=&tx.target;
        if tx.state.is_null(){return Ok(());}
        if matches!(tx.state["phase"].as_str(),Some("committed"|"recovered")){return tx.cleanup();}
        let old:Inventory=serde_json::from_value(tx.state["old"].clone()).map_err(|e|e.to_string())?;
        if inventory(target).ok().as_ref()!=Some(&old){
            let backup=target.with_extension("backup");
            if inventory(&backup)?!=old{return Err("Backup corrupt; preserving all bundles".into());}
            let staged=target.with_extension("restore-stage");
            if !staged.exists(){copy(&backup,&staged)?;}
            if inventory(&staged)?!=old{return Err("Restore stage incomplete; preserving all bundles".into());}
            if !target.exists() && target.with_extension("rollback-displaced").exists() {
                fs::rename(&staged,target).map_err(|e|e.to_string())?;
            } else { crate::directory_transaction::replace(target,&staged,&target.with_extension("rollback-displaced"))?; }
            fs::File::open(target.parent().ok_or("No parent")?).and_then(|f|f.sync_all()).map_err(|e|e.to_string())?;
        }
        if inventory(target)?!=old{return Err("Restored app mismatch".into());}
        tx.state["phase"]="recovered".into();write_state(root,&tx.state)?;tx.cleanup()
    }
    fn cleanup(&self)->Result<()> {
        // Runs only for a finished transaction. The live app is deliberately not compared with what
        // the transaction left: a user who has since installed another build from the DMG would
        // otherwise have every later update refused (0.7.37 did), and nothing here touches the live app.
        // Only transaction-owned fixed suffixes, never the live app or profile.
        // Keep one verified backup; failures retain all material for inspection.
        for suffix in ["backup-previous","update-displaced","rollback-displaced","backup-staging","restore-stage"]{
            let path=self.target.with_extension(suffix);real(&path)?;
            if path.exists(){fs::remove_dir_all(&path).map_err(|e|e.to_string())?;}
        }
        Ok(())
    }
}

const TARGET: &str = "/Applications/FeilingClient.app";
const LABEL: &str = "com.feiling.client.update-recovery";
fn root() -> Result<PathBuf> {Ok(dirs::data_local_dir().ok_or("No user data directory")?.join("FeilingClient/updates/macos-recovery"))}
fn agent() -> Result<PathBuf> {Ok(dirs::home_dir().ok_or("No user home")?.join("Library/LaunchAgents").join(format!("{LABEL}.plist")))}
fn domain() -> String {unsafe extern "C" {fn getuid()->u32;}format!("gui/{}",unsafe{getuid()})}
fn xml(value:&str)->String {value.replace('&',"&amp;").replace('<',"&lt;").replace('>',"&gt;").replace('"',"&quot;").replace('\'',"&apos;")}
fn register(root:&Path)->Result<()> {
    let helper=root.join("recovery-updater");real(&helper)?;
    let source=std::env::current_exe().map_err(|e|e.to_string())?;
    let mut temp=tempfile::NamedTempFile::new_in(root).map_err(|e|e.to_string())?;
    std::io::copy(&mut fs::File::open(source).map_err(|e|e.to_string())?,&mut temp).map_err(|e|e.to_string())?;
    temp.as_file().set_permissions(fs::Permissions::from_mode(0o700)).map_err(|e|e.to_string())?;
    temp.as_file().sync_all().map_err(|e|e.to_string())?;
    temp.persist(&helper).map_err(|e|e.to_string())?;
    let path=agent()?;real(&path)?;fs::create_dir_all(path.parent().unwrap()).map_err(|e|e.to_string())?;
    let plist=format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\"><plist version=\"1.0\"><dict><key>Label</key><string>{LABEL}</string><key>ProgramArguments</key><array><string>{}</string><string>--recover-macos</string></array><key>RunAtLoad</key><true/><key>StartInterval</key><integer>60</integer><key>ProcessType</key><string>Background</string></dict></plist>",xml(helper.to_str().ok_or("Non-UTF8 helper")?));
    if path.exists() && fs::read_to_string(&path).map_err(|e|e.to_string())?!=plist{return Err("Foreign LaunchAgent with same label".into());}
    let mut tmp=tempfile::NamedTempFile::new_in(path.parent().unwrap()).map_err(|e|e.to_string())?;tmp.write_all(plist.as_bytes()).map_err(|e|e.to_string())?;tmp.as_file().sync_all().map_err(|e|e.to_string())?;tmp.persist(&path).map_err(|e|e.to_string())?;
    let loaded=Command::new("/bin/launchctl").args(["print",&format!("{}/{LABEL}",domain())]).output().map_err(|e|e.to_string())?.status.success();
    if !loaded && !Command::new("/bin/launchctl").arg("bootstrap").arg(domain()).arg(&path).status().map_err(|e|e.to_string())?.success(){return Err("Recovery LaunchAgent not registered; update refused".into());}
    Ok(())
}
fn unregister()->Result<()> {
    let path=agent()?;real(&path)?;
    if path.exists(){fs::remove_file(&path).map_err(|e|e.to_string())?;}
    let _=Command::new("/bin/launchctl").args(["bootout",&format!("{}/{LABEL}",domain())]).output();Ok(())
}
pub fn recover_login()->Result<()> {
    let root=root()?;
    if !root.join("state.json").exists(){return Ok(());}
    let mut tx=Transaction::open(&root,Path::new(TARGET))?;
    let completed=matches!(tx.state["phase"].as_str(),Some("committed"|"recovered"));
    // A candidate with the health challenge exits if its updater disappeared.
    // Never overwrite an app while its candidate is still alive.
    let mut system=sysinfo::System::new();system.refresh_processes(sysinfo::ProcessesToUpdate::All,true);
    if !completed && system.processes().values().any(|p|p.exe()==Some(Path::new(TARGET).join("Contents/MacOS/FeilingClient").as_path())){return Err("Client still running; retry after it exits".into());}
    tx.restore()?;
    // The persisted final state is authoritative before removing the login job.
    // Launch only after verified recovery. A completed transaction needs no relaunch.
    if !completed && !Command::new("/usr/bin/open").arg(TARGET).status().map_err(|e|e.to_string())?.success() {
        return Err("Restored application could not be opened; backup retained".into());
    }
    unregister()
}
pub fn run(args:&super::Args)->Result<()> {
    if args.target_path!=Path::new(TARGET) || !args.backup{return Err("Unsupported target or disabled backup".into());}
    if !super::wait_for_process_exit(args.main_pid,30){return Err("Original Client still running".into());}
    let root=root()?;
    // Register before creating a pending journal: a crash during backup must also
    // have an independent login worker, without relying on the app bundle.
    let mut tx=Transaction::open(&root,&args.target_path)?;
    register(&root)?;
    // With no transaction pending, a refused preparation changed nothing: finish the journal and take
    // the login worker away again instead of leaving it to run every minute.
    let idle=tx.state.is_null() || matches!(tx.state["phase"].as_str(),Some("committed"|"recovered"));
    if let Err(e)=tx.prepare(&args.version){
        if idle{drop(tx);if Transaction::recover(&root,&args.target_path).is_ok(){let _=unregister();}}
        return Err(e);
    }
    tx.updating()?;
    let replace=super::extract_and_replace(&args.update_package,&args.target_path).and_then(|_|{
        let status=Command::new("/usr/bin/codesign").args(["--verify","--deep","--strict"]).arg(&args.target_path).status().map_err(|e|e.to_string())?;
        if !status.success(){return Err("Candidate signature invalid".into());}Ok(())
    });
    if let Err(e)=replace{drop(tx);Transaction::recover(&root,&args.target_path)?;unregister()?;return Err(e);}
    let mut command=Command::new(args.target_path.join("Contents/MacOS/FeilingClient"));
    command.current_dir(args.target_path.join("Contents/MacOS"));
    match crate::update_health::launch_and_commit(&mut command,&args.version,std::time::Duration::from_secs(90),std::time::Duration::from_secs(3),|_|tx.commit()) {
        Ok(())=>{tx.cleanup()?;drop(tx);unregister()?;Ok(())}
        Err(e)=>{if !e.candidate_stopped{return Err(e.to_string());}drop(tx);Transaction::recover(&root,&args.target_path)?;unregister()?;let _=Command::new("/usr/bin/open").arg(&args.target_path).spawn();Err(e.to_string())}
    }
}

#[cfg(test)] mod tests {
    use super::*;
    fn fixture()->(tempfile::TempDir,PathBuf,PathBuf){let root=tempfile::tempdir().unwrap();let base=fs::canonicalize(root.path()).unwrap();let app=base.join("FeilingClient.app");fs::create_dir(&app).unwrap();fs::write(app.join("binary"),b"old").unwrap();let journal=base.join("journal");(root,app,journal)}
    #[test] fn interruption_restores_exact_old_and_keeps_identity(){let(r,a,j)=fixture();let id=r.path().join("session");fs::write(&id,b"untouched").unwrap();{let mut t=Transaction::begin(&j,&a,"2").unwrap();t.updating().unwrap();fs::write(a.join("binary"),b"new").unwrap();}Transaction::recover(&j,&a).unwrap();assert_eq!(fs::read(a.join("binary")).unwrap(),b"old");assert_eq!(fs::read(id).unwrap(),b"untouched");}
    #[test] fn healthy_commit_allows_consecutive_updates_with_one_backup(){let(_r,a,j)=fixture();for version in ["two","three"]{let mut t=Transaction::begin(&j,&a,version).unwrap();t.updating().unwrap();fs::write(a.join("binary"),version).unwrap();t.commit().unwrap();t.cleanup().unwrap();}assert_eq!(fs::read(a.with_extension("backup").join("binary")).unwrap(),b"two");assert!(!a.with_extension("backup-previous").exists());}
    #[test] fn app_replaced_by_hand_after_an_update_does_not_block_the_next_one(){let(_r,a,j)=fixture();{let mut t=Transaction::begin(&j,&a,"two").unwrap();t.updating().unwrap();fs::write(a.join("binary"),b"two").unwrap();t.commit().unwrap();t.cleanup().unwrap();}fs::write(a.join("binary"),b"from the dmg").unwrap();Transaction::recover(&j,&a).unwrap();assert_eq!(fs::read(a.join("binary")).unwrap(),b"from the dmg");let mut t=Transaction::begin(&j,&a,"three").unwrap();t.updating().unwrap();fs::write(a.join("binary"),b"three").unwrap();t.commit().unwrap();t.cleanup().unwrap();drop(t);assert_eq!(fs::read(a.with_extension("backup").join("binary")).unwrap(),b"from the dmg");assert_eq!(fs::read(a.join("binary")).unwrap(),b"three");}
    #[test] fn corrupt_backup_never_deletes_live(){let(_r,a,j)=fixture();{let mut t=Transaction::begin(&j,&a,"2").unwrap();t.updating().unwrap();}fs::write(a.join("binary"),b"new").unwrap();fs::write(a.with_extension("backup").join("binary"),b"bad").unwrap();assert!(Transaction::recover(&j,&a).is_err());assert_eq!(fs::read(a.join("binary")).unwrap(),b"new");}
    #[test] fn worker_cannot_race_live_updater(){let(_r,a,j)=fixture();let _t=Transaction::begin(&j,&a,"2").unwrap();assert!(Transaction::recover(&j,&a).is_err());}
    #[test] fn interruption_between_restore_renames_is_recoverable(){let(_r,a,j)=fixture();{let mut t=Transaction::begin(&j,&a,"2").unwrap();t.updating().unwrap();}fs::write(a.join("binary"),b"new").unwrap();copy(&a.with_extension("backup"),&a.with_extension("restore-stage")).unwrap();fs::rename(&a,&a.with_extension("rollback-displaced")).unwrap();Transaction::recover(&j,&a).unwrap();assert_eq!(fs::read(a.join("binary")).unwrap(),b"old");}
}
