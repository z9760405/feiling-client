use crate::api::{ApiClient, CustomerContractStatusResponse, API_CLIENT};
use crate::Route;
use dioxus::prelude::*;

/// 詳細資訊頁面（設備綁定帳號資訊 + 公司聯絡資訊）
#[component]
pub fn DeviceInfo() -> Element {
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

    // 客戶合約狀態
    let mut contract_status = use_signal(|| None::<CustomerContractStatusResponse>);
    let mut is_loading = use_signal(|| true);
    let mut error_msg = use_signal(|| None::<String>);

    // 異步獲取客戶合約狀態
    use_effect(move || {
        let client = API_CLIENT.get_or_init(ApiClient::new);
        spawn(async move {
            match client.get_customer_contract_status().await {
                Ok(status) => {
                    contract_status.set(Some(status));
                    is_loading.set(false);
                }
                Err(e) => {
                    error_msg.set(Some(format!("獲取資料失敗: {}", e)));
                    is_loading.set(false);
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

    rsx! {
        div { class: "h-[calc(100vh-46px)] bg-slate-100 dark:bg-gray-900 flex overflow-hidden",

            // ===== 左側 Sidebar =====
            crate::views::dashboard::Sidebar {
                user_name: user_name.clone(),
                is_logging_out: is_logging_out(),
                on_logout: handle_logout,
                current_page: "device_info",
            }

            // ===== 右側主內容區 =====
            main { class: "flex-1 h-[calc(100vh-46px)] overflow-y-auto",

                // 主要內容
                div { class: "p-8",

                    // 頁面標題
                    div { class: "mb-8",
                        h1 { class: "text-2xl font-bold text-slate-900 dark:text-white",
                            "詳細資訊"
                        }
                        p { class: "text-slate-600 dark:text-slate-400 mt-1",
                            "設備綁定帳號與公司聯絡資訊"
                        }
                    }

                    // 設備綁定帳號資訊區塊
                    div {
                        class: "mb-8 animate-slide-up",
                        style: "animation-delay: 0.1s",
                        div { class: "bg-white/80 backdrop-blur-md dark:bg-gray-800/80 rounded-2xl shadow-sm border border-slate-200/60 dark:border-gray-700/60 overflow-hidden",
                            // 區塊標題
                            div { class: "px-6 py-5 border-b border-slate-100 dark:border-gray-700/50 flex items-center gap-4 bg-slate-50/50 dark:bg-gray-800/50",
                                div { class: "w-12 h-12 rounded-xl bg-blue-50 dark:bg-blue-900/20 flex items-center justify-center text-2xl shadow-sm",
                                    crate::components::UiIcon { symbol: "🏢" }
                                }
                                h2 { class: "text-xl font-bold text-slate-800 dark:text-white",
                                    "綁定客戶資訊"
                                }
                            }
                            // 資訊內容
                            div { class: "p-8 space-y-6",
                                if is_loading() {
                                    div { class: "text-center py-8",
                                        div { class: "animate-spin inline-block w-8 h-8 border-4 border-blue-600 border-t-transparent rounded-full" }
                                        p { class: "mt-4 text-slate-600 dark:text-slate-400",
                                            "載入中..."
                                        }
                                    }
                                } else if let Some(err) = error_msg() {
                                    div { class: "text-center py-8",
                                        p { class: "text-red-600 dark:text-red-400",
                                            "{err}"
                                        }
                                    }
                                } else if let Some(status) = contract_status() {
                                    if status.bindings.is_empty() {
                                        div { class: "text-center py-8",
                                            p { class: "text-slate-600 dark:text-slate-400",
                                                "目前沒有綁定的客戶資訊"
                                            }
                                        }
                                    } else {
                                        // 顯示第一個綁定的資訊
                                        {status.bindings.first().map(|binding| {
                                            let full_address = format!(
                                                "{}{}{}",
                                                binding.city_name.as_deref().unwrap_or(""),
                                                binding.district_name.as_deref().unwrap_or(""),
                                                binding.address.as_deref().unwrap_or(""),
                                            );
                                            let address_display = if full_address.is_empty() {
                                                "未提供".to_string()
                                            } else {
                                                full_address
                                            };
                                            rsx! {
                                                // 公司名稱
                                                InfoRow {
                                                    label: "公司名稱",
                                                    value: binding.company_name.clone(),
                                                    icon: "🏭",
                                                }

                                                InfoRow {
                                                    label: "公司地址",
                                                    value: address_display,
                                                    icon: "📍",
                                                }

                                                InfoRow {
                                                    label: "負責工程師",
                                                    value: binding
                                                        .responsible_engineer_name
                                                        .clone()
                                                        .unwrap_or_else(|| "尚未指派".to_string()),
                                                    icon: "👨‍💼",
                                                }
                                            }
                                        })}
                                    }
                                } else {
                                    div { class: "text-center py-8",
                                        p { class: "text-slate-600 dark:text-slate-400",
                                            "無資料"
                                        }
                                    }
                                }
                            }
                        }
                    }

                    // 公司聯絡資訊區塊
                    crate::views::privacy_card::InventoryReportingCard {}

                    div {
                        class: "mb-8 animate-slide-up",
                        style: "animation-delay: 0.2s",
                        div { class: "bg-white/80 backdrop-blur-md dark:bg-gray-800/80 rounded-2xl shadow-sm border border-slate-200/60 dark:border-gray-700/60 overflow-hidden",
                            // 區塊標題
                            div { class: "px-6 py-5 border-b border-slate-100 dark:border-gray-700/50 flex items-center gap-4 bg-slate-50/50 dark:bg-gray-800/50",
                                div { class: "w-12 h-12 rounded-xl bg-indigo-50 dark:bg-indigo-900/20 flex items-center justify-center text-2xl shadow-sm",
                                    crate::components::UiIcon { symbol: "📞" }
                                }
                                h2 { class: "text-xl font-bold text-slate-800 dark:text-white",
                                    "斐嶺資訊聯絡方式"
                                }
                            }
                            // 資訊內容
                            div { class: "p-8 grid grid-cols-1 md:grid-cols-2 gap-8",
                                div { class: "space-y-6",
                                    // 公司名稱
                                    InfoRow {
                                        label: "公司名稱",
                                        value: "斐嶺資訊有限公司",
                                        icon: "🏢",
                                    }

                                    // 公司地址
                                    InfoRow {
                                        label: "公司地址",
                                        value: "台北市大同區寧夏路155號6樓",
                                        icon: "📍",
                                    }

                                    // 聯絡電話
                                    InfoRow {
                                        label: "聯絡電話",
                                        value: "(02) 2571-1055",
                                        icon: "📞",
                                    }

                                    // 傳真號碼
                                    InfoRow {
                                        label: "傳真號碼",
                                        value: "(02) 2571-1056",
                                        icon: "📠",
                                    }

                                    // 官方網站
                                    InfoRow {
                                        label: "官方網站",
                                        value: "https://www.feiling.com.tw",
                                        icon: "🌐",
                                    }

                                    // Line 官方帳號
                                    InfoRow {
                                        label: "Line 官方帳號",
                                        value: "@ngc8218h",
                                        icon: "💬",
                                    }
                                }

                                // Line QR Code 區域
                                div { class: "flex flex-col items-center justify-center bg-slate-50/50 dark:bg-gray-900/30 rounded-2xl border border-slate-100 dark:border-gray-800 p-8",
                                    div { class: "text-center mb-6",
                                        span { class: "text-4xl mb-2 block", crate::components::UiIcon { symbol: "📱" } }
                                        h3 { class: "text-lg font-bold text-slate-800 dark:text-white",
                                            "Line 官方帳號"
                                        }
                                        p { class: "text-sm text-slate-500 dark:text-slate-400 mt-1",
                                            "掃描 QR Code 加入好友"
                                        }
                                    }
                                    div { class: "p-4 bg-white dark:bg-gray-800 rounded-2xl shadow-sm border border-slate-200 dark:border-gray-700",
                                        // QR Code 圖片
                                        img {
                                            src: "/assets/line_offical_qrcode.png",
                                            alt: "Line 官方帳號 QR Code",
                                            class: "w-48 h-48 rounded-xl",
                                        }
                                    }
                                }
                            }
                        }
                    }

                    // 服務時間資訊
                    div {
                        class: "mb-8 animate-slide-up",
                        style: "animation-delay: 0.3s",
                        div { class: "bg-white/80 backdrop-blur-md dark:bg-gray-800/80 rounded-2xl shadow-sm border border-slate-200/60 dark:border-gray-700/60 overflow-hidden",
                            div { class: "px-6 py-5 border-b border-slate-100 dark:border-gray-700/50 flex items-center gap-4 bg-slate-50/50 dark:bg-gray-800/50",
                                div { class: "w-12 h-12 rounded-xl bg-emerald-50 dark:bg-emerald-900/20 flex items-center justify-center text-2xl shadow-sm",
                                    "⏰"
                                }
                                h2 { class: "text-xl font-bold text-slate-800 dark:text-white",
                                    "服務時間"
                                }
                            }
                            div { class: "p-8 grid grid-cols-1 md:grid-cols-3 gap-6",
                                InfoRow {
                                    label: "營業時間",
                                    value: "週一至週五 09:00 - 18:00",
                                    icon: "📅",
                                }
                                InfoRow {
                                    label: "客服時間",
                                    value: "週一至週五 09:00 - 18:00",
                                    icon: "🎧",
                                }
                                InfoRow {
                                    label: "例假日",
                                    value: "週六、週日及國定假日休息",
                                    icon: "🏖️",
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// 資訊行組件（顯示單筆資訊）
#[component]
fn InfoRow(label: &'static str, value: String, icon: &'static str) -> Element {
    rsx! {
        div { class: "flex flex-col space-y-2 group",
            label { class: "text-xs font-semibold text-slate-400 dark:text-slate-500 uppercase tracking-wider flex items-center gap-2 group-hover:text-blue-500 transition-colors",
                span { class: "text-lg", crate::components::UiIcon { symbol: icon.to_string() } }
                span { "{label}" }
            }
            div { class: "text-sm font-medium text-slate-800 dark:text-slate-200 bg-slate-50 dark:bg-gray-900/50 px-4 py-3 rounded-xl border border-slate-100 dark:border-gray-800 group-hover:border-blue-200 dark:group-hover:border-blue-900/50 transition-colors",
                "{value}"
            }
        }
    }
}
