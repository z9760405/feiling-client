//! 磁碟健康偵測模組
//!
//! 在 Windows 上透過 IOCTL 直接讀取 SMART 數據（與 CrystalDiskInfo 同原理）
//! macOS/Linux 使用各自的原生方法

/// 磁碟健康摘要
#[derive(Debug, Clone, Default)]
#[allow(dead_code)]
pub struct DiskHealthSummary {
    pub diagnostics: serde_json::Value,
    /// 健康狀態文字（正常 / 注意 / 異常 / 不支援）
    pub status: String,
    /// 溫度（攝氏度），None 表示無法讀取
    pub temperature_c: Option<u16>,
    /// 累計通電時數
    pub power_on_hours: Option<u64>,
    /// 通電次數
    pub power_cycle_count: Option<u64>,
}

pub fn smart_status_label(status: &str) -> &str {
    match status.trim().to_lowercase().as_str() {
        "正常" | "良好" | "healthy" | "normal" | "ok" | "passed"
        | "注意" | "警告" | "warning" | "預測故障" | "故障" | "異常"
        | "critical" | "failing" | "failed" | "degraded" | "pred fail" => status,
        _ => "健康狀態無法取得",
    }
}

#[cfg(test)]
mod display_tests {
    #[test]
    fn unavailable_health_is_not_a_fault_label() {
        for status in ["不支援", "未知", "Not Supported", "unavailable", ""] {
            assert_eq!(super::smart_status_label(status), "健康狀態無法取得");
        }
        assert_eq!(super::smart_status_label("正常"), "正常");
        assert_eq!(super::smart_status_label("故障"), "故障");
    }
}

fn storage_health_status(
    health_status: u16,
    operational_status: &[u16],
    wear: Option<u8>,
    uncorrected_errors: u64,
) -> String {
    if health_status == 2
        || operational_status
            .iter()
            .any(|status| matches!(status, 6 | 7))
    {
        "異常".to_string()
    } else if health_status == 1
        || operational_status
            .iter()
            .any(|status| matches!(status, 3 | 4 | 5 | 12 | 13 | 14 | 16))
        || wear.is_some_and(|value| value >= 90)
        || uncorrected_errors > 0
    {
        "注意".to_string()
    } else if health_status == 0 {
        "正常".to_string()
    } else {
        "未知".to_string()
    }
}

fn diagnostics(source: &str, reasons: Vec<&str>) -> serde_json::Value {
    serde_json::json!({"schema_version":1,"source":source,
        "observed_at":chrono::Utc::now().to_rfc3339(),"reason_codes":reasons})
}

fn ata_failure_without_attributes() -> DiskHealthSummary {
    let mut detail=diagnostics("ata_smart",vec!["ata_smart_failed","smart_read_unavailable"]);
    detail["ata_overall_passed"]=serde_json::json!(false);
    DiskHealthSummary {status:"異常".into(),diagnostics:detail,..Default::default()}
}

fn parse_ata_health(data: &[u8], thresholds: Option<&[u8]>, overall: Option<bool>, model: &str) -> Option<DiskHealthSummary> {
    let valid = |page: &[u8]| page.len() >= 512 && page[..2] != [0,0]
        && page[..512].iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte)) == 0;
    if !valid(data) {
        return if overall==Some(false) {
            Some(ata_failure_without_attributes())
        } else { None };
    }
    let thresholds = thresholds.filter(|page| valid(page));
    let mut result = DiskHealthSummary::default();
    let mut attrs = Vec::new();
    let mut reasons = Vec::new();
    let mx500=model.to_ascii_uppercase().contains("MX500SSD");
    let mut vendor_pending_ecc=false;
    let mut wear_percent=None;
    if overall == Some(false) { reasons.push("ata_smart_failed"); }
    for i in 0..30 {
        let offset = 2+i*12;
        let attr = &data[offset..offset+12];
        let id = attr[0];
        if id == 0 { continue; }
        let raw = u64::from_le_bytes([attr[5],attr[6],attr[7],attr[8],attr[9],attr[10],0,0]);
        let threshold = thresholds.and_then(|page| (0..30).map(|j| 2+j*12)
            .find(|off| page[*off] == id).map(|off| page[off+1]));
        // Worst is historical, not the manufacturer's failure threshold.
        if threshold.is_some_and(|limit| limit>0 && attr[3]<=limit) {
            reasons.push("ata_attribute_threshold");
        }
        match id {
            5 if raw>0 => reasons.push("ata_reallocated_sectors"),
            // MX500 ID197 is pending ECC work, not the HDD pending-sector field.
            197 if raw>0 && mx500 => vendor_pending_ecc=true,
            197 if raw>0 => reasons.push("ata_pending_sectors"),
            198 if raw>0 => reasons.push("ata_uncorrectable_sectors"),
            202 if mx500 => {
                wear_percent=Some(raw.min(255) as u8);
                if raw>=90 { reasons.push("wear_limit_reached"); }
            },
            194 | 190 if attr[5]>0 && attr[5]<120 => result.temperature_c=Some(u16::from(attr[5])),
            9 => result.power_on_hours=Some(raw & 0xFFFF_FFFF),
            12 => result.power_cycle_count=Some(raw),
            _ => {}
        }
        attrs.push(serde_json::json!({"id":id,"current":attr[3],"worst":attr[4],"threshold":threshold,"raw":raw}));
    }
    if attrs.is_empty() { return if overall==Some(false) { Some(ata_failure_without_attributes()) } else { None }; }
    result.status = if overall==Some(false) { "異常" } else if !reasons.is_empty() { "注意" }
        else if overall==Some(true) { "正常" } else { "未知" }.into();
    if overall.is_none() { reasons.push("ata_health_unavailable"); }
    if vendor_pending_ecc { reasons.push("ata_vendor_pending_ecc"); }
    result.diagnostics=diagnostics("ata_smart",reasons);
    result.diagnostics["ata_overall_passed"]=serde_json::json!(overall);
    result.diagnostics["ata_attributes"]=serde_json::json!(attrs);
    if let Some(wear)=wear_percent { result.diagnostics["wear_percent"]=serde_json::json!(wear); }
    Some(result)
}

