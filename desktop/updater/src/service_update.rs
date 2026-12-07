use std::{fs, path::Path, time::{Duration, Instant}};
use windows_service::{service::{ServiceAccess, ServiceState}, service_manager::{ServiceManager, ServiceManagerAccess}};
use sha2::{Digest, Sha256};

const NAME: &str = "FeilingClientService";
const RECOVERY: &str = r"C:\ProgramData\FeilingClient\recovery";

// Compiled only into the unpublished acceptance runner, never the normal package.
#[cfg(feature = "recovery-fault-tests")]
fn disk_full_probe(phase: &str, source: &Path) -> Result<(), String> {
    if std::env::var("FEILING_TEST_DISK_FULL").ok().as_deref() != Some(phase) { return Ok(()); }
    // The acceptance host name is supplied at build time; without it the probe always refuses.
    if option_env!("FEILING_FAULT_TEST_HOST").is_none()
        || std::env::var("COMPUTERNAME").ok().as_deref() != option_env!("FEILING_FAULT_TEST_HOST")
        || fs::read_to_string(r"R:\feiling-fault-volume.txt").ok().as_deref() != Some("FEILING_DISKFULL_ACCEPTANCE_ONLY") {
        return Err("Disk-full test requires the authorized isolated volume".into());
    }
    match fs::copy(source, r"R:\probe.bin") {
        Err(error) if error.raw_os_error() == Some(112) => Err(format!("DISK_FULL_ACCEPTANCE phase={phase} win32=112: {error}")),
        Err(error) => Err(format!("Unexpected probe failure: {error}")),
        Ok(_) => Err("Probe volume was not full; test refused".into()),
    }
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().ok_or("Missing parent")?).map_err(|e| e.to_string())?;
    temp.write_all(bytes).and_then(|_| temp.as_file().sync_all()).map_err(|e| e.to_string())?;
    temp.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}

fn hashes(root: &Path) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    fn walk(root: &Path, path: &Path, out: &mut serde_json::Map<String, serde_json::Value>) -> Result<(), String> {
        use std::os::windows::fs::MetadataExt;
        for entry in fs::read_dir(path).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = entry.path();
            let meta = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
            if meta.file_attributes() & 0x400 != 0 { return Err("Reparse point rejected".into()); }
            if meta.is_dir() { walk(root, &path, out)?; }
            else {
                let digest = format!("{:x}", Sha256::digest(fs::read(&path).map_err(|e| e.to_string())?));
                out.insert(path.strip_prefix(root).map_err(|e| e.to_string())?.to_string_lossy().replace('\\', "/"), digest.into());
            }
        }
        Ok(())
    }
    let mut out = serde_json::Map::new();
    walk(root, root, &mut out)?;
    Ok(out)
}

