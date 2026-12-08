use crate::api::{ApiClient, API_CLIENT};
use crate::notification_state;
use crate::system_info::{MemoryModuleInfo, SystemInfo};
use crate::updater_client::version::check_for_updates;
use crate::Route;
use dioxus::prelude::*;

/// 主控制台頁面（登入後）
#[component]
pub fn Dashboard() -> Element {
    let nav = navigator();

    // 獲取 API Client
    let client = API_CLIENT.get_or_init(ApiClient::new);

    // 檢查是否已登入
    let is_logged_in = client.is_logged_in();
    let user_name = client.get_user_name().unwrap_or_else(|| "客戶".to_string());

    // 如果未登入，重定向到登入頁面
    if !is_logged_in {
        nav.push(Route::Login {});
        return rsx! {
            div { class: "min-h-[calc(100vh-46px)] flex items-center justify-center",
                p { "正在跳轉到登入頁面..." }
            }
        };
    }

    // 系統資訊（先用預設值，背景載入）
    let mut system_info = use_signal(SystemInfo::default);
    let mut system_info_loaded = use_signal(|| false);
    let mut system_info_started = use_signal(|| false);
    let mut system_details_finished = use_signal(|| false);
    let mut system_disks_finished = use_signal(|| false);

    // 記憶體模組資訊
    let mut memory_modules = use_signal(|| Vec::<MemoryModuleInfo>::new());

    // 外網 IP（異步獲取）
    let mut external_ip = use_signal(|| "載入中...".to_string());

    // 自動更新檢查狀態
    let mut update_checked = use_signal(|| false);
    let mut has_update = use_signal(|| false);
    let mut update_version = use_signal(|| String::new());
    let mut is_mandatory = use_signal(|| false);

    // 異步獲取系統資訊和外網 IP（只執行一次）
    use_effect(move || {
        if !system_info_started() {
            system_info_started.set(true);

            // 首屏只收集不依賴 WMI/SMART 的基本資料。
            spawn(async move {
                let started = std::time::Instant::now();
                let info = tokio::task::spawn_blocking(SystemInfo::collect_dashboard_basic_cached)
                    .await
                    .unwrap_or_default();
                system_info.set(info);
                system_info_loaded.set(true);
                crate::app_log::log(&format!(
                    "Dashboard basic info ready: elapsed_ms={}",
                    started.elapsed().as_millis()
                ));
            });

            // 完整硬體資訊可能碰到異常 WMI/磁碟驅動，UI 最多等待 12 秒。
            spawn(async move {
                let started = std::time::Instant::now();
                // Both functions share the thread-local WMI connection when
                // they run on the same blocking thread.
                let collect = tokio::task::spawn_blocking(|| {
                    (
                        SystemInfo::collect_fast_cached(),
                        SystemInfo::get_memory_modules_cached(),
                    )
                });
                let mut details_ready = false;
                match tokio::time::timeout(std::time::Duration::from_secs(12), collect).await {
                    Ok(Ok((info, modules))) => {
                        system_info.set(info);
                        memory_modules.set(modules);
                        details_ready = true;
                        crate::app_log::log(&format!(
                            "Dashboard detail and memory info ready: elapsed_ms={}",
                            started.elapsed().as_millis()
                        ));
                    }
                    Ok(Err(e)) => crate::app_log::log(&format!(
                        "Dashboard detail collection task failed: {e:?}"
                    )),
                    Err(_) => crate::app_log::log(
                        "Dashboard detail collection timed out after 12 seconds",
                    ),
                }
                system_details_finished.set(true);

                // 不和主機板 WMI 查詢競爭；主資訊若已超時，也不再加重 WMI 負載。
                if details_ready {
                    let started = std::time::Instant::now();
                    let collect =
                        tokio::task::spawn_blocking(SystemInfo::get_dashboard_disks_cached);
                    match tokio::time::timeout(std::time::Duration::from_secs(20), collect).await {
                        Ok(Ok(disks)) => {
                            system_info.write().disks = disks;
                            crate::app_log::log(&format!(
                                "Dashboard disks ready: elapsed_ms={}",
                                started.elapsed().as_millis()
                            ));
                        }
                        Ok(Err(e)) => crate::app_log::log(&format!(
                            "Dashboard disk collection task failed: {e:?}"
                        )),
                        Err(_) => crate::app_log::log(
                            "Dashboard disk collection timed out after 20 seconds",
                        ),
                    }
                }
                system_disks_finished.set(true);
            });

            // 同時獲取外網 IP
            spawn(async move {
                // 查詢對外 IP 會連到第三方服務；關閉資料回報時不查。
                if !crate::privacy_setting::inventory_reporting_enabled() {
                    external_ip.set("未查詢（已關閉資料回報）".to_string());
                    return;
                }
                let ip_client = reqwest::Client::builder()
                    .connect_timeout(std::time::Duration::from_secs(3))
                    .timeout(std::time::Duration::from_secs(5))
                    .build();
                let ip = match ip_client {
                    Ok(client) => match client.get("https://api.ipify.org").send().await {
                        Ok(resp) => resp.text().await.unwrap_or_else(|_| "無法獲取".to_string()),
                        Err(_) => "無法獲取".to_string(),
                    },
                    Err(_) => "無法獲取".to_string(),
                };
                external_ip.set(ip);
            });
        }
    });

    // 啟動時自動檢查更新（只執行一次）
    use_effect(move || {
        if !update_checked() {
            update_checked.set(true);

            spawn(async move {
                match check_for_updates().await {
                    Ok(Some(info)) => {
                        has_update.set(true);
                        update_version.set(info.latest_version.clone());
                        is_mandatory.set(info.is_mandatory);

                        // 顯示系統通知
                        if info.is_mandatory {
                            notification_state::show_native_notification(
                                "強制更新",
                                "檢測到強制更新，請前往更新頁面更新",
                            );
                        } else {
                            notification_state::show_native_notification(
                                "可用更新",
                                &format!("發現新版本 {}，可前往更新頁面查看", info.latest_version),
                            );
                        }
                    }
                    Ok(None) => {
                        // 已是最新版本，不顯示通知
                    }
                    Err(_) => {
                        // 更新檢查失敗，靜默處理
                    }
                }
            });
        }
    });

    // 監聽強制登出事件
    use_effect(move || {
        spawn(async move {
            if let Some(mut event_receiver) = notification_state::subscribe_notifications() {
                while let Ok(event) = event_receiver.recv().await {
                    if let notification_state::NotificationEvent::ForceLogout { .. } = event {
                        nav.push(Route::Login {});
                    }
                }
            }
        });
    });

    // 登出狀態
    let mut is_logging_out = use_signal(|| false);

    // 登出處理
    let handle_logout = move |_| {
        spawn(async move {
            is_logging_out.set(true);
            let client = API_CLIENT.get_or_init(ApiClient::new);
            let _ = client.logout().await;
            nav.push(Route::Login {});
        });
    };

    let info = system_info();
    let is_loading = !system_info_loaded() || info.cpu_model.is_empty();

    // 輔助函數：如果值為空則顯示「載入中...」
    let display_value = |value: &str| -> String {
        if value.is_empty() {
            if system_details_finished() {
                "無法取得".to_string()
            } else {
                "載入中...".to_string()
            }
        } else {
            value.to_string()
        }
    };

    rsx! {
        div { class: "h-[calc(100vh-46px)] bg-slate-100 dark:bg-gray-900 flex overflow-hidden",

            // ===== 左側 Sidebar =====
            Sidebar {
                user_name: user_name.clone(),
                is_logging_out: is_logging_out(),
                on_logout: handle_logout,
                current_page: "dashboard",
                has_update: has_update(),
                is_mandatory_update: is_mandatory(),
            }

            // ===== 右側主內容區 =====
            main { class: "flex-1 h-[calc(100vh-46px)] overflow-y-auto",

                // 主要內容
                div { class: "p-8",

                    // 頁面標題
                    div { class: "mb-8",
                        h1 { class: "text-2xl font-bold text-slate-900 dark:text-white",
                            "系統資訊儀表板"
                        }
                        p { class: "text-slate-600 dark:text-slate-400 mt-1",
                            "本機電腦硬體與軟體資訊"
                            if is_loading {
                                span { class: "ml-2 text-blue-500", "（資料載入中...）" }
                            }
                        }
                    }

                    crate::views::device_note::DeviceNoteEditor {}
                    // 系統資訊卡片網格
                    div { class: "grid grid-cols-1 md:grid-cols-2 xl:grid-cols-3 gap-6 animate-fade-in",

                        // CPU 資訊卡片
                        InfoCard {
                            icon: "🖥️",
                            title: "處理器資訊",
                            items: vec![
                                ("CPU 型號", display_value(&info.cpu_model)),
                                (
                                    "CPU 核心數",
                                    if info.cpu_cores > 0 {
                                        info.cpu_cores.to_string()
                                    } else {
                                        "載入中...".to_string()
                                    },
                                ),
                                ("CPU ID", display_value(&info.cpu_id)),
                                ("系統型別", display_value(&info.system_type)),
                            ],
                        }

                        // 網路資訊卡片
                        InfoCard {
                            icon: "🌐",
                            title: "網路資訊",
                            items: vec![
                                ("主機名稱", display_value(&info.hostname)),
                                ("內網 IP", display_value(&info.internal_ip)),
                                ("外網 IP", external_ip().clone()),
                            ],
                        }

                        // 主機板資訊卡片
                        InfoCard {
                            icon: "🔲",
                            title: "主機板資訊",
                            items: vec![
                                ("廠牌", display_value(&info.motherboard_vendor)),
                                ("型號", display_value(&info.motherboard_model)),
                                ("序號", display_value(&info.motherboard_id)),
                            ],
                        }

                        // 系統資訊卡片
                        InfoCard {
                            icon: "💻",
                            title: "作業系統",
                            items: vec![
                                ("作業系統", display_value(&info.os)),
                                (
                                    "記憶體",
                                    if info.memory_gb > 0.0 {
                                        let mut mem_info = format!("{:.1} GB", info.memory_gb);

                                        // 添加槽位資訊
                                        match (info.memory_total_slots, info.memory_used_slots) {
                                            (Some(total), Some(used)) => {
                                                mem_info.push_str(&format!(" ({}/{} 槽位)", used, total));
                                            }
                                            (None, Some(used)) => {
                                                mem_info.push_str(&format!(" ({} 槽位)", used));
                                            }
                                            (None, None) => {
                                                // M 系列 Mac 使用統一記憶體，沒有槽位
                                                // 用 cpu_model 判斷（避免 Rosetta 下 ARCH 誤判）
                                                let cpu_lower = info.cpu_model.to_lowercase();
                                                if cpu_lower.contains("apple") {
                                                    mem_info.push_str(" (統一記憶體)");
                                                }
                                            }
                                            _ => {}
                                        }

                                        mem_info
                                    } else {
                                        "載入中...".to_string()
                                    },
                                ),
                                ("顯示卡", display_value(&info.graphics_card)),
                            ],
                        }
                    }

                    // MAC 地址列表
                    div {
                        class: "mt-8 animate-slide-up",
                        style: "animation-delay: 0.1s",
                        div { class: "bg-white/80 backdrop-blur-md dark:bg-gray-800/80 rounded-2xl shadow-sm border border-slate-200/60 dark:border-gray-700/60 overflow-hidden",
                            div { class: "px-6 py-5 border-b border-slate-100 dark:border-gray-700/50 flex items-center gap-4 bg-slate-50/50 dark:bg-gray-800/50",
                                div { class: "w-12 h-12 rounded-xl bg-indigo-50 dark:bg-indigo-900/20 flex items-center justify-center text-2xl shadow-sm",
                                    crate::components::UiIcon { symbol: "🔌" }
                                }
                                h3 { class: "text-xl font-bold text-slate-800 dark:text-white",
                                    "網路卡 MAC 地址"
                                }
                            }
                            div { class: "overflow-x-auto custom-scrollbar",
                                table { class: "w-full",
                                    thead { class: "bg-slate-50/80 dark:bg-gray-900/80 border-b border-slate-200 dark:border-gray-700",
                                        tr {
                                            th { class: "px-6 py-4 text-left text-xs font-bold text-slate-500 dark:text-slate-400 uppercase tracking-wider",
                                                "網卡名稱"
                                            }
                                            th { class: "px-6 py-4 text-left text-xs font-bold text-slate-500 dark:text-slate-400 uppercase tracking-wider",
                                                "MAC 地址"
                                            }
                                        }
                                    }
                                    tbody { class: "divide-y divide-slate-100 dark:divide-gray-800",
                                        for mac_info in info.mac_addresses.iter() {
                                            tr { class: "hover:bg-blue-50/50 dark:hover:bg-gray-700/50 transition-colors duration-150",
                                                td { class: "px-6 py-4 whitespace-nowrap text-sm font-semibold text-slate-800 dark:text-slate-200",
                                                    "{mac_info.interface}"
                                                }
                                                td { class: "px-6 py-4 whitespace-nowrap text-sm text-slate-600 dark:text-slate-400 font-mono bg-slate-50 dark:bg-gray-900/50 rounded-md inline-block mt-2 mb-2 ml-6 border border-slate-100 dark:border-gray-800",
                                                    "{mac_info.mac}"
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    // 記憶體模組列表
                    div {
                        class: "mt-8 animate-slide-up",
                        style: "animation-delay: 0.2s",
                        div { class: "bg-white/80 backdrop-blur-md dark:bg-gray-800/80 rounded-2xl shadow-sm border border-slate-200/60 dark:border-gray-700/60 overflow-hidden",
                            div { class: "px-6 py-5 border-b border-slate-100 dark:border-gray-700/50 flex items-center gap-4 bg-slate-50/50 dark:bg-gray-800/50",
                                div { class: "w-12 h-12 rounded-xl bg-purple-50 dark:bg-purple-900/20 flex items-center justify-center text-2xl shadow-sm",
                                    crate::components::UiIcon { symbol: "🧠" }
                                }
                                h3 { class: "text-xl font-bold text-slate-800 dark:text-white",
                                    "記憶體模組"
                                }
                            }
                            if memory_modules().is_empty() && is_loading {
                                div { class: "p-12 text-center text-slate-500 dark:text-slate-400 flex flex-col items-center justify-center",
                                    div { class: "w-8 h-8 border-4 border-purple-200 border-t-purple-600 rounded-full animate-spin mb-4" }
                                    "載入中..."
                                }
                            } else if memory_modules().is_empty() {
                                div { class: "p-12 text-center text-slate-500 dark:text-slate-400 flex flex-col items-center justify-center",
                                    div { class: "text-4xl mb-4 opacity-50", crate::components::UiIcon { symbol: "🔍" } }
                                    "無法偵測到記憶體模組資訊"
                                }
                            } else {
                                div { class: "overflow-x-auto custom-scrollbar",
                                    table { class: "w-full",
                                        thead { class: "bg-slate-50/80 dark:bg-gray-900/80 border-b border-slate-200 dark:border-gray-700",
                                            tr {
                                                th { class: "px-6 py-4 text-left text-xs font-bold text-slate-500 dark:text-slate-400 uppercase tracking-wider",
                                                    "插槽"
                                                }
                                                th { class: "px-6 py-4 text-left text-xs font-bold text-slate-500 dark:text-slate-400 uppercase tracking-wider",
                                                    "容量"
                                                }
                                                th { class: "px-6 py-4 text-left text-xs font-bold text-slate-500 dark:text-slate-400 uppercase tracking-wider",
                                                    "類型"
                                                }
                                                th { class: "px-6 py-4 text-left text-xs font-bold text-slate-500 dark:text-slate-400 uppercase tracking-wider",
                                                    "速度"
                                                }
                                                th { class: "px-6 py-4 text-left text-xs font-bold text-slate-500 dark:text-slate-400 uppercase tracking-wider",
                                                    "製造商"
                                                }
                                                th { class: "px-6 py-4 text-left text-xs font-bold text-slate-500 dark:text-slate-400 uppercase tracking-wider",
                                                    "料號"
                                                }
                                            }
                                        }
                                        tbody { class: "divide-y divide-slate-100 dark:divide-gray-800",
                                            for module in memory_modules().iter() {
                                                tr { class: "hover:bg-purple-50/50 dark:hover:bg-gray-700/50 transition-colors duration-150",
                                                    td { class: "px-6 py-4 whitespace-nowrap text-sm font-semibold text-slate-800 dark:text-slate-200",
                                                        "{module.slot}"
                                                    }
                                                    td { class: "px-6 py-4 whitespace-nowrap text-sm text-slate-600 dark:text-slate-300",
                                                        span { class: "px-3 py-1.5 text-xs font-bold rounded-lg bg-purple-100 dark:bg-purple-900/30 text-purple-700 dark:text-purple-300 border border-purple-200 dark:border-purple-800/50",
                                                            "{module.size}"
                                                        }
                                                    }
                                                    td { class: "px-6 py-4 whitespace-nowrap text-sm text-slate-600 dark:text-slate-300",
                                                        span { class: "px-3 py-1.5 text-xs font-medium rounded-lg bg-slate-100 dark:bg-gray-800 border border-slate-200 dark:border-gray-700",
                                                            "{module.memory_type}"
                                                        }
                                                    }
                                                    td { class: "px-6 py-4 whitespace-nowrap text-sm font-medium text-slate-700 dark:text-slate-300",
                                                        {if module.speed.is_empty() { "N/A".to_string() } else { module.speed.clone() }}
                                                    }
                                                    td { class: "px-6 py-4 whitespace-nowrap text-sm font-medium text-slate-700 dark:text-slate-300",
                                                        "{module.manufacturer}"
                                                    }
                                                    td { class: "px-6 py-4 whitespace-nowrap text-sm text-slate-500 dark:text-slate-400 font-mono bg-slate-50 dark:bg-gray-900/50 rounded-md inline-block mt-2 mb-2 border border-slate-100 dark:border-gray-800",
                                                        "{module.part_number}"
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    // 硬碟列表
                    div {
                        class: "mt-8 animate-slide-up",
                        style: "animation-delay: 0.3s",
                        div { class: "bg-white/80 backdrop-blur-md dark:bg-gray-800/80 rounded-2xl shadow-sm border border-slate-200/60 dark:border-gray-700/60 overflow-hidden",
                            div { class: "px-6 py-5 border-b border-slate-100 dark:border-gray-700/50 flex items-center gap-4 bg-slate-50/50 dark:bg-gray-800/50",
                                div { class: "w-12 h-12 rounded-xl bg-emerald-50 dark:bg-emerald-900/20 flex items-center justify-center text-2xl shadow-sm",
                                    crate::components::UiIcon { symbol: "💾" }
                                }
                                h3 { class: "text-xl font-bold text-slate-800 dark:text-white",
                                    "硬碟列表"
                                }
                            }
                            div { class: "overflow-x-auto custom-scrollbar",
                                table { class: "w-full",
                                    thead { class: "bg-slate-50/80 dark:bg-gray-900/80 border-b border-slate-200 dark:border-gray-700",
                                        tr {
                                            th { class: "px-6 py-4 text-left text-xs font-bold text-slate-500 dark:text-slate-400 uppercase tracking-wider",
                                                "名稱"
                                            }
                                            th { class: "px-6 py-4 text-left text-xs font-bold text-slate-500 dark:text-slate-400 uppercase tracking-wider",
                                                "型號"
                                            }
                                            th { class: "px-6 py-4 text-left text-xs font-bold text-slate-500 dark:text-slate-400 uppercase tracking-wider",
                                                "類型"
                                            }
                                            th { class: "px-6 py-4 text-left text-xs font-bold text-slate-500 dark:text-slate-400 uppercase tracking-wider",
                                                "檔案系統"
                                            }
                                            th { class: "px-6 py-4 text-left text-xs font-bold text-slate-500 dark:text-slate-400 uppercase tracking-wider",
                                                "總容量"
                                            }
                                            th { class: "px-6 py-4 text-left text-xs font-bold text-slate-500 dark:text-slate-400 uppercase tracking-wider",
                                                "可用空間"
                                            }
                                            th { class: "px-6 py-4 text-left text-xs font-bold text-slate-500 dark:text-slate-400 uppercase tracking-wider",
                                                "使用率"
                                            }
                                            th { class: "px-6 py-4 text-left text-xs font-bold text-slate-500 dark:text-slate-400 uppercase tracking-wider",
                                                "SMART 狀態"
                                            }
                                            th { class: "px-6 py-4 text-left text-xs font-bold text-slate-500 dark:text-slate-400 uppercase tracking-wider",
                                                "溫度"
                                            }
                                        }
                                    }
                                    tbody { class: "divide-y divide-slate-100 dark:divide-gray-800",
                                        if info.disks.is_empty() {
                                            tr {
                                                td {
                                                    colspan: "9",
                                                    class: "px-6 py-8 text-center text-sm text-slate-500 dark:text-slate-400",
                                                    if system_disks_finished() { "無法取得磁碟資訊" } else { "載入中..." }
                                                }
                                            }
                                        }
                                        for disk in info.disks.iter() {
                                            {
                                                let usage_percent = if disk.total_gb > 0.0 {
                                                    ((disk.total_gb - disk.available_gb) / disk.total_gb * 100.0) as u32
                                                } else {
                                                    0
                                                };
                                                let usage_color = if usage_percent > 90 {
                                                    "bg-gradient-to-r from-red-500 to-rose-600"
                                                } else if usage_percent > 70 {
                                                    "bg-gradient-to-r from-amber-400 to-orange-500"
                                                } else {
                                                    "bg-gradient-to-r from-emerald-400 to-teal-500"
                                                };
                                                let smart_color = match disk.smart_status.as_str() {
                                                    "正常" => {
                                                        "text-emerald-600 dark:text-emerald-400 bg-emerald-50 dark:bg-emerald-900/20 px-3 py-1.5 rounded-lg border border-emerald-100 dark:border-emerald-800/50"
                                                    }
                                                    "注意" => {
                                                        "text-amber-600 dark:text-amber-400 bg-amber-50 dark:bg-amber-900/20 px-3 py-1.5 rounded-lg border border-amber-100 dark:border-amber-800/50"
                                                    }
                                                    "預測故障" | "故障" | "異常" => {
                                                        "text-red-600 dark:text-red-400 bg-red-50 dark:bg-red-900/20 px-3 py-1.5 rounded-lg border border-red-100 dark:border-red-800/50 animate-pulse"
                                                    }
                                                    _ => {
                                                        "text-slate-600 dark:text-slate-300 bg-slate-50 dark:bg-gray-800 px-3 py-1.5 rounded-lg border border-slate-200 dark:border-gray-700"
                                                    }
                                                };
                                                let temp_display = disk
                                                    .temperature_c
                                                    .map(|t| format!("{}°C", t))
                                                    .unwrap_or_else(|| "—".to_string());
                                                let temp_color = match disk.temperature_c {
                                                    Some(t) if t >= 60 => "text-red-600 dark:text-red-400 font-bold",
                                                    Some(t) if t >= 45 => "text-amber-600 dark:text-amber-400 font-bold",
                                                    Some(_) => "text-slate-600 dark:text-slate-400",
                                                    None => "text-slate-400 dark:text-slate-500",
                                                };
                                                rsx! {
                                                    tr { class: "hover:bg-emerald-50/30 dark:hover:bg-gray-700/50 transition-colors duration-150",
                                                        td { class: "px-6 py-4 whitespace-nowrap text-sm font-bold text-slate-800 dark:text-slate-200",
                                                            "{disk.name}"
                                                        }
                                                        td { class: "px-6 py-4 whitespace-nowrap text-sm font-medium text-slate-600 dark:text-slate-400",
                                                            "{disk.model}"
                                                        }
                                                        td { class: "px-6 py-4 whitespace-nowrap text-sm text-slate-600 dark:text-slate-300",
                                                            span { class: "px-3 py-1.5 text-xs font-bold rounded-lg bg-slate-100 dark:bg-gray-800 border border-slate-200 dark:border-gray-700",
                                                                "{disk.disk_type}"
                                                            }
                                                        }
                                                        td { class: "px-6 py-4 whitespace-nowrap text-sm font-medium text-slate-600 dark:text-slate-400",
                                                            "{disk.file_system}"
                                                        }
                                                        td { class: "px-6 py-4 whitespace-nowrap text-sm font-bold text-slate-700 dark:text-slate-300",
                                                            "{disk.total_gb:.1} GB"
                                                        }
                                                        td { class: "px-6 py-4 whitespace-nowrap text-sm font-bold text-slate-700 dark:text-slate-300",
                                                            "{disk.available_gb:.1} GB"
                                                        }
                                                        td { class: "px-6 py-4 whitespace-nowrap",
                                                            div { class: "flex items-center gap-3",
                                                                div { class: "flex-1 h-2.5 bg-slate-100 dark:bg-gray-800 rounded-full overflow-hidden w-24 border border-slate-200/50 dark:border-gray-700/50 shadow-inner",
                                                                    div {
                                                                        class: "h-full {usage_color} rounded-full transition-all duration-1000 ease-out",
                                                                        style: "width: {usage_percent}%",
                                                                    }
                                                                }
                                                                span { class: "text-xs font-bold text-slate-600 dark:text-slate-400 w-10",
                                                                    "{usage_percent}%"
                                                                }
                                                            }
                                                        }
                                                        td { class: "px-6 py-4 whitespace-nowrap text-sm font-bold",
                                                            span { class: "{smart_color}", title: "{disk.smart_status}", {crate::disk_health::smart_status_label(&disk.smart_status)} }
                                                        }
                                                        td { class: "px-6 py-4 whitespace-nowrap text-sm {temp_color}", "{temp_display}" }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// 側邊欄組件（公開供其他頁面使用）
#[component]
pub fn Sidebar(
    user_name: String,
    is_logging_out: bool,
    on_logout: EventHandler<MouseEvent>,
    current_page: &'static str,
    #[props(default = false)] has_update: bool,
    #[props(default = false)] is_mandatory_update: bool,
) -> Element {
    let nav = navigator();

    rsx! {
        aside { class: "w-64 bg-white dark:bg-gray-800 shadow-lg flex flex-col h-[calc(100vh-46px)]",

            // Logo 區域
            div { class: "p-6 border-b border-slate-200 dark:border-gray-700 flex-shrink-0",
                div { class: "flex items-center gap-3",
                    div { class: "w-10 h-10 flex items-center justify-center",
                        img {
                            src: "/assets/feiling_logo.png",
                            alt: "斐嶺資訊 Logo",
                            class: "w-10 h-10 object-contain",
                        }
                    }
                    div {
                        h1 { class: "text-lg font-bold text-slate-900 dark:text-white",
                            "斐嶺資訊"
                        }
                        p { class: "text-xs text-slate-500 dark:text-slate-400", "客戶端工具" }
                    }
                }
            }

            // 導航選單
            nav { class: "flex-1 p-4 overflow-y-auto",
                ul { class: "space-y-2",
                    // 儀表板
                    li {
                        a {
                            class: if current_page == "dashboard" { "flex items-center gap-3 px-4 py-3 rounded-lg bg-primary/10 text-primary font-medium" } else { "flex items-center gap-3 px-4 py-3 rounded-lg text-slate-600 dark:text-slate-300 hover:bg-slate-100 dark:hover:bg-gray-700 transition-colors" },
                            onclick: move |_| {
                                nav.push(Route::Dashboard {});
                            },
                            span { class: "text-xl", crate::components::UiIcon { symbol: "📊" } }
                            span { "儀表板" }
                        }
                    }

                    // 更新
                    li {
                        a {
                            class: if current_page == "update" { "flex items-center gap-3 px-4 py-3 rounded-lg bg-primary/10 text-primary font-medium relative" } else { "flex items-center gap-3 px-4 py-3 rounded-lg text-slate-600 dark:text-slate-300 hover:bg-slate-100 dark:hover:bg-gray-700 transition-colors relative" },
                            onclick: move |_| {
                                nav.push(Route::Update {});
                            },
                            span { class: "text-xl", crate::components::UiIcon { symbol: "🔄" } }
                            span { "軟體更新" }
                            // 顯示更新徽章
                            if has_update {
                                if is_mandatory_update {
                                    span { class: "absolute right-3 top-1/2 -translate-y-1/2 px-2 py-0.5 text-xs font-semibold bg-red-500 text-white rounded-full animate-pulse",
                                        "強制"
                                    }
                                } else {
                                    span { class: "absolute right-3 top-1/2 -translate-y-1/2 w-2 h-2 bg-blue-500 rounded-full animate-pulse" }
                                }
                            }
                        }
                    }

                    // 通知
                    li {
                        a {
                            class: if current_page == "notifications" { "flex items-center gap-3 px-4 py-3 rounded-lg bg-primary/10 text-primary font-medium" } else { "flex items-center gap-3 px-4 py-3 rounded-lg text-slate-600 dark:text-slate-300 hover:bg-slate-100 dark:hover:bg-gray-700 transition-colors" },
                            onclick: move |_| {
                                nav.push(Route::Notifications {});
                            },
                            span { class: "text-xl", crate::components::UiIcon { symbol: "🔔" } }
                            span { "通知中心" }
                        }
                    }

                    // 軟體清單
                    li {
                        a {
                            class: if current_page == "software" { "flex items-center gap-3 px-4 py-3 rounded-lg bg-primary/10 text-primary font-medium" } else { "flex items-center gap-3 px-4 py-3 rounded-lg text-slate-600 dark:text-slate-300 hover:bg-slate-100 dark:hover:bg-gray-700 transition-colors" },
                            onclick: move |_| {
                                nav.push(Route::SoftwareList {});
                            },
                            span { class: "text-xl", crate::components::UiIcon { symbol: "📦" } }
                            span { "軟體清單" }
                        }
                    }

                    // 工具箱
                    li {
                        a {
                            class: if current_page == "toolbox" { "flex items-center gap-3 px-4 py-3 rounded-lg bg-primary/10 text-primary font-medium" } else { "flex items-center gap-3 px-4 py-3 rounded-lg text-slate-600 dark:text-slate-300 hover:bg-slate-100 dark:hover:bg-gray-700 transition-colors" },
                            onclick: move |_| {
                                nav.push(Route::Toolbox {});
                            },
                            span { class: "text-xl", crate::components::UiIcon { symbol: "🧰" } }
                            span { "工具箱" }
                        }
                    }

                    // 詳細資訊
                    li {
                        a {
                            class: if current_page == "device_info" { "flex items-center gap-3 px-4 py-3 rounded-lg bg-primary/10 text-primary font-medium" } else { "flex items-center gap-3 px-4 py-3 rounded-lg text-slate-600 dark:text-slate-300 hover:bg-slate-100 dark:hover:bg-gray-700 transition-colors" },
                            onclick: move |_| {
                                nav.push(Route::DeviceInfo {});
                            },
                            span { class: "text-xl", crate::components::UiIcon { symbol: "📋" } }
                            span { "詳細資訊" }
                        }
                    }
                }
            }

            // 用戶資訊和登出
            div { class: "p-4 border-t border-slate-200 dark:border-gray-700 flex-shrink-0",
                div { class: "flex items-center gap-3 mb-3",
                    div { class: "w-10 h-10 bg-slate-200 dark:bg-gray-700 rounded-full flex items-center justify-center",
                        span { class: "text-lg", crate::components::UiIcon { symbol: "👤" } }
                    }
                    div { class: "flex-1 min-w-0",
                        p { class: "text-sm font-medium text-slate-900 dark:text-white truncate",
                            "{user_name}"
                        }
                        p { class: "text-xs text-slate-500 dark:text-slate-400", "已登入" }
                    }
                }
                button {
                    class: "w-full py-2 px-4 text-sm font-medium text-red-600 dark:text-red-400 hover:bg-red-50 dark:hover:bg-red-900/20 rounded-lg transition-colors",
                    onclick: move |e| on_logout.call(e),
                    disabled: is_logging_out,
                    if is_logging_out {
                        "登出中..."
                    } else {
                        "登出"
                    }
                }
            }
        }
    }
}

/// 資訊卡片組件
#[component]
fn InfoCard(
    icon: &'static str,
    title: &'static str,
    items: Vec<(&'static str, String)>,
) -> Element {
    rsx! {
        div { class: "bg-white/80 backdrop-blur-md dark:bg-gray-800/80 rounded-2xl shadow-sm border border-slate-200/60 dark:border-gray-700/60 overflow-hidden hover:shadow-md transition-all duration-300 animate-slide-up",
            // 卡片標題
            div { class: "px-6 py-4 border-b border-slate-100 dark:border-gray-700/50 flex items-center gap-3 bg-slate-50/50 dark:bg-gray-800/50",
                div { class: "w-10 h-10 rounded-xl bg-blue-50 dark:bg-blue-900/20 flex items-center justify-center text-xl shadow-sm",
                    crate::components::UiIcon { symbol: icon.to_string() }
                }
                h3 { class: "text-lg font-bold text-slate-800 dark:text-white", "{title}" }
            }
            // 卡片內容
            div { class: "p-6 space-y-5",
                for (label , value) in items.iter() {
                    div { class: "flex flex-col group",
                        span { class: "text-xs font-semibold text-slate-400 dark:text-slate-500 uppercase tracking-wider mb-1.5 group-hover:text-blue-500 transition-colors",
                            "{label}"
                        }
                        span { class: "text-sm font-medium text-slate-800 dark:text-slate-200 break-all bg-slate-50 dark:bg-gray-900/50 px-3 py-2 rounded-lg border border-slate-100 dark:border-gray-800",
                            "{value}"
                        }
                    }
                }
            }
        }
    }
}
