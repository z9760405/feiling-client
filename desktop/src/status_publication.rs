//! Service side of the read-only status viewer (see `shared/status_snapshot.rs`).
//! Everything here is best effort: none of it may keep the service from running.
#![cfg_attr(not(target_os = "windows"), allow(dead_code))]
use crate::status_snapshot as shared;

const RUN_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "FeilingClientStatus";

/// Makes the snapshot folder readable (never writable) by ordinary users, puts a copy of the viewer
/// there and registers that copy to start at every account's logon. Skipped entirely on packages
/// that ship no viewer.
///
/// The viewer never runs from the installation folder: a running program locks its file, and a
/// viewer left open by some account would then block the next update or upgrade from replacing it.
#[cfg(target_os = "windows")]
pub fn prepare() {
    use std::os::windows::process::CommandExt;
    let Some(source) = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.join(shared::VIEWER_EXE))) else { return };
    if !source.is_file() { return; }
    let folder = std::path::Path::new(shared::PUBLIC_DIR);
    // The folder sits where any account may create folders, and what is in it runs at every
    // account's logon. A folder this service did not create is never reused: see SECURE_FOLDER.
    let secured = (|| -> std::io::Result<bool> {
        use std::io::Write;
        let mut child = std::process::Command::new(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", "-"])
            .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
            .creation_flags(0x08000000).spawn()?;
        // `-Command -` reads line by line: a block left open exits 0 without having run. Send one
        // block with its terminating blank line, and accept only the script's own success code.
        child.stdin.take().ok_or(std::io::ErrorKind::BrokenPipe)?.write_all(format!("& {{\n{SECURE_FOLDER}\n}}\n\n").as_bytes())?;
        Ok(child.wait()?.code() == Some(37))
    })();
    if !secured.is_ok_and(|ok| ok) {
        crate::app_log::log("Status folder is not under this service's control; status viewer not published");
        withdraw_logon_entry();
        return;
    }
    READY.store(true, std::sync::atomic::Ordering::SeqCst);
    let viewer = folder.join(shared::VIEWER_EXE);
    if let Err(error) = refresh_copy(&source, &viewer, folder) {
        crate::app_log::log(&format!("Status viewer copy could not be refreshed: {error}"));
        if !viewer.is_file() { return; }
    }
    let registered = (|| -> std::io::Result<()> {
        let hklm = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE);
        let (run, _) = hklm.create_subkey(RUN_KEY)?;
        run.set_value(RUN_VALUE, &format!("\"{}\" {}", viewer.to_string_lossy(), shared::LOGON_FLAG))
    })();
    if let Err(error) = registered {
        crate::app_log::log(&format!("Status viewer logon entry could not be registered: {error}"));
    }
}

/// Set once the folder is known to be created by this service with its own access rules. Nothing
/// is written there before that: a folder prepared by another account could redirect the writes.
static READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(target_os = "windows")]
fn withdraw_logon_entry() {
    if let Ok(run) = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE).open_subkey_with_flags(RUN_KEY, winreg::enums::KEY_SET_VALUE) {
        let _ = run.delete_value(RUN_VALUE);
    }
}

/// Leaves the folder owned by SYSTEM or Administrators, not a link, with exactly three access rules
/// (SYSTEM and Administrators full, Users read and execute), or fails. A folder that does not
/// already look like that is taken out of the way and a new one is created together with its
/// access rules in one step, so there is no moment at which another account may add to it.
/// Nothing inside a folder made by someone else is ever deleted: this runs as SYSTEM, and a tree
/// another account controls can be turned into links to other places while it is being walked.
/// A link is removed as the link itself; an ordinary folder is renamed aside (one operation, no
/// walk) and left there for its owner. If neither works the folder is left alone and not used.
#[cfg(target_os = "windows")]
const SECURE_FOLDER: &str = r#"$ErrorActionPreference = 'Stop'
try {
    $path = 'C:\ProgramData\FeilingClientStatus'
    $sddl = 'O:BAG:SYD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)'
    function Trusted {
        $item = Get-Item -LiteralPath $path -Force
        if (!$item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) { return $false }
        $acl = [IO.Directory]::GetAccessControl($path, 'Owner,Access')
        if (@('S-1-5-18', 'S-1-5-32-544') -notcontains $acl.GetOwner([Security.Principal.SecurityIdentifier]).Value) { return $false }
        if (!$acl.AreAccessRulesProtected) { return $false }
        foreach ($rule in $acl.GetAccessRules($true, $true, [Security.Principal.SecurityIdentifier])) {
            if ($rule.AccessControlType -ne 'Allow') { return $false }
            $sid = $rule.IdentityReference.Value
            if ($sid -eq 'S-1-5-18' -or $sid -eq 'S-1-5-32-544') { continue }
            if ($sid -ne 'S-1-5-32-545') { return $false }
            if ($rule.FileSystemRights -band (-bnot [int][Security.AccessControl.FileSystemRights]'ReadAndExecute, Synchronize')) { return $false }
        }
        return $true
    }
    if ((Test-Path -LiteralPath $path) -and !(Trusted)) {
        $item = Get-Item -LiteralPath $path -Force
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { [IO.Directory]::Delete($path, $false) }
        elseif ($item.PSIsContainer) { [IO.Directory]::Move($path, $path + '.untrusted-' + [Guid]::NewGuid().ToString('N')) }
        else { [IO.File]::Move($path, $path + '.untrusted-' + [Guid]::NewGuid().ToString('N')) }
        if (Test-Path -LiteralPath $path) { exit 1 }
    }
    if (!(Test-Path -LiteralPath $path)) {
        $acl = New-Object Security.AccessControl.DirectorySecurity
        $acl.SetSecurityDescriptorSddlForm($sddl)
        $null = [IO.Directory]::CreateDirectory($path, $acl)
    }
    if (!(Trusted)) { exit 1 }
    exit 37
} catch { exit 1 }"#;

