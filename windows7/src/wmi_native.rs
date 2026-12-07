//! Windows WMI 原生查詢模組
//!
//! 使用 `wmi` crate 直接查詢 WMI，取代 PowerShell 子進程呼叫
//! 避免 wmic/powershell 在某些機器上卡住或失敗

/// Normalize a hardware identifier and reject common OEM placeholders.
pub fn normalize_hardware_identifier(value: &str) -> Option<String> {
    let trimmed = value.trim().trim_matches('\0').trim();
    if trimmed.len() < 4 {
        return None;
    }

    let normalized = trimmed.to_ascii_lowercase();
    let placeholders = [
        "unknown",
        "default string",
        "to be filled by o.e.m.",
        "to be filled by oem",
        "system serial number",
        "base board serial number",
        "chassis serial number",
        "not applicable",
        "not specified",
        "no asset tag",
        "invalid",
        "none",
        "n/a",
    ];
    if placeholders.iter().any(|value| normalized == *value) {
        return None;
    }

    let compact: String = normalized
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .collect();
    if compact.is_empty()
        || compact.chars().all(|character| character == '0')
        || compact.chars().all(|character| character == 'f')
        || compact == "03000200040005000006000700080009"
        || compact.ends_with("00080009")
    {
        return None;
    }

    Some(trimmed.to_string())
}

#[cfg(target_os = "windows")]
pub mod queries {
    use serde::Deserialize;
    use std::cell::RefCell;
    use wmi::{COMLibrary, WMIConnection};

    // Only retain the COM initialization token. WMI interfaces must be released
    // before thread teardown: Windows can tear down COM before Rust TLS destructors.
    thread_local! {
        static COM_LIBRARY: RefCell<Option<COMLibrary>> = RefCell::new(None);
    }

    fn com_library() -> Option<COMLibrary> {
        COM_LIBRARY.with(|cell| {
            let mut com = cell.borrow_mut();
            if com.is_none() { *com = Some(COMLibrary::new().ok()?); }
            *com
        })
    }

    fn with_storage_connection<F, R>(f: F) -> Option<R>
    where
        F: FnOnce(&WMIConnection) -> Option<R>,
    {
        let conn = WMIConnection::with_namespace_path("ROOT\\Microsoft\\Windows\\Storage", com_library()?).ok()?;
        f(&conn)
    }

    fn with_connection<F, R>(f: F) -> Option<R>
    where
        F: FnOnce(&WMIConnection) -> Option<R>,
    {
        let conn = WMIConnection::new(com_library()?).ok()?;
        f(&conn)
    }

    #[cfg(feature = "win7-compat")]
    #[derive(Deserialize, Debug)]
    #[serde(rename_all = "PascalCase")]
    pub struct LegacyAdapter {
        pub index: u32,
        pub name: Option<String>,
        #[serde(rename = "NetConnectionID")]
        pub connection_name: Option<String>,
        #[serde(rename = "MACAddress")]
        pub mac: Option<String>,
        pub net_connection_status: Option<u16>,
        pub speed: Option<u64>,
        pub physical_adapter: Option<bool>,
        #[serde(rename = "AdapterTypeID")]
        pub adapter_type: Option<u16>,
    }

    #[cfg(feature = "win7-compat")]
    #[derive(Deserialize, Debug)]
    pub struct LegacyAdapterConfig {
        #[serde(rename = "Index")]
        pub index: u32,
        #[serde(rename = "IPAddress")]
        pub addresses: Option<Vec<String>>,
    }

    #[cfg(feature = "win7-compat")]
    pub fn legacy_network_adapters() -> Option<(Vec<LegacyAdapter>, Vec<LegacyAdapterConfig>)> {
        with_connection(|conn| {
            let adapters = conn.raw_query("SELECT Index,Name,NetConnectionID,MACAddress,NetConnectionStatus,Speed,PhysicalAdapter,AdapterTypeID FROM Win32_NetworkAdapter").ok()?;
            let configs = conn.raw_query("SELECT Index,IPAddress FROM Win32_NetworkAdapterConfiguration WHERE IPEnabled=True").ok()?;
            Some((adapters, configs))
        })
    }

