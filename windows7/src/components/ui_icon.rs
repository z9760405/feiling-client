use dioxus::prelude::*;

// Bundled Lucide SVGs avoid depending on Win7's incomplete Emoji fonts.
#[component]
pub fn UiIcon(symbol: String) -> Element {
    #[cfg(feature = "win7-compat")]
    {
        let svg = match symbol.as_str() {
            "🖥️" => include_str!("../../assets/lucide/monitor.svg"),
            "🌐" => include_str!("../../assets/lucide/globe.svg"),
            "🔲" => include_str!("../../assets/lucide/cpu.svg"),
            "💻" => include_str!("../../assets/lucide/laptop.svg"),
            "🔌" => include_str!("../../assets/lucide/plug.svg"),
            "🧠" => include_str!("../../assets/lucide/memory-stick.svg"),
            "🔍" => include_str!("../../assets/lucide/search.svg"),
            "💾" => include_str!("../../assets/lucide/hard-drive.svg"),
            "📊" => include_str!("../../assets/lucide/chart-column.svg"),
            "🔄" => include_str!("../../assets/lucide/refresh-cw.svg"),
            "🔔" => include_str!("../../assets/lucide/bell.svg"),
            "📦" => include_str!("../../assets/lucide/package.svg"),
            "🧰" => include_str!("../../assets/lucide/briefcase-business.svg"),
            "📋" => include_str!("../../assets/lucide/clipboard-list.svg"),
            "👤" => include_str!("../../assets/lucide/user.svg"),
            "⚠️" => include_str!("../../assets/lucide/triangle-alert.svg"),
            "📢" => include_str!("../../assets/lucide/megaphone.svg"),
            "📭" => include_str!("../../assets/lucide/inbox.svg"),
            "🏢" => include_str!("../../assets/lucide/building-2.svg"),
            "🏭" => include_str!("../../assets/lucide/factory.svg"),
            "📍" => include_str!("../../assets/lucide/map-pin.svg"),
            "👨‍💼" => include_str!("../../assets/lucide/user.svg"),
            "📞" => include_str!("../../assets/lucide/phone.svg"),
            "📠" => include_str!("../../assets/lucide/printer.svg"),
            "💬" => include_str!("../../assets/lucide/message-circle.svg"),
            "📱" => include_str!("../../assets/lucide/smartphone.svg"),
            "📅" => include_str!("../../assets/lucide/calendar.svg"),
            "🎧" => include_str!("../../assets/lucide/headphones.svg"),
            "🏖️" => include_str!("../../assets/lucide/umbrella.svg"),
            "✅" => include_str!("../../assets/lucide/check.svg"),
            "❌" => include_str!("../../assets/lucide/circle-x.svg"),
            "📝" => include_str!("../../assets/lucide/notebook-pen.svg"),
            "🪟" => include_str!("../../assets/lucide/panels-top-left.svg"),
            "ℹ️" => include_str!("../../assets/lucide/info.svg"),
            "⚙️" => include_str!("../../assets/lucide/settings.svg"),
            _ => include_str!("../../assets/lucide/wrench.svg"),
        };
        rsx! { span {
            class: "feiling-ui-icon",
            "aria-hidden": "true",
            style: "display:inline-flex;width:1em;height:1em;flex-shrink:0;vertical-align:-0.125em;",
            dangerous_inner_html: svg,
        } }
    }
    #[cfg(not(feature = "win7-compat"))]
    rsx! { span { "{symbol}" } }
}