fn merge_health(mut primary: DiskHealthSummary, storage: DiskHealthSummary) -> DiskHealthSummary {
    if primary.diagnostics.is_null() { primary.diagnostics=storage.diagnostics.clone(); }
    let rank = |status: &str| match status { "異常"=>3,"注意"=>2,"正常"=>1,_=>0 };
    if rank(&storage.status)>rank(&primary.status) {
        if rank(&primary.status)==0 { primary.diagnostics["source"]=storage.diagnostics["source"].clone(); }
        primary.status=storage.status.clone();
    }
    let mut reasons=primary.diagnostics["reason_codes"].as_array().cloned().unwrap_or_default();
    for reason in storage.diagnostics["reason_codes"].as_array().into_iter().flatten() {
        if !reasons.contains(reason) { reasons.push(reason.clone()); }
    }
    primary.diagnostics["reason_codes"]=serde_json::json!(reasons);
    for key in ["windows_health_status","windows_operational_status","wear_percent","read_errors_uncorrected","write_errors_uncorrected","win32_disk_status"] {
        if let Some(value)=storage.diagnostics.get(key).filter(|v| !v.is_null()) {
            if key=="wear_percent" {
                let wear=primary.diagnostics[key].as_u64().unwrap_or(0).max(value.as_u64().unwrap_or(0));
                primary.diagnostics[key]=serde_json::json!(wear);
            } else { primary.diagnostics[key]=value.clone(); }
        }
    }
    primary.temperature_c=primary.temperature_c.or(storage.temperature_c);
    primary.power_on_hours=primary.power_on_hours.or(storage.power_on_hours);
    primary.power_cycle_count=primary.power_cycle_count.or(storage.power_cycle_count);
    primary
}

pub fn merge_win32_status(health: DiskHealthSummary, status: &str) -> DiskHealthSummary {
    let (condition,reason)=match status.trim().to_ascii_lowercase().as_str() {
        "pred fail"=>("異常","win32_predicted_failure"),
        "error"=>("異常","win32_disk_error"),
        "degraded"=>("注意","win32_disk_degraded"),
        _=>return health,
    };
    let mut detail=diagnostics("win32_disk",vec![reason]);
    detail["win32_disk_status"]=serde_json::json!(status.trim());
    merge_health(health,DiskHealthSummary {status:condition.into(),diagnostics:detail,..Default::default()})
}

fn nvme_health(critical: u8, used: u8, spare: u8, threshold: u8, media_errors: u128) -> (&'static str,Vec<&'static str>) {
    let mut reasons=Vec::new();
    if critical!=0 { reasons.push("nvme_critical_warning"); }
    if used>=90 { reasons.push("nvme_wear_limit"); }
    if threshold>0 && spare<threshold { reasons.push("nvme_spare_below_threshold"); }
    if media_errors>0 { reasons.push("nvme_media_errors"); }
    (if critical!=0 { "異常" } else if !reasons.is_empty() { "注意" } else { "正常" },reasons)
}

