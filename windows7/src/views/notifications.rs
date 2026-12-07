//! 通知中心頁面
//!
//! 顯示用戶通知列表，支援：
//! - 從後端 API 載入通知
//! - 透過 MQTT 即時接收新通知
//! - 標記已讀、刪除通知

use crate::api::{ApiClient, NotificationItem, API_CLIENT};
use crate::notification_state;
use crate::views::dashboard::Sidebar;
use crate::Route;
use dioxus::prelude::*;

/// 通知類型（用於 UI 顯示）
#[derive(Clone, PartialEq)]
enum NotificationType {
    General,
    System,
    Alert,
    Announcement,
}

impl NotificationType {
    fn from_str(s: &str) -> Self {
        match s {
            "system" => NotificationType::System,
            "alert" => NotificationType::Alert,
            "announcement" => NotificationType::Announcement,
            _ => NotificationType::General,
        }
    }

    fn icon(&self) -> &'static str {
        match self {
            NotificationType::General => "ℹ️",
            NotificationType::System => "⚙️",
            NotificationType::Alert => "⚠️",
            NotificationType::Announcement => "📢",
        }
    }
}

/// 格式化時間顯示
fn format_time(datetime_str: &str) -> String {
    // 簡單處理 ISO 8601 格式
    if let Some(t_idx) = datetime_str.find('T') {
        let date_part = &datetime_str[..t_idx];
        let time_part = if datetime_str.len() > t_idx + 6 {
            &datetime_str[t_idx + 1..t_idx + 6]
        } else {
            ""
        };
        format!("{} {}", date_part, time_part)
    } else {
        datetime_str.to_string()
    }
}

