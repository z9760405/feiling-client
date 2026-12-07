//! Isolated legacy channel. Never fall back to the modern Windows feed.
use super::{UpdateError, VersionInfo};
use serde::Deserialize;

pub fn preview_enabled() -> bool { std::env::args().any(|s|s=="--private-preview") }

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    schema: u32,
    platform: String,
    architecture: String,
    pub release: VersionInfo,
}

pub fn http_client(seconds: u64) -> Result<reqwest::Client, UpdateError> {
    let mut builder = reqwest::Client::builder().timeout(std::time::Duration::from_secs(seconds))
        .redirect(reqwest::redirect::Policy::none());
    #[cfg(feature = "win7-lab")]
    if let Some(value) = option_env!("FEILING_WIN7_TEST_AUTHORIZATION") {
        let mut headers = reqwest::header::HeaderMap::new();
        let mut authorization = reqwest::header::HeaderValue::from_str(value)
            .map_err(|_| UpdateError::Network("Invalid test authorization".into()))?;
        authorization.set_sensitive(true);
        headers.insert(reqwest::header::AUTHORIZATION, authorization);
        builder = builder.default_headers(headers);
    }
    #[cfg(feature = "win7-lab")]
    if let Some(pem) = option_env!("FEILING_WIN7_TEST_CA_PEM") {
        // The lab CA and DNS mapping apply only to this HTTP client, not the OS,
        // EIS login/MQTT, or release builds without this compile-time fixture.
        builder = builder.add_root_certificate(reqwest::Certificate::from_pem(pem.as_bytes())
            .map_err(|e| UpdateError::Network(e.to_string()))?)
            .resolve("win7-update.test", option_env!("FEILING_WIN7_TEST_ADDRESS").unwrap_or("127.0.0.1:18444").parse().unwrap()).no_proxy();
    }
    builder.build().map_err(|e| UpdateError::Network(e.to_string()))
}

pub fn validate(manifest: Manifest, feed: &str) -> Result<VersionInfo, UpdateError> {
    let invalid = || UpdateError::VersionParse("Invalid Windows 7 x64 update channel".into());
    let origin = reqwest::Url::parse(feed).map_err(|_| invalid())?;
    let info = manifest.release;
    let package = reqwest::Url::parse(info.download_url.windows.as_deref().ok_or_else(invalid)?).map_err(|_| invalid())?;
    let loopback_lab = cfg!(feature = "win7-lab") && origin.as_str() == "http://127.0.0.1:18087/windows7-x64.json";
    if manifest.schema != 1 || manifest.platform != "windows7" || manifest.architecture != "x86_64"
        || (!loopback_lab && origin.scheme() != "https")
        || package.origin() != origin.origin() || !package.username().is_empty() || package.password().is_some()
        || package.fragment().is_some() || package.query().is_some()
        || !allowed_package_path(&package, &info, feed)
        || info.download_url.macos.is_some() || info.download_url.linux.is_some()
        || !info.sha256.windows.as_ref().map(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())).unwrap_or(false)
        || info.file_size.as_ref().and_then(|s| s.windows).map(|n| n == 0 || n > 536_870_912).unwrap_or(true)
    { return Err(invalid()); }
    let latest=semver::Version::parse(&info.latest_version).map_err(|_| invalid())?;
    let minimum=semver::Version::parse(&info.minimum_version).map_err(|_| invalid())?;
    if minimum > latest { return Err(invalid()); }
    Ok(info)
}

fn allowed_package_path(url: &reqwest::Url, info: &VersionInfo, feed: &str) -> bool {
    let hash = info.sha256.windows.as_deref().unwrap_or("");
    let canonical = format!("/files/client-versions/windows7/x64/{}/{}.zip", info.latest_version, hash);
    if url.path() == canonical { return true; }
    let preview_feed = reqwest::Url::parse(feed).ok().is_some_and(|u| u.path()=="/api/client/win7-preview");
    if preview_feed && preview_download_path(url.path()) { return true; }
    // Preserve explicit old lab fixtures, never relax the EIS API channel.
    !feed.contains("/api/") && cfg!(feature="win7-lab") && url.path().starts_with("/windows7-x64/") && url.path().ends_with(".zip")
}

