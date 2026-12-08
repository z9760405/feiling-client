//! 系統資訊模組
//!
//! 收集本機電腦的硬體和軟體資訊

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::process::Command;
use std::sync::OnceLock;
use sysinfo::{Disks, System};

// ─── 顯示用快取（OnceLock 保證只收集一次，不影響 hardware report 路徑）─────
static DISPLAY_INFO_CACHE: OnceLock<SystemInfo> = OnceLock::new();
static DISPLAY_BASIC_CACHE: OnceLock<SystemInfo> = OnceLock::new();
static DISPLAY_MEM_CACHE: OnceLock<Vec<MemoryModuleInfo>> = OnceLock::new();
static DISPLAY_DISK_CACHE: OnceLock<Vec<DiskInfo>> = OnceLock::new();

// ─── 外部 IP 帶 TTL 快取 ─────────────────────────────────────────────────
// 避免每次硬體回報都同步阻塞查外部 IP（0–3 秒）。回報路徑讀快取立即返回；
// 過期時於背景執行緒刷新（不阻塞），下次回報即帶到新值。
static EXTERNAL_IP_CACHE: OnceLock<std::sync::Mutex<Option<(String, std::time::Instant)>>> =
    OnceLock::new();
static EXTERNAL_IP_REFRESHING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// 系統資訊結構
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SystemInfo {
    #[serde(skip)]
    pub collection_owner: Option<String>,
    #[serde(skip)]
    pub collected_at: Option<chrono::DateTime<chrono::Utc>>,
    /// CPU 型號
    pub cpu_model: String,
    /// CPU 核心數（邏輯核心）
    pub cpu_cores: i32,
    /// CPU ID
    pub cpu_id: String,
    /// 系統型別 (x64-based PC, ARM64, etc.)
    pub system_type: String,
    /// 主機名稱
    pub hostname: String,
    /// 網卡 MAC 地址列表
    pub mac_addresses: Vec<MacAddressInfo>,
    #[serde(default)]
    pub network_interfaces: Vec<crate::network_links::Interface>,
    /// 內網 IP
    pub internal_ip: String,
    /// 外網 IP
    pub external_ip: String,
    /// 主機板廠牌
    pub motherboard_vendor: String,
    /// 主機板型號
    pub motherboard_model: String,
    /// 主機板 ID
    pub motherboard_id: String,
    /// 作業系統
    pub os: String,
    /// 記憶體 (GB)
    pub memory_gb: f64,
    /// 記憶體總槽位數
    pub memory_total_slots: Option<i32>,
    /// 記憶體已使用槽位數
    pub memory_used_slots: Option<i32>,
    /// 顯示卡
    pub graphics_card: String,
    /// 硬碟列表
    pub disks: Vec<DiskInfo>,
}

/// 網卡 MAC 地址資訊
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MacAddressInfo {
    /// 網卡名稱
    pub interface: String,
    /// MAC 地址
    pub mac: String,
}

/// 硬碟資訊
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DiskInfo {
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub health_diagnostics: serde_json::Value,
    #[serde(default)]
    pub serial_number: String,
    /// 名稱
    pub name: String,
    /// 型號
    pub model: String,
    /// 掛載點
    pub mount_point: String,
    /// 總容量 (GB)
    pub total_gb: f64,
    /// 可用容量 (GB)
    pub available_gb: f64,
    /// 檔案系統
    pub file_system: String,
    /// SMART 狀態
    pub smart_status: String,
    /// 磁碟類型 (SSD/HDD)
    pub disk_type: String,
    /// 溫度（攝氏度），None 表示無法讀取
    pub temperature_c: Option<u16>,
}

/// 記憶體模組資訊
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MemoryModuleInfo {
    /// 插槽名稱 (e.g. "BANK 0/DIMM0", "DIMM1")
    pub slot: String,
    /// 容量 (e.g. "8 GB", "16 GB")
    pub size: String,
    /// 類型 (e.g. "DDR4", "DDR5", "LPDDR5")
    pub memory_type: String,
    /// 速度 (e.g. "3200 MHz", "4800 MT/s")
    pub speed: String,
    /// 製造商
    pub manufacturer: String,
    /// 料號 / 型號
    pub part_number: String,
    /// 序號
    pub serial_number: String,
}

/// 即時系統狀態（用於系統托盤）
#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct SystemStatus {
    /// CPU 使用率 (%)
    pub cpu_usage: f32,
    /// 記憶體使用率 (%)
    pub memory_usage: f32,
    /// 已使用記憶體 (GB)
    pub memory_used_gb: f64,
    /// 總記憶體 (GB)
    pub memory_total_gb: f64,
}

#[allow(dead_code)]
impl SystemStatus {
    /// 收集即時系統狀態
    pub fn collect() -> Self {
        let mut sys = System::new_all();
        sys.refresh_all();

        // 等待一下讓 CPU 使用率更準確
        std::thread::sleep(std::time::Duration::from_millis(200));
        sys.refresh_cpu_all();

        let cpu_usage = sys.global_cpu_usage();
        let memory_total = sys.total_memory() as f64;
        let memory_used = sys.used_memory() as f64;
        let memory_total_gb = memory_total / 1024.0 / 1024.0 / 1024.0;
        let memory_used_gb = memory_used / 1024.0 / 1024.0 / 1024.0;
        let memory_usage = if memory_total > 0.0 {
            (memory_used / memory_total * 100.0) as f32
        } else {
            0.0
        };

        Self {
            cpu_usage,
            memory_usage,
            memory_used_gb,
            memory_total_gb,
        }
    }
}

impl SystemInfo {
    /// 儀表板首屏資料。只使用 sysinfo/標準函式，不執行 WMI、PowerShell、SMART
    /// 或外部網路請求，讓硬體服務異常的機器仍能立即顯示基本資訊。
    pub fn collect_dashboard_basic_cached() -> Self {
        DISPLAY_BASIC_CACHE
            .get_or_init(|| {
                let mut sys = System::new_all();
                sys.refresh_all();

                Self {
                    cpu_model: Self::get_cpu_model(&sys),
                    cpu_cores: sys.cpus().len() as i32,
                    cpu_id: Self::get_cpu_id(),
                    system_type: Self::get_system_type(),
                    hostname: Self::get_hostname(),
                    internal_ip: local_ip_address::local_ip()
                        .map(|ip| ip.to_string())
                        .unwrap_or_else(|_| "Unknown".to_string()),
                    os: Self::get_os(),
                    memory_gb: Self::get_memory_gb(&sys),
                    ..Default::default()
                }
            })
            .clone()
    }

