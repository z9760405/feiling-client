//! The snapshot the Windows service publishes for accounts that cannot use the full program, and
//! how it is read back. Shared with the stand-alone status viewer; depends on nothing but serde_json.
//!
//! The managed Client keeps its identity, session and browser cache in the profile of the account
//! that authorised the installation, readable by SYSTEM and administrators only, and the program
//! itself demands administrator rights. Any other account — typically a standard user whose IT
//! administrator typed the credentials — saw no tray icon and was asked for an administrator
//! password on opening it. The snapshot carries no secret, so such an account can at least see
//! that monitoring is working.
#![allow(dead_code)]

/// Deliberately outside `C:\ProgramData\FeilingClient`, whose access rules the installer verifies.
pub const PUBLIC_DIR: &str = r"C:\ProgramData\FeilingClientStatus";
pub const STATUS_FILE: &str = "status.json";
pub const VIEWER_EXE: &str = "FeilingClientStatus.exe";
/// Marks a start made by the all-users logon entry, as opposed to someone opening the viewer.
pub const LOGON_FLAG: &str = "--logon";
/// The service rewrites the snapshot every 15 seconds.
pub const STALE_AFTER_SECONDS: i64 = 90;

pub fn status_path() -> std::path::PathBuf { std::path::Path::new(PUBLIC_DIR).join(STATUS_FILE) }

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_secs() as i64)
}

pub fn snapshot(version: &str, computer: &str, logged_in: bool, server_connected: bool, updated_at: i64) -> serde_json::Value {
    serde_json::json!({
        "schema": 1, "version": version, "computer": computer,
        "logged_in": logged_in, "server_connected": server_connected, "updated_at": updated_at,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub service: &'static str,
    pub login: &'static str,
    pub server: &'static str,
    pub version: String,
    pub computer: String,
    pub healthy: bool,
}

impl Shown {
    pub fn lines(&self) -> [String; 4] {
        [format!("監控服務：{}", self.service), format!("登入狀態：{}", self.login),
         format!("伺服器連線：{}", self.server), format!("版本：{}", if self.version.is_empty() { "—" } else { &self.version })]
    }
}

/// Turns the snapshot text (or its absence) into what the viewer displays.
pub fn interpret(content: Option<&str>, now: i64) -> Shown {
    let unknown = |service| Shown { service, login: "—", server: "—", version: String::new(), computer: String::new(), healthy: false };
    let Some(value) = content.and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok()) else {
        return unknown("未執行");
    };
    let version = value["version"].as_str().unwrap_or_default().to_string();
    let computer = value["computer"].as_str().unwrap_or_default().to_string();
    if now - value["updated_at"].as_i64().unwrap_or(0) > STALE_AFTER_SECONDS {
        return Shown { version, computer, ..unknown("沒有回應") };
    }
    let logged_in = value["logged_in"] == true;
    let connected = value["server_connected"] == true;
    Shown {
        service: "執行中",
        login: if logged_in { "已登入" } else { "尚未登入" },
        server: if connected { "已連線" } else if logged_in { "未連線" } else { "—" },
        version, computer,
        healthy: logged_in && connected,
    }
}

/// What a start of the viewer should do.
/// `managed`: the service owns this machine. `owner`: this account's own data folder is the service profile.
pub fn viewer_should_run(managed: bool, logon_entry: bool, owner: bool) -> bool {
    // Without the service there is nothing to show. At logon the owner already gets the full
    // program from an autostart of their own; a second tray icon would only be noise.
    managed && !(logon_entry && owner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_viewer_runs_only_where_it_has_something_to_add() {
        assert!(!viewer_should_run(false, true, false));
        assert!(!viewer_should_run(false, false, false));
        assert!(viewer_should_run(true, true, false), "another account at logon");
        assert!(viewer_should_run(true, false, false), "another account opening it by hand");
        assert!(!viewer_should_run(true, true, true), "the owner at logon has the full program");
        assert!(viewer_should_run(true, false, true), "the owner may still open it by hand");
    }

    #[test]
    fn the_snapshot_carries_no_secret_and_is_read_back() {
        let published = snapshot("0.7.38", "PC-1", true, true, 1000);
        let mut keys: Vec<&str> = published.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort();
        assert_eq!(keys, ["computer", "logged_in", "schema", "server_connected", "updated_at", "version"]);
        let shown = interpret(Some(&published.to_string()), 1010);
        assert_eq!((shown.service, shown.login, shown.server, shown.healthy), ("執行中", "已登入", "已連線", true));
        assert_eq!(shown.lines(), ["監控服務：執行中", "登入狀態：已登入", "伺服器連線：已連線", "版本：0.7.38"]);
    }

    #[test]
    fn missing_stale_or_signed_out_states_are_told_apart() {
        assert_eq!(interpret(None, 0).service, "未執行");
        assert_eq!(interpret(Some("not json"), 0).service, "未執行");
        assert_eq!(interpret(None, 0).lines()[3], "版本：—");
        let stale = interpret(Some(&snapshot("9.9.9", "PC-1", true, true, 1000).to_string()), 1000 + STALE_AFTER_SECONDS + 1);
        assert_eq!((stale.service, stale.login, stale.version.as_str(), stale.healthy), ("沒有回應", "—", "9.9.9", false));
        let signed_out = interpret(Some(&snapshot("1", "", false, false, 1000).to_string()), 1001);
        assert_eq!((signed_out.login, signed_out.server, signed_out.healthy), ("尚未登入", "—", false));
        assert_eq!(interpret(Some(&snapshot("1", "", true, false, 1000).to_string()), 1001).server, "未連線");
    }
}
