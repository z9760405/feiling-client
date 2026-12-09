//! Bounded Windows ZIP extraction into a new private directory, never the live target.
use std::{collections::BTreeMap, fs::{self, File, OpenOptions}, io::{self, Read}, path::Path};

#[derive(Clone, Copy)]
pub struct Limits { pub entries: usize, pub file_bytes: u64, pub total_bytes: u64 }
pub const WINDOWS_LIMITS: Limits = Limits { entries: 4096, file_bytes: 512 * 1024 * 1024, total_bytes: 1024 * 1024 * 1024 };

fn name(raw: &str, directory: bool) -> Result<String, String> {
    let path = if directory { raw.strip_suffix('/').unwrap_or(raw) } else { raw };
    if path.is_empty() || path.len() > 200 || !path.is_ascii() || path.contains('\\') {
        return Err("Unsupported archive path".into());
    }
    for part in path.split('/') {
        let stem = part.split('.').next().unwrap_or("").to_ascii_uppercase();
        if part.is_empty() || part == "." || part == ".." || part.ends_with('.') || part.ends_with(' ')
            || part.bytes().any(|b| b < 32 || b == 127 || b"<>:\"|?*".contains(&b))
            || matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CLOCK$")
            || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT"))
                && matches!(stem.as_bytes()[3], b'0'..=b'9')) {
            return Err("Unsafe Windows archive name".into());
        }
    }
    Ok(path.to_owned())
}