fn recovery(register: bool) -> Result<(), String> {
    let mut command = std::process::Command::new(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe");
    command.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(Path::new(RECOVERY).join("Recover-Service.ps1"));
    if register { command.arg("-Register"); }
    let output = command.output().map_err(|e| e.to_string())?;
    print!("{}", String::from_utf8_lossy(&output.stdout));
    if !output.status.success() { return Err(format!("Recovery pending: {}", String::from_utf8_lossy(&output.stderr))); }
    if !register && Path::new(RECOVERY).join("pending.json").exists() {
        return Err("Recovery is deferred or still running; journal remains pending".into());
    }
    Ok(())
}

fn service() -> Result<windows_service::service::Service, String> {
    ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .and_then(|m| m.open_service(NAME, ServiceAccess::QUERY_STATUS | ServiceAccess::START | ServiceAccess::STOP))
        .map_err(|e| e.to_string())
}

fn stop() -> Result<(), String> {
    let s = service()?;
    let initial = s.query_status().map_err(|e| e.to_string())?;
    if initial.current_state == ServiceState::Stopped { return Ok(()); }
    s.stop().map_err(|e| e.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(45);
    loop {
        if s.query_status().map_err(|e| e.to_string())?.current_state == ServiceState::Stopped {
            // SCM may report Stopped before the process releases its loaded image.
            if initial.process_id.is_some_and(|pid| !super::wait_for_process_exit(pid, 15)) {
                return Err("Service process did not exit after reporting Stopped".into());
            }
            return Ok(());
        }
        if Instant::now() > deadline { return Err("Service stop timed out".into()); }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn start(profile: &Path, manifest: &serde_json::Value) -> Result<(), String> {
    let ready = profile.join("service-ready.json");
    let _ = fs::remove_file(&ready);
    let s = service()?;
    s.start::<&str>(&[]).map_err(|e| e.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(40);
    loop {
        let status = s.query_status().map_err(|e| e.to_string())?;
        let payload = fs::read(&ready).ok().and_then(|v| serde_json::from_slice::<serde_json::Value>(&v).ok());
        if status.current_state == ServiceState::Running && payload.is_some_and(|v| {
            v["pid"].as_u64() == status.process_id.map(u64::from)
                && v["version"] == manifest["version"] && v["build"] == manifest["build"]
        }) { return Ok(()); }
        if status.current_state == ServiceState::Stopped || Instant::now() > deadline { return Err("New service failed readiness/version verification".into()); }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    fs::create_dir_all(to).map_err(|e| e.to_string())?;
    for entry in fs::read_dir(from).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if entry.file_type().map_err(|e| e.to_string())?.is_symlink() { return Err("Links are not permitted in an installation".into()); }
        let dest = to.join(entry.file_name());
        if entry.path().is_dir() { copy_tree(&entry.path(), &dest)?; }
        else {
            let source = entry.path();
            #[cfg(feature = "recovery-fault-tests")]
            if entry.file_name() == "updater.exe" && from.file_name().is_some_and(|n| n.to_string_lossy().starts_with("service-stage-")) {
                disk_full_probe("replace", &source)?;
            }
            let deadline = Instant::now() + Duration::from_secs(15);
            let mut retried = false;
            loop {
                match fs::copy(&source, &dest) {
                    Ok(_) => break,
                    Err(error) if matches!(error.raw_os_error(), Some(32 | 33)) && Instant::now() < deadline => {
                        if !retried {
                            println!("Waiting for file lock: {} -> {}", source.display(), dest.display());
                            retried = true;
                        }
                        std::thread::sleep(Duration::from_millis(250));
                    }
                    Err(error) => return Err(format!("Copy {} -> {} failed: {error}", source.display(), dest.display())),
                }
            }
        }
    }
    Ok(())
}

pub fn run(args: &super::Args) -> Result<(), String> {
    let target = fs::canonicalize(&args.target_path).map_err(|e| e.to_string())?;
    let expected = fs::canonicalize(r"C:\Program Files\FeilingClient").map_err(|e| e.to_string())?;
    if target != expected { return Err("Service installation path mismatch".into()); }
    let profile = super::product_contract::service_profile().ok_or("Missing service profile")?;
    use std::os::windows::fs::OpenOptionsExt;
    // Windows share_mode=0 keeps concurrent updater processes out without stale lock recovery.
    let lock = fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).share_mode(0)
        .open(r"C:\ProgramData\FeilingClient\setup.lock").map_err(|e| e.to_string())?;
    let recovery_root = Path::new(RECOVERY);
    fs::create_dir_all(recovery_root).map_err(|e| e.to_string())?;
    let journal = recovery_root.join("pending.json");
    if journal.exists() {
        drop(lock);
        recovery(false)?;
        return Err("Previous transaction recovered; retry the requested update".into());
    }
    atomic_write(&recovery_root.join("Recover-Service.ps1"), include_bytes!("../Recover-Service.ps1"))?;
    recovery(true)?;
    // Unpack where only SYSTEM and Administrators can write. The profile lies inside the installing
    // account's AppData; once the service has stopped nothing holds that folder open, and the
    // account could rename it away and plant its own files under the same path before they are
    // copied into Program Files.
    let staging = tempfile::Builder::new().prefix("service-stage-").tempdir_in(recovery_root).map_err(|e| e.to_string())?;
    super::extract_zip(&args.update_package, &staging.path().to_path_buf())?;
    let manifest: serde_json::Value = serde_json::from_slice(&fs::read(staging.path().join("service-build.json")).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    if manifest["version"].as_str() != Some(args.version.as_str()) || manifest["build"].as_str().is_none() { return Err("Service package version mismatch".into()); }
    for file in ["FeilingClient.exe", "updater.exe", "WebView2Loader.dll"] {
        if !staging.path().join(file).is_file() { return Err(format!("Missing {file}")); }
    }
    let previous: serde_json::Value = serde_json::from_slice(&fs::read(target.join("service-build.json")).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let transaction = tempfile::Builder::new().prefix("transaction-").tempdir_in(recovery_root).map_err(|e| e.to_string())?.keep();
    let backup = transaction.join("backup");
    let proof = hashes(&target)?;
    #[cfg(feature = "recovery-fault-tests")]
    disk_full_probe("backup", &target.join("FeilingClient.exe"))?;
    copy_tree(&target, &backup)?;
    if hashes(&backup)? != proof { return Err("Backup verification failed".into()); }
    for name in proof.keys() {
        fs::OpenOptions::new().write(true).open(backup.join(name)).and_then(|f| f.sync_all()).map_err(|e| e.to_string())?;
    }
    let mut sys = super::System::new_all();
    sys.refresh_processes(super::ProcessesToUpdate::All, true);
    let exe = target.join("FeilingClient.exe");
    let service_pid = service()?.query_status().map_err(|e| e.to_string())?.process_id;
    let had_ui = sys.processes().values().any(|p| Some(p.pid().as_u32()) != service_pid && p.exe().and_then(|p| fs::canonicalize(p).ok()).as_ref() == Some(&exe));
    let mut state = serde_json::json!({"schema":1,"phase":"prepared","transaction":transaction.file_name().unwrap().to_string_lossy(),"files":proof,"previous":previous,"had_ui":had_ui});
    atomic_write(&journal, &serde_json::to_vec(&state).map_err(|e| e.to_string())?)?;
    let guard = std::process::Command::new(r"C:\Windows\System32\reg.exe")
        .args(["add", r"HKLM\SOFTWARE\FeilingClient\Service", "/v", "UpdatePending", "/t", "REG_DWORD", "/d", "1", "/f"]).output().map_err(|e| e.to_string())?;
    if !guard.status.success() { return Err("Cannot arm installer recovery guard; no live files changed".into()); }
    println!("TRANSACTION PREPARED: {}", transaction.display());
    let result = (|| {
        stop()?;
        let mut sys = super::System::new_all();
        sys.refresh_processes(super::ProcessesToUpdate::All, true);
        let exe = target.join("FeilingClient.exe");
        for process in sys.processes().values() {
            if process.exe().and_then(|p| fs::canonicalize(p).ok()).as_ref() == Some(&exe) {
                process.kill();
                if !super::wait_for_process_exit(process.pid().as_u32(), 15) { return Err("Desktop UI did not exit".into()); }
            }
        }
        copy_tree(staging.path(), &target)?;
        start(&profile, &manifest)?;
        super::update_windows_display_version(&args.version)?;
        state["phase"] = "committed".into();
        atomic_write(&journal, &serde_json::to_vec(&state).map_err(|e| e.to_string())?)?;
        Ok(())
    })();
    if let Err(error) = result {
        drop(lock);
        recovery(false).map_err(|e| format!("{error}; {e}; independent recovery will retry"))?;
        println!("ROLLBACK PASS: previous service restored; backup={}", backup.display());
        return Err(error);
    }
    drop(lock);
    recovery(false)?;
    println!("PASS: service update ready; backup={}", backup.display());
    restore_ui(had_ui);
    Ok(())
}

fn restore_ui(was_running: bool) {
    if was_running {
        // The existing interactive task retains the original user context and paths.
        let _ = std::process::Command::new(r"C:\Windows\System32\schtasks.exe").args(["/Run", "/TN", "FeilingClientAutoStart"]).output();
    }
}
