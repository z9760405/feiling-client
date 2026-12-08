use dioxus::prelude::*;

pub const PRIVACY_POLICY_URL: &str = "https://github.com/z9760405/feiling-client/blob/main/PRIVACY.md";
pub const REPORTING_LABEL: &str = "回報這台電腦的硬體與軟體清單";
pub const REPORTING_SUMMARY: &str = "勾選時，本程式會把這台電腦的硬體規格、硬碟健康狀態、已安裝軟體清單、網路介面與 IP 位址、電腦名稱，以及網路測速結果傳給斐嶺資訊，用於資產管理與維護服務。取消勾選後仍可登入、接收通知、更新與使用工具箱，但不會收集或上傳上述資料。";

/// 詳細資訊頁上的「資料回報」開關。
#[component]
pub fn InventoryReportingCard() -> Element {
    let mut enabled = use_signal(crate::privacy_setting::inventory_reporting_enabled);
    let mut error = use_signal(String::new);

    rsx! {
        div { class: "mb-8 animate-slide-up",
            div { class: "bg-white/80 backdrop-blur-md dark:bg-gray-800/80 rounded-2xl shadow-sm border border-slate-200/60 dark:border-gray-700/60 overflow-hidden",
                div { class: "px-6 py-5 border-b border-slate-100 dark:border-gray-700/50 bg-slate-50/50 dark:bg-gray-800/50",
                    h2 { class: "text-xl font-bold text-slate-800 dark:text-white", "資料回報" }
                }
                div { class: "p-8 space-y-4",
                    div { class: "flex items-center",
                        input {
                            class: "h-4 w-4 rounded border-slate-300 text-blue-600 focus:ring-blue-500 cursor-pointer",
                            id: "inventory-reporting-setting",
                            r#type: "checkbox",
                            checked: enabled(),
                            oninput: move |evt| {
                                let wanted = evt.checked();
                                match crate::privacy_setting::set_inventory_reporting(wanted) {
                                    Ok(()) => {
                                        error.set(String::new());
                                        enabled.set(wanted);
                                    }
                                    Err(reason) => {
                                        error.set(format!("無法儲存設定：{reason}"));
                                        enabled.set(crate::privacy_setting::inventory_reporting_enabled());
                                    }
                                }
                            },
                        }
                        label {
                            class: "ml-2 block text-sm font-medium text-slate-800 dark:text-slate-200 cursor-pointer select-none",
                            r#for: "inventory-reporting-setting",
                            "{REPORTING_LABEL}"
                        }
                    }
                    p { class: "text-sm text-slate-600 dark:text-slate-400 leading-relaxed", "{REPORTING_SUMMARY}" }
                    p { class: "text-sm text-slate-600 dark:text-slate-400",
                        if enabled() { "目前狀態：已開啟" } else { "目前狀態：已關閉，不會收集或上傳這台電腦的清單" }
                    }
                    p { class: "text-xs text-slate-500 dark:text-slate-500 select-text break-all", "隱私權政策：{PRIVACY_POLICY_URL}" }
                    if !error().is_empty() {
                        p { class: "text-sm text-red-600 dark:text-red-400", "{error}" }
                    }
                }
            }
        }
    }
}