    /// 收集系統資訊
    pub fn collect() -> Self {
        let collection_owner = crate::api::API_CLIENT
            .get()
            .and_then(|client| client.network_owner());
        let mut sys = System::new_all();
        sys.refresh_all();

        let (memory_total_slots, memory_used_slots) = Self::get_memory_slots();
        let (motherboard_vendor, motherboard_model, motherboard_id) = Self::get_motherboard_info();

        Self {
            collection_owner,
            collected_at: Some(chrono::Utc::now()),
            cpu_model: Self::get_cpu_model(&sys),
            cpu_cores: sys.cpus().len() as i32,
            cpu_id: Self::get_cpu_id(),
            system_type: Self::get_system_type(),
            hostname: Self::get_hostname(),
            mac_addresses: Self::get_all_mac_addresses(),
            network_interfaces: crate::network_links::collect(),
            internal_ip: Self::get_internal_ip(),
            // 非阻塞：讀快取立即返回，過期時背景刷新（省下每次採集 0–3 秒）
            external_ip: Self::external_ip_cached(std::time::Duration::from_secs(3600)),
            motherboard_vendor,
            motherboard_model,
            motherboard_id,
            os: Self::get_os(),
            memory_gb: Self::get_memory_gb(&sys),
            memory_total_slots,
            memory_used_slots,
            graphics_card: Self::get_graphics_card(),
            disks: Self::get_disks(),
        }
    }

    /// Dashboard details excluding disk/SMART probing, which has a separate
    /// loading path so a slow storage driver cannot hold back every card.
    pub fn collect_fast_cached() -> Self {
        DISPLAY_INFO_CACHE
            .get_or_init(|| {
                let mut sys = System::new_all();
                sys.refresh_all();
                let (motherboard_vendor, motherboard_model, motherboard_id) =
                    Self::get_motherboard_info();

                Self {
                    collection_owner: None,
                    collected_at: None,
                    cpu_model: Self::get_cpu_model(&sys),
                    cpu_cores: sys.cpus().len() as i32,
                    cpu_id: Self::get_cpu_id(),
                    system_type: Self::get_system_type(),
                    hostname: Self::get_hostname(),
                    mac_addresses: Self::get_all_mac_addresses(),
                    network_interfaces: Vec::new(),
                    internal_ip: Self::get_internal_ip(),
                    external_ip: String::new(), // 儀表板由獨立 async reqwest 取得，不在此阻塞
                    motherboard_vendor,
                    motherboard_model,
                    motherboard_id,
                    os: Self::get_os(),
                    memory_gb: Self::get_memory_gb(&sys),
                    memory_total_slots: None,
                    memory_used_slots: None,
                    graphics_card: Self::get_graphics_card(),
                    disks: Vec::new(),
                }
            })
            .clone()
    }

    /// Dashboard disk details are deliberately isolated from other fields.
    /// Hardware reports still use `collect()` and collect the same full data.
    pub fn get_dashboard_disks_cached() -> Vec<DiskInfo> {
        DISPLAY_DISK_CACHE.get_or_init(Self::get_disks).clone()
    }

    /// 記憶體模組快取版（只收集一次）
    pub fn get_memory_modules_cached() -> Vec<MemoryModuleInfo> {
        DISPLAY_MEM_CACHE
            .get_or_init(Self::get_memory_modules)
            .clone()
    }

    /// 獲取 CPU 型號
    fn get_cpu_model(sys: &System) -> String {
        sys.cpus()
            .first()
            .map(|cpu| cpu.brand().to_string())
            .unwrap_or_else(|| "Unknown".to_string())
    }

    /// Legacy API field name. Asset identity is always the persisted device ID;
    /// hardware fingerprints are metadata and may be missing, duplicated or change.
    pub fn get_cpu_id() -> String {
        crate::api::SessionManager::new().get_or_create_device_id()
    }

    /// 獲取系統型別
    fn get_system_type() -> String {
        let arch = std::env::consts::ARCH;
        match arch {
            "x86_64" => "x64-based PC".to_string(),
            "aarch64" => "ARM64-based PC".to_string(),
            "x86" => "x86-based PC".to_string(),
            _ => format!("{}-based PC", arch),
        }
    }

    /// 獲取主機名稱
    fn get_hostname() -> String {
        hostname::get()
            .ok()
            .and_then(|h| h.into_string().ok())
            .unwrap_or_else(|| "Unknown".to_string())
    }

    /// 獲取所有實體網卡 MAC 地址（過濾虛擬網卡）
    fn get_all_mac_addresses() -> Vec<MacAddressInfo> {
        let mut addresses = Vec::new();

        #[cfg(target_os = "macos")]
        {
            // 使用 networksetup 獲取所有網卡
            if let Some(output) = Self::run_command("networksetup", &["-listallhardwareports"]) {
                let mut current_interface = String::new();
                for line in output.lines() {
                    if line.starts_with("Hardware Port:") {
                        current_interface = line.replace("Hardware Port:", "").trim().to_string();
                    } else if line.starts_with("Ethernet Address:") {
                        let mac = line.replace("Ethernet Address:", "").trim().to_string();
                        if !mac.is_empty() && mac != "(null)" && mac != "N/A" {
                            // 過濾虛擬網卡
                            if !Self::is_virtual_interface(&current_interface) {
                                addresses.push(MacAddressInfo {
                                    interface: current_interface.clone(),
                                    mac,
                                });
                            }
                        }
                    }
                }
            }
        }

        #[cfg(target_os = "windows")]
        {
            // 方法 1：使用 getmac（輕量原生命令、不依賴 PowerShell）
            if let Some(output) = Self::run_command("getmac", &["/v", "/fo", "csv"]) {
                for line in output.lines().skip(1) {
                    let parts: Vec<&str> = line.split(',').collect();
                    if parts.len() >= 4 {
                        let interface = parts[0].trim_matches('"').to_string();
                        let mac = parts[2].trim_matches('"').to_string();
                        let status = parts[3].trim_matches('"').to_string();
                        if !mac.is_empty()
                            && mac != "N/A"
                            && !status.contains("Media disconnected")
                            && !Self::is_virtual_interface(&interface)
                        {
                            addresses.push(MacAddressInfo {
                                interface,
                                mac: mac.replace('-', ":"),
                            });
                        }
                    }
                }
            }

            // 方法 2：備用 PowerShell
            if addresses.is_empty() {
                if let Some(output) = Self::run_command(
                    "powershell",
                    &[
                        "-Command",
                        "Get-NetAdapter -Physical | Select-Object Name, MacAddress | Format-Table -HideTableHeaders",
                    ],
                ) {
                    for line in output.lines() {
                        let line = line.trim();
                        if line.is_empty() {
                            continue;
                        }
                        let parts: Vec<&str> = line.splitn(2, char::is_whitespace).collect();
                        if parts.len() >= 2 {
                            let interface = parts[0].trim().to_string();
                            let mac = parts[1].trim().replace('-', ":").to_string();
                            if !mac.is_empty() && !Self::is_virtual_interface(&interface) {
                                addresses.push(MacAddressInfo { interface, mac });
                            }
                        }
                    }
                }
            }
        }

        #[cfg(target_os = "linux")]
        {
            if let Some(output) = Self::run_command("ip", &["link", "show"]) {
                let mut current_interface = String::new();
                for line in output.lines() {
                    if line.contains(": ") && !line.starts_with(' ') {
                        if let Some(name) = line.split(": ").nth(1) {
                            current_interface = name.split(':').next().unwrap_or("").to_string();
                        }
                    } else if line.contains("link/ether") {
                        if let Some(mac) = line.split_whitespace().nth(1) {
                            if !mac.is_empty() && !Self::is_virtual_interface(&current_interface) {
                                addresses.push(MacAddressInfo {
                                    interface: current_interface.clone(),
                                    mac: mac.to_string(),
                                });
                            }
                        }
                    }
                }
            }
        }

        // 如果沒有獲取到任何 MAC 地址，使用原來的方法獲取一個
        if addresses.is_empty() {
            if let Ok(Some(mac)) = mac_address::get_mac_address() {
                addresses.push(MacAddressInfo {
                    interface: "Default".to_string(),
                    mac: mac.to_string(),
                });
            }
        }

        addresses
    }

