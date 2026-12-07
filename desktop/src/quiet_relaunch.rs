//! Keeps the main window closed when the Client comes back after an update it started on its own.
//!
//! The updater restarts the Client without `--hidden`, and the updater that does so is the one
//! already installed, so it cannot be told otherwise. Instead the Client leaves a note just before
//! it hands over to the updater for an automatic update; the next start reads the note and stays
//! in the tray. A manual update from the update page leaves no note, so the window returns.

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

/// An update and its restart finish within minutes; an older note is left over from something
/// that never completed and must not hide a window the user opened themself.
const VALID_FOR: Duration = Duration::from_secs(15 * 60);

fn note_path() -> PathBuf {
    crate::product_contract::local_data_dir()
        .join(crate::product_contract::STATE_DIR_NAME)
        .join(".relaunch_hidden")
}

/// Ask the next start to stay hidden.
pub fn request() {
    let path = note_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, b"automatic update");
}

/// Withdraw the request (the updater could not be started).
pub fn cancel() {
    let _ = std::fs::remove_file(note_path());
}

/// True once if a recent request is waiting; the note is removed either way.
pub fn take() -> bool {
    take_at(&note_path(), SystemTime::now())
}

fn take_at(path: &std::path::Path, now: SystemTime) -> bool {
    let Ok(written) = std::fs::metadata(path).and_then(|m| m.modified()) else {
        return false;
    };
    let _ = std::fs::remove_file(path);
    matches!(now.duration_since(written), Ok(age) if age <= VALID_FOR)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("feiling-quiet-relaunch-{}-{name}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        dir.join("note")
    }

    #[test]
    fn a_fresh_note_hides_one_start_only() {
        let path = scratch("fresh");
        std::fs::write(&path, b"x").unwrap();
        assert!(take_at(&path, SystemTime::now()));
        assert!(!path.exists());
        assert!(!take_at(&path, SystemTime::now()));
    }

    #[test]
    fn a_stale_note_is_removed_and_ignored() {
        let path = scratch("stale");
        std::fs::write(&path, b"x").unwrap();
        let later = SystemTime::now() + VALID_FOR + Duration::from_secs(60);
        assert!(!take_at(&path, later));
        assert!(!path.exists());
    }

    #[test]
    fn no_note_means_a_normal_start() {
        assert!(!take_at(&scratch("none"), SystemTime::now()));
    }
}
