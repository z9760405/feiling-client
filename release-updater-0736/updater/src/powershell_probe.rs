//! Read-only diagnostic, available only in the isolated fault-test build.
use std::{io::Read, process::{Command, Stdio}, time::{Duration, Instant}};
pub fn run() -> Result<(), String> {
    if std::env::var("COMPUTERNAME").unwrap_or_default().to_uppercase() != "USER-PC" { return Err("Wrong guest".into()); }
    use std::os::windows::process::CommandExt;
    for mode in ["baseline", "new-console", "no-window", "all-stdio-inherit"] {
        let mut cmd = Command::new(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe");
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", "Write-Output 'FEILING_PS_PROBE_OK'"])
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        match mode {
            "stdin-pipe" => {cmd.stdin(Stdio::piped());},
            "stdin-inherit" => {cmd.stdin(Stdio::inherit());},
            "system32-cwd" => {cmd.current_dir(r"C:\Windows\System32");},
            "without-psmodulepath" => {cmd.env_remove("PSModulePath");},
            "new-console" => {cmd.creation_flags(0x10);},
            "no-window" => {cmd.creation_flags(0x08000000);},
            "all-stdio-inherit" => {cmd.stdin(Stdio::inherit()).stdout(Stdio::inherit()).stderr(Stdio::inherit());},
            _ => {}
        }
        let mut child=cmd.spawn().map_err(|e| e.to_string())?;
        drop(child.stdin.take());
        let deadline=Instant::now()+Duration::from_secs(15);
        while child.try_wait().map_err(|e| e.to_string())?.is_none() {
            if Instant::now()>deadline { let _=child.kill(); let _=child.wait(); return Err(format!("{mode} timed out")); }
            std::thread::sleep(Duration::from_millis(50));
        }
        let status=child.wait().map_err(|e| e.to_string())?;
        let mut out=String::new();let mut err=Vec::new();
        if let Some(mut f)=child.stdout.take(){f.read_to_string(&mut out).map_err(|e| e.to_string())?;}
        if let Some(mut f)=child.stderr.take(){f.read_to_end(&mut err).map_err(|e| e.to_string())?;}
        println!("PROBE {mode} exit={:?} marker={} stderr={}",status.code(),out.contains("FEILING_PS_PROBE_OK"),String::from_utf8_lossy(&err));
    }
    Ok(())
}