    // ─── WMI 結構 ────────────────────────

    #[derive(Deserialize, Debug)]
    #[serde(rename = "Win32_Processor")]
    #[serde(rename_all = "PascalCase")]
    #[allow(dead_code)]
    pub struct Processor {
        pub processor_id: Option<String>,
        pub name: Option<String>,
    }

    #[derive(Deserialize, Debug)]
    #[serde(rename = "Win32_BaseBoard")]
    #[serde(rename_all = "PascalCase")]
    pub struct BaseBoard {
        pub manufacturer: Option<String>,
        pub product: Option<String>,
        pub serial_number: Option<String>,
    }

    #[derive(Deserialize, Debug)]
    #[serde(rename = "Win32_ComputerSystemProduct")]
    #[serde(rename_all = "PascalCase")]
    #[allow(dead_code)]
    pub struct ComputerSystemProduct {
        #[serde(rename = "UUID")]
        pub uuid: Option<String>,
        pub identifying_number: Option<String>,
    }

    #[derive(Deserialize, Debug)]
    #[serde(rename = "Win32_BIOS")]
    #[serde(rename_all = "PascalCase")]
    pub struct Bios {
        pub serial_number: Option<String>,
    }

    #[derive(Deserialize, Debug)]
    #[serde(rename = "Win32_VideoController")]
    #[serde(rename_all = "PascalCase")]
    pub struct VideoController {
        pub name: Option<String>,
    }

    #[derive(Deserialize, Debug)]
    #[serde(rename = "Win32_DiskDrive")]
    #[serde(rename_all = "PascalCase")]
    #[allow(dead_code)]
    pub struct DiskDrive {
        pub index: Option<u32>,
        pub model: Option<String>,
        pub media_type: Option<String>,
        pub interface_type: Option<String>,
        pub size: Option<u64>,
        pub status: Option<String>,
        pub serial_number: Option<String>,
    }

    #[derive(Deserialize, Debug)]
    #[serde(rename = "MSFT_PhysicalDisk")]
    #[serde(rename_all = "PascalCase")]
    struct PhysicalDiskHealth {
        #[serde(rename = "__Path")]
        path: String,
        device_id: String,
        serial_number: Option<String>,
        health_status: u16,
        operational_status: Vec<u16>,
    }

    #[derive(Deserialize, Debug)]
    #[serde(rename = "MSFT_StorageReliabilityCounter")]
    #[serde(rename_all = "PascalCase")]
    struct StorageReliabilityCounter {
        device_id: String,
        temperature: Option<u8>,
        power_on_hours: Option<u16>,
        start_stop_cycle_count: Option<u32>,
        wear: Option<u8>,
        read_errors_uncorrected: Option<u64>,
        write_errors_uncorrected: Option<u64>,
    }

    #[derive(Deserialize, Debug)]
    #[serde(rename = "MSFT_PhysicalDiskToStorageReliabilityCounter")]
    struct PhysicalDiskToStorageReliabilityCounter {}

    #[derive(Debug, Clone)]
    pub struct WindowsStorageHealth {
        pub health_status: u16,
        pub operational_status: Vec<u16>,
        pub temperature_c: Option<u16>,
        pub power_on_hours: Option<u64>,
        pub power_cycle_count: Option<u64>,
        pub wear: Option<u8>,
        pub uncorrected_errors: u64,
        pub read_errors_uncorrected: Option<u64>,
        pub write_errors_uncorrected: Option<u64>,
    }

    #[derive(Deserialize, Debug)]
    #[serde(rename = "Win32_DiskDriveToDiskPartition")]
    #[serde(rename_all = "PascalCase")]
    pub struct DiskDriveToPartition {
        pub antecedent: Option<String>,
        pub dependent: Option<String>,
    }

