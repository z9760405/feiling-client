use crate::api::{ApiClient, API_CLIENT};
use crate::software_info::{self, SoftwareList as SoftwareListData};
use crate::views::dashboard::Sidebar;
use crate::Route;
use dioxus::prelude::*;

/// 軟體清單頁面
#[component]
pub fn SoftwareList() -> Element {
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

    // 軟體清單狀態
    let mut software_list = use_signal(|| None::<SoftwareListData>);
    let mut loading = use_signal(|| true);
    let mut error_message = use_signal(|| None::<String>);
    let mut search_keyword = use_signal(|| String::new());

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

    // 加載軟體清單（優先從緩存讀取）
    use_effect(move || {
        if loading() {
            spawn(async move {
                loading.set(true);
                error_message.set(None);

                match software_info::load_software_cache().await {
                    Ok(list) => {
                        software_list.set(Some(list));
                        loading.set(false);
                    }
                    Err(e) => {
                        // 緩存不存在或載入失敗
                        error_message.set(Some(format!(
                            "尚未收集軟體清單，管理員可透過後台觸發收集。({e})"
                        )));
                        loading.set(false);
                    }
                }
            });
        }
    });

    // 過濾軟體列表
    let filtered_software = move || {
        if let Some(ref list) = software_list() {
            if search_keyword().is_empty() {
                return list.software.clone();
            }
            let keyword_lower = search_keyword().to_lowercase();
            return list
                .software
                .iter()
                .filter(|s| {
                    s.name.to_lowercase().contains(&keyword_lower)
                        || s.version.to_lowercase().contains(&keyword_lower)
                        || s.publisher
                            .as_ref()
                            .map(|p| p.to_lowercase().contains(&keyword_lower))
                            .unwrap_or(false)
                })
                .cloned()
                .collect();
        }
        Vec::new()
    };

    // 手動刷新
    let handle_refresh = move |_| {
        spawn(async move {
            loading.set(true);
            error_message.set(None);

            // 使用 spawn_blocking 在獨立線程中收集軟體清單
            let result = tokio::task::spawn_blocking(|| {
                tokio::runtime::Handle::current()
                    .block_on(async { software_info::collect_software_list().await })
            })
            .await;

            match result {
                Ok(Ok(list)) => {
                    software_list.set(Some(list));
                    loading.set(false);
                }
                Ok(Err(e)) => {
                    error_message.set(Some(format!("收集失敗: {}", e)));
                    loading.set(false);
                }
                Err(e) => {
                    error_message.set(Some(format!("執行失敗: {:?}", e)));
                    loading.set(false);
                }
            }
        });
    };

    rsx! {
        div { class: "h-[calc(100vh-46px)] bg-slate-100 dark:bg-gray-900 flex overflow-hidden",
            // ===== 左側 Sidebar =====
            Sidebar {
                user_name,
                is_logging_out: is_logging_out(),
                current_page: "software",
                on_logout: handle_logout,
            }

            // ===== 右側內容 =====
            div { class: "flex-1 h-[calc(100vh-46px)] overflow-y-auto",
                div { class: "p-8",
                    // 頁面標題
                    div { class: "flex items-center justify-between mb-8",
                        div {
                            h1 { class: "text-2xl font-bold text-slate-900 dark:text-white",
                                "軟體清單"
                            }
                            if let Some(ref list) = software_list() {
                                p { class: "text-sm text-slate-600 dark:text-slate-400 mt-1",
                                    "作業系統: {list.os_type} · 收集時間: {list.collected_at} · 共 {list.total_count} 個軟體"
                                }
                            } else {
                                p { class: "text-sm text-slate-600 dark:text-slate-400 mt-1",
                                    "檢視本機安裝的軟體資訊"
                                }
                            }
                        }
                        button {
                            class: "px-5 py-2.5 bg-blue-600 hover:bg-blue-700 text-white font-medium rounded-xl shadow-sm shadow-blue-500/30 transition-all duration-200 flex items-center gap-2 disabled:opacity-50 disabled:cursor-not-allowed",
                            onclick: handle_refresh,
                            disabled: loading(),
                            if loading() {
                                div { class: "w-5 h-5 border-2 border-white/30 border-t-white rounded-full animate-spin" }
                                span { "收集中..." }
                            } else {
                                svg {
                                    class: "w-5 h-5",
                                    fill: "none",
                                    stroke: "currentColor",
                                    view_box: "0 0 24 24",
                                    path {
                                        stroke_linecap: "round",
                                        stroke_linejoin: "round",
                                        stroke_width: "2",
                                        d: "M4 4v5h.582m15.356 2A8.001 8.001 0 004.582 9m0 0H9m11 11v-5h-.581m0 0a8.003 8.003 0 01-15.357-2m15.357 2H15",
                                    }
                                }
                                span { "重新收集" }
                            }
                        }
                    }

                    // 搜尋列
                    if software_list().is_some() {
                        div {
                            class: "mb-6 animate-slide-up",
                            style: "animation-delay: 0.1s",
                            div { class: "relative",
                                div { class: "absolute inset-y-0 left-0 pl-4 flex items-center pointer-events-none",
                                    svg {
                                        class: "w-5 h-5 text-slate-400",
                                        fill: "none",
                                        stroke: "currentColor",
                                        view_box: "0 0 24 24",
                                        path {
                                            stroke_linecap: "round",
                                            stroke_linejoin: "round",
                                            stroke_width: "2",
                                            d: "M21 21l-6-6m2-5a7 7 0 11-14 0 7 7 0 0114 0z",
                                        }
                                    }
                                }
                                input {
                                    r#type: "text",
                                    class: "w-full pl-11 pr-4 py-3 rounded-xl border border-slate-200 dark:border-gray-700 bg-white/80 backdrop-blur-md dark:bg-gray-800/80 text-slate-900 dark:text-white shadow-sm focus:ring-2 focus:ring-blue-500 focus:border-transparent transition-all outline-none",
                                    placeholder: "搜尋軟體名稱、版本或發行商...",
                                    value: "{search_keyword()}",
                                    oninput: move |e| search_keyword.set(e.value()),
                                }
                            }
                        }
                    }

                    // 內容區域
                    div {
                        class: "bg-white/80 backdrop-blur-md dark:bg-gray-800/80 rounded-2xl shadow-sm border border-slate-200/60 dark:border-gray-700/60 overflow-hidden animate-slide-up",
                        style: "animation-delay: 0.2s",
                        if loading() {
                            div { class: "flex flex-col items-center justify-center py-24",
                                div { class: "w-12 h-12 border-4 border-blue-200 border-t-blue-600 rounded-full animate-spin mb-6" }
                                p { class: "text-lg font-medium text-slate-600 dark:text-slate-400",
                                    "正在載入軟體清單..."
                                }
                            }
                        } else if let Some(err) = error_message() {
                            div { class: "flex flex-col items-center justify-center py-24",
                                div { class: "w-20 h-20 bg-red-50 dark:bg-red-900/20 rounded-full flex items-center justify-center mb-6",
                                    span { class: "text-4xl", crate::components::UiIcon { symbol: "⚠️" } }
                                }
                                p { class: "text-lg font-medium text-slate-800 dark:text-slate-200 mb-2",
                                    "載入失敗"
                                }
                                p { class: "text-sm text-slate-500 dark:text-slate-400 max-w-md text-center",
                                    "{err}"
                                }
                            }
                        } else if let Some(ref list) = software_list() {
                            if list.software.is_empty() {
                                div { class: "flex flex-col items-center justify-center py-24",
                                    div { class: "w-20 h-20 bg-slate-50 dark:bg-gray-900/50 rounded-full flex items-center justify-center mb-6",
                                        span { class: "text-4xl", crate::components::UiIcon { symbol: "📦" } }
                                    }
                                    p { class: "text-lg font-medium text-slate-800 dark:text-slate-200",
                                        "尚無軟體資料"
                                    }
                                }
                            } else {
                                div { class: "overflow-x-auto custom-scrollbar",
                                    table { class: "w-full",
                                        thead { class: "bg-slate-50/80 dark:bg-gray-900/80 border-b border-slate-200 dark:border-gray-700 sticky top-0 z-10",
                                            tr {
                                                th { class: "px-6 py-4 text-left text-xs font-bold text-slate-500 dark:text-slate-400 uppercase tracking-wider",
                                                    "軟體名稱"
                                                }
                                                th { class: "px-6 py-4 text-left text-xs font-bold text-slate-500 dark:text-slate-400 uppercase tracking-wider",
                                                    "版本"
                                                }
                                                th { class: "px-6 py-4 text-left text-xs font-bold text-slate-500 dark:text-slate-400 uppercase tracking-wider",
                                                    "發行商"
                                                }
                                                th { class: "px-6 py-4 text-left text-xs font-bold text-slate-500 dark:text-slate-400 uppercase tracking-wider",
                                                    "安裝日期"
                                                }
                                            }
                                        }
                                        tbody { class: "divide-y divide-slate-100 dark:divide-gray-800",
                                            for (idx , item) in filtered_software().iter().enumerate() {
                                                tr {
                                                    class: "hover:bg-blue-50/30 dark:hover:bg-gray-700/50 transition-colors duration-150 animate-slide-up",
                                                    style: format!("animation-delay: {}ms", (idx % 20) * 20),
                                                    td { class: "px-6 py-4",
                                                        div { class: "font-bold text-slate-800 dark:text-slate-200",
                                                            "{item.name}"
                                                        }
                                                        if let Some(location) = &item.install_location {
                                                            div {
                                                                class: "text-xs font-medium text-slate-400 dark:text-slate-500 mt-1.5 truncate max-w-md",
                                                                title: "{location}",
                                                                "{location}"
                                                            }
                                                        }
                                                    }
                                                    td { class: "px-6 py-4 whitespace-nowrap",
                                                        span { class: "px-2.5 py-1 text-xs font-bold rounded-lg bg-slate-100 dark:bg-gray-800 text-slate-600 dark:text-slate-300 border border-slate-200 dark:border-gray-700",
                                                            "{item.version}"
                                                        }
                                                    }
                                                    td { class: "px-6 py-4 text-sm font-medium text-slate-600 dark:text-slate-400",
                                                        {item.publisher.clone().unwrap_or_else(|| "-".to_string())}
                                                    }
                                                    td { class: "px-6 py-4 whitespace-nowrap text-sm font-medium text-slate-500 dark:text-slate-400",
                                                        {item.install_date.clone().unwrap_or_else(|| "-".to_string())}
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                if filtered_software().len() < list.software.len() {
                                    div { class: "px-6 py-4 bg-slate-50/80 dark:bg-gray-900/80 border-t border-slate-100 dark:border-gray-800 text-center text-sm font-medium text-slate-500",
                                        "顯示 {filtered_software().len()} / {list.software.len()} 個軟體"
                                    }
                                }
                            }
                        } else {
                            div { class: "flex flex-col items-center justify-center py-24",
                                div { class: "w-20 h-20 bg-slate-50 dark:bg-gray-900/50 rounded-full flex items-center justify-center mb-6",
                                    span { class: "text-4xl", crate::components::UiIcon { symbol: "📦" } }
                                }
                                p { class: "text-lg font-medium text-slate-800 dark:text-slate-200",
                                    "尚未收集軟體清單"
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
