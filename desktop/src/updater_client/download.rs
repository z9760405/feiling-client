//! 下載管理模組
//!
//! 負責下載更新包、顯示進度、驗證檔案完整性

use super::{package_extension, UpdateError, VersionInfo};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::PathBuf;
use tokio::sync::mpsc;

/// 下載進度事件
#[derive(Debug, Clone)]
pub struct DownloadProgress {
    /// 已下載位元組數
    pub downloaded: u64,
    /// 總位元組數
    pub total: u64,
    /// 百分比 (0.0 - 100.0)
    pub percentage: f32,
}

/// 下載結果
pub struct DownloadResult {
    /// 下載的檔案路徑
    pub file_path: PathBuf,
    /// 檔案大小
    pub file_size: u64,
}

/// 更新檔大小上限。目前的套件約 40 MB；伺服器列出更大的檔一律不下載。
pub const MAX_PACKAGE_BYTES: u64 = 512 * 1024 * 1024;
/// 整個下載（含連線）的時間上限。
const DOWNLOAD_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30 * 60);

/// 下載前檢查伺服器給的網址與大小：只接受 https（開發用的本機 API 位址除外）、
/// 不帶帳號密碼的網址，以及有列出、且不超過上限的檔案大小。回傳應有的大小。
pub fn checked_download(download_url: &str, listed_size: Option<u64>, api_base: &str) -> Result<u64, UpdateError> {
    let url = reqwest::Url::parse(download_url).map_err(|e| UpdateError::Download(format!("更新檔網址無效: {e}")))?;
    let same_origin_as_api = reqwest::Url::parse(api_base).is_ok_and(|base| base.origin() == url.origin());
    if url.scheme() != "https" && !same_origin_as_api {
        return Err(UpdateError::Download("更新檔網址不是 https，已拒絕".into()));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(UpdateError::Download("更新檔網址帶有帳號密碼，已拒絕".into()));
    }
    match listed_size {
        Some(size) if size > 0 && size <= MAX_PACKAGE_BYTES => Ok(size),
        Some(size) => Err(UpdateError::Download(format!("更新檔大小 {size} 位元組超出允許範圍，已拒絕"))),
        None => Err(UpdateError::Download("伺服器沒有列出更新檔大小，已拒絕".into())),
    }
}

/// 取得更新包暫存目錄
pub fn get_update_temp_dir() -> Result<PathBuf, UpdateError> {
    let temp_dir =
        crate::product_contract::local_data_dir().join(crate::product_contract::UPDATES_DIR_NAME);

    // 確保目錄存在
    if !temp_dir.exists() {
        std::fs::create_dir_all(&temp_dir).map_err(|e| UpdateError::Io(e.to_string()))?;
    }

    Ok(temp_dir)
}

/// 清理更新暫存目錄
pub fn cleanup_temp_dir() -> Result<(), UpdateError> {
    let temp_dir = get_update_temp_dir()?;

    if temp_dir.exists() {
        std::fs::remove_dir_all(&temp_dir).map_err(|e| UpdateError::Io(e.to_string()))?;
    }

    Ok(())
}