/// Brings `viewer` up to date with `source`. A copy that some account is still running cannot be
/// overwritten but can be renamed aside; it is removed on a later start, once nobody runs it.
fn refresh_copy(source: &std::path::Path, viewer: &std::path::Path, folder: &std::path::Path) -> std::io::Result<()> {
    const ASIDE: &str = "FeilingClientStatus.old-";
    for entry in std::fs::read_dir(folder)?.flatten() {
        if entry.file_name().to_string_lossy().starts_with(ASIDE) { let _ = std::fs::remove_file(entry.path()); }
    }
    let wanted = std::fs::read(source)?;
    if std::fs::read(viewer).is_ok_and(|current| current == wanted) { return Ok(()); }
    if viewer.exists() && std::fs::remove_file(viewer).is_err() {
        std::fs::rename(viewer, folder.join(format!("{ASIDE}{}.exe", shared::now())))?;
    }
    let temporary = folder.join("FeilingClientStatus.new");
    std::fs::write(&temporary, wanted)?;
    std::fs::rename(&temporary, viewer)
}

#[cfg(not(target_os = "windows"))]
pub fn prepare() {}

/// Replaces the snapshot atomically so a reader never sees half a file.
pub fn publish(logged_in: bool, server_connected: bool) {
    if !READY.load(std::sync::atomic::Ordering::SeqCst) { return; }
    let path = shared::status_path();
    if !path.parent().is_some_and(|folder| folder.is_dir()) { return; }
    let computer = hostname::get().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let content = shared::snapshot(env!("CARGO_PKG_VERSION"), &computer, logged_in, server_connected, shared::now()).to_string();
    let temporary = path.with_extension("tmp");
    if std::fs::write(&temporary, content).is_ok() {
        let _ = std::fs::rename(&temporary, &path);
    }
}

pub fn withdraw() { if READY.load(std::sync::atomic::Ordering::SeqCst) { let _ = std::fs::remove_file(shared::status_path()); } }

#[cfg(test)]
mod tests {
    #[test]
    fn the_viewer_copy_follows_the_installed_one_and_old_copies_are_cleared() {
        let folder = std::env::temp_dir().join(format!("feiling-status-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let (source, viewer) = (folder.join("installed.exe"), folder.join("FeilingClientStatus.exe"));
        std::fs::write(&source, b"version one").unwrap();
        super::refresh_copy(&source, &viewer, &folder).unwrap();
        assert_eq!(std::fs::read(&viewer).unwrap(), b"version one");
        // Unchanged: nothing is rewritten.
        let written = std::fs::metadata(&viewer).unwrap().modified().unwrap();
        super::refresh_copy(&source, &viewer, &folder).unwrap();
        assert_eq!(std::fs::metadata(&viewer).unwrap().modified().unwrap(), written);
        // A copy renamed aside while it was running is cleared, and a new build replaces the copy.
        std::fs::write(folder.join("FeilingClientStatus.old-1.exe"), b"left running").unwrap();
        std::fs::write(&source, b"version two").unwrap();
        super::refresh_copy(&source, &viewer, &folder).unwrap();
        assert_eq!(std::fs::read(&viewer).unwrap(), b"version two");
        let mut names: Vec<String> = std::fs::read_dir(&folder).unwrap().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        assert_eq!(names, ["FeilingClientStatus.exe", "installed.exe"]);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
