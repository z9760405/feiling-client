use crate::api::{ApiClient, API_CLIENT};
use crate::Route;
use dioxus::prelude::*;

fn preserve_login_input(value: String) -> String {
    value
}

fn submitted_text(value: Option<FormValue>, fallback: String) -> String {
    match value {
        Some(FormValue::Text(text)) => text,
        _ => fallback,
    }
}

/// 客戶桌面軟體登入頁面
#[component]
pub fn Login() -> Element {
    let nav = navigator();

    // 自動登入檢查（只在首次載入時執行）
    let mut auto_login_checked = use_signal(|| false);

    // 異步檢查是否已有有效 session
    use_effect(move || {
        if !auto_login_checked() {
            auto_login_checked.set(true);

            spawn(async move {
                let client = API_CLIENT.get_or_init(ApiClient::new);

                // 主程式已在背景驗證 session 與連 MQTT。登入頁只讀本地
                // session，避免畫面因 API 或 broker 延遲而多轉數秒。
                if client.is_logged_in() && client.has_mqtt_info() {
                    nav.replace(Route::Dashboard {});
                }
            });
        }
    });

    // 狀態管理
    let mut username = use_signal(|| String::new());
    let mut password = use_signal(|| String::new());
    let mut error_message = use_signal(|| String::new());
    let mut is_loading = use_signal(|| false);
    let mut remember_me = use_signal(|| true);
    // 這台電腦是否回報硬體與軟體清單；預設沿用安裝時的選擇。
    let mut report_inventory = use_signal(crate::privacy_setting::inventory_reporting_enabled);

    // 表單提交處理
    let on_submit = move |evt: Event<FormData>| {
        evt.prevent_default();
        if is_loading() {
            return;
        }
        // Read the actual form snapshot, including autofill, without echoing stale input events.
        let submitted_username = submitted_text(evt.get_first("username"), username());
        let submitted_password = submitted_text(evt.get_first("password"), password());
        let remember = remember_me();
        // 先存下選擇再登入：登入時是否送出電腦名稱取決於它，存不下來就不登入。
        let report = report_inventory();
        if report != crate::privacy_setting::inventory_reporting_enabled() {
            if let Err(reason) = crate::privacy_setting::set_inventory_reporting(report) {
                error_message.set(format!("無法儲存資料回報設定：{reason}"));
                return;
            }
        }
        is_loading.set(true);
        spawn(async move {
            error_message.set(String::new());

            // 使用全局 API Client
            let client = API_CLIENT.get_or_init(ApiClient::new);

            match client
                .login(&submitted_username, &submitted_password, remember)
                .await
            {
                Ok(response) => {
                    if response.success {
                        nav.replace(Route::Dashboard {});
                    } else {
                        // 登入失敗
                        error_message.set(response.error.unwrap_or("登入失敗".to_string()));
                    }
                }
                Err(e) => {
                    error_message.set(format!("無法連接到伺服器: {}", e));
                }
            }

            is_loading.set(false);
        });
    };

    rsx! {
        div { class: "min-h-screen bg-gradient-to-br from-slate-50 to-slate-100 dark:from-gray-900 dark:to-slate-900 flex items-center justify-center p-8 animate-fade-in",

            div { class: "w-full max-w-5xl grid grid-cols-1 lg:grid-cols-2 gap-8 items-center",

                // 左側：品牌資訊
                div { class: "hidden lg:flex flex-col justify-center space-y-8 text-slate-800 dark:text-white animate-slide-in-right",

                    div { class: "space-y-6",
                        // Logo 區域
                        div { class: "flex items-center gap-6 mb-8",
                            div { class: "w-20 h-20 flex items-center justify-center",
                                img {
                                    src: "/assets/feiling_logo.png",
                                    alt: "斐嶺資訊 Logo",
                                    class: "w-20 h-20 object-contain",
                                }
                            }
                            div {
                                h1 { class: "text-5xl font-extrabold text-slate-900 dark:text-white tracking-tight",
                                    "斐嶺資訊"
                                }
                                p { class: "text-xl text-slate-500 dark:text-slate-400 mt-1 font-medium",
                                    "FeiLing Information Co., Ltd."
                                }
                            }
                        }

                        // 特色說明
                        div { class: "space-y-6 pl-6 border-l-4 border-blue-500",
                            div { class: "flex items-start gap-4 group",
                                div { class: "w-8 h-8 rounded-full bg-blue-100 dark:bg-blue-900/50 flex items-center justify-center text-blue-600 dark:text-blue-400 group-hover:scale-110 transition-transform",
                                    "✓"
                                }
                                div {
                                    h3 { class: "font-bold text-xl text-slate-800 dark:text-slate-200",
                                        "專業服務"
                                    }
                                    p { class: "text-base text-slate-500 dark:text-slate-400 mt-1",
                                        "為您提供專業的資訊解決方案"
                                    }
                                }
                            }
                            div { class: "flex items-start gap-4 group",
                                div { class: "w-8 h-8 rounded-full bg-blue-100 dark:bg-blue-900/50 flex items-center justify-center text-blue-600 dark:text-blue-400 group-hover:scale-110 transition-transform",
                                    "✓"
                                }
                                div {
                                    h3 { class: "font-bold text-xl text-slate-800 dark:text-slate-200",
                                        "安全可靠"
                                    }
                                    p { class: "text-base text-slate-500 dark:text-slate-400 mt-1",
                                        "企業級安全保障，數據加密傳輸"
                                    }
                                }
                            }
                            div { class: "flex items-start gap-4 group",
                                div { class: "w-8 h-8 rounded-full bg-blue-100 dark:bg-blue-900/50 flex items-center justify-center text-blue-600 dark:text-blue-400 group-hover:scale-110 transition-transform",
                                    "✓"
                                }
                                div {
                                    h3 { class: "font-bold text-xl text-slate-800 dark:text-slate-200",
                                        "即時支援"
                                    }
                                    p { class: "text-base text-slate-500 dark:text-slate-400 mt-1",
                                        "週一至週五 09:00–18:00 技術支援"
                                    }
                                }
                            }
                        }
                    }

                    // 版權資訊
                    p { class: "text-sm text-slate-400 dark:text-slate-500 mt-12 font-medium",
                        "© 2024 斐嶺資訊有限公司。保留所有權利。"
                    }
                }

                // 右側：登入表單
                div { class: "w-full animate-slide-up",

                    div { class: "bg-white/80 dark:bg-gray-800/80 backdrop-blur-xl rounded-3xl shadow-2xl border border-white/20 dark:border-gray-700/50 overflow-hidden",

                        // 表單頂部
                        div { class: "px-10 pt-10 pb-6 text-center",
                            h2 { class: "text-3xl font-bold text-slate-900 dark:text-white mb-3",
                                "客戶登入"
                            }
                            p { class: "text-base text-slate-500 dark:text-slate-400",
                                "歡迎使用斐嶺資訊客戶服務系統"
                            }
                        }

                        // 表單內容
                        div { class: "px-10 pb-10",

                            // 錯誤訊息
                            if !error_message().is_empty() {
                                div { class: "mb-6 p-4 rounded-xl bg-red-50 dark:bg-red-900/20 border border-red-200 dark:border-red-800 animate-fade-in",
                                    p { class: "text-sm text-red-800 dark:text-red-300 flex items-center gap-2 font-medium",
                                        span { crate::components::UiIcon { symbol: "⚠️" } }
                                        "{error_message()}"
                                    }
                                }
                            }

                            form { class: "space-y-6", onsubmit: on_submit,

                                // 用戶名
                                div { class: "space-y-2",
                                    label {
                                        class: "block text-sm font-semibold text-slate-700 dark:text-slate-300",
                                        r#for: "username",
                                        "帳號"
                                    }
                                    input {
                                        class: "block w-full px-4 py-3.5 rounded-xl border border-slate-200 dark:border-gray-600 bg-slate-50 dark:bg-gray-700/50 text-slate-900 dark:text-white placeholder-slate-400 focus:outline-none focus:ring-2 focus:ring-blue-500 focus:border-transparent transition-all duration-200 hover:bg-white dark:hover:bg-gray-700",
                                        id: "username",
                                        name: "username",
                                        r#type: "text",
                                        inputmode: "text",
                                        autocapitalize: "none",
                                        autocomplete: "username",
                                        spellcheck: false,
                                        required: true,
                                        placeholder: "請輸入您的帳號",
                                        disabled: is_loading(),
                                        oninput: move |evt| username.set(preserve_login_input(evt.value())),
                                    }
                                }

                                // 密碼
                                div { class: "space-y-2",
                                    label {
                                        class: "block text-sm font-semibold text-slate-700 dark:text-slate-300",
                                        r#for: "password",
                                        "密碼"
                                    }
                                    input {
                                        class: "block w-full px-4 py-3.5 rounded-xl border border-slate-200 dark:border-gray-600 bg-slate-50 dark:bg-gray-700/50 text-slate-900 dark:text-white placeholder-slate-400 focus:outline-none focus:ring-2 focus:ring-blue-500 focus:border-transparent transition-all duration-200 hover:bg-white dark:hover:bg-gray-700",
                                        id: "password",
                                        name: "password",
                                        r#type: "password",
                                        inputmode: "text",
                                        autocapitalize: "none",
                                        autocomplete: "current-password",
                                        spellcheck: false,
                                        required: true,
                                        placeholder: "請輸入您的密碼",
                                        disabled: is_loading(),
                                        oninput: move |evt| password.set(preserve_login_input(evt.value())),
                                    }
                                }

                                // 記住我
                                div { class: "flex items-center pt-2",
                                    input {
                                        class: "h-4 w-4 rounded border-slate-300 text-blue-600 focus:ring-blue-500 transition-colors cursor-pointer",
                                        id: "remember-me",
                                        r#type: "checkbox",
                                        checked: remember_me(),
                                        oninput: move |evt| remember_me.set(evt.checked()),
                                    }
                                    label {
                                        class: "ml-2 block text-sm text-slate-600 dark:text-slate-400 cursor-pointer select-none",
                                        r#for: "remember-me",
                                        "保持登入狀態"
                                    }
                                }

                                // 資料回報
                                div { class: "pt-2",
                                    div { class: "flex items-center",
                                        input {
                                            class: "h-4 w-4 rounded border-slate-300 text-blue-600 focus:ring-blue-500 transition-colors cursor-pointer",
                                            id: "report-inventory",
                                            r#type: "checkbox",
                                            checked: report_inventory(),
                                            oninput: move |evt| report_inventory.set(evt.checked()),
                                        }
                                        label {
                                            class: "ml-2 block text-sm text-slate-600 dark:text-slate-400 cursor-pointer select-none",
                                            r#for: "report-inventory",
                                            "{crate::views::privacy_card::REPORTING_LABEL}"
                                        }
                                    }
                                    p { class: "mt-1 ml-6 text-xs text-slate-500 dark:text-slate-500 leading-relaxed",
                                        "{crate::views::privacy_card::REPORTING_SUMMARY}"
                                    }
                                    p { class: "mt-1 ml-6 text-xs text-slate-500 dark:text-slate-500 select-text break-all",
                                        "隱私權政策：{crate::views::privacy_card::PRIVACY_POLICY_URL}"
                                    }
                                }

                                // 登入按鈕
                                button {
                                    class: "w-full mt-8 py-4 px-4 bg-gradient-to-r from-blue-600 to-blue-700 hover:from-blue-500 hover:to-blue-600 text-white font-bold rounded-xl shadow-lg shadow-blue-500/30 hover:shadow-blue-500/50 transform hover:-translate-y-0.5 transition-all duration-200 disabled:opacity-50 disabled:cursor-not-allowed disabled:transform-none flex items-center justify-center gap-2",
                                    r#type: "submit",
                                    disabled: is_loading(),
                                    if is_loading() {
                                        div { class: "w-5 h-5 border-2 border-white/30 border-t-white rounded-full animate-spin" }
                                        "登入中..."
                                    } else {
                                        "登入系統"
                                    }
                                }
                            }

                            // 幫助資訊
                            div { class: "mt-8 text-center",
                                p { class: "text-sm text-slate-500 dark:text-slate-400",
                                    "如有問題，請聯繫客服："
                                    a {
                                        class: "text-blue-600 dark:text-blue-400 hover:text-blue-700 dark:hover:text-blue-300 hover:underline ml-1 font-medium transition-colors",
                                        href: "mailto:service@feiling.com.tw",
                                        "service@feiling.com.tw"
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

#[cfg(test)]
mod tests {
    use super::{preserve_login_input, submitted_text, FormValue};

    #[test]
    fn submit_uses_current_form_snapshot_without_changing_characters() {
        let text = " engineer_name-test !#$%^&*()_+-=[]{}|;:',.<>/?`~中文 ";
        assert_eq!(
            submitted_text(Some(FormValue::Text(text.into())), "old event".into()),
            text
        );
        let source = include_str!("login.rs");
        assert!(!source.contains(concat!("value: \"{", "username()}", "\"")));
        assert!(!source.contains(concat!("value: \"{", "password()}", "\"")));
    }

    #[test]
    fn login_input_keeps_account_and_password_characters_exactly() {
        let value = "engineer_name-test@example.com !#$%^&*()_+-=[]{}|;:',.<>/?`~中文";

        assert_eq!(preserve_login_input(value.to_string()), value);
    }
}