/// 下載更新包（帶進度回報）
///
/// # Arguments
/// * `version_info` - 版本資訊
/// * `progress_tx` - 進度發送器（可選）
///
/// # Returns
/// * `DownloadResult` - 下載結果，包含檔案路徑
pub async fn download_update(
    version_info: &VersionInfo,
    progress_tx: Option<mpsc::Sender<DownloadProgress>>,
) -> Result<DownloadResult, UpdateError> {
    // 1. 取得下載 URL
    let download_url = version_info
        .get_download_url()
        .ok_or(UpdateError::UnsupportedPlatform)?;

    let expected_size = checked_download(download_url, version_info.get_file_size(), crate::config::API_BASE_URL)?;

    // Re-authorize before using cached private bytes; revoked grants must not
    // become a successful download merely because a previous attempt was cached.
    let preview_response = if super::private_preview::enabled() {
        super::private_preview::validate(version_info)?;
        Some(super::private_preview::request(download_url, false).await?)
    } else {
        if reqwest::Url::parse(download_url).ok().is_some_and(|u| u.path().starts_with("/api/client/desktop-preview")) {
            return Err(UpdateError::Download("Private preview is not enabled".into()));
        }
        None
    };

    // 2. 準備暫存路徑
    let temp_dir = get_update_temp_dir()?;
    let file_name = format!(
        "feiling-client-{}.{}",
        version_info.latest_version,
        package_extension()
    );
    let file_path = temp_dir.join(&file_name);

    // 3. 如果檔案已存在且校驗通過，直接返回
    if file_path.exists() {
        if let Some(expected_hash) = version_info.get_sha256() {
            if verify_file_checksum(&file_path, expected_hash)? && publisher_signed(&file_path, version_info).is_ok() {
                let metadata =
                    std::fs::metadata(&file_path).map_err(|e| UpdateError::Io(e.to_string()))?;
                if super::private_preview::enabled() && version_info.get_file_size()!=Some(metadata.len()) {
                    return Err(UpdateError::Download("Private package size mismatch".into()));
                }
                return Ok(DownloadResult {
                    file_path,
                    file_size: metadata.len(),
                });
            }
        }
        // 校驗失敗，刪除重新下載
        std::fs::remove_file(&file_path).map_err(|e| UpdateError::Io(e.to_string()))?;
    }

    // 4. 開始下載
    let response = match preview_response {
        Some(response) => response,
        None => reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(30))
            .timeout(DOWNLOAD_TIMEOUT)
            .build()
            .map_err(|e| UpdateError::Network(e.to_string()))?
            .get(download_url)
            .send()
            .await
            .map_err(|e| UpdateError::Network(e.to_string()))?,
    };

    if !response.status().is_success() {
        return Err(UpdateError::Download(format!("HTTP {}", response.status())));
    }

    let total_size = response.content_length().unwrap_or(0);

    // 5. 建立檔案
    let mut file = std::fs::File::create(&file_path).map_err(|e| UpdateError::Io(e.to_string()))?;

    // 6. 下載並寫入檔案
    let mut downloaded: u64 = 0;
    let mut stream = response.bytes_stream();

    use futures_util::StreamExt;

    while let Some(chunk) = stream.next().await {
        // 中途出錯（含逾時）不留半截檔。
        let chunk = match chunk {
            Ok(chunk) => chunk,
            Err(e) => {
                drop(file);
                let _ = std::fs::remove_file(&file_path);
                return Err(UpdateError::Download(e.to_string()));
            }
        };

        if downloaded.saturating_add(chunk.len() as u64) > expected_size {
            drop(file);
            let _ = std::fs::remove_file(&file_path);
            return Err(UpdateError::Download("更新檔超過伺服器列出的大小，已中止".into()));
        }

        if let Err(e) = file.write_all(&chunk) {
            drop(file);
            let _ = std::fs::remove_file(&file_path);
            return Err(UpdateError::Io(e.to_string()));
        }

        downloaded += chunk.len() as u64;

        // 發送進度
        if let Some(ref tx) = progress_tx {
            let percentage = if total_size > 0 {
                (downloaded as f32 / total_size as f32) * 100.0
            } else {
                0.0
            };

            let _ = tx
                .send(DownloadProgress {
                    downloaded,
                    total: total_size,
                    percentage,
                })
                .await;
        }
    }

    // 7. 確保寫入完成
    file.flush().map_err(|e| UpdateError::Io(e.to_string()))?;
    drop(file);

    if downloaded != expected_size {
        let _ = std::fs::remove_file(&file_path);
        return Err(UpdateError::Download("更新檔大小與伺服器列出的不符".into()));
    }

    // 8. 驗證校驗碼。沒有雜湊就不接受，不再略過。
    let expected_hash = version_info.get_sha256().ok_or(UpdateError::ChecksumMismatch)?;
    if !verify_file_checksum(&file_path, expected_hash)? {
        // 刪除損壞的檔案
        let _ = std::fs::remove_file(&file_path);
        return Err(UpdateError::ChecksumMismatch);
    }

    // 9. 驗證發行者簽章：伺服器給的雜湊只能證明檔案與伺服器所列一致。
    if let Err(error) = publisher_signed(&file_path, version_info) {
        let _ = std::fs::remove_file(&file_path);
        return Err(error);
    }

    Ok(DownloadResult {
        file_path,
        file_size: downloaded,
    })
}

