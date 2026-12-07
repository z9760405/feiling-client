//! 工具箱頁面 - 提供各種系統修復和工具功能

use crate::Route;
use dioxus::prelude::*;

/// 工具箱主頁面
#[component]
pub fn Toolbox() -> Element {
    let nav = navigator();
    let mut is_logging_out = use_signal(|| false);

    // 從 session 獲取用戶名稱
    let user_name = use_memo(move || {
        let client = crate::api::API_CLIENT.get_or_init(crate::api::ApiClient::new);
        client.get_user_name().unwrap_or_else(|| "訪客".to_string())
    });

    let on_logout = move |_: MouseEvent| {
        is_logging_out.set(true);
        spawn(async move {
            let client = crate::api::API_CLIENT.get_or_init(crate::api::ApiClient::new);
            match client.logout().await {
                Ok(_) => {
                    // 登出 MQTT
                    crate::mqtt::disconnect_mqtt().await;
                    nav.push(Route::Login {});
                }
                Err(_) => {}
            }
            is_logging_out.set(false);
        });
    };

    rsx! {
        div { class: "h-[calc(100vh-46px)] bg-slate-50 dark:bg-slate-900 flex overflow-hidden animate-fade-in",
            // Sidebar
            crate::views::dashboard::Sidebar {
                user_name: user_name(),
                is_logging_out: is_logging_out(),
                on_logout,
                current_page: "toolbox",
            }

            // 主內容區域
            main { class: "flex-1 h-[calc(100vh-46px)] overflow-y-auto custom-scrollbar",
                div { class: "max-w-7xl mx-auto p-8",
                    // 頁面標題
                    div { class: "mb-8 animate-slide-up",
                        h1 { class: "text-3xl font-bold text-slate-900 dark:text-white mb-2 flex items-center gap-3",
                            span { class: "p-2 bg-blue-100 dark:bg-blue-900/30 text-blue-600 dark:text-blue-400 rounded-xl",
                                svg {
                                    class: "w-8 h-8",
                                    fill: "none",
                                    stroke: "currentColor",
                                    view_box: "0 0 24 24",
                                    path {
                                        stroke_linecap: "round",
                                        stroke_linejoin: "round",
                                        stroke_width: "2",
                                        d: "M10.325 4.317c.426-1.756 2.924-1.756 3.35 0a1.724 1.724 0 002.573 1.066c1.543-.94 3.31.826 2.37 2.37a1.724 1.724 0 001.065 2.572c1.756.426 1.756 2.924 0 3.35a1.724 1.724 0 00-1.066 2.573c.94 1.543-.826 3.31-2.37 2.37a1.724 1.724 0 00-2.572 1.065c-.426 1.756-2.924 1.756-3.35 0a1.724 1.724 0 00-2.573-1.066c-1.543.94-3.31-.826-2.37-2.37a1.724 1.724 0 00-1.065-2.572c-1.756-.426-1.756-2.924 0-3.35a1.724 1.724 0 001.066-2.573c-.94-1.543.826-3.31 2.37-2.37.996.608 2.296.07 2.572-1.065z",
                                    }
                                    path {
                                        stroke_linecap: "round",
                                        stroke_linejoin: "round",
                                        stroke_width: "2",
                                        d: "M15 12a3 3 0 11-6 0 3 3 0 016 0z",
                                    }
                                }
                            }
                            "系統工具箱"
                        }
                        p { class: "text-slate-600 dark:text-slate-400 ml-14",
                            "提供常用的系統修復與設定工具，協助解決常見問題"
                        }
                    }

                    // 工具分類
                    div { class: "space-y-8",
                        // Windows 工具區
                        ToolSection {
                            title: "Windows 工具",
                            icon: "🪟",
                            description: "Windows 系統專用修復工具",
                            delay: "100ms",
                            tools: vec![
                                ToolItem {
                                    name: "修復 WIN10/WIN11 網路芳鄰",
                                    description: "連不上舊型 NAS、分享資料夾或網路印表機時使用。會調低 SMB 與列印的安全性設定，執行前會先說明",
                                    icon: "🌐",
                                    action: "fix_smb",
                                    platform: "windows",
                                    warning: crate::windows_tools::SMB_FIX_WARNING,
                                },
                                ToolItem {
                                    name: "還原網路芳鄰設定",
                                    description: "把「修復網路芳鄰」改過的設定改回修復前的值",
                                    icon: "↩️",
                                    action: "restore_smb",
                                    platform: "windows",
                                    warning: "",
                                },
                            ],
                        }

                    // 未來可以添加更多分類
                    // MacOS 工具區
                    // ToolSection { ... }
                    }
                }
            }
        }
    }
}