/// 根據物理磁碟編號取得 SMART 健康摘要
/// `drive_index`: 物理磁碟代號（0, 1, 2, ...），對應 \\.\PhysicalDrive0 等
pub fn get_disk_health(drive_index: u32, serial: &str, model: &str) -> DiskHealthSummary {
    #[cfg(target_os = "windows")]
    {
        windows_smart::get_health(drive_index, serial, model)
    }
    #[cfg(target_os = "macos")]
    {
        let _ = (drive_index, serial, model);
        DiskHealthSummary {
            status: "未知".to_string(),
            ..Default::default()
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = (drive_index, serial, model);
        DiskHealthSummary {
            status: "不支援".to_string(),
            ..Default::default()
        }
    }
}

// ─── Windows SMART IOCTL 實作 ─────────────────────────────────

#[cfg(target_os = "windows")]
mod windows_smart {
    use super::DiskHealthSummary;
    use std::mem;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::IO::DeviceIoControl;

    // ── CreateFileW 直接 FFI（避免 windows crate 的 Win32_Security feature gate）──
    const FILE_SHARE_READ: u32 = 0x0000_0001;
    const FILE_SHARE_WRITE: u32 = 0x0000_0002;
    const OPEN_EXISTING: u32 = 3;
    const INVALID_HANDLE_VALUE: isize = -1;
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateFileW(
            lpFileName: *const u16,
            dwDesiredAccess: u32,
            dwShareMode: u32,
            lpSecurityAttributes: *const std::ffi::c_void,
            dwCreationDisposition: u32,
            dwFlagsAndAttributes: u32,
            hTemplateFile: *const std::ffi::c_void,
        ) -> isize;
    }

    // ── SMART IOCTL 常數 ──
    const SMART_GET_VERSION: u32 = 0x0007_4080;
    const SMART_RCV_DRIVE_DATA: u32 = 0x0007_C088;
    const SMART_SEND_DRIVE_COMMAND: u32 = 0x0007_C084;
    const READ_ATTRIBUTES: u8 = 0xD0;
    const READ_THRESHOLDS: u8 = 0xD1;
    const RETURN_SMART_STATUS: u8 = 0xDA;
    const SMART_CMD: u8 = 0xB0;

    // NVMe
    const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
    const STORAGE_DEVICE_PROTOCOL_SPECIFIC_PROPERTY: u32 = 50;
    const PROTOCOL_TYPE_NVME: u32 = 3;
    const NVME_DATA_TYPE_LOG_PAGE: u32 = 2;
    const NVME_LOG_PAGE_HEALTH: u32 = 0x02;

    // 用於偵測 bus type
    const IOCTL_STORAGE_QUERY_PROPERTY_DEVICE: u32 = 0x002D_1400;

    // ── 結構定義 ──

    #[repr(C, packed)]
    #[allow(non_snake_case)]
    struct GETVERSIONINPARAMS {
        bVersion: u8,
        bRevision: u8,
        bReserved: u8,
        bIDEDeviceMap: u8,
        fCapabilities: u32,
        dwReserved: [u32; 4],
    }

    #[repr(C, packed)]
    #[allow(non_snake_case)]
    struct IDEREGS {
        bFeaturesReg: u8,
        bSectorCountReg: u8,
        bSectorNumberReg: u8,
        bCylLowReg: u8,
        bCylHighReg: u8,
        bDriveHeadReg: u8,
        bCommandReg: u8,
        bReserved: u8,
    }

    #[repr(C, packed)]
    #[allow(non_snake_case)]
    struct SENDCMDINPARAMS {
        cBufferSize: u32,
        irDriveRegs: IDEREGS,
        bDriveNumber: u8,
        bReserved: [u8; 3],
        dwReserved: [u32; 4],
        bBuffer: [u8; 1],
    }

    #[repr(C, packed)]
    #[allow(non_snake_case)]
    struct SENDCMDOUTPARAMS_HEADER {
        cBufferSize: u32,
        DriverStatus_bDriverError: u8,
        DriverStatus_bIDEError: u8,
        DriverStatus_bReserved: [u8; 2],
        DriverStatus_dwReserved: [u32; 2],
    }

    // NVMe SMART Log Page（512 bytes）
    // Ref: NVMe Spec 1.4+ Figure 197
    #[repr(C, packed)]
    #[allow(non_snake_case, dead_code)]
    struct NvmeSmartLog {
        critical_warning: u8,
        composite_temperature: [u8; 2], // Kelvin
        available_spare: u8,
        available_spare_threshold: u8,
        percentage_used: u8,
        endurance_group_critical_warning_summary: u8,
        _reserved1: [u8; 25],
        data_units_read: [u8; 16],
        data_units_written: [u8; 16],
        host_read_commands: [u8; 16],
        host_write_commands: [u8; 16],
        controller_busy_time: [u8; 16],
        power_cycles: [u8; 16],
        power_on_hours: [u8; 16],
        unsafe_shutdowns: [u8; 16],
        media_errors: [u8; 16],
        num_err_log_entries: [u8; 16],
        warning_composite_temperature_time: u32,
        critical_composite_temperature_time: u32,
        temperature_sensor: [u16; 8],
        // ... 更多欄位 (省略至 512 bytes)
    }

    // STORAGE_PROPERTY_QUERY
    #[repr(C)]
    #[allow(non_snake_case)]
    struct STORAGE_PROPERTY_QUERY {
        PropertyId: u32,
        QueryType: u32, // 0 = PropertyStandardQuery
        AdditionalParameters: [u8; 1],
    }

    #[repr(C)]
    #[allow(non_snake_case)]
    struct NVME_PROPERTY_HEADER {
        PropertyId: u32,
        QueryType: u32,
    }

    // STORAGE_PROTOCOL_SPECIFIC_DATA
    #[repr(C)]
    #[allow(non_snake_case)]
    struct STORAGE_PROTOCOL_SPECIFIC_DATA {
        ProtocolType: u32,
        DataType: u32,
        ProtocolDataRequestValue: u32,
        ProtocolDataRequestSubValue: u32,
        ProtocolDataOffset: u32,
        ProtocolDataLength: u32,
        FixedProtocolReturnData: u32,
        ProtocolDataRequestSubValue2: u32,
        ProtocolDataRequestSubValue3: u32,
        ProtocolDataRequestSubValue4: u32,
    }

    // NVMe 查詢 buffer
    #[repr(C)]
    #[allow(non_snake_case)]
    struct NvmeHealthQuery {
        query: NVME_PROPERTY_HEADER,
        protocol_data: STORAGE_PROTOCOL_SPECIFIC_DATA,
        data: [u8; 512], // NVMe SMART Log is 512 bytes
    }

    const _: () = {
        assert!(PROTOCOL_TYPE_NVME == windows::Win32::System::Ioctl::ProtocolTypeNvme.0 as u32);
        assert!(STORAGE_DEVICE_PROTOCOL_SPECIFIC_PROPERTY == windows::Win32::System::Ioctl::StorageDeviceProtocolSpecificProperty.0 as u32);
        assert!(SMART_SEND_DRIVE_COMMAND == windows::Win32::System::Ioctl::SMART_SEND_DRIVE_COMMAND);
        assert!(mem::size_of::<NVME_PROPERTY_HEADER>() == mem::offset_of!(STORAGE_PROPERTY_QUERY, AdditionalParameters));
        assert!(mem::size_of::<SENDCMDINPARAMS>() == 33);
        assert!(mem::size_of::<SENDCMDINPARAMS>() == mem::size_of::<windows::Win32::System::Ioctl::SENDCMDINPARAMS>());
    };

    // 用於偵測磁碟 bus type
    #[repr(C)]
    #[allow(non_snake_case)]
    struct STORAGE_DEVICE_DESCRIPTOR {
        Version: u32,
        Size: u32,
        DeviceType: u8,
        DeviceTypeModifier: u8,
        RemovableMedia: u8, // BOOLEAN
        CommandQueueing: u8,
        VendorIdOffset: u32,
        ProductIdOffset: u32,
        ProductRevisionOffset: u32,
        SerialNumberOffset: u32,
        BusType: u32, // STORAGE_BUS_TYPE
        RawPropertiesLength: u32,
        // RawDeviceProperties follows
    }

    // STORAGE_BUS_TYPE 值
    const BUS_TYPE_NVME: u32 = 17;
    const BUS_TYPE_USB: u32 = 7;

    fn open_physical_drive(index: u32) -> Option<HANDLE> {
        let path: Vec<u16> = format!("\\\\.\\PhysicalDrive{}", index)
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();

        unsafe {
            // SMART IOCTL 需要 GENERIC_READ | GENERIC_WRITE（與 CrystalDiskInfo 相同）
            let raw = CreateFileW(
                path.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null(),
            );
            if raw != INVALID_HANDLE_VALUE && raw != 0 {
                return Some(HANDLE(raw as *mut std::ffi::c_void));
            }

            // 備用：降級為唯讀（非管理員可能無法 GENERIC_WRITE）
            let raw = CreateFileW(
                path.as_ptr(),
                GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null(),
            );
            if raw != INVALID_HANDLE_VALUE && raw != 0 {
                return Some(HANDLE(raw as *mut std::ffi::c_void));
            }

            None
        }
    }

    /// 偵測磁碟是否為 NVMe
    fn is_nvme_drive(handle: HANDLE) -> bool {
        let mut query = STORAGE_PROPERTY_QUERY {
            PropertyId: 0, // StorageDeviceProperty
            QueryType: 0,
            AdditionalParameters: [0],
        };
        let mut buf = vec![0u8; 1024];
        let mut returned = 0u32;

        let ok = unsafe {
            DeviceIoControl(
                handle,
                IOCTL_STORAGE_QUERY_PROPERTY_DEVICE,
                Some(&mut query as *mut _ as *mut _),
                mem::size_of::<STORAGE_PROPERTY_QUERY>() as u32,
                Some(buf.as_mut_ptr() as *mut _),
                buf.len() as u32,
                Some(&mut returned),
                None,
            )
        };

        if ok.is_ok() && returned as usize >= mem::size_of::<STORAGE_DEVICE_DESCRIPTOR>() {
            let desc = unsafe { &*(buf.as_ptr() as *const STORAGE_DEVICE_DESCRIPTOR) };
            return desc.BusType == BUS_TYPE_NVME;
        }

        false
    }

    /// 偵測是否為 USB 外接
    fn is_usb_drive(handle: HANDLE) -> bool {
        let mut query = STORAGE_PROPERTY_QUERY {
            PropertyId: 0,
            QueryType: 0,
            AdditionalParameters: [0],
        };
        let mut buf = vec![0u8; 1024];
        let mut returned = 0u32;

        let ok = unsafe {
            DeviceIoControl(
                handle,
                IOCTL_STORAGE_QUERY_PROPERTY_DEVICE,
                Some(&mut query as *mut _ as *mut _),
                mem::size_of::<STORAGE_PROPERTY_QUERY>() as u32,
                Some(buf.as_mut_ptr() as *mut _),
                buf.len() as u32,
                Some(&mut returned),
                None,
            )
        };

        if ok.is_ok() && returned as usize >= mem::size_of::<STORAGE_DEVICE_DESCRIPTOR>() {
            let desc = unsafe { &*(buf.as_ptr() as *const STORAGE_DEVICE_DESCRIPTOR) };
            return desc.BusType == BUS_TYPE_USB;
        }

        false
    }

    fn read_ata_page(handle: HANDLE, drive_index: u32, feature: u8) -> Option<Vec<u8>> {
        let buf_size=mem::size_of::<SENDCMDINPARAMS>()-1;
        let mut in_buf=vec![0u8;mem::size_of::<SENDCMDINPARAMS>()];
        let cmd=unsafe { &mut *(in_buf.as_mut_ptr() as *mut SENDCMDINPARAMS) };
        cmd.cBufferSize=512;
        cmd.irDriveRegs.bFeaturesReg=feature;
        cmd.irDriveRegs.bSectorCountReg=1;
        cmd.irDriveRegs.bSectorNumberReg=1;
        cmd.irDriveRegs.bCylLowReg=0x4F;
        cmd.irDriveRegs.bCylHighReg=0xC2;
        cmd.irDriveRegs.bDriveHeadReg=0xA0 | ((drive_index as u8 & 1)<<4);
        cmd.irDriveRegs.bCommandReg=SMART_CMD;
        cmd.bDriveNumber=drive_index as u8;
        let header=mem::size_of::<SENDCMDOUTPARAMS_HEADER>();
        let mut out=vec![0u8;header+512];
        let mut returned=0;
        let ok=unsafe { DeviceIoControl(handle,SMART_RCV_DRIVE_DATA,
            Some(in_buf.as_mut_ptr().cast()),buf_size as u32,
            Some(out.as_mut_ptr().cast()),out.len() as u32,Some(&mut returned),None) };
        if ok.is_err() || (returned as usize)<header+512 || out[4]!=0 { return None; }
        Some(out[header..header+512].to_vec())
    }

    /// 讀取 ATA SMART 屬性（傳統 SATA HDD / SSD）
    fn read_ata_smart(handle: HANDLE, drive_index: u32, model: &str) -> Option<DiskHealthSummary> {
        // 1) 確認 SMART 支援
        {
            let mut ver: GETVERSIONINPARAMS = unsafe { mem::zeroed() };
            let mut returned = 0u32;
            let ok = unsafe {
                DeviceIoControl(
                    handle,
                    SMART_GET_VERSION,
                    None,
                    0,
                    Some(&mut ver as *mut _ as *mut _),
                    mem::size_of::<GETVERSIONINPARAMS>() as u32,
                    Some(&mut returned),
                    None,
                )
            };
            if ok.is_err() || (returned as usize)<mem::size_of::<GETVERSIONINPARAMS>() {
                return None;
            }
            // CAP_SMART_CMD is bit 2; bit 0 only advertises ATA IDENTIFY.
            if (ver.fCapabilities & windows::Win32::System::Ioctl::CAP_SMART_CMD) == 0 {
                return Some(DiskHealthSummary {
                    status: "不支援".to_string(),
                    ..Default::default()
                });
            }
        }

        // 2) 讀取 SMART 屬性

        // 3) 讀取 SMART 整體狀態（RETURN SMART STATUS）
        let overall_passed = {
            let buf_size = mem::size_of::<SENDCMDINPARAMS>() - 1;
            let mut in_buf = vec![0u8; mem::size_of::<SENDCMDINPARAMS>()];
            let cmd = unsafe { &mut *(in_buf.as_mut_ptr() as *mut SENDCMDINPARAMS) };
            cmd.cBufferSize = 0;
            cmd.irDriveRegs.bFeaturesReg = RETURN_SMART_STATUS;
            cmd.irDriveRegs.bSectorCountReg = 1;
            cmd.irDriveRegs.bSectorNumberReg = 1;
            cmd.irDriveRegs.bCylLowReg = 0x4F;
            cmd.irDriveRegs.bCylHighReg = 0xC2;
            cmd.irDriveRegs.bDriveHeadReg = 0xA0 | ((drive_index as u8 & 1) << 4);
            cmd.irDriveRegs.bCommandReg = SMART_CMD;
            cmd.bDriveNumber = drive_index as u8;

            let out_size = mem::size_of::<SENDCMDOUTPARAMS_HEADER>() + 16;
            let mut out_buf = vec![0u8; out_size];
            let mut returned = 0u32;

            let ok = unsafe {
                DeviceIoControl(
                    handle,
                    SMART_SEND_DRIVE_COMMAND,
                    Some(in_buf.as_mut_ptr() as *mut _),
                    buf_size as u32,
                    Some(out_buf.as_mut_ptr() as *mut _),
                    out_size as u32,
                    Some(&mut returned),
                    None,
                )
            };

            if ok.is_ok() {
                // IDEREGS 在 SENDCMDOUTPARAMS_HEADER 之後
                let header_size = mem::size_of::<SENDCMDOUTPARAMS_HEADER>();
                if returned as usize >= header_size + 8 && out_buf[4]==0 {
                    let cyl_low = out_buf[header_size + 3];
                    let cyl_high = out_buf[header_size + 4];
                    // CylLow=0x4F, CylHigh=0xC2 → 正常
                    // CylLow=0xF4, CylHigh=0x2C → 故障
                    match (cyl_low,cyl_high) { (0x4F,0xC2)=>Some(true),(0xF4,0x2C)=>Some(false),_=>None }
                } else {
                    None
                }
            } else {
                None
            }
        };

        // 4) 解析屬性，提取關鍵值
        let attr_buf=read_ata_page(handle,drive_index,READ_ATTRIBUTES).unwrap_or_default();
        let thresholds=read_ata_page(handle,drive_index,READ_THRESHOLDS);
        super::parse_ata_health(&attr_buf, thresholds.as_deref(), overall_passed,model)
    }


    /// 讀取 NVMe SMART Log（Log Page 02）
    fn read_nvme_smart(handle: HANDLE) -> Option<DiskHealthSummary> {
        let mut query = NvmeHealthQuery {
            query: NVME_PROPERTY_HEADER {
                PropertyId: STORAGE_DEVICE_PROTOCOL_SPECIFIC_PROPERTY,
                QueryType: 0, // PropertyStandardQuery
            },
            protocol_data: STORAGE_PROTOCOL_SPECIFIC_DATA {
                ProtocolType: PROTOCOL_TYPE_NVME,
                DataType: NVME_DATA_TYPE_LOG_PAGE,
                ProtocolDataRequestValue: NVME_LOG_PAGE_HEALTH,
                ProtocolDataRequestSubValue: 0,
                ProtocolDataOffset: mem::size_of::<STORAGE_PROTOCOL_SPECIFIC_DATA>() as u32,
                ProtocolDataLength: 512,
                FixedProtocolReturnData: 0,
                ProtocolDataRequestSubValue2: 0,
                ProtocolDataRequestSubValue3: 0,
                ProtocolDataRequestSubValue4: 0,
            },
            data: [0u8; 512],
        };

        let mut returned = 0u32;
        let total_size = mem::size_of::<NvmeHealthQuery>();

        let ok = unsafe {
            DeviceIoControl(
                handle,
                IOCTL_STORAGE_QUERY_PROPERTY,
                Some(&mut query as *mut _ as *mut _),
                total_size as u32,
                Some(&mut query as *mut _ as *mut _),
                total_size as u32,
                Some(&mut returned),
                None,
            )
        };

        if ok.is_err() || (returned as usize)<total_size {
            return None;
        }
        let descriptor_size=8+mem::size_of::<STORAGE_PROTOCOL_SPECIFIC_DATA>();
        if query.query.PropertyId as usize!=descriptor_size || query.query.QueryType as usize!=descriptor_size
            || query.protocol_data.ProtocolDataOffset as usize!=mem::size_of::<STORAGE_PROTOCOL_SPECIFIC_DATA>()
            || query.protocol_data.ProtocolDataLength<512 || query.protocol_data.ProtocolType!=PROTOCOL_TYPE_NVME
            || !query.data.iter().any(|byte|*byte!=0) { return None; }

        // 解析 NVMe SMART Log
        let log = unsafe { &*(query.data.as_ptr() as *const NvmeSmartLog) };

        // 溫度（Kelvin → Celsius）
        let temp_kelvin =
            u16::from_le_bytes([log.composite_temperature[0], log.composite_temperature[1]]);
        let temperature = if temp_kelvin > 273 && temp_kelvin < 473 {
            Some(temp_kelvin - 273)
        } else {
            None
        };

        // Power-On Hours（128-bit LE，取低 64 位）
        let power_on_hours = {
            let mut bytes = [0u8; 8];
            bytes.copy_from_slice(&log.power_on_hours[..8]);
            Some(u64::from_le_bytes(bytes))
        };

        // Power Cycles（128-bit LE，取低 64 位）
        let power_cycle_count = {
            let mut bytes = [0u8; 8];
            bytes.copy_from_slice(&log.power_cycles[..8]);
            Some(u64::from_le_bytes(bytes))
        };

        // 健康狀態
        let critical = log.critical_warning;
        let pct_used = log.percentage_used;
        let spare = log.available_spare;
        let spare_threshold = log.available_spare_threshold;

        let media_errors=u128::from_le_bytes(log.media_errors);
        let (status,reasons)=super::nvme_health(critical,pct_used,spare,spare_threshold,media_errors);

        Some(DiskHealthSummary {
            diagnostics: {
                let mut detail=super::diagnostics("nvme_smart",reasons);
                detail["nvme_critical_warning"]=serde_json::json!(critical);
                detail["percentage_used"]=serde_json::json!(pct_used);
                detail["available_spare"]=serde_json::json!(spare);
                detail["available_spare_threshold"]=serde_json::json!(spare_threshold);
                detail["nvme_media_errors"]=serde_json::json!(media_errors.to_string());
                detail
            },
            status:status.into(),
            temperature_c: temperature,
            power_on_hours,
            power_cycle_count,
        })
    }

    /// 主要入口
    pub fn get_health(drive_index: u32, serial: &str, model: &str) -> DiskHealthSummary {
        let storage=crate::wmi_native::queries::get_storage_health(drive_index,serial).map(|storage| {
            let mut reasons=Vec::new();
            if storage.health_status==1 { reasons.push("windows_health_warning"); }
            if storage.health_status==2 { reasons.push("windows_health_unhealthy"); }
            if storage.operational_status.iter().any(|s| matches!(s,6|7)) { reasons.push("windows_operational_failure"); }
            if storage.operational_status.iter().any(|s| matches!(s,3|4|5|12|13|14|16)) { reasons.push("windows_operational_warning"); }
            if storage.wear.is_some_and(|wear| wear>=90) { reasons.push("wear_limit_reached"); }
            if storage.read_errors_uncorrected.is_some_and(|n|n>0) { reasons.push("uncorrected_read_errors"); }
            if storage.write_errors_uncorrected.is_some_and(|n|n>0) { reasons.push("uncorrected_write_errors"); }
            let mut detail=super::diagnostics("windows_storage",reasons);
            detail["windows_health_status"]=serde_json::json!(storage.health_status);
            detail["windows_operational_status"]=serde_json::json!(storage.operational_status);
            detail["wear_percent"]=serde_json::json!(storage.wear);
            detail["read_errors_uncorrected"]=serde_json::json!(storage.read_errors_uncorrected);
            detail["write_errors_uncorrected"]=serde_json::json!(storage.write_errors_uncorrected);
            DiskHealthSummary {
                diagnostics:detail,
                status: super::storage_health_status(
                    storage.health_status,
                    &storage.operational_status,
                    storage.wear,
                    storage.uncorrected_errors,
                ),
                temperature_c: storage.temperature_c,
                power_on_hours: storage.power_on_hours,
                power_cycle_count: storage.power_cycle_count,
            }
        });

        let handle = match open_physical_drive(drive_index) {
            Some(h) => h,
            None => {
                let inaccessible=DiskHealthSummary {
                    diagnostics:super::diagnostics("unavailable",vec!["smart_read_unavailable"]),
                    status: "無法存取".to_string(),
                    ..Default::default()
                };
                return match storage { Some(storage)=>super::merge_health(inaccessible,storage),None=>inaccessible };
            }
        };

        let result = if is_usb_drive(handle) {
            // USB 外接碟通常不支援 SMART
            DiskHealthSummary {
                diagnostics:super::diagnostics("unavailable",vec!["usb_smart_unsupported"]),
                status: "不支援".to_string(),
                ..Default::default()
            }
        } else if is_nvme_drive(handle) {
            read_nvme_smart(handle).unwrap_or(DiskHealthSummary {
                diagnostics:super::diagnostics("unavailable",vec!["smart_read_unavailable"]),
                status: "無法讀取".to_string(),
                ..Default::default()
            })
        } else {
            read_ata_smart(handle, drive_index,model).unwrap_or(DiskHealthSummary {
                diagnostics:super::diagnostics("unavailable",vec!["smart_read_unavailable"]),
                status: "無法讀取".to_string(),
                ..Default::default()
            })
        };

        unsafe {
            let _ = CloseHandle(handle);
        }

        let mut result=match storage { Some(storage)=>super::merge_health(result,storage),None=>result };
        result.diagnostics["drive_index"]=serde_json::json!(drive_index);
        result.diagnostics["identity_verified"]=serde_json::json!(!serial.is_empty());
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ata_page(id: u8,current: u8,worst: u8,raw: u64) -> Vec<u8> {
        let mut data=vec![0u8;512];
        data[0]=1;data[2]=id;data[3]=1;data[5]=current;data[6]=worst;
        data[7..13].copy_from_slice(&raw.to_le_bytes()[..6]);
        data[511]=0u8.wrapping_sub(data[..511].iter().fold(0u8,|s,b|s.wrapping_add(*b)));
        data
    }
    fn threshold_page(id: u8, threshold: u8) -> Vec<u8> {
        let mut page=vec![0u8;512];page[0]=1;page[2]=id;page[3]=threshold;
        page[511]=0u8.wrapping_sub(page[..511].iter().fold(0u8,|s,b|s.wrapping_add(*b)));page
    }

    #[test]
    fn ata_uses_actual_threshold_not_historic_worst() {
        let data=ata_page(180,5,5,100);
        let threshold=threshold_page(180,0);
        assert_eq!(parse_ata_health(&data,Some(&threshold),Some(true),"CT500MX500SSD1").unwrap().status,"正常");
        let threshold=threshold_page(180,10);
        assert_eq!(parse_ata_health(&data,Some(&threshold),Some(true),"CT500MX500SSD1").unwrap().status,"注意");
    }

    #[test]
    fn missing_or_invalid_ata_status_never_invents_normal() {
        let data=ata_page(9,100,100,500);
        assert_eq!(parse_ata_health(&data,None,None,"disk").unwrap().status,"未知");
        assert_eq!(parse_ata_health(&data,None,Some(false),"disk").unwrap().status,"異常");
        let mut invalid=data.clone();invalid[30]=1;
        assert!(parse_ata_health(&invalid,None,Some(true),"disk").is_none());
        assert!(parse_ata_health(&data[..362],None,Some(true),"disk").is_none());
        assert_eq!(parse_ata_health(&invalid,None,Some(false),"disk").unwrap().status,"異常");
        assert_eq!(parse_ata_health(&[],None,Some(false),"disk").unwrap().status,"異常");
        let mut empty=vec![0u8;512];empty[0]=1;empty[511]=255;
        let failure=parse_ata_health(&empty,None,Some(false),"disk").unwrap();
        let healthy=DiskHealthSummary {status:"正常".into(),diagnostics:diagnostics("windows_storage",vec![]),..Default::default()};
        assert_eq!(merge_health(failure,healthy).status,"異常");
    }

    #[test]
    fn mx500_vendor_ecc_fluctuation_is_not_a_pending_sector_fault() {
        let data=ata_page(197,100,100,1);
        let good=parse_ata_health(&data,None,Some(true),"CT500MX500SSD1").unwrap();
        assert_eq!(good.status,"正常");
        assert!(good.diagnostics["reason_codes"].as_array().unwrap().contains(&serde_json::json!("ata_vendor_pending_ecc")));
        assert_eq!(parse_ata_health(&data,None,Some(true),"WDC HDD").unwrap().status,"注意");
        assert_eq!(parse_ata_health(&data,None,Some(false),"CT500MX500SSD1").unwrap().status,"異常");
        for id in [5,198] { assert_eq!(parse_ata_health(&ata_page(id,100,100,1),None,Some(true),"CT500MX500SSD1").unwrap().status,"注意"); }
    }

    #[test]
    fn mx500_wear_is_preserved_when_windows_counter_is_unavailable() {
        assert_eq!(parse_ata_health(&ata_page(202,5,5,95),None,Some(true),"CT500MX500SSD1").unwrap().status,"注意");
        assert_eq!(parse_ata_health(&ata_page(202,95,95,5),None,Some(true),"CT500MX500SSD1").unwrap().status,"正常");
    }

    #[test]
    fn source_disagreement_retains_failure_and_warning_evidence() {
        let raw=parse_ata_health(&ata_page(9,100,100,200),None,Some(false),"disk").unwrap();
        let storage=DiskHealthSummary {status:"正常".into(),diagnostics:diagnostics("windows_storage",vec![]),..Default::default()};
        assert_eq!(merge_health(raw,storage).status,"異常");
        let raw=parse_ata_health(&ata_page(9,100,100,200),None,Some(true),"disk").unwrap();
        let storage=DiskHealthSummary {status:"注意".into(),diagnostics:diagnostics("windows_storage",vec!["wear_limit_reached"]),..Default::default()};
        let combined=merge_health(raw,storage);
        assert_eq!(combined.status,"注意");
        assert!(combined.diagnostics["reason_codes"].as_array().unwrap().contains(&serde_json::json!("wear_limit_reached")));
    }

    #[test]
    fn normal_operating_states_do_not_generate_faults() {
        for op in [2,8,9,10,11,15,17,18] { assert_eq!(storage_health_status(0,&[op],None,0),"正常"); }
        for op in [6,7] { assert_eq!(storage_health_status(0,&[op],None,0),"異常"); }
        for op in [3,4,5,12,13,14,16] { assert_eq!(storage_health_status(0,&[op],None,0),"注意"); }
    }

    #[test]
    fn win32_predicted_failure_survives_unavailable_or_healthy_smart() {
        for status in ["正常","未知","無法讀取"] {
            let summary=DiskHealthSummary {status:status.into(),diagnostics:diagnostics("unavailable",vec![]),..Default::default()};
            let fail=merge_win32_status(summary,"Pred Fail");
            assert_eq!(fail.status,"異常");
            assert_eq!(fail.diagnostics["win32_disk_status"],"Pred Fail");
        }
        let bad=DiskHealthSummary {status:"注意".into(),..Default::default()};
        assert_eq!(merge_win32_status(bad,"OK").status,"注意");
    }

    #[test]
    fn nvme_real_faults_and_full_width_media_errors_are_retained() {
        assert_eq!(nvme_health(0,0,100,10,0).0,"正常");
        assert_eq!(nvme_health(1,0,100,10,0).0,"異常");
        assert_eq!(nvme_health(0,90,100,10,0).0,"注意");
        assert_eq!(nvme_health(0,0,0,10,0).0,"注意");
        let media=nvme_health(0,0,100,10,1u128<<100);
        assert_eq!(media.0,"注意");
        assert!(media.1.contains(&"nvme_media_errors"));
    }

    #[test]
    fn maps_windows_storage_health_without_treating_unknown_as_healthy() {
        assert_eq!(storage_health_status(0, &[2], Some(0), 0), "正常");
        assert_eq!(storage_health_status(1, &[3], Some(50), 0), "注意");
        assert_eq!(storage_health_status(2, &[6], Some(10), 0), "異常");
        assert_eq!(storage_health_status(5, &[0], None, 0), "未知");
        assert_eq!(storage_health_status(5, &[2], None, 0), "未知");
    }

    #[test]
    fn maps_wear_and_uncorrected_errors_to_warning() {
        assert_eq!(storage_health_status(0, &[2], Some(90), 0), "注意");
        assert_eq!(storage_health_status(0, &[2], Some(1), 1), "注意");
    }
}
