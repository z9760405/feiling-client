//! Session 持久化管理
//!
//! 將 session cookie 保存到本地文件，支援應用重啟後自動登入

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::sync::RwLock;

const ENCRYPTED_SESSION_MAGIC: &[u8] = b"FCS1";

/// Session 資料結構
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SessionData {
    /// Session Cookie 值
    pub session_cookie: Option<String>,
    /// 用戶名稱
    pub user_name: Option<String>,
    /// 設備 ID（保持一致）
    pub device_id: String,
    /// 記住我
    pub remember_me: bool,
    /// 過期時間戳（Unix timestamp）
    pub expires_at: Option<i64>,
    /// MQTT Token
    pub mqtt_token: Option<String>,
    /// MQTT Broker 主機
    pub mqtt_host: Option<String>,
    /// MQTT Broker 連接埠
    pub mqtt_port: Option<u16>,
}

impl SessionData {
    /// 檢查 session 是否過期
    pub fn is_expired(&self) -> bool {
        if let Some(expires_at) = self.expires_at {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs() as i64;
            now > expires_at
        } else {
            // 沒有過期時間 = 記住我，檢查 30 天
            false
        }
    }

    /// 檢查是否有有效的 session
    pub fn is_valid(&self) -> bool {
        self.session_cookie.is_some() && !self.is_expired()
    }
}

/// Session 管理器
pub struct SessionManager {
    /// Session 資料
    data: RwLock<SessionData>,
    /// 儲存路徑
    file_path: PathBuf,
}

impl SessionManager {
    fn synchronize(&self) -> Option<fs::File> {
        #[cfg(target_os = "windows")]
        if crate::service_host::managed() {
            let file = fs::OpenOptions::new().create(true).truncate(false).read(true).write(true)
                .open(self.file_path.with_extension("lock")).expect("Session lock unavailable");
            fs2::FileExt::lock_exclusive(&file).expect("Session lock failed");
            let latest = Self::load_from_file(&self.file_path).expect("Managed session unreadable");
            *self.data.write().unwrap() = latest;
            return Some(file);
        }
        None
    }
    /// 創建新的 Session 管理器
    pub fn new() -> Self {
        let file_path = Self::get_session_file_path();
        let requires_encryption_migration = cfg!(target_os = "windows")
            && fs::read(&file_path)
                .map(|content| !content.starts_with(ENCRYPTED_SESSION_MAGIC))
                .unwrap_or(false);
        let loaded = Self::load_from_file(&file_path);
        if crate::service_host::managed() && loaded.as_ref().is_none_or(|s| s.device_id.is_empty()) {
            panic!("Managed device identity cannot be loaded; refusing to create a replacement");
        }
        let data = loaded.unwrap_or_default();

        let manager = Self {
            data: RwLock::new(data),
            file_path,
        };
        if requires_encryption_migration && !crate::service_host::managed() {
            if let Err(error) = manager.save_to_file() {
                crate::app_log::log(&format!("session encryption migration failed: {error}"));
            }
        }
        manager
    }

    /// 獲取 session 文件路徑
    fn get_session_file_path() -> PathBuf {
        let app_dir = crate::product_contract::local_data_dir();

        // 確保目錄存在
        if !app_dir.exists() {
            let _ = fs::create_dir_all(&app_dir);
        }

        let session_path = app_dir.join("session.json");
        crate::product_contract::migrate_legacy_file("session.json", &session_path);
        // 這裡沒有加密：登入檔與資料夾只留給本人讀寫（舊版建立的也在這裡收緊）。
        #[cfg(unix)]
        {
            owner_only(&app_dir, 0o700);
            owner_only(&session_path, 0o600);
        }
        session_path
    }