/// 更新檔必須帶有發行者為這個平台、這個版本所做的簽章（見 update_signature.rs）。
fn publisher_signed(file_path: &PathBuf, version_info: &VersionInfo) -> Result<(), UpdateError> {
    crate::update_signature::verify_package(file_path, super::current_platform(), &version_info.latest_version)
        .map_err(|error| UpdateError::Download(format!("更新檔未通過發行者簽章驗證，已拒絕: {error}")))
}

/// 驗證檔案 SHA256 校驗碼
pub fn verify_file_checksum(file_path: &PathBuf, expected_hash: &str) -> Result<bool, UpdateError> {
    let file = std::fs::File::open(file_path).map_err(|e| UpdateError::Io(e.to_string()))?;

    let mut reader = std::io::BufReader::new(file);
    let mut hasher = Sha256::new();

    std::io::copy(&mut reader, &mut hasher).map_err(|e| UpdateError::Io(e.to_string()))?;

    let result = hasher.finalize();
    let actual_hash = format!("{:x}", result);

    // 比較（不區分大小寫）
    Ok(actual_hash.eq_ignore_ascii_case(expected_hash))
}

/// 格式化檔案大小為人類可讀格式
pub fn format_file_size(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = KB * 1024;
    const GB: u64 = MB * 1024;

    if bytes >= GB {
        format!("{:.2} GB", bytes as f64 / GB as f64)
    } else if bytes >= MB {
        format!("{:.2} MB", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{:.2} KB", bytes as f64 / KB as f64)
    } else {
        format!("{} bytes", bytes)
    }
}

/// 格式化下載速度
#[allow(dead_code)]
pub fn format_speed(bytes_per_second: f64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;

    if bytes_per_second >= MB {
        format!("{:.2} MB/s", bytes_per_second / MB)
    } else if bytes_per_second >= KB {
        format!("{:.2} KB/s", bytes_per_second / KB)
    } else {
        format!("{:.0} B/s", bytes_per_second)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const API: &str = "https://eis.feiling.com.tw";

    #[test]
    fn a_listed_https_package_within_the_limit_is_accepted() {
        assert_eq!(checked_download("https://eis.feiling.com.tw/files/client-versions/0.7.38/a.zip", Some(39_720_182), API).unwrap(), 39_720_182);
        assert_eq!(checked_download("https://downloads.example.test/a.zip", Some(MAX_PACKAGE_BYTES), API).unwrap(), MAX_PACKAGE_BYTES);
    }

    #[test]
    fn plain_http_credentials_and_unparsable_addresses_are_refused() {
        assert!(checked_download("http://eis.feiling.com.tw/a.zip", Some(1), API).is_err());
        assert!(checked_download("https://user:secret@eis.feiling.com.tw/a.zip", Some(1), API).is_err());
        assert!(checked_download("https://user:secret@eis.feiling.com.tw/a.zip", Some(1), API).unwrap_err().to_string().contains("帳號密碼"));
        assert!(checked_download("http://eis.feiling.com.tw/a.zip", Some(1), API).unwrap_err().to_string().contains("不是 https"));
        assert!(checked_download("not a url", Some(1), API).is_err());
        // 開發建置的 API 位址本身是 http：只有同一個來源才放行。
        assert!(checked_download("http://127.0.0.1:8000/files/a.zip", Some(1), "http://127.0.0.1:8000").is_ok());
        assert!(checked_download("http://127.0.0.1:9000/files/a.zip", Some(1), "http://127.0.0.1:8000").is_err());
    }

    #[test]
    fn a_missing_zero_or_oversized_size_is_refused() {
        assert!(checked_download("https://eis.feiling.com.tw/a.zip", None, API).is_err());
        assert!(checked_download("https://eis.feiling.com.tw/a.zip", Some(0), API).is_err());
        assert!(checked_download("https://eis.feiling.com.tw/a.zip", Some(MAX_PACKAGE_BYTES + 1), API).is_err());
    }
}