    /// 判斷是否為虛擬網卡或非實體網卡
    fn is_virtual_interface(name: &str) -> bool {
        let name_lower = name.to_lowercase();

        // 常見虛擬網卡和非實體網卡關鍵字
        let virtual_keywords = [
            // Hyper-V
            "hyper-v",
            "vethernet",
            // VMware
            "vmware",
            "vmnet",
            // VirtualBox
            "virtualbox",
            "vboxnet",
            // Docker
            "docker",
            "br-",
            "veth",
            // WSL
            "wsl",
            // VPN 相關
            "vpn",
            "tunnel",
            "tun",
            "tap",
            // 其他虛擬網卡
            "virtual",
            "loopback",
            "lo0",
            "bridge",
            "virbr",
            // Parallels
            "parallels",
            // QEMU
            "qemu",
            "kvm",
            // macOS Thunderbolt（通常是橋接或未使用）
            "thunderbolt",
            // 通用 Ethernet Adapter（macOS 上通常是虛擬或橋接介面）
            "ethernet adapter",
        ];

        virtual_keywords.iter().any(|kw| name_lower.contains(kw))
    }

    /// 獲取內網 IP（優先使用正在連線的網卡）
    fn get_internal_ip() -> String {
        // 優先嘗試獲取實際正在使用的網路介面 IP
        #[cfg(target_os = "macos")]
        {
            // 使用 route 命令找出預設閘道使用的介面
            if let Some(output) = Self::run_command("route", &["-n", "get", "default"]) {
                if let Some(interface) = output
                    .lines()
                    .find(|line| line.contains("interface:"))
                    .and_then(|line| line.split(':').nth(1).map(|s| s.trim()))
                {
                    // 獲取該介面的 IP
                    if let Some(ip_output) =
                        Self::run_command("ipconfig", &["getifaddr", interface])
                    {
                        let ip = ip_output.trim();
                        if !ip.is_empty() {
                            return ip.to_string();
                        }
                    }
                }
            }
        }

        #[cfg(target_os = "windows")]
        {
            // 方法 1：local_ip_address 庫（純 Rust，不依賴外部命令）
            if let Ok(ip) = local_ip_address::local_ip() {
                let ip_str = ip.to_string();
                if !ip_str.is_empty() && ip_str != "127.0.0.1" {
                    return ip_str;
                }
            }

            // 方法 2：ipconfig（原生 Windows 命令，不依賴 PowerShell）
            if let Some(output) = Self::run_command("ipconfig", &[]) {
                let mut current_is_physical = false;
                for line in output.lines() {
                    let trimmed = line.trim();
                    // 偵測區段標頭（乙太網路、Wi-Fi 等）
                    if !trimmed.is_empty() && !trimmed.starts_with(' ') && trimmed.ends_with(':') {
                        let lower = trimmed.to_lowercase();
                        current_is_physical = lower.contains("ethernet")
                            || lower.contains("乙太網路")
                            || lower.contains("wi-fi")
                            || lower.contains("無線");
                    }
                    // 擷取 IPv4 位址
                    if current_is_physical {
                        if let Some(ip) = trimmed
                            .strip_prefix("IPv4 Address")
                            .or_else(|| trimmed.strip_prefix("IPv4 位址"))
                        {
                            if let Some(ip) = ip.split(':').last() {
                                let ip = ip.trim();
                                if !ip.is_empty() && ip != "127.0.0.1" {
                                    return ip.to_string();
                                }
                            }
                        }
                    }
                }
            }

            // 方法 3：備用 PowerShell
            if let Some(output) = Self::run_command(
                "powershell",
                &[
                    "-Command",
                    "(Get-NetRoute -DestinationPrefix '0.0.0.0/0' | Sort-Object -Property RouteMetric | Select-Object -First 1 | Get-NetIPAddress -AddressFamily IPv4).IPAddress",
                ],
            ) {
                let ip = output.trim();
                if !ip.is_empty() && !ip.starts_with("Error") {
                    return ip.to_string();
                }
            }
        }

        #[cfg(target_os = "linux")]
        {
            // 使用 ip route 找出預設路由的介面
            if let Some(output) = Self::run_command("ip", &["route", "get", "1.1.1.1"]) {
                if let Some(ip) = output.split_whitespace().skip_while(|&s| s != "src").nth(1) {
                    if !ip.is_empty() {
                        return ip.to_string();
                    }
                }
            }
        }

        // 最後備用：使用 local_ip_address 庫
        local_ip_address::local_ip()
            .map(|ip| ip.to_string())
            .unwrap_or_else(|_| "Unknown".to_string())
    }

    /// 獲取外部 IP（同步阻塞版本）
    fn get_external_ip_blocking() -> String {
        use std::time::Duration;

        // 使用 ureq 同步請求外部 IP 服務
        // 設置較短的超時時間避免阻塞太久
        let timeout = Duration::from_secs(3);

        // 嘗試多個 IP 檢測服務，提高成功率
        let services = [
            "https://api.ipify.org",
            "https://icanhazip.com",
            "https://ifconfig.me/ip",
        ];

        for service in services.iter() {
            if let Ok(response) = ureq::get(service).timeout(timeout).call() {
                if let Ok(ip) = response.into_string() {
                    let ip = ip.trim().to_string();
                    if !ip.is_empty() && ip.contains('.') {
                        return ip;
                    }
                }
            }
        }

        // 如果所有服務都失敗，返回空字串
        String::new()
    }

    /// 取得外部 IP（帶 TTL 快取，非阻塞）
    ///
    /// hardware report 路徑改用此函式：立即回傳快取值，過期時在背景執行緒刷新，
    /// 不會像 `get_external_ip_blocking` 那樣同步阻塞 0–3 秒。
    /// 首次（快取為空）會回傳空字串並觸發背景查詢，下次回報即帶到 IP；
    /// 後端 `external_ip` 欄位為 `#[serde(default)]`，空值可容許。
    fn external_ip_cached(ttl: std::time::Duration) -> String {
        // 查詢對外 IP 會連到第三方服務；關閉資料回報時不查。
        if !crate::privacy_setting::inventory_reporting_enabled() {
            return String::new();
        }
        use std::sync::atomic::Ordering;
        use std::time::Instant;

        let cache = EXTERNAL_IP_CACHE.get_or_init(|| std::sync::Mutex::new(None));

        // 讀取目前快取值與是否仍新鮮
        let (current, fresh) = match cache.lock() {
            Ok(guard) => match guard.as_ref() {
                Some((ip, at)) => (ip.clone(), at.elapsed() < ttl),
                None => (String::new(), false),
            },
            Err(_) => (String::new(), false),
        };

        // 過期或尚未取得 → 背景刷新（compare_exchange 避免同時開多條刷新執行緒）
        if !fresh
            && EXTERNAL_IP_REFRESHING
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
        {
            std::thread::spawn(|| {
                let ip = Self::get_external_ip_blocking();
                if !ip.is_empty() {
                    if let Some(cache) = EXTERNAL_IP_CACHE.get() {
                        if let Ok(mut guard) = cache.lock() {
                            *guard = Some((ip, Instant::now()));
                        }
                    }
                }
                EXTERNAL_IP_REFRESHING.store(false, Ordering::SeqCst);
            });
        }

        current
    }

