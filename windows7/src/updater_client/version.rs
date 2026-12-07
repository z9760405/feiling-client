//! 版本檢查模組
//!
//! 負責向後端 API 查詢最新版本，並比較是否需要更新

use super::{current_platform, current_version, UpdateError, VersionInfo};
use semver::Version;

use crate::config::API_BASE_URL;

/// 檢查是否有可用更新
pub async fn check_for_updates() -> Result<Option<VersionInfo>, UpdateError> {
    #[cfg(all(windows, feature = "win7-compat"))]
    {
        #[cfg(feature = "win7-lab")]
        if std::env::var("COMPUTERNAME").unwrap_or_default().to_uppercase() != "USER-PC" {
            return Err(UpdateError::Network("Wrong acceptance guest".into()));
        }
        return match super::win7_channel::fetch().await? {
            Some(info) => evaluate_update(info, current_version()),
            None => Ok(None),
        };
    }
    // 1. 獲取遠端版本資訊
    let version_info = fetch_version_info().await?;

    evaluate_update(version_info, current_version())
}

fn evaluate_update(
    version_info: VersionInfo,
    installed_version: &str,
) -> Result<Option<VersionInfo>, UpdateError> {
    // A release without an artifact for this OS is not an available update.
    if version_info.get_download_url().is_none()
        || version_info.get_sha256().is_none()
        || version_info.get_file_size().is_none()
    {
        return Ok(None);
    }

    // 2. 比較版本
    let current = parse_version(installed_version)?;
    let latest = parse_version(&version_info.latest_version)?;

    if latest > current {
        // 檢查是否為強制更新
        let minimum = parse_version(&version_info.minimum_version)?;
        let mut info = version_info;
        info.is_mandatory = current < minimum;
        Ok(Some(info))
    } else {
        Ok(None)
    }
}

/// 從後端 API 獲取版本資訊
pub async fn fetch_version_info() -> Result<VersionInfo, UpdateError> {
    let url = format!(
        "{}/api/client/version?platform={}",
        API_BASE_URL,
        current_platform()
    );

    let response = reqwest::get(&url)
        .await
        .map_err(|e| UpdateError::Network(e.to_string()))?;

    if !response.status().is_success() {
        return Err(UpdateError::Network(format!("HTTP {}", response.status())));
    }

    let version_info: VersionInfo = response
        .json()
        .await
        .map_err(|e| UpdateError::VersionParse(e.to_string()))?;

    Ok(version_info)
}

/// 解析版本號字串
fn parse_version(version_str: &str) -> Result<Version, UpdateError> {
    // 移除可能的 'v' 前綴
    let clean_version = version_str.trim_start_matches('v');

    Version::parse(clean_version).map_err(|e| UpdateError::VersionParse(e.to_string()))
}

/// 比較兩個版本
/// 返回: -1 (v1 < v2), 0 (v1 == v2), 1 (v1 > v2)
#[allow(dead_code)]
pub fn compare_versions(v1: &str, v2: &str) -> Result<i32, UpdateError> {
    let ver1 = parse_version(v1)?;
    let ver2 = parse_version(v2)?;

    Ok(match ver1.cmp(&ver2) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    })
}

/// 檢查當前版本是否低於最低要求版本
#[allow(dead_code)]
pub fn is_below_minimum(current: &str, minimum: &str) -> Result<bool, UpdateError> {
    let current_ver = parse_version(current)?;
    let minimum_ver = parse_version(minimum)?;
    Ok(current_ver < minimum_ver)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updater_client::{DownloadUrls, FileSizes, Sha256Checksums};

    fn version_info_with_current_platform_artifact(include_artifact: bool) -> VersionInfo {
        let mut download_url = DownloadUrls {
            windows: None,
            macos: None,
            linux: None,
        };
        let mut sha256 = Sha256Checksums {
            windows: None,
            macos: None,
            linux: None,
        };
        let mut file_size = FileSizes {
            windows: None,
            macos: None,
            linux: None,
        };
        if include_artifact {
            #[cfg(target_os = "windows")]
            {
                download_url.windows = Some("https://example.test/update.zip".into());
                sha256.windows = Some("a".repeat(64));
                file_size.windows = Some(1);
            }
            #[cfg(target_os = "macos")]
            {
                download_url.macos = Some("https://example.test/update.tar.gz".into());
                sha256.macos = Some("a".repeat(64));
                file_size.macos = Some(1);
            }
            #[cfg(target_os = "linux")]
            {
                download_url.linux = Some("https://example.test/update.tar.gz".into());
                sha256.linux = Some("a".repeat(64));
                file_size.linux = Some(1);
            }
        }
        VersionInfo {
            latest_version: "9.0.0".into(),
            minimum_version: "0.1.0".into(),
            download_url,
            sha256,
            release_notes: String::new(),
            release_date: "2026-08-03T00:00:00Z".into(),
            is_mandatory: false,
            file_size: Some(file_size),
        }
    }

    #[test]
    fn test_parse_version() {
        assert!(parse_version("1.0.0").is_ok());
        assert!(parse_version("v1.0.0").is_ok());
        assert!(parse_version("1.2.3").is_ok());
        assert!(parse_version("0.1.0").is_ok());
    }

    #[test]
    fn test_compare_versions() {
        assert_eq!(compare_versions("1.0.0", "1.0.0").unwrap(), 0);
        assert_eq!(compare_versions("1.0.0", "1.0.1").unwrap(), -1);
        assert_eq!(compare_versions("1.1.0", "1.0.0").unwrap(), 1);
        assert_eq!(compare_versions("2.0.0", "1.9.9").unwrap(), 1);
    }

    #[test]
    fn test_is_below_minimum() {
        assert!(is_below_minimum("0.9.0", "1.0.0").unwrap());
        assert!(!is_below_minimum("1.0.0", "1.0.0").unwrap());
        assert!(!is_below_minimum("1.1.0", "1.0.0").unwrap());
    }

    #[test]
    fn newer_version_without_current_platform_artifact_is_not_an_update() {
        let info = version_info_with_current_platform_artifact(false);
        assert!(evaluate_update(info, "1.0.0").unwrap().is_none());
    }

    #[test]
    fn newer_version_with_current_platform_artifact_is_an_update() {
        let info = version_info_with_current_platform_artifact(true);
        assert!(evaluate_update(info, "1.0.0").unwrap().is_some());
    }
}
