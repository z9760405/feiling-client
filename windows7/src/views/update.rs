use crate::api::{ApiClient, API_CLIENT};
use crate::notification_state;
use crate::updater_client::{
    self,
    download::{download_update, format_file_size, DownloadProgress},
    launcher::{is_updater_available, launch_updater},
    version::check_for_updates,
    UpdateState, VersionInfo,
};
use crate::views::dashboard::Sidebar;
use crate::Route;
use dioxus::prelude::*;

/// 軟體更新頁面
#[component]
pub fn Update() -> Element {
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

    // 更新狀態
    let mut update_state = use_signal(|| UpdateState::Idle);
    let mut version_info: Signal<Option<VersionInfo>> = use_signal(|| None);
    let mut download_progress = use_signal(|| 0.0f32);
    let mut downloaded_bytes = use_signal(|| 0u64);
    let mut total_bytes = use_signal(|| 0u64);
    let mut error_message = use_signal(|| String::new());

    // 當前版本
    let current_version = updater_client::current_version();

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

    // 檢查更新
    let check_update = move |_| {
        spawn(async move {
            update_state.set(UpdateState::Checking);
            error_message.set(String::new());

            match check_for_updates().await {
                Ok(Some(info)) => {
                    let is_mandatory = info.is_mandatory;
                    version_info.set(Some(info.clone()));
                    update_state.set(UpdateState::UpdateAvailable(info));

                    if is_mandatory {
                        error_message.set("此版本為強制更新，請立即更新以繼續使用".to_string());
                    }
                }
                Ok(None) => {
                    update_state.set(UpdateState::UpToDate);
                }
                Err(e) => {
                    update_state.set(UpdateState::Failed(e.to_string()));
                    error_message.set(e.to_string());
                }
            }
        });
    };

    // 下載更新
    let start_download = move |_| {
        spawn(async move {
            if let Some(info) = version_info() {
                update_state.set(UpdateState::Downloading {
                    progress: 0.0,
                    downloaded: 0,
                    total: info.get_file_size().unwrap_or(0),
                });

                // 設置進度回報通道
                let (tx, mut rx) = tokio::sync::mpsc::channel::<DownloadProgress>(100);

                // 獨立消費進度事件。下載成功時 sender 會正常關閉；這不是錯誤，
                // 不能和下載 future 用 select 競速，否則會偶發誤判下載失敗。
                spawn(async move {
                    while let Some(progress) = rx.recv().await {
                        download_progress.set(progress.percentage);
                        downloaded_bytes.set(progress.downloaded);
                        total_bytes.set(progress.total);
                    }
                });

                let result = download_update(&info, Some(tx)).await;

                match result {
                    Ok(download_result) => {
                        update_state.set(UpdateState::ReadyToInstall {
                            version: info.latest_version.clone(),
                            package_path: download_result.file_path.to_string_lossy().to_string(),
                        });
                    }
                    Err(e) => {
                        update_state.set(UpdateState::Failed(e.to_string()));
                        error_message.set(e.to_string());
                    }
                }
            }
        });
    };

    // 安裝更新
    let install_update = move |_| {
        spawn(async move {
            if let UpdateState::ReadyToInstall {
                version,
                package_path,
            } = update_state()
            {
                update_state.set(UpdateState::Installing);

                let pkg_path = std::path::PathBuf::from(&package_path);

                // macOS：若 updater 不存在（舊版 0.1.0 bootstrap），直接在主程式內自更新
                #[cfg(target_os = "macos")]
                if !is_updater_available() {
                    match crate::updater_client::launcher::perform_macos_self_update(
                        &pkg_path, &version,
                    )
                    .await
                    {
                        Ok(_) => {
                            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                            std::process::exit(0);
                        }
                        Err(e) => {
                            update_state.set(UpdateState::Failed(e.to_string()));
                            error_message.set(format!("自動更新失敗：{}", e));
                        }
                    }
                    return;
                }

                // 其他平台：檢查 updater 是否存在
                if !is_updater_available() {
                    update_state.set(UpdateState::Failed(
                        "更新程式不存在，請重新下載完整安裝包".to_string(),
                    ));
                    error_message.set("更新程式不存在".to_string());
                    return;
                }

                // 啟動 updater
                match launch_updater(&pkg_path, &version) {
                    Ok(_) => {
                        // 給 updater 一點時間啟動
                        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                        // 關閉主程式
                        std::process::exit(0);
                    }
                    Err(e) => {
                        update_state.set(UpdateState::Failed(e.to_string()));
                        error_message.set(e.to_string());
                    }
                }
            }
        });
    };

    // 取得狀態顯示文字
    let status_text = match update_state() {
        UpdateState::Idle => "尚未檢查",
        UpdateState::Checking => "正在檢查更新...",
        UpdateState::UpToDate => "您的軟體已是最新版本",
        UpdateState::UpdateAvailable(_) => "發現新版本",
        UpdateState::Downloading { .. } => "正在下載更新...",
        UpdateState::ReadyToInstall { .. } => "下載完成，準備安裝",
        UpdateState::Installing => "正在安裝更新...",
        UpdateState::Failed(_) => "檢查更新失敗",
    };

    // 是否正在處理中
    let is_busy = matches!(
        update_state(),
        UpdateState::Checking | UpdateState::Downloading { .. } | UpdateState::Installing
    );

    rsx! {
        div { class: "h-[calc(100vh-46px)] bg-slate-50 dark:bg-slate-900 flex overflow-hidden animate-fade-in",

            // 左側 Sidebar
            Sidebar {
                user_name: user_name.clone(),
                is_logging_out: is_logging_out(),
                on_logout: handle_logout,
                current_page: "update",
            }

            // 右側主內容區
            main { class: "flex-1 h-[calc(100vh-46px)] overflow-y-auto custom-scrollbar",
                div { class: "p-8 max-w-4xl mx-auto",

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
                                        d: "M4 4v5h.582m15.356 2A8.001 8.001 0 004.582 9m0 0H9m11 11v-5h-.581m0 0a8.003 8.003 0 01-15.357-2m15.357 2H15",
                                    }
                                }
                            }
                            "軟體更新"
                        }
                        p { class: "text-slate-600 dark:text-slate-400 ml-14",
                            "檢查並安裝最新版本的客戶端工具"
                        }
                    }

                    // 版本資訊卡片
                    div {
                        class: "bg-white/80 dark:bg-slate-800/80 backdrop-blur-md rounded-2xl shadow-sm border border-slate-200/50 dark:border-slate-700/50 overflow-hidden mb-8 animate-slide-up",
                        style: "animation-delay: 100ms",
                        div { class: "p-8",
                            // 應用圖示和名稱
                            div { class: "flex items-center gap-5 mb-8",
                                div { class: "w-20 h-20 flex items-center justify-center",
                                    img {
                                        src: "/assets/feiling_logo.png",
                                        alt: "斐嶺資訊 Logo",
                                        class: "w-20 h-20 object-contain",
                                    }
                                }
                                div {
                                    h2 { class: "text-2xl font-bold text-slate-900 dark:text-white mb-1",
                                        {crate::product_contract::PRODUCT_DISPLAY_NAME}
                                    }
                                    div { class: "flex items-center gap-2",
                                        span { class: "px-2.5 py-1 bg-slate-100 dark:bg-slate-700 text-slate-600 dark:text-slate-300 rounded-md text-sm font-medium",
                                            "目前版本 {current_version}"
                                        }
                                        if let UpdateState::UpToDate = update_state() {
                                            span { class: "px-2.5 py-1 bg-green-100 dark:bg-green-900/30 text-green-700 dark:text-green-400 rounded-md text-sm font-medium flex items-center gap-1",
                                                "✓ 已是最新"
                                            }
                                        }
                                    }
                                }
                            }

                            // 分隔線
                            div { class: "h-px bg-gradient-to-r from-transparent via-slate-200 dark:via-slate-700 to-transparent my-8" }

                            // 錯誤訊息
                            if !error_message().is_empty() {
                                div { class: "mb-6 p-4 rounded-xl bg-red-50 dark:bg-red-900/20 border border-red-200 dark:border-red-800/50 animate-fade-in",
                                    p { class: "text-sm text-red-800 dark:text-red-300 flex items-center gap-2",
                                        span { class: "text-lg", crate::components::UiIcon { symbol: "⚠️" } }
                                        "{error_message()}"
                                    }
                                }
                            }

                            // 更新狀態
                            div { class: "mb-8",
                                div { class: "flex items-center gap-4 mb-6",
                                    match update_state() {
                                        UpdateState::Checking
                                        | UpdateState::Downloading { .. }
                                        | UpdateState::Installing => rsx! {
                                            div { class: "relative flex items-center justify-center w-10 h-10",
                                                div { class: "absolute inset-0 border-4 border-blue-100 dark:border-blue-900/30 rounded-full" }
                                                div { class: "absolute inset-0 border-4 border-blue-600 dark:border-blue-400 border-t-transparent rounded-full animate-spin" }
                                            }
                                        },
                                        UpdateState::UpdateAvailable(_) | UpdateState::ReadyToInstall { .. } => {
                                            rsx! {
                                                div { class: "w-10 h-10 bg-blue-100 dark:bg-blue-900/30 text-blue-600 dark:text-blue-400 rounded-full flex items-center justify-center text-xl",
                                                    "🆕"
                                                }
                                            }
                                        }
                                        UpdateState::UpToDate => rsx! {
                                            div { class: "w-10 h-10 bg-green-100 dark:bg-green-900/30 text-green-600 dark:text-green-400 rounded-full flex items-center justify-center text-xl",
                                                crate::components::UiIcon { symbol: "✅" }
                                            }
                                        },
                                        UpdateState::Failed(_) => rsx! {
                                            div { class: "w-10 h-10 bg-red-100 dark:bg-red-900/30 text-red-600 dark:text-red-400 rounded-full flex items-center justify-center text-xl",
                                                crate::components::UiIcon { symbol: "❌" }
                                            }
                                        },
                                        UpdateState::Idle => rsx! {
                                            div { class: "w-10 h-10 bg-slate-100 dark:bg-slate-700 text-slate-600 dark:text-slate-400 rounded-full flex items-center justify-center text-xl",
                                                crate::components::UiIcon { symbol: "🔍" }
                                            }
                                        },
                                    }
                                    span { class: "text-xl font-semibold text-slate-900 dark:text-white",
                                        "{status_text}"
                                    }
                                }

                                // 新版本資訊
                                if let UpdateState::UpdateAvailable(ref info) = update_state() {
                                    div { class: "bg-gradient-to-br from-blue-50 to-indigo-50 dark:from-blue-900/20 dark:to-indigo-900/20 border border-blue-200/50 dark:border-blue-800/50 rounded-xl p-5 mb-6 animate-fade-in",
                                        div { class: "flex justify-between items-start",
                                            div {
                                                p { class: "text-blue-900 dark:text-blue-100 font-semibold text-lg mb-1",
                                                    "發現新版本 {info.latest_version}"
                                                }
                                                if let Some(size) = info.get_file_size() {
                                                    p { class: "text-sm text-blue-700 dark:text-blue-300 flex items-center gap-1",
                                                        svg {
                                                            class: "w-4 h-4",
                                                            fill: "none",
                                                            stroke: "currentColor",
                                                            view_box: "0 0 24 24",
                                                            path {
                                                                stroke_linecap: "round",
                                                                stroke_linejoin: "round",
                                                                stroke_width: "2",
                                                                d: "M4 16v1a3 3 0 003 3h10a3 3 0 003-3v-1m-4-4l-4 4m0 0l-4-4m4 4V4",
                                                            }
                                                        }
                                                        "檔案大小: {format_file_size(size)}"
                                                    }
                                                }
                                            }
                                            if info.is_mandatory {
                                                span { class: "px-3 py-1 text-xs font-bold bg-red-100 dark:bg-red-900/50 text-red-700 dark:text-red-300 rounded-full border border-red-200 dark:border-red-800/50 shadow-sm",
                                                    "強制更新"
                                                }
                                            }
                                        }
                                    }
                                }

                                // 下載進度
                                if let UpdateState::Downloading { .. } = update_state() {
                                    div { class: "mb-6 bg-slate-50 dark:bg-slate-800/50 rounded-xl p-5 border border-slate-200 dark:border-slate-700",
                                        div { class: "flex justify-between text-sm font-medium text-slate-700 dark:text-slate-300 mb-3",
                                            span { class: "flex items-center gap-2",
                                                div { class: "w-2 h-2 bg-blue-500 rounded-full animate-pulse" }
                                                "下載進度"
                                            }
                                            span { class: "font-mono",
                                                "{format_file_size(downloaded_bytes())} / {format_file_size(total_bytes())} ({download_progress():.1}%)"
                                            }
                                        }
                                        div { class: "w-full h-4 bg-slate-200 dark:bg-slate-700 rounded-full overflow-hidden shadow-inner",
                                            div {
                                                class: "h-full bg-gradient-to-r from-blue-500 to-indigo-500 rounded-full transition-all duration-300 relative",
                                                style: "width: {download_progress()}%",
                                                div { class: "absolute inset-0 bg-white/20 animate-[pulse-slow_2s_ease-in-out_infinite]" }
                                            }
                                        }
                                    }
                                }

                                // 準備安裝提示
                                if let UpdateState::ReadyToInstall { version, .. } = update_state() {
                                    div { class: "bg-green-50 dark:bg-green-900/20 border border-green-200 dark:border-green-800/50 rounded-xl p-5 mb-6 animate-fade-in",
                                        p { class: "text-green-800 dark:text-green-300 flex items-center gap-2",
                                            span { class: "text-xl", "✨" }
                                            "版本 {version} 已下載完成，點擊「安裝更新」將關閉程式並執行更新。"
                                        }
                                    }
                                }
                            }

                            // 操作按鈕
                            div { class: "flex gap-4",
                                match update_state() {
                                    UpdateState::Idle | UpdateState::UpToDate | UpdateState::Failed(_) => {
                                        rsx! {
                                            button {
                                                class: "px-8 py-3.5 bg-blue-600 hover:bg-blue-700 text-white font-semibold rounded-xl shadow-sm hover:shadow-md hover:shadow-blue-500/20 transition-all duration-200 disabled:opacity-50 disabled:cursor-not-allowed flex items-center gap-2",
                                                onclick: check_update,
                                                disabled: is_busy,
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
                                                "檢查更新"
                                            }
                                        }
                                    }
                                    UpdateState::Checking => rsx! {
                                        button {
                                            class: "px-8 py-3.5 bg-blue-600 text-white font-semibold rounded-xl opacity-70 cursor-not-allowed flex items-center gap-2",
                                            disabled: true,
                                            div { class: "w-5 h-5 border-2 border-white/30 border-t-white rounded-full animate-spin" }
                                            "檢查中..."
                                        }
                                    },
                                    UpdateState::UpdateAvailable(_) => rsx! {
                                        button {
                                            class: "px-6 py-3.5 bg-white dark:bg-slate-800 text-slate-700 dark:text-slate-300 font-semibold rounded-xl border border-slate-200 dark:border-slate-700 hover:bg-slate-50 dark:hover:bg-slate-700 transition-colors",
                                            onclick: check_update,
                                            "重新檢查"
                                        }
                                        button {
                                            class: "px-8 py-3.5 bg-green-600 hover:bg-green-700 text-white font-semibold rounded-xl shadow-sm hover:shadow-md hover:shadow-green-500/20 transition-all duration-200 flex items-center gap-2",
                                            onclick: start_download,
                                            svg {
                                                class: "w-5 h-5",
                                                fill: "none",
                                                stroke: "currentColor",
                                                view_box: "0 0 24 24",
                                                path {
                                                    stroke_linecap: "round",
                                                    stroke_linejoin: "round",
                                                    stroke_width: "2",
                                                    d: "M4 16v1a3 3 0 003 3h10a3 3 0 003-3v-1m-4-4l-4 4m0 0l-4-4m4 4V4",
                                                }
                                            }
                                            "下載更新"
                                        }
                                    },
                                    UpdateState::Downloading { .. } => rsx! {
                                        button {
                                            class: "px-8 py-3.5 bg-blue-600 text-white font-semibold rounded-xl opacity-70 cursor-not-allowed flex items-center gap-2",
                                            disabled: true,
                                            div { class: "w-5 h-5 border-2 border-white/30 border-t-white rounded-full animate-spin" }
                                            "下載中..."
                                        }
                                    },
                                    UpdateState::ReadyToInstall { .. } => rsx! {
                                        button {
                                            class: "px-8 py-3.5 bg-green-600 hover:bg-green-700 text-white font-semibold rounded-xl shadow-sm hover:shadow-md hover:shadow-green-500/20 transition-all duration-200 flex items-center gap-2 animate-pulse-slow",
                                            onclick: install_update,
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
                                            "安裝更新"
                                        }
                                    },
                                    UpdateState::Installing => rsx! {
                                        button {
                                            class: "px-8 py-3.5 bg-green-600 text-white font-semibold rounded-xl opacity-70 cursor-not-allowed flex items-center gap-2",
                                            disabled: true,
                                            div { class: "w-5 h-5 border-2 border-white/30 border-t-white rounded-full animate-spin" }
                                            "安裝中..."
                                        }
                                    },
                                }
                            }
                        }
                    }

                    // 更新日誌
                    if let Some(info) = version_info() {
                        if !info.release_notes.is_empty() {
                            div {
                                class: "bg-white/80 dark:bg-slate-800/80 backdrop-blur-md rounded-2xl shadow-sm border border-slate-200/50 dark:border-slate-700/50 overflow-hidden mb-8 animate-slide-up",
                                style: "animation-delay: 200ms",
                                div { class: "px-8 py-5 border-b border-slate-100 dark:border-slate-700/50 bg-slate-50/50 dark:bg-slate-800/50",
                                    h3 { class: "text-lg font-bold text-slate-900 dark:text-white flex items-center gap-2",
                                        span { crate::components::UiIcon { symbol: "📝" } }
                                        "版本 {info.latest_version} 更新內容"
                                    }
                                }
                                div { class: "p-8",
                                    div { class: "prose prose-slate dark:prose-invert max-w-none",
                                        pre { class: "text-sm text-slate-600 dark:text-slate-300 whitespace-pre-wrap font-sans bg-slate-50 dark:bg-slate-900/50 p-6 rounded-xl border border-slate-100 dark:border-slate-700/50",
                                            "{info.release_notes}"
                                        }
                                    }
                                }
                            }
                        }
                    }

                    // 當前版本資訊
                    div {
                        class: "bg-white/80 dark:bg-slate-800/80 backdrop-blur-md rounded-2xl shadow-sm border border-slate-200/50 dark:border-slate-700/50 overflow-hidden animate-slide-up",
                        style: "animation-delay: 300ms",
                        div { class: "px-8 py-5 border-b border-slate-100 dark:border-slate-700/50 bg-slate-50/50 dark:bg-slate-800/50",
                            h3 { class: "text-lg font-bold text-slate-900 dark:text-white flex items-center gap-2",
                                span { crate::components::UiIcon { symbol: "ℹ️" } }
                                "關於目前版本"
                            }
                        }
                        div { class: "p-8",
                            div { class: "grid grid-cols-1 md:grid-cols-2 gap-6",
                                div { class: "bg-slate-50 dark:bg-slate-900/50 p-4 rounded-xl border border-slate-100 dark:border-slate-700/50",
                                    span { class: "text-sm font-medium text-slate-500 dark:text-slate-400 block mb-1",
                                        "版本號碼"
                                    }
                                    p { class: "text-lg font-semibold text-slate-900 dark:text-white",
                                        "{current_version}"
                                    }
                                }
                                div { class: "bg-slate-50 dark:bg-slate-900/50 p-4 rounded-xl border border-slate-100 dark:border-slate-700/50",
                                    span { class: "text-sm font-medium text-slate-500 dark:text-slate-400 block mb-1",
                                        "平台"
                                    }
                                    p { class: "text-lg font-semibold text-slate-900 dark:text-white",
                                        "{updater_client::current_platform()}"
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
