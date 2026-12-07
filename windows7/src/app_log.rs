//! 輕量檔案日誌
//!
//! 客戶端指令/連線路徑先前完全沒有日誌，任何失敗（收集失敗、上傳失敗、
//! MQTT 斷線）在現場都不可見。這裡用標準庫寫一份滾動日誌到既有資料目錄，
//! 不引入新的 crate、不影響 updater。
//!
//! 檔案：<data_local_dir>/FeilingClient/logs/client.log
//! 超過 512KB 時輪替為 client.log.1（僅保留一份舊檔）。

use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

const MAX_BYTES: u64 = 512 * 1024;
static LOCK: Mutex<()> = Mutex::new(());

fn log_path() -> PathBuf {
    let dir =
        crate::product_contract::local_data_dir().join(crate::product_contract::LOGS_DIR_NAME);
    let _ = std::fs::create_dir_all(&dir);
    dir.join("client.log")
}

/// 寫一行日誌（含 UTC 時間戳）。失敗時靜默略過——日誌本身不該讓程式崩潰。
pub fn log(message: &str) {
    let _guard = LOCK.lock();
    let path = log_path();

    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.len() > MAX_BYTES {
            let _ = std::fs::rename(&path, path.with_extension("log.1"));
        }
    }

    let line = format!("{} {}\n", chrono::Utc::now().to_rfc3339(), message);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = f.write_all(line.as_bytes());
    }
}
