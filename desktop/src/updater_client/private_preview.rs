//! Explicit, process-local opt-in. Never persist a private channel or relax TLS.
use super::{UpdateError, VersionInfo};

pub fn enabled() -> bool { std::env::args().any(|s| s == "--private-preview") }

fn trusted(url: &reqwest::Url, base: &reqwest::Url, feed: bool) -> bool {
    if base.scheme() != "https" || url.scheme() != "https" || url.origin() != base.origin()
        || !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
        return false;
    }
    if feed {
        url.path() == "/api/client/desktop-preview"
            && url.query() == Some(&format!("platform={}",super::current_platform()))
    } else {
        url.query().is_none() && url.path().strip_prefix("/api/client/desktop-preview/")
            .and_then(|p|p.strip_suffix("/download"))
            .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok_and(|u| u.to_string() == id))
    }
}

pub fn validate(info: &VersionInfo) -> Result<(),UpdateError> {
    let bad=||UpdateError::VersionParse("Invalid private preview manifest".into());
    let base=reqwest::Url::parse(crate::config::API_BASE_URL).map_err(|_|bad())?;
    let url=reqwest::Url::parse(info.get_download_url().ok_or_else(bad)?).map_err(|_|bad())?;
    let latest=semver::Version::parse(&info.latest_version).map_err(|_|bad())?;
    let minimum=semver::Version::parse(&info.minimum_version).map_err(|_|bad())?;
    let count=[&info.download_url.windows,&info.download_url.macos,&info.download_url.linux].iter().filter(|v|v.is_some()).count();
    if !trusted(&url,&base,false) || count!=1 || minimum>latest
        || info.get_sha256().is_none_or(|s|s.len()!=64 || !s.bytes().all(|b|b.is_ascii_hexdigit()))
        || info.get_file_size().is_none_or(|n|n==0 || n>128*1024*1024) {
        return Err(bad());
    }
    Ok(())
}

pub async fn request(url: &str, feed: bool) -> Result<reqwest::Response,UpdateError> {
    let bad=||UpdateError::Network("Private preview destination rejected".into());
    let base=reqwest::Url::parse(crate::config::API_BASE_URL).map_err(|_|bad())?;
    let url=reqwest::Url::parse(url).map_err(|_|bad())?;
    if !enabled() || !trusted(&url,&base,feed) { return Err(bad()); }
    let api=crate::api::API_CLIENT.get().ok_or_else(||UpdateError::Network("Private preview requires login".into()))?;
    if !api.is_logged_in(){return Err(UpdateError::Network("Private preview requires login".into()));}
    let client=reqwest::Client::builder().redirect(reqwest::redirect::Policy::none())
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(if feed {20}else{600}))
        .build().map_err(|_|UpdateError::Network("Cannot create preview client".into()))?;
    let response=client.get(url).headers(api.preview_headers()).send().await
        .map_err(|_|UpdateError::Network("Private preview request failed".into()))?;
    if response.status()!=reqwest::StatusCode::OK && !(feed && response.status()==reqwest::StatusCode::NO_CONTENT){
        return Err(UpdateError::Network(format!("Private preview HTTP {}",response.status())));
    }
    Ok(response)
}

pub async fn fetch() -> Result<Option<VersionInfo>,UpdateError> {
    let url=format!("{}/api/client/desktop-preview?platform={}",crate::config::API_BASE_URL.trim_end_matches('/'),super::current_platform());
    let mut response=request(&url,true).await?;
    if response.status()==reqwest::StatusCode::NO_CONTENT{return Ok(None);}
    let mut bytes=Vec::new();
    while let Some(chunk)=response.chunk().await.map_err(|_|UpdateError::Network("Preview manifest interrupted".into()))? {
        if chunk.len()>65536usize.saturating_sub(bytes.len()){return Err(UpdateError::VersionParse("Preview manifest exceeds 64 KiB".into()));}
        bytes.extend_from_slice(&chunk);
    }
    let info=serde_json::from_slice(&bytes).map_err(|_|UpdateError::VersionParse("Invalid preview JSON".into()))?;
    validate(&info)?;Ok(Some(info))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn manifest_requires_one_platform_valid_versions_hash_and_size() {
        let key=super::super::current_platform();
        let mut value=serde_json::json!({"latest_version":"0.7.36","minimum_version":"0.7.0",
          "download_url":{(key):format!("{}/api/client/desktop-preview/12345678-1234-4234-8234-123456789012/download",crate::config::API_BASE_URL)},
          "sha256":{(key):"a".repeat(64)},"file_size":{(key):100},
          "release_notes":"","release_date":"2026-10-27T00:00:00Z","is_mandatory":false});
        // Production builds use HTTPS; tests must supply the same compile-time origin.
        if !crate::config::API_BASE_URL.starts_with("https://") {return;}
        assert!(validate(&serde_json::from_value(value.clone()).unwrap()).is_ok());
        for (field,bad) in [("latest_version",serde_json::json!("../../escape")),("minimum_version",serde_json::json!("9.0.0")),
          ("sha256",serde_json::json!({(key):"no"})),("file_size",serde_json::json!({(key):0})),
          ("file_size",serde_json::json!({(key):134217729}))] {
            let mut v=value.clone();v[field]=bad;assert!(validate(&serde_json::from_value(v).unwrap()).is_err());
        }
        value["download_url"]["linux"]=serde_json::json!("https://example.test/file");
        assert!(validate(&serde_json::from_value(value).unwrap()).is_err());
    }
    #[test]
    fn credentials_only_target_exact_same_origin_preview_routes() {
        let base=reqwest::Url::parse("https://eis.example.test").unwrap();
        let path="/api/client/desktop-preview/12345678-1234-4234-8234-123456789012/download";
        assert!(trusted(&base.join(path).unwrap(),&base,false));
        for u in [format!("http://eis.example.test{path}"),format!("https://other.test{path}"),
            format!("https://eis.example.test:444{path}"),format!("https://user@eis.example.test{path}"),
            format!("https://eis.example.test{path}?secret=x"),format!("https://eis.example.test{path}#x"),
            "https://eis.example.test/files/test.zip".into(),"https://eis.example.test/api/client/desktop-preview/no-id/download".into()] {
            assert!(!trusted(&reqwest::Url::parse(&u).unwrap(),&base,false),"{u}");
        }
        let url=base.join(&format!("/api/client/desktop-preview?platform={}",super::super::current_platform())).unwrap();
        assert!(trusted(&url,&base,true));
        assert!(!trusted(&url,&base,false));
    }
}