pub fn extract(zip_path: &Path, destination: &Path, limits: Limits) -> Result<(), String> {
    let input = File::open(zip_path).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(input).map_err(|e| e.to_string())?;
    if archive.is_empty() || archive.len() > limits.entries { return Err("Archive entry limit".into()); }
    let mut paths = Vec::new();
    let mut kinds = BTreeMap::new();
    let mut total = 0u64;
    for index in 0..archive.len() {
        let entry = archive.by_index(index).map_err(|e| e.to_string())?;
        let path = name(entry.name(), entry.is_dir())?;
        if let Some(mode) = entry.unix_mode() {
            let kind = mode & 0o170000;
            if kind != 0 && kind != if entry.is_dir() { 0o040000 } else { 0o100000 } {
                return Err("Archive links and special files are forbidden".into());
            }
        }
        if entry.is_dir() && entry.size() != 0 { return Err("Directory contains data".into()); }
        if entry.size() > limits.file_bytes { return Err("Archive file size limit".into()); }
        total = total.checked_add(entry.size()).ok_or("Archive size overflow")?;
        if total > limits.total_bytes { return Err("Archive total size limit".into()); }
        if kinds.insert(path.to_ascii_lowercase(), entry.is_dir()).is_some() { return Err("Duplicate archive path".into()); }
        paths.push(path);
    }
    for path in kinds.keys() {
        let mut parent = path.as_str();
        while let Some((head, _)) = parent.rsplit_once('/') {
            if kinds.get(head) == Some(&false) { return Err("Archive file/directory collision".into()); }
            parent = head;
        }
    }
    // create_dir refuses an existing stage, including a symlink. Callers use an
    // OS-created private TempDir so archive entries cannot target existing files.
    fs::create_dir(destination).map_err(|e| e.to_string())?;
    let result = (|| {
        let mut written = 0u64;
        for (index, path) in paths.iter().enumerate() {
            let mut entry = archive.by_index(index).map_err(|e| e.to_string())?;
            let output = destination.join(path);
            if entry.is_dir() { fs::create_dir_all(&output).map_err(|e| e.to_string())?; continue; }
            fs::create_dir_all(output.parent().ok_or("Missing parent")?).map_err(|e| e.to_string())?;
            let mut file = OpenOptions::new().write(true).create_new(true).open(output).map_err(|e| e.to_string())?;
            let size = entry.size();
            let count = io::copy(&mut (&mut entry).take(size.saturating_add(1)), &mut file).map_err(|e| e.to_string())?;
            if count != size { return Err("Archive expanded size mismatch".into()); }
            written = written.checked_add(count).ok_or("Expanded size overflow")?;
            if written > limits.total_bytes { return Err("Expanded archive exceeds limit".into()); }
            file.sync_all().map_err(|e| e.to_string())?;
        }
        Ok(())
    })();
    if result.is_err() { let _ = fs::remove_dir_all(destination); }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    fn package(entries: &[(&str, &[u8])]) -> (tempfile::TempDir, std::path::PathBuf) {
        let root = tempfile::tempdir().unwrap(); let path = root.path().join("test.zip");
        let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
        for (name, bytes) in entries {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap(); (root, path)
    }
    #[test] fn valid_assets_and_executables() {
        let (d,z) = package(&[("FeilingClient.exe", b"client"), ("assets/logo.png", b"png")]);
        let stage=d.path().join("stage"); extract(&z,&stage,WINDOWS_LIMITS).unwrap();
        assert_eq!(fs::read(stage.join("assets/logo.png")).unwrap(),b"png");
    }
    #[test] fn unsafe_names_fail_before_stage_creation() {
        for path in ["../evil", "/evil", "C:/evil", "a\\b", "a/../evil", "a//b", "a/./b", "x:stream", "NUL.txt", "COM1.exe", "a. ", "a.", "a ", "a/PRN", "a\u{1}b"] {
            let (d,z)=package(&[(path,b"x")]);let stage=d.path().join("stage");
            assert!(extract(&z,&stage,WINDOWS_LIMITS).is_err(),"{path}"); assert!(!stage.exists());
        }
    }
    #[test] fn case_collision_and_parent_file_rejected() {
        for entries in [vec![("A.exe",b"x".as_slice()),("a.exe",b"y".as_slice())], vec![("assets",b"x".as_slice()),("assets/x",b"y".as_slice())]] {
            let(d,z)=package(&entries);assert!(extract(&z,&d.path().join("stage"),WINDOWS_LIMITS).is_err());
        }
    }
    #[test] fn declared_limits_precede_writes() {
        let(d,z)=package(&[("a",b"1234"),("b",b"5678")]);
        for limits in [Limits{entries:1,..WINDOWS_LIMITS},Limits{file_bytes:3,..WINDOWS_LIMITS},Limits{total_bytes:7,..WINDOWS_LIMITS}] {
            let stage=d.path().join("stage");assert!(extract(&z,&stage,limits).is_err());assert!(!stage.exists());
        }
    }
    #[test] fn existing_destination_never_removed() {
        let(d,z)=package(&[("a",b"x")]);let stage=d.path().join("stage");fs::create_dir(&stage).unwrap();fs::write(stage.join("keep"),b"old").unwrap();
        assert!(extract(&z,&stage,WINDOWS_LIMITS).is_err());assert_eq!(fs::read(stage.join("keep")).unwrap(),b"old");
    }
    #[test] fn truncated_zip_rejected() {
        let(d,z)=package(&[("a",b"x")]);let mut bytes=fs::read(&z).unwrap();bytes.truncate(bytes.len()/2);fs::write(&z,bytes).unwrap();
        assert!(extract(&z,&d.path().join("stage"),WINDOWS_LIMITS).is_err());
    }
    #[test] fn crc_failure_removes_only_private_stage() {
        let d=tempfile::tempdir().unwrap();let z=d.path().join("bad.zip");
        let mut zip=zip::ZipWriter::new(File::create(&z).unwrap());
        zip.start_file("file",zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored)).unwrap();
        zip.write_all(b"unique-payload-for-crc").unwrap();zip.finish().unwrap();
        let payload=b"unique-payload-for-crc";
        let mut data=fs::read(&z).unwrap();let offset=data.windows(payload.len()).position(|v|v==payload).unwrap();data[offset]^=1;fs::write(&z,data).unwrap();
        let live=d.path().join("live");fs::write(&live,b"unchanged").unwrap();
        let stage=d.path().join("stage");assert!(extract(&z,&stage,WINDOWS_LIMITS).is_err());
        assert!(!stage.exists());assert_eq!(fs::read(live).unwrap(),b"unchanged");
    }
    #[test] fn symlink_entry_rejected() {
        let d=tempfile::tempdir().unwrap();let z=d.path().join("test.zip");let mut zip=zip::ZipWriter::new(File::create(&z).unwrap());
        zip.add_symlink("link","../outside",zip::write::SimpleFileOptions::default()).unwrap();zip.finish().unwrap();
        assert!(extract(&z,&d.path().join("stage"),WINDOWS_LIMITS).is_err());
    }
}