    #[derive(Deserialize, Debug)]
    #[serde(rename = "Win32_LogicalDiskToPartition")]
    #[serde(rename_all = "PascalCase")]
    pub struct LogicalDiskToPartition {
        pub antecedent: Option<String>,
        pub dependent: Option<String>,
    }

    #[derive(Deserialize, Debug)]
    #[serde(rename = "Win32_PhysicalMemoryArray")]
    #[serde(rename_all = "PascalCase")]
    pub struct PhysicalMemoryArray {
        pub memory_devices: Option<u32>,
    }

    #[derive(Deserialize, Debug)]
    #[serde(rename = "Win32_PhysicalMemory")]
    #[serde(rename_all = "PascalCase")]
    pub struct PhysicalMemory {
        pub device_locator: Option<String>,
        pub capacity: Option<u64>,
        pub speed: Option<u32>,
        pub manufacturer: Option<String>,
        pub part_number: Option<String>,
        pub serial_number: Option<String>,
        #[serde(rename = "SMBIOSMemoryType")]
        pub smbios_memory_type: Option<u32>,
    }

    // ─── 查詢函數 ────────────────────────

    /// 取得 CPU ProcessorId
    pub fn get_processor_id() -> Option<String> {
        with_connection(|conn| {
            let results: Vec<Processor> = conn
                .raw_query("SELECT ProcessorId FROM Win32_Processor")
                .ok()?;
            results
                .first()
                .and_then(|p| p.processor_id.clone())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
    }

    /// 取得 SMBIOS 系統 UUID（每台實體機器唯一，不像 ProcessorId 會同型號重複）
    ///
    /// 會過濾掉 OEM 佔位值（全 0 / 全 F）。
    pub fn get_system_uuid() -> Option<String> {
        with_connection(|conn| {
            let results: Vec<ComputerSystemProduct> = conn
                .raw_query("SELECT UUID, IdentifyingNumber FROM Win32_ComputerSystemProduct")
                .ok()?;
            results
                .first()
                .and_then(|p| p.uuid.clone())
                .and_then(|value| super::normalize_hardware_identifier(&value))
                .filter(|value| !is_placeholder_uuid(value))
        })
    }

    pub fn get_system_product_serial() -> Option<String> {
        with_connection(|conn| {
            let results: Vec<ComputerSystemProduct> = conn
                .raw_query("SELECT UUID, IdentifyingNumber FROM Win32_ComputerSystemProduct")
                .ok()?;
            results
                .first()
                .and_then(|product| product.identifying_number.as_deref())
                .and_then(super::normalize_hardware_identifier)
        })
    }

    pub fn get_bios_serial() -> Option<String> {
        with_connection(|conn| {
            let results: Vec<Bios> = conn.raw_query("SELECT SerialNumber FROM Win32_BIOS").ok()?;
            results
                .first()
                .and_then(|bios| bios.serial_number.as_deref())
                .and_then(super::normalize_hardware_identifier)
        })
    }

    pub fn get_machine_guid() -> Option<String> {
        use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ};
        use winreg::RegKey;

        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        let key = hklm
            .open_subkey_with_flags(r"SOFTWARE\Microsoft\Cryptography", KEY_READ)
            .ok()?;
        let value: String = key.get_value("MachineGuid").ok()?;
        super::normalize_hardware_identifier(&value)
    }

    /// 判斷是否為無效 / 佔位 UUID
    fn is_placeholder_uuid(s: &str) -> bool {
        let t = s.trim();
        if t.is_empty() {
            return true;
        }
        let stripped: String = t.chars().filter(|c| *c != '-').collect();
        let upper = stripped.to_ascii_uppercase();
        upper.is_empty()
            || upper.chars().all(|c| c == '0')
            || upper.chars().all(|c| c == 'F')
            || upper == "03000200040005000006000700080009" // 已知 AMI 佔位
    }

    /// 取得主機板資訊
    pub fn get_baseboard() -> Option<BaseBoard> {
        with_connection(|conn| {
            let results: Vec<BaseBoard> = conn
                .raw_query("SELECT Manufacturer, Product, SerialNumber FROM Win32_BaseBoard")
                .ok()?;
            results.into_iter().next()
        })
    }

    /// 取得顯示卡名稱（多張用 " / " 連接）
    pub fn get_video_controllers() -> Option<String> {
        with_connection(|conn| {
            let results: Vec<VideoController> = conn
                .raw_query("SELECT Name FROM Win32_VideoController")
                .ok()?;
            let names: Vec<String> = results
                .iter()
                .filter_map(|v| v.name.clone())
                .filter(|s| !s.is_empty())
                .collect();
            if names.is_empty() {
                None
            } else {
                Some(names.join(" / "))
            }
        })
    }

    /// 取得所有物理磁碟
    pub fn get_disk_drives() -> Vec<DiskDrive> {
        with_connection(|conn| {
            Some(conn.raw_query("SELECT Index, Model, MediaType, InterfaceType, Size, Status, SerialNumber FROM Win32_DiskDrive")
                .unwrap_or_default())
        })
        .unwrap_or_default()
    }

    /// Query the Windows Storage provider. It supports modern NVMe devices where
    /// the legacy MSStorageDriver SMART provider is commonly unavailable.
    pub fn get_storage_health(_drive_index: u32, expected_serial: &str) -> Option<WindowsStorageHealth> {
        with_storage_connection(|conn| {
            let physical_disks: Vec<PhysicalDiskHealth> = conn
                .raw_query(
                    "SELECT __Path, DeviceId, SerialNumber, HealthStatus, OperationalStatus FROM MSFT_PhysicalDisk",
                )
                .ok()?;
            let normalize=|serial: &str| serial.chars().filter(|c| !c.is_ascii_whitespace()).collect::<String>().to_ascii_uppercase();
            let serial=normalize(expected_serial);
            if serial.is_empty() { return None; }
            let mut matches=physical_disks.into_iter().filter(|disk|
                disk.serial_number.as_deref().is_some_and(|candidate| normalize(candidate)==serial));
            let disk=matches.next()?;
            if matches.next().is_some() { return None; }

            let counters: Vec<StorageReliabilityCounter> = conn
                .associators::<StorageReliabilityCounter, PhysicalDiskToStorageReliabilityCounter>(
                    &disk.path,
                )
                .unwrap_or_default();
            let counter = counters
                .into_iter()
                .find(|counter| counter.device_id == disk.device_id);

            Some(WindowsStorageHealth {
                health_status: disk.health_status,
                operational_status: disk.operational_status,
                temperature_c: counter
                    .as_ref()
                    .and_then(|value| value.temperature.map(u16::from)),
                power_on_hours: counter
                    .as_ref()
                    .and_then(|value| value.power_on_hours.map(u64::from)),
                power_cycle_count: counter
                    .as_ref()
                    .and_then(|value| value.start_stop_cycle_count.map(u64::from)),
                wear: counter.as_ref().and_then(|value| value.wear),
                read_errors_uncorrected: counter.as_ref().and_then(|value| value.read_errors_uncorrected),
                write_errors_uncorrected: counter.as_ref().and_then(|value| value.write_errors_uncorrected),
                uncorrected_errors: counter
                    .as_ref()
                    .map(|value| {
                        value.read_errors_uncorrected.unwrap_or(0)
                            .saturating_add(value.write_errors_uncorrected.unwrap_or(0))
                    })
                    .unwrap_or(0),
            })
        })
    }

    /// 取得 磁碟代號 → 物理磁碟 Index 映射
    /// 例如 'C' → 0, 'D' → 1
    pub fn get_drive_letter_to_disk_index() -> std::collections::HashMap<char, u32> {
        with_connection(|conn| {
            let dd_to_part: Vec<DiskDriveToPartition> = conn
                .raw_query("SELECT Antecedent, Dependent FROM Win32_DiskDriveToDiskPartition")
                .unwrap_or_default();

            let ld_to_part: Vec<LogicalDiskToPartition> = conn
                .raw_query("SELECT Antecedent, Dependent FROM Win32_LogicalDiskToPartition")
                .unwrap_or_default();

            let mut map = std::collections::HashMap::new();

            for ld in &ld_to_part {
                let partition_ref = match &ld.antecedent {
                    Some(s) => s.clone(),
                    None => continue,
                };
                let drive_letter = match &ld.dependent {
                    Some(s) => {
                        // 格式: \\...\Win32_LogicalDisk.DeviceID="C:"
                        s.chars()
                            .rev()
                            .find(|c| c.is_ascii_alphabetic())
                            .and_then(|c| {
                                if c.is_ascii_uppercase() {
                                    Some(c)
                                } else {
                                    Some(c.to_ascii_uppercase())
                                }
                            })
                    }
                    None => continue,
                };

                let drive_letter = match drive_letter {
                    Some(l) => l,
                    None => continue,
                };

                // 找對應的物理磁碟
                for dd in &dd_to_part {
                    let dd_partition = match &dd.dependent {
                        Some(s) => s,
                        None => continue,
                    };
                    // 比對 partition 路徑
                    if extract_partition_id(dd_partition) == extract_partition_id(&partition_ref) {
                        if let Some(antecedent) = &dd.antecedent {
                            // 格式: \\...\Win32_DiskDrive.DeviceID="\\\\.\\PHYSICALDRIVE0"
                            if let Some(idx) = extract_physical_drive_index(antecedent) {
                                map.insert(drive_letter, idx);
                            }
                        }
                    }
                }
            }

            Some(map)
        })
        .unwrap_or_default()
    }

    /// 取得記憶體陣列（總槽位數）
    pub fn get_memory_array() -> Option<PhysicalMemoryArray> {
        with_connection(|conn| {
            let results: Vec<PhysicalMemoryArray> = conn
                .raw_query("SELECT MemoryDevices FROM Win32_PhysicalMemoryArray")
                .ok()?;
            results.into_iter().next()
        })
    }

    /// 取得記憶體模組列表
    pub fn get_physical_memory() -> Vec<PhysicalMemory> {
        with_connection(|conn| {
            Some(conn.raw_query("SELECT DeviceLocator, Capacity, Speed, Manufacturer, PartNumber, SerialNumber, SMBIOSMemoryType FROM Win32_PhysicalMemory")
                .unwrap_or_default())
        })
        .unwrap_or_default()
    }

    // ─── 輔助函數 ────────────────────────

    /// 從 WMI 路徑中提取 Partition 識別碼
    fn extract_partition_id(path: &str) -> String {
        // 格式: \\SERVER\root\cimv2:Win32_DiskPartition.DeviceID="Disk #0, Partition #1"
        if let Some(start) = path.find("DeviceID=") {
            path[start..].to_string()
        } else {
            path.to_string()
        }
    }

    /// 從 WMI 路徑中提取物理磁碟 Index
    fn extract_physical_drive_index(path: &str) -> Option<u32> {
        // 格式: ...PHYSICALDRIVE0" 或 ...PhysicalDrive0"
        let upper = path.to_uppercase();
        if let Some(pos) = upper.rfind("PHYSICALDRIVE") {
            let after = &path[pos + "PHYSICALDRIVE".len()..];
            let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse().ok()
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::normalize_hardware_identifier;

    #[test]
    fn rejects_oem_placeholders() {
        for value in [
            "Unknown",
            "Default string",
            "To Be Filled By O.E.M.",
            "00000000-0000-0000-0000-000000000000",
            "03D502E0-045E-0589-4806-160700080009",
        ] {
            assert_eq!(normalize_hardware_identifier(value), None, "{value}");
        }
    }

    #[test]
    fn retains_real_hardware_identifiers() {
        assert_eq!(
            normalize_hardware_identifier(" a1b2c3d4-5e6f-4a7b-8c9d-0e1f2a3b4c5d "),
            Some("a1b2c3d4-5e6f-4a7b-8c9d-0e1f2a3b4c5d".to_string())
        );
    }
}