    /// 從文件載入 session
    fn load_from_file(path: &PathBuf) -> Option<SessionData> {
        let stored = fs::read(path).ok()?;
        let content = if stored.starts_with(ENCRYPTED_SESSION_MAGIC) || stored.starts_with(b"FCS2") {
            unprotect_session(&stored[ENCRYPTED_SESSION_MAGIC.len()..]).ok()?
        } else {
            stored
        };
        serde_json::from_slice(&content).ok()
    }

    /// 保存 session 到文件
    fn save_to_file(&self) -> Result<(), String> {
        let data = self.data.read().map_err(|e| e.to_string())?;
        let content = serde_json::to_vec(&*data).map_err(|e| e.to_string())?;
        let protected = protect_session(&content)?;
        let mut stored = Vec::with_capacity(ENCRYPTED_SESSION_MAGIC.len() + protected.len());
        stored.extend_from_slice(if crate::service_host::managed() { b"FCS2" } else { ENCRYPTED_SESSION_MAGIC });
        stored.extend_from_slice(&protected);

        let temporary = self.file_path.with_extension("tmp");
        write_private(&temporary, &stored)?;
        replace_file(&temporary, &self.file_path)
    }

    /// 保存登入成功的 session
    pub fn save_session(
        &self,
        cookie: String,
        user_name: Option<String>,
        device_id: String,
        remember_me: bool,
    ) -> Result<(), String> {
        let _lock = self.synchronize();
        let expires_at = if remember_me {
            None // 30 天由後端控制
        } else {
            // 12 小時後過期
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs() as i64;
            Some(now + 3600 * 12)
        };

        {
            let mut data = self.data.write().map_err(|e| e.to_string())?;
            data.session_cookie = Some(cookie);
            data.user_name = user_name;
            data.device_id = device_id;
            data.remember_me = remember_me;
            data.expires_at = expires_at;
        }

        self.save_to_file()
    }

    /// 保存 MQTT 連線資訊
    pub fn save_mqtt_info(&self, token: String, host: String, port: u16) -> Result<(), String> {
        let _lock = self.synchronize();
        {
            let mut data = self.data.write().map_err(|e| e.to_string())?;
            data.mqtt_token = Some(token.clone());
            data.mqtt_host = Some(host.clone());
            data.mqtt_port = Some(port);
        }
        self.save_to_file()
    }

    /// 獲取 MQTT 連線資訊
    pub fn get_mqtt_info(&self) -> Option<(String, String, u16, String)> {
        let _lock = self.synchronize();
        let data = self.data.read().ok()?;

        if data.is_valid() {
            let token = data.mqtt_token.clone()?;
            let host = data.mqtt_host.clone()?;
            let port = data.mqtt_port?;
            let device_id = data.device_id.clone();
            Some((token, host, port, device_id))
        } else {
            None
        }
    }

    /// 獲取 session cookie
    pub fn get_cookie(&self) -> Option<String> {
        let _lock = self.synchronize();
        let data = self.data.read().ok()?;
        if data.is_valid() {
            data.session_cookie.clone()
        } else {
            None
        }
    }

    /// 獲取用戶名稱
    pub fn get_user_name(&self) -> Option<String> {
        let _lock = self.synchronize();
        let data = self.data.read().ok()?;
        data.user_name.clone()
    }

    /// 獲取設備 ID（如果沒有則生成新的）
    pub fn get_or_create_device_id(&self) -> String {
        let _lock = self.synchronize();
        {
            let data = self.data.read().ok();
            if let Some(data) = data {
                if !data.device_id.is_empty() {
                    return data.device_id.clone();
                }
            }
        }

        // 生成新的設備 ID
        let new_id = uuid::Uuid::new_v4().to_string();

        // 保存
        if let Ok(mut data) = self.data.write() {
            data.device_id = new_id.clone();
        }
        let _ = self.save_to_file();

        new_id
    }

