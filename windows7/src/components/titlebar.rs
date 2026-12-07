use dioxus::desktop::use_window;
use dioxus::prelude::*;

/// 自訂視窗標題列
/// - 整條 bar 可拖曳移動視窗（-webkit-app-region: drag）
/// - 右側三個按鈕：縮小、最大化/還原、關閉（隱藏到系統托盤）
/// - 高度固定 46px，對應各 view 的 h-[calc(100vh-46px)]
#[component]
pub fn TitleBar() -> Element {
    let window = use_window();
    let win_minimize = window.clone();
    let win_maximize = window.clone();
    let win_drag = window.clone();

    rsx! {
        div {
            class: "flex items-center justify-between bg-gray-950 border-b border-gray-800 flex-shrink-0",
            style: "height: 46px; user-select: none;",
            onmousedown: move |_| win_drag.drag(),

            // 左側：App 標題
            div {
                class: "flex items-center gap-2 pl-4",
                span {
                    class: "text-sm font-medium text-slate-400 tracking-wide",
                    {crate::product_contract::PRODUCT_DISPLAY_NAME}
                }
            }

            // 右側：視窗控制按鈕
            div {
                class: "flex items-stretch h-full",
                onmousedown: move |evt| evt.stop_propagation(),

                // 縮小
                button {
                    class: "flex items-center justify-center w-[46px] h-full text-slate-400 hover:text-white hover:bg-gray-700 transition-colors duration-150",
                    title: "縮小",
                    onclick: move |_| win_minimize.window.set_minimized(true),
                    svg {
                        width: "12",
                        height: "1",
                        view_box: "0 0 12 1",
                        fill: "currentColor",
                        rect { width: "12", height: "1" }
                    }
                }

                // 最大化 / 還原
                button {
                    class: "flex items-center justify-center w-[46px] h-full text-slate-400 hover:text-white hover:bg-gray-700 transition-colors duration-150",
                    title: "最大化",
                    onclick: move |_| win_maximize.toggle_maximized(),
                    svg {
                        width: "11",
                        height: "11",
                        view_box: "0 0 11 11",
                        fill: "none",
                        stroke: "currentColor",
                        stroke_width: "1.2",
                        rect { x: "0.6", y: "0.6", width: "9.8", height: "9.8" }
                    }
                }

                // 關閉（隱藏到系統托盤）
                button {
                    class: "flex items-center justify-center w-[46px] h-full text-slate-400 hover:text-white hover:bg-red-600 transition-colors duration-150",
                    title: "關閉到系統托盤",
                    onclick: move |_| window.set_visible(false),
                    svg {
                        width: "11",
                        height: "11",
                        view_box: "0 0 11 11",
                        fill: "none",
                        stroke: "currentColor",
                        stroke_width: "1.6",
                        stroke_linecap: "round",
                        line { x1: "0.5", y1: "0.5", x2: "10.5", y2: "10.5" }
                        line { x1: "10.5", y1: "0.5", x2: "0.5", y2: "10.5" }
                    }
                }
            }
        }
    }
}