/// 工具分類區域
#[component]
fn ToolSection(
    title: String,
    icon: String,
    description: String,
    delay: String,
    tools: Vec<ToolItem>,
) -> Element {
    rsx! {
        div {
            class: "bg-white/80 dark:bg-slate-800/80 backdrop-blur-md rounded-2xl shadow-sm border border-slate-200/50 dark:border-slate-700/50 p-6 animate-slide-up",
            style: "animation-delay: {delay}",

            // 分類標題
            div { class: "flex items-center gap-4 mb-6 pb-4 border-b border-slate-100 dark:border-slate-700",
                div { class: "w-12 h-12 rounded-xl bg-gradient-to-br from-blue-50 to-indigo-50 dark:from-blue-900/20 dark:to-indigo-900/20 flex items-center justify-center text-2xl shadow-sm",
                    crate::components::UiIcon { symbol: icon.to_string() }
                }
                div {
                    h2 { class: "text-xl font-bold text-slate-900 dark:text-white",
                        "{title}"
                    }
                    p { class: "text-sm text-slate-500 dark:text-slate-400 mt-1",
                        "{description}"
                    }
                }
            }

            // 工具列表
            div { class: "grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3 gap-5",
                for tool in tools {
                    ToolButton { tool }
                }
            }
        }
    }
}

/// 工具項目資料結構
#[derive(Clone, PartialEq, Props)]
struct ToolItem {
    name: &'static str,
    description: &'static str,
    icon: &'static str,
    action: &'static str,
    platform: &'static str,
    /// 非空字串時，按下後先顯示這段說明，使用者按「確定執行」才動手。
    warning: &'static str,
}

