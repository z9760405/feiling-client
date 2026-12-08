//! Whether this computer reports its hardware and software inventory.
//!
//! The choice is made in the installer (Windows) or on the sign-in page, and can be changed later
//! on the device-information page. It is a per-computer setting. When it is off the client still
//! signs in, receives notifications, checks for updates and offers the toolbox, but it does not
//! collect or upload the hardware report, the software list or disk alerts, does not run the
//! network speed test, does not ask a third party for the public IP address, and does not send
//! the computer name when signing in.
//!
//! Windows: string value `InventoryReporting` under `HKLM\SOFTWARE\FeilingClient` (64-bit view),
//! written by the installer. "1" is on; a missing value is on (installations made before the
//! setting existed); anything else is off.
//! Other systems: the file `state/inventory-reporting` in the data folder, same contents.

#[cfg(target_os = "windows")]
const REGISTRY_KEY: &str = r"SOFTWARE\FeilingClient";
#[cfg(target_os = "windows")]
const REGISTRY_VALUE: &str = "InventoryReporting";
#[cfg(not(target_os = "windows"))]
const FILE_NAME: &str = "inventory-reporting";

/// What a stored value means; `None` is "nothing stored".
fn interpret(stored: Option<&str>) -> bool {
    match stored {
        None => true,
        Some(text) => text.trim() == "1",
    }
}

#[cfg(target_os = "windows")]
pub fn inventory_reporting_enabled() -> bool {
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY};
    let key = match winreg::RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(REGISTRY_KEY, KEY_READ | KEY_WOW64_64KEY)
    {
        Ok(key) => key,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return true,
        // The key exists but cannot be read: do not report on a guess.
        Err(_) => return false,
    };
    match key.get_value::<String, _>(REGISTRY_VALUE) {
        Ok(text) => interpret(Some(&text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
        // Present but not a string: accept the number 1, refuse everything else.
        Err(_) => key.get_value::<u32, _>(REGISTRY_VALUE).map(|number| number == 1).unwrap_or(false),
    }
}

#[cfg(target_os = "windows")]
pub fn set_inventory_reporting(enabled: bool) -> Result<(), String> {
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_SET_VALUE, KEY_WOW64_64KEY};
    let (key, _) = winreg::RegKey::predef(HKEY_LOCAL_MACHINE)
        .create_subkey_with_flags(REGISTRY_KEY, KEY_SET_VALUE | KEY_WOW64_64KEY)
        .map_err(|error| error.to_string())?;
    key.set_value(REGISTRY_VALUE, &(if enabled { "1" } else { "0" }).to_string())
        .map_err(|error| error.to_string())?;
    after_change(enabled);
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn setting_path() -> std::path::PathBuf {
    crate::product_contract::local_data_dir()
        .join(crate::product_contract::STATE_DIR_NAME)
        .join(FILE_NAME)
}

#[cfg(not(target_os = "windows"))]
pub fn inventory_reporting_enabled() -> bool {
    match std::fs::read_to_string(setting_path()) {
        Ok(text) => interpret(Some(&text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
        Err(_) => false,
    }
}

#[cfg(not(target_os = "windows"))]
pub fn set_inventory_reporting(enabled: bool) -> Result<(), String> {
    let path = setting_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    std::fs::write(&path, if enabled { "1" } else { "0" }).map_err(|error| error.to_string())?;
    after_change(enabled);
    Ok(())
}

fn after_change(enabled: bool) {
    crate::app_log::log(&format!("inventory reporting set by the user: enabled={enabled}"));
    if !enabled {
        discard_pending_uploads();
    }
}

/// Reports that were collected but not yet delivered are not sent after the user turns reporting off.
pub fn discard_pending_uploads() {
    let pending = crate::outbox::load();
    if pending.is_empty() {
        return;
    }
    for entry in &pending {
        crate::outbox::remove(&entry.id);
    }
    crate::app_log::log(&format!(
        "pending uploads discarded because inventory reporting is off: count={}",
        pending.len()
    ));
}

#[cfg(test)]
mod tests {
    use super::interpret;

    #[test]
    fn missing_value_is_on_and_only_one_means_on() {
        assert!(interpret(None));
        assert!(interpret(Some("1")));
        assert!(interpret(Some(" 1\n")));
        for off in ["0", "", "true", "yes", "2", "01"] {
            assert!(!interpret(Some(off)), "{off:?} must be off");
        }
    }
}