pub(super) fn preview_download_path(path: &str) -> bool {
    path.strip_prefix("/api/client/win7-preview/").and_then(|s|s.strip_suffix("/download"))
        .is_some_and(|s| uuid::Uuid::parse_str(s).is_ok())
}

pub fn request(url: reqwest::Url, seconds: u64) -> Result<reqwest::RequestBuilder, UpdateError> {
    let mut request = http_client(seconds)?.get(url.clone());
    if url.path()=="/api/client/win7-preview" || preview_download_path(url.path()) {
        let base=reqwest::Url::parse(crate::config::API_BASE_URL).map_err(|e|UpdateError::Network(e.to_string()))?;
        if url.scheme()!="https" || url.origin()!=base.origin() || !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some() {
            return Err(UpdateError::Network("Untrusted preview destination".into()));
        }
        let api=crate::api::API_CLIENT.get().ok_or_else(||UpdateError::Network("Login required for preview".into()))?;
        request=request.headers(api.win7_preview_headers());
    }
    Ok(request)
}

pub async fn fetch() -> Result<Option<VersionInfo>, UpdateError> {
    // An explicitly empty override disables updates; an absent override selects Win7 only.
    let default_feed=if preview_enabled() {
        format!("{}/api/client/win7-preview",crate::config::API_BASE_URL.trim_end_matches('/'))
    } else {
        format!("{}/api/client/version?platform=windows7&architecture=x64",crate::config::API_BASE_URL.trim_end_matches('/'))
    };
    #[cfg(feature = "win7-lab")]
    let feed = option_env!("FEILING_WIN7_FEED_URL").unwrap_or(&default_feed);
    #[cfg(not(feature = "win7-lab"))]
    let feed = default_feed.as_str();
    if feed.is_empty() { return Ok(None); }
    let url = reqwest::Url::parse(feed).map_err(|e| UpdateError::Network(e.to_string()))?;
    if url.scheme() != "https" && !(cfg!(feature = "win7-lab") && feed == "http://127.0.0.1:18087/windows7-x64.json") {
        return Err(UpdateError::Network("Win7 update source requires HTTPS".into()));
    }
    let mut response = request(url,20)?.send().await.map_err(|e| UpdateError::Network(e.to_string()))?;
    if response.status() == reqwest::StatusCode::NO_CONTENT { return Ok(None); }
    if response.status() != reqwest::StatusCode::OK { return Err(UpdateError::Network(format!("Win7 channel HTTP {}", response.status()))); }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| UpdateError::Network(e.to_string()))? {
        if bytes.len() + chunk.len() > 65536 { return Err(UpdateError::VersionParse("Manifest exceeds 64 KiB".into())); }
        bytes.extend_from_slice(&chunk);
    }
    let manifest = serde_json::from_slice(&bytes).map_err(|e| UpdateError::VersionParse(e.to_string()))?;
    validate(manifest, feed).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn manifest(url:&str) -> Manifest {
        serde_json::from_value(serde_json::json!({"schema":1,"platform":"windows7","architecture":"x86_64","release":{
            "latest_version":"1.2.3","minimum_version":"1.0.0","download_url":{"windows":url},"sha256":{"windows":"a".repeat(64)},
            "file_size":{"windows":1024},"release_notes":"","release_date":"2026-10-25T00:00:00Z","is_mandatory":false
        }})).unwrap()
    }
    #[test]
    fn eis_paths_are_channel_specific() {
        let feed="https://example.test/api/client/version?platform=windows7&architecture=x64";
        let url=format!("https://example.test/files/client-versions/windows7/x64/1.2.3/{}.zip","a".repeat(64));
        assert!(validate(manifest(&url),feed).is_ok());
        for invalid in [url.replace("windows7/x64","windows/x64"),url.replace("example.test","other.test"),format!("{url}?token=x"),"https://example.test/windows7-x64/test.zip".into()] {
            assert!(validate(manifest(&invalid),feed).is_err());
        }
        let preview="https://example.test/api/client/win7-preview/932d4e0d-5678-4f6e-9fc5-a988a907a82b/download";
        assert!(validate(manifest(preview),feed).is_err());
        assert!(validate(manifest(preview),"https://example.test/api/client/win7-preview").is_ok());
    }
}