/// 工具按鈕組件
#[component]
fn ToolButton(tool: ToolItem) -> Element {
    let mut is_running = use_signal(|| false);
    let mut result_message = use_signal(|| None::<String>);
    let mut show_result = use_signal(|| false);
    let mut confirming = use_signal(|| false);

    // 檢查平台是否匹配
    let is_platform_match = {
        #[cfg(target_os = "windows")]
        {
            tool.platform == "windows"
        }
        #[cfg(target_os = "macos")]
        {
            tool.platform == "macos"
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            false
        }
    };

    let mut run_tool = move || {
        confirming.set(false);
        is_running.set(true);
        show_result.set(false);
        result_message.set(None);

        spawn(async move {
            let result = match tool.action {
                "fix_smb" => {
                    #[cfg(target_os = "windows")]
                    {
                        crate::windows_tools::fix_smb_settings().await
                    }
                    #[cfg(not(target_os = "windows"))]
                    {
                        Err("不支援的平台".to_string())
                    }
                }
                "restore_smb" => {
                    #[cfg(target_os = "windows")]
                    {
                        crate::windows_tools::restore_smb_settings().await
                    }
                    #[cfg(not(target_os = "windows"))]
                    {
                        Err("不支援的平台".to_string())
                    }
                }
                _ => Err("未知的工具".to_string()),
            };

            match result {
                Ok(msg) => {
                    result_message.set(Some(msg));
                }
                Err(e) => {
                    result_message.set(Some(format!("執行失敗: {}", e)));
                }
            }

            is_running.set(false);
            show_result.set(true);
        });
    };

    let on_click = move |_: MouseEvent| {
        if !is_platform_match {
            result_message.set(Some("此工具不支援當前作業系統".to_string()));
            show_result.set(true);
            return;
        }
        if tool.warning.is_empty() {
            run_tool();
        } else {
            // 先說明會改什麼，確定後才執行。
            show_result.set(false);
            confirming.set(true);
        }
    };

    rsx! {
        div { class: "relative group h-full",
            button {
                class: if is_platform_match { "w-full h-full p-5 text-left bg-white dark:bg-slate-800 rounded-xl border border-slate-200 dark:border-slate-700 hover:border-blue-300 dark:hover:border-blue-500/50 hover:shadow-md transition-all duration-300 disabled:opacity-50 disabled:cursor-not-allowed flex flex-col" } else { "w-full h-full p-5 text-left bg-slate-50 dark:bg-slate-800/50 rounded-xl border border-slate-200 dark:border-slate-700 opacity-60 cursor-not-allowed flex flex-col" },
                onclick: on_click,
                disabled: is_running() || !is_platform_match,

                div { class: "flex items-start gap-4 mb-3",
                    div { class: "w-10 h-10 rounded-lg bg-slate-100 dark:bg-slate-700 flex items-center justify-center text-xl group-hover:scale-110 transition-transform duration-300",
                        crate::components::UiIcon { symbol: tool.icon.to_string() }
                    }
                    div { class: "flex-1",
                        h3 { class: "font-semibold text-slate-900 dark:text-white group-hover:text-blue-600 dark:group-hover:text-blue-400 transition-colors",
                            "{tool.name}"
                        }
                        if !is_platform_match {
                            span { class: "inline-flex items-center px-2 py-0.5 rounded text-xs font-medium bg-red-100 text-red-800 dark:bg-red-900/30 dark:text-red-400 mt-1",
                                "不支援當前系統"
                            }
                        }
                    }
                }

                p { class: "text-sm text-slate-600 dark:text-slate-400 flex-1 leading-relaxed",
                    "{tool.description}"
                }

                if is_running() {
                    div { class: "mt-4 flex items-center justify-center gap-2 text-sm font-medium text-blue-600 dark:text-blue-400 bg-blue-50 dark:bg-blue-900/20 py-2 rounded-lg",
                        div { class: "w-4 h-4 border-2 border-blue-600 dark:border-blue-400 border-t-transparent rounded-full animate-spin" }
                        span { "執行中..." }
                    }
                }
            }

            // 執行前的說明與確認
            if confirming() {
                div { class: "absolute top-full left-0 right-0 mt-2 p-4 rounded-xl text-sm shadow-lg z-20 animate-slide-up bg-amber-50 dark:bg-amber-900/90 text-amber-900 dark:text-amber-100 border border-amber-300 dark:border-amber-700",
                    p { class: "whitespace-pre-line leading-relaxed", "{tool.warning}" }
                    div { class: "mt-3 flex justify-end gap-2",
                        button {
                            class: "px-3 py-1.5 rounded-lg border border-amber-300 dark:border-amber-600 hover:bg-amber-100 dark:hover:bg-amber-800",
                            onclick: move |_| confirming.set(false),
                            "取消"
                        }
                        button {
                            class: "px-3 py-1.5 rounded-lg bg-amber-600 text-white hover:bg-amber-700",
                            onclick: move |_| run_tool(),
                            "確定執行"
                        }
                    }
                }
            }

            // 結果訊息
            if show_result() {
                if let Some(msg) = result_message() {
                    div {
                        class: "absolute top-full left-0 right-0 mt-2 p-3 rounded-xl text-sm shadow-lg z-10 animate-slide-up whitespace-pre-line",
                        class: if msg.contains("成功") || msg.contains("✅") { "bg-green-50 dark:bg-green-900/90 text-green-700 dark:text-green-300 border border-green-200 dark:border-green-800" } else { "bg-red-50 dark:bg-red-900/90 text-red-700 dark:text-red-300 border border-red-200 dark:border-red-800" },
                        "{msg}"
                    }
                }
            }
        }
    }
}
