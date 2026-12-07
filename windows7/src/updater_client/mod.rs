//! 自動更新客戶端模組
//!
//! 負責版本檢查、下載更新包、啟動 Updater

pub mod download;
pub mod launcher;
pub mod version;
#[cfg(feature = "win7-compat")]
pub mod win7_channel;

use serde::{Deserialize, Serialize};

/// 更新狀態
#[derive(Debug, Clone, PartialEq)]
pub enum UpdateState {
    /// 閒置（未檢查）
    Idle,
    /// 正在檢查更新
    Checking,
    /// 已是最新版本
    UpToDate,
    /// 有可用更新
    UpdateAvailable(VersionInfo),
    /// 正在下載
    Downloading {
        progress: f32,
        downloaded: u64,
        total: u64,
    },
    /// 下載完成，準備安裝
    ReadyToInstall {
        version: String,
        package_path: String,
    },
    /// 正在安裝
    Installing,
    /// 更新失敗
    Failed(String),
}

/// 版本資訊
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VersionInfo {
    /// 最新版本號
    pub latest_version: String,
    /// 最低支援版本（低於此版本強制更新）
    pub minimum_version: String,
    /// 下載 URL（按平台）
    pub download_url: DownloadUrls,
    /// SHA256 校驗碼（按平台）
    pub sha256: Sha256Checksums,
    /// 更新說明
    pub release_notes: String,
    /// 發布日期
    pub release_date: String,
    /// 是否強制更新
    pub is_mandatory: bool,
    /// 檔案大小（bytes）
    pub file_size: Option<FileSizes>,
}

/// 各平台下載 URL
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DownloadUrls {
    #[serde(default)]
    pub windows: Option<String>,
    #[serde(default)]
    pub macos: Option<String>,
    #[serde(default)]
    pub linux: Option<String>,
}

/// 各平台 SHA256 校驗碼
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sha256Checksums {
    #[serde(default)]
    pub windows: Option<String>,
    #[serde(default)]
    pub macos: Option<String>,
    #[serde(default)]
    pub linux: Option<String>,
}

/// 各平台檔案大小
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileSizes {
    #[serde(default)]
    pub windows: Option<u64>,
    #[serde(default)]
    pub macos: Option<u64>,
    #[serde(default)]
    pub linux: Option<u64>,
}

impl VersionInfo {
    /// 取得當前平台的下載 URL
    pub fn get_download_url(&self) -> Option<&String> {
        #[cfg(target_os = "windows")]
        {
            self.download_url.windows.as_ref()
        }
        #[cfg(target_os = "macos")]
        {
            self.download_url.macos.as_ref()
        }
        #[cfg(target_os = "linux")]
        {
            self.download_url.linux.as_ref()
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
        {
            None
        }
    }

    /// 取得當前平台的 SHA256 校驗碼
    pub fn get_sha256(&self) -> Option<&String> {
        #[cfg(target_os = "windows")]
        {
            self.sha256.windows.as_ref()
        }
        #[cfg(target_os = "macos")]
        {
            self.sha256.macos.as_ref()
        }
        #[cfg(target_os = "linux")]
        {
            self.sha256.linux.as_ref()
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
        {
            None
        }
    }

    /// 取得當前平台的檔案大小
    pub fn get_file_size(&self) -> Option<u64> {
        self.file_size.as_ref().and_then(|sizes| {
            #[cfg(target_os = "windows")]
            {
                sizes.windows
            }
            #[cfg(target_os = "macos")]
            {
                sizes.macos
            }
            #[cfg(target_os = "linux")]
            {
                sizes.linux
            }
            #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
            {
                None
            }
        })
    }
}

/// 更新錯誤類型
#[derive(Debug, Clone)]
pub enum UpdateError {
    /// 網路錯誤
    Network(String),
    /// 版本解析錯誤
    VersionParse(String),
    /// 下載錯誤
    Download(String),
    /// 校驗失敗
    ChecksumMismatch,
    /// IO 錯誤
    Io(String),
    /// 不支援的平台
    UnsupportedPlatform,
    /// Updater 啟動失敗
    LaunchFailed(String),
}

impl std::fmt::Display for UpdateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UpdateError::Network(msg) => write!(f, "網路錯誤: {}", msg),
            UpdateError::VersionParse(msg) => write!(f, "版本解析錯誤: {}", msg),
            UpdateError::Download(msg) => write!(f, "下載錯誤: {}", msg),
            UpdateError::ChecksumMismatch => write!(f, "檔案校驗失敗，可能已損壞"),
            UpdateError::Io(msg) => write!(f, "IO 錯誤: {}", msg),
            UpdateError::UnsupportedPlatform => write!(f, "不支援的作業系統平台"),
            UpdateError::LaunchFailed(msg) => write!(f, "啟動更新程式失敗: {}", msg),
        }
    }
}

impl std::error::Error for UpdateError {}

/// 取得當前應用程式版本
pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// 取得當前平台名稱
pub fn current_platform() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "windows"
    }
    #[cfg(target_os = "macos")]
    {
        "macos"
    }
    #[cfg(target_os = "linux")]
    {
        "linux"
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        "unknown"
    }
}

/// 取得更新包的副檔名（依平台）
pub fn package_extension() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "zip"
    }
    #[cfg(target_os = "macos")]
    {
        "tar.gz"
    }
    #[cfg(target_os = "linux")]
    {
        "tar.gz"
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        "zip"
    }
}
