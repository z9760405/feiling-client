//! Test aid, never shipped: runs the toolbox's network-neighbourhood repair or its restore exactly
//! as the Client does and prints the outcome. Usage: smb_fix_probe.exe fix|restore|status
#![allow(dead_code)]
#[path = "../src/windows_tools.rs"]
mod windows_tools;

fn main() {
    #[cfg(target_os = "windows")]
    {
        let action = std::env::args().nth(1).unwrap_or_default();
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let outcome = match action.as_str() {
            "fix" => runtime.block_on(windows_tools::fix_smb_settings()),
            "restore" => runtime.block_on(windows_tools::restore_smb_settings()),
            "status" => Ok(String::new()),
            _ => Err("usage: fix|restore|status".to_string()),
        };
        println!("{}={:?}", action, outcome);
        println!("backup_exists={}", windows_tools::smb_fix_backup_exists());
    }
}