    /// 清除 session（登出）
    pub fn clear(&self) -> Result<(), String> {
        let _lock = self.synchronize();
        {
            let mut data = self.data.write().map_err(|e| e.to_string())?;
            data.session_cookie = None;
            data.user_name = None;
            data.expires_at = None;
            // 清除 MQTT 資訊
            data.mqtt_token = None;
            data.mqtt_host = None;
            data.mqtt_port = None;
            // 保留 device_id 和 remember_me 設定
        }
        self.save_to_file()
    }

    /// 檢查是否有有效的 session
    pub fn has_valid_session(&self) -> bool {
        let _lock = self.synchronize();
        self.data.read().map(|d| d.is_valid()).unwrap_or(false)
    }
}

/// 寫入暫存檔。Windows 上內容已加密；其他系統沒有加密，檔案從建立起就只有本人能讀寫。
fn write_private(path: &std::path::Path, content: &[u8]) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        // 先移除：既有檔案的權限不會因為重新開啟而改變。
        let _ = fs::remove_file(path);
        let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path).map_err(|e| e.to_string())?;
        file.write_all(content).map_err(|e| e.to_string())
    }
    #[cfg(not(unix))]
    fs::write(path, content).map_err(|e| e.to_string())
}

#[cfg(unix)]
fn owner_only(path: &std::path::Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(metadata) = fs::metadata(path) {
        if metadata.permissions().mode() & 0o777 != mode {
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
        }
    }
}

#[cfg(all(test, unix))]
mod permission_tests {
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn the_session_file_is_readable_by_its_owner_only() {
        let folder = std::env::temp_dir().join(format!("feiling-session-mode-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("session.tmp");
        // 舊版留下、別人讀得到的暫存檔也會被換掉。
        std::fs::write(&path, b"old").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        super::write_private(&path, b"secret").unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read(&path).unwrap(), b"secret");
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
        super::owner_only(&folder, 0o700);
        assert_eq!(std::fs::metadata(&folder).unwrap().permissions().mode() & 0o777, 0o700);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}

#[cfg(not(target_os = "windows"))]
fn protect_session(content: &[u8]) -> Result<Vec<u8>, String> {
    Ok(content.to_vec())
}

#[cfg(not(target_os = "windows"))]
fn unprotect_session(content: &[u8]) -> Result<Vec<u8>, String> {
    Ok(content.to_vec())
}

#[cfg(not(target_os = "windows"))]
fn replace_file(source: &std::path::Path, destination: &std::path::Path) -> Result<(), String> {
    fs::rename(source, destination).map_err(|e| e.to_string())
}

#[cfg(target_os = "windows")]
fn replace_file(source: &std::path::Path, destination: &std::path::Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    let source: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
    let destination: Vec<u16> = destination
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    unsafe {
        MoveFileExW(
            PCWSTR(source.as_ptr()),
            PCWSTR(destination.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
        .map_err(|error| error.to_string())
    }
}

#[cfg(target_os = "windows")]
fn protect_session(content: &[u8]) -> Result<Vec<u8>, String> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let input = CRYPT_INTEGER_BLOB {
        cbData: content.len() as u32,
        pbData: content.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptProtectData(
            &input,
            PCWSTR::null(),
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN | if crate::service_host::managed() { windows::Win32::Security::Cryptography::CRYPTPROTECT_LOCAL_MACHINE } else { 0 },
            &mut output,
        )
        .map_err(|error| error.to_string())?;
        let encrypted = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        let _ = LocalFree(HLOCAL(output.pbData.cast()));
        Ok(encrypted)
    }
}

#[cfg(target_os = "windows")]
fn unprotect_session(content: &[u8]) -> Result<Vec<u8>, String> {
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let input = CRYPT_INTEGER_BLOB {
        cbData: content.len() as u32,
        pbData: content.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptUnprotectData(
            &input,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
        .map_err(|error| error.to_string())?;
        let decrypted = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        let _ = LocalFree(HLOCAL(output.pbData.cast()));
        Ok(decrypted)
    }
}

impl Default for SessionManager {
    fn default() -> Self {
        Self::new()
    }
}