    /// 獲取主機板廠牌
    fn get_motherboard_info() -> (String, String, String) {
        #[cfg(target_os = "windows")]
        {
            let board = crate::wmi_native::queries::get_baseboard();
            let vendor = board
                .as_ref()
                .and_then(|value| value.manufacturer.as_deref())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| "Unknown".to_string());
            let model = board
                .as_ref()
                .and_then(|value| value.product.as_deref())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| "Unknown".to_string());
            let serial = board
                .as_ref()
                .and_then(|value| value.serial_number.as_deref())
                .and_then(crate::wmi_native::normalize_hardware_identifier)
                .or_else(crate::wmi_native::queries::get_bios_serial)
                .or_else(crate::wmi_native::queries::get_system_product_serial)
                .map(|value| value.to_string())
                .or_else(|| {
                    crate::wmi_native::queries::get_system_uuid()
                        .map(|value| format!("SYSTEM-UUID-{value}"))
                })
                .or_else(|| {
                    crate::wmi_native::queries::get_machine_guid()
                        .map(|value| format!("MACHINE-GUID-{value}"))
                })
                .unwrap_or_else(|| "Unavailable".to_string());

            return (vendor, model, serial);
        }

        #[cfg(not(target_os = "windows"))]
        {
            (
                Self::get_motherboard_vendor(),
                Self::get_motherboard_model(),
                Self::get_motherboard_id(),
            )
        }
    }

    /// 獲取主機板廠牌
    fn get_motherboard_vendor() -> String {
        #[cfg(target_os = "macos")]
        {
            "Apple Inc.".to_string()
        }
        #[cfg(target_os = "windows")]
        {
            // 優先使用 WMI 原生查詢
            if let Some(board) = crate::wmi_native::queries::get_baseboard() {
                if let Some(mfr) = board.manufacturer {
                    let mfr = mfr.trim().to_string();
                    if !mfr.is_empty() {
                        return mfr;
                    }
                }
            }
            // 備用：傳統 wmic
            Self::run_command("wmic", &["baseboard", "get", "Manufacturer"])
                .map(|s| s.lines().nth(1).unwrap_or("Unknown").trim().to_string())
                .unwrap_or_else(|| "Unknown".to_string())
        }
        #[cfg(target_os = "linux")]
        {
            Self::run_command("cat", &["/sys/class/dmi/id/board_vendor"])
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|| "Unknown".to_string())
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            "Unknown".to_string()
        }
    }

    /// 獲取主機板型號
    fn get_motherboard_model() -> String {
        #[cfg(target_os = "macos")]
        {
            Self::run_command("sysctl", &["-n", "hw.model"])
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|| "Unknown".to_string())
        }
        #[cfg(target_os = "windows")]
        {
            // 優先使用 WMI 原生查詢
            if let Some(board) = crate::wmi_native::queries::get_baseboard() {
                if let Some(product) = board.product {
                    let product = product.trim().to_string();
                    if !product.is_empty() {
                        return product;
                    }
                }
            }
            // 備用：傳統 wmic
            Self::run_command("wmic", &["baseboard", "get", "Product"])
                .map(|s| s.lines().nth(1).unwrap_or("Unknown").trim().to_string())
                .unwrap_or_else(|| "Unknown".to_string())
        }
        #[cfg(target_os = "linux")]
        {
            Self::run_command("cat", &["/sys/class/dmi/id/board_name"])
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|| "Unknown".to_string())
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            "Unknown".to_string()
        }
    }

    /// 獲取主機板 ID
    fn get_motherboard_id() -> String {
        #[cfg(target_os = "macos")]
        {
            Self::run_command("ioreg", &["-rd1", "-c", "IOPlatformExpertDevice"])
                .and_then(|s| {
                    s.lines()
                        .find(|line| line.contains("IOPlatformSerialNumber"))
                        .and_then(|line| line.split('"').nth(3).map(|s| s.to_string()))
                })
                .unwrap_or_else(|| "Unknown".to_string())
        }
        #[cfg(target_os = "windows")]
        {
            if let Some(board) = crate::wmi_native::queries::get_baseboard() {
                if let Some(serial) = board
                    .serial_number
                    .as_deref()
                    .and_then(crate::wmi_native::normalize_hardware_identifier)
                {
                    return serial;
                }
            }
            if let Some(serial) = crate::wmi_native::queries::get_bios_serial() {
                return serial;
            }
            if let Some(serial) = crate::wmi_native::queries::get_system_product_serial() {
                return serial;
            }
            if let Some(uuid) = crate::wmi_native::queries::get_system_uuid() {
                return format!("SYSTEM-UUID-{uuid}");
            }
            if let Some(guid) = crate::wmi_native::queries::get_machine_guid() {
                return format!("MACHINE-GUID-{guid}");
            }
            "Unavailable".to_string()
        }
        #[cfg(target_os = "linux")]
        {
            Self::run_command("cat", &["/sys/class/dmi/id/board_serial"])
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|| "Unknown".to_string())
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            "Unknown".to_string()
        }
    }

    /// 獲取作業系統
    fn get_os() -> String {
        #[cfg(all(target_os = "windows", feature = "win7-compat"))]
        {
            use winreg::{enums::*, RegKey};
            if let Ok(key) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey_with_flags(
                r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", KEY_READ | KEY_WOW64_64KEY,
            ) {
                if let (Ok(product), Ok(version), Ok(build)) = (
                    key.get_value::<String, _>("ProductName"),
                    key.get_value::<String, _>("CurrentVersion"),
                    key.get_value::<String, _>("CurrentBuildNumber"),
                ) {
                    if !product.trim().is_empty() && !version.trim().is_empty() && !build.trim().is_empty() {
                        return format!("{} ({}, build {})", product.trim(), version.trim(), build.trim());
                    }
                }
            }
        }
        System::name()
            .map(|name| {
                let version = System::os_version().unwrap_or_default();
                format!("{} {}", name, version)
            })
            .unwrap_or_else(|| "Unknown".to_string())
    }

    /// 獲取記憶體 (GB)
    fn get_memory_gb(sys: &System) -> f64 {
        let total_bytes = sys.total_memory();
        (total_bytes as f64) / 1024.0 / 1024.0 / 1024.0
    }

    /// 獲取記憶體槽位資訊 (總槽位數, 已使用槽位數)
    /// M 系列 Mac 使用統一記憶體架構，沒有傳統的記憶體槽位，會回傳 None
    pub fn get_memory_slots() -> (Option<i32>, Option<i32>) {
        #[cfg(target_os = "macos")]
        {
            // 檢查是否為 Apple Silicon (M 系列)
            if Self::is_apple_silicon() {
                // M 系列 Mac 使用統一記憶體，沒有槽位
                return (None, None);
            }

            // Intel Mac：使用 system_profiler 獲取記憶體槽位資訊
            if let Some(output) = Self::run_command("system_profiler", &["SPMemoryDataType"]) {
                let mut total_slots = 0;
                let mut used_slots = 0;

                // 解析輸出找到 BANK 或插槽資訊
                for line in output.lines() {
                    let line = line.trim();

                    // 找到 BANK 或 DIMM 槽位
                    if line.starts_with("BANK") || line.starts_with("DIMM") {
                        total_slots += 1;

                        // 檢查下一行是否顯示有記憶體
                        // 如果有 "Size:" 且不是 "Empty"，則該槽位被使用
                    } else if line.starts_with("Size:") {
                        let size = line.split(':').nth(1).unwrap_or("").trim();
                        if !size.is_empty() && !size.contains("Empty") {
                            used_slots += 1;
                        }
                    }
                }

                if total_slots > 0 {
                    return (Some(total_slots), Some(used_slots));
                }
            }
        }

        #[cfg(target_os = "windows")]
        {
            // 優先使用 WMI 原生查詢
            {
                let total_slots = crate::wmi_native::queries::get_memory_array()
                    .and_then(|a| a.memory_devices.map(|n| n as i32));
                let used_slots = {
                    let mems = crate::wmi_native::queries::get_physical_memory();
                    if mems.is_empty() {
                        None
                    } else {
                        Some(mems.len() as i32)
                    }
                };
                if total_slots.is_some() || used_slots.is_some() {
                    return (total_slots, used_slots);
                }
            }

            // 備用方案：PowerShell
            if let Some(output) = Self::run_command(
                "powershell",
                &[
                    "-Command",
                    "Get-WmiObject Win32_PhysicalMemoryArray | Select-Object MemoryDevices | Format-Table -HideTableHeaders; Get-WmiObject Win32_PhysicalMemory | Measure-Object | Select-Object Count | Format-Table -HideTableHeaders",
                ],
            ) {
                let lines: Vec<&str> = output.lines().filter(|l| !l.trim().is_empty()).collect();
                if lines.len() >= 2 {
                    // 第一行是總槽位數
                    if let Ok(total) = lines[0].trim().parse::<i32>() {
                        // 第二行是已使用槽位數
                        if let Ok(used) = lines[1].trim().parse::<i32>() {
                            return (Some(total), Some(used));
                        }
                    }
                }
            }

            // 備用方案：只獲取已使用的槽位數
            if let Some(output) = Self::run_command(
                "powershell",
                &["-Command", "(Get-WmiObject Win32_PhysicalMemory).Count"],
            ) {
                if let Ok(used) = output.trim().parse::<i32>() {
                    // 無法獲取總槽位數，但至少有已使用的
                    return (None, Some(used));
                }
            }
        }

        #[cfg(target_os = "linux")]
        {
            // Linux: 使用 dmidecode (需要 root 權限)
            if let Some(output) = Self::run_command("sudo", &["dmidecode", "-t", "memory"]) {
                let mut total_slots = 0;
                let mut used_slots = 0;
                let mut in_device_section = false;

                for line in output.lines() {
                    let line = line.trim();

                    if line.starts_with("Memory Device") {
                        in_device_section = true;
                        total_slots += 1;
                    } else if in_device_section && line.starts_with("Size:") {
                        let size = line.split(':').nth(1).unwrap_or("").trim();
                        if !size.starts_with("No Module") && !size.is_empty() {
                            used_slots += 1;
                        }
                        in_device_section = false;
                    }
                }

                if total_slots > 0 {
                    return (Some(total_slots), Some(used_slots));
                }
            }

            // 備用方案：不需要 sudo
            if let Some(output) = Self::run_command("dmidecode", &["-t", "memory"]) {
                let mut total_slots = 0;
                let mut used_slots = 0;
                let mut in_device_section = false;

                for line in output.lines() {
                    let line = line.trim();

                    if line.starts_with("Memory Device") {
                        in_device_section = true;
                        total_slots += 1;
                    } else if in_device_section && line.starts_with("Size:") {
                        let size = line.split(':').nth(1).unwrap_or("").trim();
                        if !size.starts_with("No Module") && !size.is_empty() {
                            used_slots += 1;
                        }
                        in_device_section = false;
                    }
                }

                if total_slots > 0 {
                    return (Some(total_slots), Some(used_slots));
                }
            }
        }

        // 無法獲取槽位資訊
        (None, None)
    }

    /// 檢查是否為 Apple Silicon (M 系列晶片)
    #[cfg(target_os = "macos")]
    fn is_apple_silicon() -> bool {
        // 檢查架構
        let arch = std::env::consts::ARCH;
        if arch == "aarch64" {
            return true;
        }

        // 備用檢查：使用 sysctl
        if let Some(output) = Self::run_command("sysctl", &["-n", "machdep.cpu.brand_string"]) {
            let brand = output.to_lowercase();
            if brand.contains("apple") {
                return true;
            }
        }

        false
    }

    /// 獲取顯示卡
    fn get_graphics_card() -> String {
        #[cfg(target_os = "macos")]
        {
            Self::run_command("system_profiler", &["SPDisplaysDataType"])
                .and_then(|s| {
                    s.lines()
                        .find(|line| line.contains("Chipset Model"))
                        .map(|line| {
                            line.split(':')
                                .nth(1)
                                .unwrap_or("Unknown")
                                .trim()
                                .to_string()
                        })
                })
                .unwrap_or_else(|| "Unknown".to_string())
        }
        #[cfg(target_os = "windows")]
        {
            // 優先使用 WMI 原生查詢
            if let Some(gpus) = crate::wmi_native::queries::get_video_controllers() {
                return gpus;
            }
            // 備用：傳統 wmic
            Self::run_command("wmic", &["path", "win32_videocontroller", "get", "name"])
                .map(|s| {
                    let gpus: Vec<&str> = s
                        .lines()
                        .skip(1) // 跳過 "Name" 標題行
                        .map(|l| l.trim())
                        .filter(|l| !l.is_empty())
                        .collect();
                    if gpus.is_empty() {
                        "Unknown".to_string()
                    } else {
                        gpus.join(" / ")
                    }
                })
                .unwrap_or_else(|| "Unknown".to_string())
        }
        #[cfg(target_os = "linux")]
        {
            Self::run_command("lspci", &["-v"])
                .and_then(|s| {
                    s.lines()
                        .find(|line| line.contains("VGA"))
                        .map(|line| line.to_string())
                })
                .unwrap_or_else(|| "Unknown".to_string())
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            "Unknown".to_string()
        }
    }

    /// 獲取硬碟列表（去重並包含 SMART 狀態）
    fn get_disks() -> Vec<DiskInfo> {
        let disks = Disks::new_with_refreshed_list();
        let mut disk_map: HashMap<String, DiskInfo> = HashMap::new();
        #[cfg(target_os = "macos")]
        let mut macos_disks = crate::macos_disk::Collector::new();

        // Windows: 預先建立 drive letter → physical disk index 映射 + WMI 磁碟資訊
        #[cfg(target_os = "windows")]
        let letter_to_index = crate::wmi_native::queries::get_drive_letter_to_disk_index();
        #[cfg(target_os = "windows")]
        let wmi_disks = crate::wmi_native::queries::get_disk_drives();
        #[cfg(target_os = "windows")]
        let mut physical_health=HashMap::new();

        for disk in disks.iter() {
            let name = disk.name().to_string_lossy().to_string();
            let mount_point = disk.mount_point().to_string_lossy().to_string();
            #[cfg(target_os = "windows")]
            let serial_number = mount_point.chars().next()
                .and_then(|c| letter_to_index.get(&c.to_ascii_uppercase()))
                .and_then(|index| wmi_disks.iter().find(|d| d.index == Some(*index)))
                .and_then(|d| d.serial_number.as_deref())
                .and_then(crate::wmi_native::normalize_hardware_identifier).unwrap_or_default();
            #[cfg(not(target_os = "windows"))]
            let serial_number = String::new();

            // 使用磁碟名稱作為 key 來去重
            // 如果名稱為空，使用掛載點
            #[cfg(target_os = "windows")]
            let key=mount_point.clone();
            #[cfg(not(target_os = "windows"))]
            let key = if name.is_empty() {
                mount_point.clone()
            } else {
                name.clone()
            };

            // 跳過系統分區和快照（macOS）
            if mount_point.contains("/System/Volumes") && mount_point != "/System/Volumes/Data" {
                continue;
            }

            // 如果已存在同名磁碟，只保留根掛載點或容量較大的
            if let Some(existing) = disk_map.get(&key) {
                let new_total = disk.total_space() as f64;
                if existing.total_gb * 1024.0 * 1024.0 * 1024.0 >= new_total {
                    continue;
                }
            }

            let total_gb = (disk.total_space() as f64) / 1024.0 / 1024.0 / 1024.0;
            let available_gb = (disk.available_space() as f64) / 1024.0 / 1024.0 / 1024.0;

            // Windows: 使用 WMI + IOCTL 取得磁碟資訊
            #[cfg(target_os = "windows")]
            let (smart_status, disk_type, model, temperature_c, health_diagnostics) = {
                let drive_letter = mount_point
                    .chars()
                    .next()
                    .filter(|c| c.is_ascii_alphabetic())
                    .map(|c| c.to_ascii_uppercase());

                let disk_index = drive_letter.and_then(|l| letter_to_index.get(&l).copied());

                // 從 WMI 取得 model / media_type / interface_type
                let wmi_disk =
                    disk_index.and_then(|idx| wmi_disks.iter().find(|d| d.index == Some(idx)));

                let model = wmi_disk
                    .and_then(|d| d.model.clone())
                    .unwrap_or_else(|| Self::get_disk_model(&name, &mount_point));

                let disk_type = if let Some(d) = wmi_disk {
                    let iface = d.interface_type.as_deref().unwrap_or("");
                    let media = d.media_type.as_deref().unwrap_or("");
                    if iface.eq_ignore_ascii_case("USB") {
                        "USB".to_string()
                    } else if media.contains("SSD") || media.contains("Solid") {
                        "SSD".to_string()
                    } else if media.contains("HDD") || media.contains("Fixed") {
                        // "Fixed hard disk media" 可能是 SSD 也可能是 HDD
                        // 嘗試用 NVMe interface 判斷
                        if iface.eq_ignore_ascii_case("NVMe") || iface.eq_ignore_ascii_case("SCSI")
                        {
                            "SSD".to_string()
                        } else {
                            Self::get_disk_type(&name, &mount_point)
                        }
                    } else {
                        Self::get_disk_type(&name, &mount_point)
                    }
                } else {
                    Self::get_disk_type(&name, &mount_point)
                };

                // SMART via IOCTL
                let health = disk_index.map(|idx| physical_health.entry(idx)
                    .or_insert_with(||crate::disk_health::merge_win32_status(
                        crate::disk_health::get_disk_health(idx,&serial_number,&model),
                        wmi_disk.and_then(|d|d.status.as_deref()).unwrap_or(""))).clone());

                let smart_status = health
                    .as_ref()
                    .map(|h| h.status.clone())
                    .unwrap_or_else(|| Self::get_disk_smart_status(&name, &mount_point));

                let temperature_c = health.as_ref().and_then(|h| h.temperature_c);
                let health_diagnostics=health.map(|h|h.diagnostics).unwrap_or(serde_json::Value::Null);

                (smart_status, disk_type, model, temperature_c, health_diagnostics)
            };

            #[cfg(target_os = "macos")]
            let (smart_status, disk_type, model, temperature_c) = macos_disks.details(&mount_point);
            #[cfg(not(target_os = "windows"))]
            let health_diagnostics=serde_json::Value::Null;

            #[cfg(not(any(target_os = "windows", target_os = "macos")))]
            let (smart_status, disk_type, model, temperature_c) = {
                let smart_status = Self::get_disk_smart_status(&name, &mount_point);
                let disk_type = Self::get_disk_type(&name, &mount_point);
                let model = Self::get_disk_model(&name, &mount_point);
                let temperature_c: Option<u16> = None;
                (smart_status, disk_type, model, temperature_c)
            };

            disk_map.insert(
                key,
                DiskInfo {
                    health_diagnostics,
                    serial_number,
                    name: if name.is_empty() {
                        mount_point.clone()
                    } else {
                        name
                    },
                    model,
                    mount_point,
                    total_gb,
                    available_gb,
                    file_system: disk.file_system().to_string_lossy().to_string(),
                    smart_status,
                    disk_type,
                    temperature_c,
                },
            );
        }

        disk_map.into_values().collect()
    }

    /// 獲取磁碟 SMART 狀態
    fn get_disk_smart_status(_name: &str, _mount_point: &str) -> String {
        #[cfg(target_os = "macos")]
        {
            crate::macos_disk::Collector::new().details(_mount_point).0
        }

        #[cfg(target_os = "windows")]
        {
            // 從掛載點（如 C:\）取磁碟代號，透過 Get-Partition | Get-Disk 找到對應的物理磁碟
            let drive = _mount_point
                .chars()
                .next()
                .filter(|c| c.is_ascii_alphabetic())
                .map(|c| c.to_ascii_uppercase())
                .unwrap_or('C');
            let cmd = format!(
                "$n = (Get-Partition -DriveLetter '{drive}' -ErrorAction SilentlyContinue | Get-Disk -ErrorAction SilentlyContinue | Select-Object -First 1).Number; if ($null -ne $n) {{ (Get-WmiObject -Query \"SELECT Status FROM Win32_DiskDrive WHERE Index=$n\").Status }}",
                drive = drive
            );
            Self::run_command("powershell", &["-Command", &cmd])
                .map(|s| match s.trim() {
                    "OK" => "正常".to_string(),
                    "Pred Fail" => "預測故障".to_string(),
                    s if !s.is_empty() => s.to_string(),
                    _ => "未知".to_string(),
                })
                .unwrap_or_else(|| "未知".to_string())
        }

        #[cfg(target_os = "linux")]
        {
            // 嘗試使用 smartctl
            let device = format!("/dev/{}", name);
            Self::run_command("smartctl", &["-H", &device])
                .map(|s| {
                    if s.contains("PASSED") {
                        "正常".to_string()
                    } else if s.contains("FAILED") {
                        "故障".to_string()
                    } else {
                        "未知".to_string()
                    }
                })
                .unwrap_or_else(|| "未知".to_string())
        }

        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            "不支援".to_string()
        }
    }

    /// 獲取磁碟類型 (SSD/HDD/USB)
    fn get_disk_type(_name: &str, _mount_point: &str) -> String {
        #[cfg(target_os = "macos")]
        {
            crate::macos_disk::Collector::new().details(_mount_point).1
        }

        #[cfg(target_os = "windows")]
        {
            // 從掛載點（如 C:\）取磁碟代號，透過 Get-Partition | Get-Disk | Get-PhysicalDisk 查類型
            // MediaType 為 "Unspecified" 時（常見於 WD/Seagate HDD），改用 SpindleSpeed 判斷
            let drive = _mount_point
                .chars()
                .next()
                .filter(|c| c.is_ascii_alphabetic())
                .map(|c| c.to_ascii_uppercase())
                .unwrap_or('C');
            let cmd = format!(
                "$n = (Get-Partition -DriveLetter '{drive}' -ErrorAction SilentlyContinue | Get-Disk -ErrorAction SilentlyContinue | Select-Object -First 1).Number; if ($null -ne $n) {{ $p = Get-Disk -Number $n -ErrorAction SilentlyContinue | Get-PhysicalDisk -ErrorAction SilentlyContinue | Select-Object -First 1; if ($p) {{ $mt = if ($p.MediaType -ne 'Unspecified') {{ $p.MediaType }} elseif ($p.SpindleSpeed -gt 0) {{ 'HDD' }} elseif ($p.BusType -eq 'USB') {{ 'USB' }} else {{ 'HDD' }}; Write-Output \"$mt $($p.BusType)\" }} }}",
                drive = drive
            );
            if let Some(output) = Self::run_command("powershell", &["-Command", &cmd]) {
                let out = output.to_uppercase();
                if out.contains("USB") {
                    return "USB".to_string();
                } else if out.contains("SSD") || out.contains("SOLID") {
                    return "SSD".to_string();
                } else if out.contains("HDD") || out.contains("ROTATING") {
                    return "HDD".to_string();
                }
            }
            "Unknown".to_string()
        }

        #[cfg(target_os = "linux")]
        {
            // 檢查是否為 USB（通過 /sys/block/*/device/removable 或 USB 路徑）
            let usb_path = format!("/sys/block/{}/device/../../driver", _name);
            if let Ok(driver) = std::fs::read_link(&usb_path) {
                if driver.to_string_lossy().contains("usb") {
                    return "USB".to_string();
                }
            }

            // 檢查是否為 SSD
            let rotational_path = format!("/sys/block/{}/queue/rotational", _name);
            std::fs::read_to_string(&rotational_path)
                .map(|s| {
                    if s.trim() == "0" {
                        "SSD".to_string()
                    } else {
                        "HDD".to_string()
                    }
                })
                .unwrap_or_else(|_| "Unknown".to_string())
        }

        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            "Unknown".to_string()
        }
    }

    /// 獲取磁碟型號
    fn get_disk_model(_name: &str, _mount_point: &str) -> String {
        #[cfg(target_os = "macos")]
        {
            crate::macos_disk::Collector::new().details(_mount_point).2
        }

        #[cfg(target_os = "windows")]
        {
            // 從掛載點（如 C:\）取磁碟代號，透過 Get-Partition | Get-Disk 找到對應物理磁碟的型號
            let drive = _mount_point
                .chars()
                .next()
                .filter(|c| c.is_ascii_alphabetic())
                .map(|c| c.to_ascii_uppercase())
                .unwrap_or('C');
            let cmd = format!(
                "$d = Get-Partition -DriveLetter '{drive}' -ErrorAction SilentlyContinue | Get-Disk -ErrorAction SilentlyContinue | Select-Object -First 1; if ($d) {{ Write-Output $d.FriendlyName }}",
                drive = drive
            );
            Self::run_command("powershell", &["-Command", &cmd])
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Unknown".to_string())
        }

        #[cfg(target_os = "linux")]
        {
            // 嘗試從 /sys/block/*/device/model 讀取
            let model_path = format!("/sys/block/{}/device/model", _name);
            std::fs::read_to_string(&model_path)
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|_| {
                    // 備用：使用 lsblk
                    Self::run_command("lsblk", &["-d", "-o", "NAME,MODEL"])
                        .and_then(|s| {
                            s.lines().find(|line| line.starts_with(_name)).map(|line| {
                                line.split_whitespace()
                                    .skip(1)
                                    .collect::<Vec<_>>()
                                    .join(" ")
                            })
                        })
                        .unwrap_or_else(|| "Unknown".to_string())
                })
        }

        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            "Unknown".to_string()
        }
    }

    /// 獲取記憶體模組詳細資訊列表
    pub fn get_memory_modules() -> Vec<MemoryModuleInfo> {
        let mut modules = Vec::new();

        #[cfg(target_os = "macos")]
        {
            // 檢查是否為 Apple Silicon
            if Self::is_apple_silicon() {
                // M 系列使用統一記憶體
                // 從 system_profiler 取得容量、類型、製造商
                let chip_name = Self::run_command("sysctl", &["-n", "machdep.cpu.brand_string"])
                    .map(|s| s.trim().to_string())
                    .unwrap_or_else(|| "Apple Silicon".to_string());

                let mut mem_size = String::new();
                let mut mem_type = "Unified Memory".to_string();
                let mut manufacturer = String::new();

                if let Some(output) = Self::run_command("system_profiler", &["SPMemoryDataType"]) {
                    for line in output.lines() {
                        if let Some((key, val)) = line.split_once(':') {
                            let key = key.trim();
                            let val = val.trim().to_string();
                            match key {
                                "Memory" => mem_size = val,
                                "Type" => mem_type = val,
                                "Manufacturer" => manufacturer = val,
                                _ => {}
                            }
                        }
                    }
                }

                // 備用：如果 system_profiler 沒給容量就用 sysinfo
                if mem_size.is_empty() {
                    let mut sys = System::new_all();
                    sys.refresh_all();
                    let total_gb = (sys.total_memory() as f64) / 1024.0 / 1024.0 / 1024.0;
                    mem_size = format!("{:.0} GB", total_gb);
                }

                modules.push(MemoryModuleInfo {
                    slot: "Unified".to_string(),
                    size: mem_size,
                    memory_type: mem_type,
                    speed: String::new(),
                    manufacturer,
                    part_number: chip_name,
                    serial_number: String::new(),
                });
            } else {
                // Intel Mac: 使用 system_profiler 解析每個 BANK
                if let Some(output) = Self::run_command("system_profiler", &["SPMemoryDataType"]) {
                    let mut current_module = MemoryModuleInfo::default();
                    let mut in_module = false;

                    for line in output.lines() {
                        let line = line.trim();

                        // 找到 BANK 或 DIMM 開頭的行（槽位名稱）
                        if line.starts_with("BANK") || line.starts_with("DIMM") {
                            // 保存上一個模組
                            if in_module
                                && !current_module.size.is_empty()
                                && !current_module.size.contains("Empty")
                            {
                                modules.push(current_module.clone());
                            }
                            let slot_name = line.trim_end_matches(':').to_string();
                            current_module = MemoryModuleInfo {
                                slot: slot_name,
                                ..Default::default()
                            };
                            in_module = true;
                        } else if in_module {
                            if let Some((key, val)) = line.split_once(':') {
                                let key = key.trim();
                                let val = val.trim().to_string();
                                match key {
                                    "Size" => current_module.size = val,
                                    "Type" => current_module.memory_type = val,
                                    "Speed" => current_module.speed = val,
                                    "Manufacturer" => current_module.manufacturer = val,
                                    "Part Number" => current_module.part_number = val,
                                    "Serial Number" => current_module.serial_number = val,
                                    _ => {}
                                }
                            }
                        }
                    }
                    // 保存最後一個模組
                    if in_module
                        && !current_module.size.is_empty()
                        && !current_module.size.contains("Empty")
                    {
                        modules.push(current_module);
                    }
                }
            }
        }

        #[cfg(target_os = "windows")]
        {
            // 優先使用 WMI 原生查詢
            let wmi_mems = crate::wmi_native::queries::get_physical_memory();
            if !wmi_mems.is_empty() {
                for m in wmi_mems {
                    let size = m
                        .capacity
                        .map(|b| format!("{} GB", b / 1024 / 1024 / 1024))
                        .unwrap_or_default();
                    let speed = m.speed.map(|s| format!("{} MHz", s)).unwrap_or_default();
                    let memory_type = m
                        .smbios_memory_type
                        .map(|t| match t {
                            20 => "DDR".to_string(),
                            21 => "DDR2".to_string(),
                            24 => "DDR3".to_string(),
                            26 => "DDR4".to_string(),
                            34 => "DDR5".to_string(),
                            other => format!("Type {}", other),
                        })
                        .unwrap_or_default();
                    modules.push(MemoryModuleInfo {
                        slot: m.device_locator.unwrap_or_default(),
                        size,
                        memory_type,
                        speed,
                        manufacturer: m.manufacturer.unwrap_or_default(),
                        part_number: m.part_number.unwrap_or_default(),
                        serial_number: m.serial_number.unwrap_or_default(),
                    });
                }
                return modules;
            }

            // 備用：PowerShell 取得 Win32_PhysicalMemory
            if let Some(output) = Self::run_command(
                "powershell",
                &[
                    "-Command",
                    "Get-WmiObject Win32_PhysicalMemory | Select-Object DeviceLocator, Capacity, Speed, Manufacturer, PartNumber, SerialNumber, SMBIOSMemoryType | Format-List",
                ],
            ) {
                let mut current_module = MemoryModuleInfo::default();
                let mut has_data = false;

                for line in output.lines() {
                    let line = line.trim();
                    if line.is_empty() {
                        if has_data {
                            modules.push(current_module.clone());
                            current_module = MemoryModuleInfo::default();
                            has_data = false;
                        }
                        continue;
                    }

                    if let Some((key, val)) = line.split_once(':') {
                        let key = key.trim();
                        let val = val.trim().to_string();
                        has_data = true;
                        match key {
                            "DeviceLocator" => current_module.slot = val,
                            "Capacity" => {
                                // 單位是 bytes，轉成 GB
                                if let Ok(bytes) = val.parse::<u64>() {
                                    let gb = bytes / 1024 / 1024 / 1024;
                                    current_module.size = format!("{} GB", gb);
                                } else {
                                    current_module.size = val;
                                }
                            }
                            "Speed" => current_module.speed = format!("{} MHz", val),
                            "Manufacturer" => current_module.manufacturer = val,
                            "PartNumber" => current_module.part_number = val,
                            "SerialNumber" => current_module.serial_number = val,
                            "SMBIOSMemoryType" => {
                                current_module.memory_type = match val.as_str() {
                                    "20" => "DDR".to_string(),
                                    "21" => "DDR2".to_string(),
                                    "24" => "DDR3".to_string(),
                                    "26" => "DDR4".to_string(),
                                    "34" => "DDR5".to_string(),
                                    other => format!("Type {}", other),
                                };
                            }
                            _ => {}
                        }
                    }
                }
                if has_data {
                    modules.push(current_module);
                }
            }
        }

        #[cfg(target_os = "linux")]
        {
            // 使用 dmidecode (可能需要 sudo)
            let output = Self::run_command("sudo", &["dmidecode", "-t", "memory"])
                .or_else(|| Self::run_command("dmidecode", &["-t", "memory"]));

            if let Some(output) = output {
                let mut current_module = MemoryModuleInfo::default();
                let mut in_device = false;
                let mut has_size = false;

                for line in output.lines() {
                    let line = line.trim();

                    if line.starts_with("Memory Device") {
                        // 保存上一個
                        if in_device && has_size {
                            modules.push(current_module.clone());
                        }
                        current_module = MemoryModuleInfo::default();
                        in_device = true;
                        has_size = false;
                    } else if in_device {
                        if let Some((key, val)) = line.split_once(':') {
                            let key = key.trim();
                            let val = val.trim().to_string();
                            match key {
                                "Size" => {
                                    if !val.starts_with("No Module") && !val.is_empty() {
                                        current_module.size = val;
                                        has_size = true;
                                    }
                                }
                                "Locator" => current_module.slot = val,
                                "Type" => current_module.memory_type = val,
                                "Speed" => {
                                    if current_module.speed.is_empty() {
                                        current_module.speed = val;
                                    }
                                }
                                "Manufacturer" => current_module.manufacturer = val,
                                "Part Number" => current_module.part_number = val,
                                "Serial Number" => current_module.serial_number = val,
                                _ => {}
                            }
                        }
                    }
                }
                if in_device && has_size {
                    modules.push(current_module);
                }
            }
        }

        modules
    }

    /// 執行命令並獲取輸出（帶超時保護，避免 PowerShell 等外部命令卡住）
    fn run_command(cmd: &str, args: &[&str]) -> Option<String> {
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            use std::time::{Duration, Instant};
            const CREATE_NO_WINDOW: u32 = 0x08000000;

            let mut child = Command::new(cmd)
                .args(args)
                .creation_flags(CREATE_NO_WINDOW)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .ok()?;

            // 最多等 10 秒
            let timeout = Duration::from_secs(10);
            let start = Instant::now();
            loop {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        if status.success() {
                            let output = child.wait_with_output().ok()?;
                            return String::from_utf8(output.stdout).ok();
                        } else {
                            return None;
                        }
                    }
                    Ok(None) => {
                        if start.elapsed() > timeout {
                            let _ = child.kill();
                            let _ = child.wait();
                            return None;
                        }
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    Err(_) => return None,
                }
            }
        }

        #[cfg(not(target_os = "windows"))]
        {
            Command::new(cmd)
                .args(args)
                .output()
                .ok()
                .and_then(|output| {
                    if output.status.success() {
                        String::from_utf8(output.stdout).ok()
                    } else {
                        None
                    }
                })
        }
    }
}