/// 通知中心頁面
#[component]
pub fn Notifications() -> Element {
    let nav = navigator();

    // 獲取 API Client
    let client = API_CLIENT.get_or_init(ApiClient::new);

    // 檢查是否已登入
    let is_logged_in = client.is_logged_in();
    let user_name = client.get_user_name().unwrap_or_else(|| "客戶".to_string());

    if !is_logged_in {
        nav.push(Route::Login {});
        return rsx! {
            div { class: "min-h-[calc(100vh-46px)] flex items-center justify-center",
                p { "正在跳轉到登入頁面..." }
            }
        };
    }

    // 狀態
    let mut notifications = use_signal(|| Vec::<NotificationItem>::new());
    let mut loading = use_signal(|| true);
    let mut error_message = use_signal(|| None::<String>);
    let mut show_read = use_signal(|| true); // 是否顯示已讀通知

    // 登出處理
    let mut is_logging_out = use_signal(|| false);
    let handle_logout = move |_| {
        spawn(async move {
            is_logging_out.set(true);
            let client = API_CLIENT.get_or_init(ApiClient::new);
            let _ = client.logout().await;
            nav.push(Route::Login {});
        });
    };

    // 載入通知並更新未讀數量
    let load_notifications = move || {
        let include_read = show_read();
        spawn(async move {
            loading.set(true);
            error_message.set(None);

            let client = API_CLIENT.get_or_init(ApiClient::new);
            match client.get_notifications(include_read).await {
                Ok(response) => {
                    // 計算未讀數量並更新全局狀態（會自動透過 context 更新 UI）
                    let count = response.notifications.iter().filter(|n| !n.is_read).count() as i64;
                    notification_state::set_unread_count(count);
                    notifications.set(response.notifications);
                }
                Err(e) => {
                    error_message.set(Some(format!("載入通知失敗: {}", e)));
                }
            }
            loading.set(false);
        });
    };

    // 初始載入
    use_effect(move || {
        load_notifications();
    });

    // 監聽通知事件（透過 broadcast channel）
    use_effect(move || {
        spawn(async move {
            // 等待通知通道初始化
            let mut retry_count = 0;
            let event_receiver = loop {
                if let Some(receiver) = notification_state::subscribe_notifications() {
                    break receiver;
                }
                retry_count += 1;
                if retry_count > 10 {
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            };

            let mut event_receiver = event_receiver;
            loop {
                match event_receiver.recv().await {
                    Ok(event) => {
                        match event {
                            notification_state::NotificationEvent::NewNotification { .. } => {
                                // 收到新通知，重新載入通知列表
                                let client = API_CLIENT.get_or_init(ApiClient::new);
                                if let Ok(response) = client.get_notifications(true).await {
                                    notifications.set(response.notifications);
                                }
                            }
                            notification_state::NotificationEvent::UnreadCountChanged(_) => {
                                // 未讀數量變更時也重新載入（確保 UI 同步）
                            }
                            notification_state::NotificationEvent::ForceLogout { .. } => {
                                // 強制登出由全局監聽器處理
                                nav.push(Route::Login {});
                            }
                        }
                    }
                    Err(_) => {
                        // 訂閱可能已斷開，嘗試重新訂閱
                        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                        if let Some(new_receiver) = notification_state::subscribe_notifications() {
                            event_receiver = new_receiver;
                        }
                    }
                }
            }
        });
    });

    // 標記單則通知為已讀
    let mark_as_read = move |notification_id: String| {
        spawn(async move {
            let client = API_CLIENT.get_or_init(ApiClient::new);
            if client
                .mark_notification_as_read(&notification_id)
                .await
                .is_ok()
            {
                // 更新本地狀態
                notifications.write().iter_mut().for_each(|n| {
                    if n.notification_id == notification_id && !n.is_read {
                        n.is_read = true;
                        // 減少未讀數量（會自動透過 context 更新 UI）
                        notification_state::decrement_unread_count();
                    }
                });
            }
        });
    };

    // 標記全部已讀
    let mark_all_read = move |_| {
        spawn(async move {
            let client = API_CLIENT.get_or_init(ApiClient::new);
            if client.mark_all_notifications_as_read().await.is_ok() {
                notifications
                    .write()
                    .iter_mut()
                    .for_each(|n| n.is_read = true);
                // 清空未讀數量（會自動透過 context 更新 UI）
                notification_state::clear_unread_count();
            }
        });
    };

    // 刪除通知
    let delete_notification = move |notification_id: String| {
        spawn(async move {
            let client = API_CLIENT.get_or_init(ApiClient::new);
            // 檢查是否未讀
            let was_unread = notifications()
                .iter()
                .any(|n| n.notification_id == notification_id && !n.is_read);

            if client.delete_notification(&notification_id).await.is_ok() {
                notifications
                    .write()
                    .retain(|n| n.notification_id != notification_id);
                // 如果刪除的是未讀通知，減少未讀數量（會自動透過 context 更新 UI）
                if was_unread {
                    notification_state::decrement_unread_count();
                }
            }
        });
    };

    // 切換顯示已讀/未讀
    let toggle_show_read = move |_| {
        show_read.set(!show_read());
        load_notifications();
    };

    let local_unread_count = notifications().iter().filter(|n| !n.is_read).count();

    rsx! {
        div { class: "h-[calc(100vh-46px)] bg-slate-100 dark:bg-gray-900 flex overflow-hidden",

            // 左側 Sidebar
            Sidebar {
                user_name: user_name.clone(),
                is_logging_out: is_logging_out(),
                on_logout: handle_logout,
                current_page: "notifications",
            }

            // 右側主內容區
            main { class: "flex-1 h-[calc(100vh-46px)] overflow-y-auto",
                div { class: "p-8",

                    // 頁面標題
                    div { class: "mb-8 flex items-center justify-between",
                        div {
                            h1 { class: "text-2xl font-bold text-slate-900 dark:text-white",
                                "通知中心"
                            }
                            p { class: "text-slate-600 dark:text-slate-400 mt-1",
                                "查看系統通知和重要訊息"
                            }
                        }

                        // 操作按鈕
                        div { class: "flex gap-3",
                            button {
                                class: "px-4 py-2 text-sm font-medium text-slate-600 dark:text-slate-300 hover:bg-slate-200 dark:hover:bg-gray-700 rounded-lg transition-colors",
                                onclick: toggle_show_read,
                                if show_read() {
                                    "只顯示未讀"
                                } else {
                                    "顯示全部"
                                }
                            }
                            button {
                                class: "px-4 py-2 text-sm font-medium text-slate-600 dark:text-slate-300 hover:bg-slate-200 dark:hover:bg-gray-700 rounded-lg transition-colors",
                                onclick: mark_all_read,
                                "全部標為已讀"
                            }
                        }
                    }

                    // 錯誤訊息
                    if let Some(error) = error_message() {
                        div { class: "mb-6 bg-red-50 dark:bg-red-900/20 border border-red-200 dark:border-red-800 rounded-lg p-4",
                            p { class: "text-red-800 dark:text-red-300", "{error}" }
                        }
                    }

                    // 未讀統計
                    if local_unread_count > 0 {
                        div { class: "mb-6 bg-blue-50 dark:bg-blue-900/20 border border-blue-200 dark:border-blue-800 rounded-lg p-4",
                            p { class: "text-blue-800 dark:text-blue-300",
                                "您有 {local_unread_count} 條未讀通知"
                            }
                        }
                    }

                    // 通知列表
                    div { class: "bg-white/80 backdrop-blur-md dark:bg-gray-800/80 rounded-2xl shadow-sm border border-slate-200/60 dark:border-gray-700/60 overflow-hidden animate-slide-up",
                        if loading() {
                            div { class: "p-16 text-center flex flex-col items-center justify-center",
                                div { class: "w-12 h-12 border-4 border-blue-200 border-t-blue-600 rounded-full animate-spin mb-6" }
                                p { class: "text-lg font-medium text-slate-600 dark:text-slate-400",
                                    "正在載入通知..."
                                }
                            }
                        } else if notifications().is_empty() {
                            div { class: "p-20 text-center flex flex-col items-center justify-center",
                                div { class: "w-24 h-24 bg-slate-50 dark:bg-gray-900/50 rounded-full flex items-center justify-center mb-6 shadow-inner",
                                    span { class: "text-5xl", crate::components::UiIcon { symbol: "📭" } }
                                }
                                h3 { class: "text-xl font-bold text-slate-800 dark:text-white mb-2",
                                    "目前沒有通知"
                                }
                                p { class: "text-slate-500 dark:text-slate-400",
                                    "當有新的系統訊息或公告時，會顯示在這裡"
                                }
                            }
                        } else {
                            div { class: "divide-y divide-slate-100 dark:divide-gray-800",
                                for (idx , notification) in notifications().iter().enumerate() {
                                    {
                                        let notification_type = NotificationType::from_str(
                                            &notification.notification_type,
                                        );
                                        let icon = notification_type.icon();
                                        let bg_class = if notification.is_read {
                                            "bg-white dark:bg-gray-800"
                                        } else {
                                            "bg-blue-50/30 dark:bg-blue-900/10"
                                        };
                                        let notification_id = notification.notification_id.clone();
                                        let notification_id_for_delete = notification.notification_id.clone();
                                        let is_read = notification.is_read;
                                        rsx! {
                                            div {
                                                class: "p-6 {bg_class} hover:bg-slate-50 dark:hover:bg-gray-700/50 transition-all duration-200 animate-slide-up group",
                                                style: format!("animation-delay: {}ms", idx * 50),
                                                div { class: "flex items-start gap-5",
                                                    div { class: "w-12 h-12 rounded-xl bg-slate-100 dark:bg-gray-700 flex items-center justify-center text-2xl flex-shrink-0 shadow-sm",
                                                        crate::components::UiIcon { symbol: icon.to_string() }
                                                    }

                                                    div { class: "flex-1 min-w-0",
                                                        div { class: "flex items-center gap-3 mb-1.5",
                                                            h3 { class: "text-lg font-bold text-slate-800 dark:text-white", "{notification.title}" }
                                                            if !notification.is_read {
                                                                span { class: "px-2 py-0.5 text-[10px] font-bold bg-blue-100 text-blue-700 dark:bg-blue-900/50 dark:text-blue-300 rounded-full uppercase tracking-wider animate-pulse-slow",
                                                                    "New"
                                                                }
                                                            }
                                                        }
                                                        p { class: "text-sm text-slate-600 dark:text-slate-300 mb-3 whitespace-pre-wrap leading-relaxed",
                                                            "{notification.content}"
                                                        }
                                                        p { class: "text-xs font-medium text-slate-400 dark:text-slate-500 flex items-center gap-1.5",
                                                            svg {
                                                                class: "w-3.5 h-3.5",
                                                                fill: "none",
                                                                stroke: "currentColor",
                                                                view_box: "0 0 24 24",
                                                                path {
                                                                    stroke_linecap: "round",
                                                                    stroke_linejoin: "round",
                                                                    stroke_width: "2",
                                                                    d: "M12 8v4l3 3m6-3a9 9 0 11-18 0 9 9 0 0118 0z",
                                                                }
                                                            }
                                                            "{format_time(&notification.created_at)}"
                                                        }
                                                    }

                                                    div { class: "flex items-center gap-2 flex-shrink-0 opacity-0 group-hover:opacity-100 transition-opacity duration-200",
                                                        if !is_read {
                                                            button {
                                                                class: "p-2.5 text-blue-600 hover:bg-blue-100 dark:text-blue-400 dark:hover:bg-blue-900/30 rounded-xl transition-colors",
                                                                title: "標為已讀",
                                                                onclick: move |_| mark_as_read(notification_id.clone()),
                                                                svg {
                                                                    class: "w-5 h-5",
                                                                    fill: "none",
                                                                    stroke: "currentColor",
                                                                    view_box: "0 0 24 24",
                                                                    path {
                                                                        stroke_linecap: "round",
                                                                        stroke_linejoin: "round",
                                                                        stroke_width: "2",
                                                                        d: "M5 13l4 4L19 7",
                                                                    }
                                                                }
                                                            }
                                                        }
                                                        button {
                                                            class: "p-2.5 text-red-500 hover:bg-red-50 dark:text-red-400 dark:hover:bg-red-900/30 rounded-xl transition-colors",
                                                            title: "刪除",
                                                            onclick: move |_| delete_notification(notification_id_for_delete.clone()),
                                                            svg {
                                                                class: "w-5 h-5",
                                                                fill: "none",
                                                                stroke: "currentColor",
                                                                view_box: "0 0 24 24",
                                                                path {
                                                                    stroke_linecap: "round",
                                                                    stroke_linejoin: "round",
                                                                    stroke_width: "2",
                                                                    d: "M19 7l-.867 12.142A2 2 0 0116.138 21H7.862a2 2 0 01-1.995-1.858L5 7m5 4v6m4-6v6m1-10V4a1 1 0 00-1-1h-4a1 1 0 00-1 1v3M4 7h16",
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
        }
    }
}
