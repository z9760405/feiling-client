//! Tray-only, read-only status viewer for Windows accounts that cannot use the full Client.
//!
//! It asks for no elevation and uses no browser component: both are exactly what failed for such
//! accounts. It shows what the service publishes (see `shared/status_snapshot.rs`) and can do
//! nothing else — no sign-in, no sign-out, no settings.
#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]

#[path = "../../shared/status_snapshot.rs"]
mod status_snapshot;

#[cfg(not(target_os = "windows"))]
fn main() {}

#[cfg(target_os = "windows")]
fn main() {
    use status_snapshot as shared;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};
    use tao::event::{Event, StartCause};
    use tao::event_loop::{ControlFlow, EventLoopBuilder};
    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::TrayIconBuilder;

    const TITLE: &str = "Feiling EIS Client";
    const NOTE: &str = "這個 Windows 帳號只能檢視狀態。\n登入、登出與其他操作需由安裝本程式的系統管理員帳號執行。";

    let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) else { return };
    // An ordinary account cannot read the marker that says the service owns this machine, so
    // being refused counts as much as reading it. The registry copy of the profile path is
    // readable by everyone and tells whether this account is the owner.
    //
    // The service itself must still be installed: machines updated by ZIP keep this viewer's logon
    // entry after an uninstall, and it must then stay silent instead of reporting "not running" forever.
    let hklm = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE);
    let managed = !matches!(std::fs::File::open(r"C:\ProgramData\FeilingClient\service-profile.txt"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound)
        && hklm.open_subkey(r"SYSTEM\CurrentControlSet\Services\FeilingClientService").is_ok();
    let registered: Option<String> = hklm
        .open_subkey(r"SOFTWARE\FeilingClient\Service").and_then(|key| key.get_value("ProfilePath")).ok();
    let owner = registered.is_some_and(|profile| Path::new(&profile).to_string_lossy().eq_ignore_ascii_case(&local.join("FeilingClient").to_string_lossy()));
    let logon_entry = std::env::args().any(|a| a == shared::LOGON_FLAG);
    // The desktop and Start menu shortcuts open this program, not the full one, so an account that
    // cannot use the full program is never asked for an administrator password. For the account
    // that can use it (and where no service is installed at all) the shortcut still means the full
    // program: hand over through the shell, which asks for elevation exactly as the shortcut used to.
    if !logon_entry && (owner || !managed) {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = std::process::Command::new(r"C:\Windows\System32\cmd.exe")
            .args(["/c", "start", "", r"C:\Program Files\FeilingClient\FeilingClient.exe"])
            .creation_flags(CREATE_NO_WINDOW).spawn();
        return;
    }
    if !shared::viewer_should_run(managed, logon_entry, owner) { return; }
    // A viewer left running from the installation folder keeps its own file open and would block
    // the next update. Continue from the copy the service publishes, where that does not matter.
    let published = Path::new(shared::PUBLIC_DIR).join(shared::VIEWER_EXE);
    if let Ok(current) = std::env::current_exe() {
        // Only a copy the service vouches for: it registers the logon entry after it has made sure
        // the folder is its own, and removes the entry when it cannot. Ordinary accounts cannot
        // write that registry key.
        let vouched = hklm.open_subkey(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run")
            .and_then(|run| run.get_value::<String, _>("FeilingClientStatus"))
            .is_ok_and(|command| command.eq_ignore_ascii_case(&format!("\"{}\" {}", published.to_string_lossy(), shared::LOGON_FLAG)));
        if vouched && !current.to_string_lossy().eq_ignore_ascii_case(&published.to_string_lossy()) && published.is_file() {
            let arguments: Vec<String> = std::env::args().skip(1).collect();
            if std::process::Command::new(&published).args(arguments).spawn().is_ok() { return; }
        }
    }

    let read = || shared::interpret(std::fs::read_to_string(shared::status_path()).ok().as_deref(), shared::now());
    let details_text = |shown: &shared::Shown| {
        let mut text = String::new();
        if !shown.computer.is_empty() { text.push_str(&format!("電腦：{}\n", shown.computer)); }
        text.push_str(&shown.lines().join("\n"));
        text.push_str("\n\n");
        text.push_str(NOTE);
        text
    };
    fn show(text: String) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND};
        let wide = |text: &str| text.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
        unsafe { MessageBoxW(std::ptr::null_mut(), wide(&text).as_ptr(), wide(TITLE).as_ptr(), MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND); }
    }
    // Opened by hand: answer at once, whether or not a viewer already sits in the tray.
    let opened_by_hand = (!logon_entry).then(|| { let text = details_text(&read()); std::thread::spawn(move || show(text)) });

    // One viewer per account; other accounts' sessions keep their own.
    let own = local.join("FeilingClientStatus");
    if std::fs::create_dir_all(&own).is_err() { return; }
    let Ok(lock) = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(own.join("viewer.lock")) else { return };
    if fs2::FileExt::try_lock_exclusive(&lock).is_err() {
        if let Some(shown) = opened_by_hand { let _ = shown.join(); }
        return;
    }
    let icon = {
        let image = image::load_from_memory(include_bytes!("../../icons/tray-icon.png")).expect("tray icon").to_rgba8();
        let (width, height) = image.dimensions();
        tray_icon::Icon::from_rgba(image.into_raw(), width, height).expect("tray icon")
    };
    let mut shown = read();
    let lines: Vec<MenuItem> = shown.lines().iter().map(|line| MenuItem::new(line, false, None)).collect();
    let details = MenuItem::new("顯示狀態…", true, None);
    let quit = MenuItem::new("結束", true, None);
    let menu = Menu::new();
    for line in &lines { let _ = menu.append(line); }
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&details);
    let _ = menu.append(&quit);
    let tooltip = |shown: &shared::Shown| format!("{TITLE}\n{}", shown.lines()[..3].join("\n"));

    let event_loop = EventLoopBuilder::new().build();
    let menu_events = MenuEvent::receiver();
    let mut tray = None;
    let mut refreshed = Instant::now();
    let mut pending_menu = Some(menu);
    event_loop.run(move |event, _, control_flow| {
        let _keep_locked = &lock;
        *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(500));
        if let Event::NewEvents(StartCause::Init) = event {
            // The tray icon must be created once the event loop is running.
            if let Some(menu) = pending_menu.take() {
                tray = TrayIconBuilder::new().with_menu(Box::new(menu)).with_menu_on_left_click(true)
                    .with_tooltip(tooltip(&shown)).with_icon(icon.clone()).build().ok();
                if tray.is_none() { *control_flow = ControlFlow::Exit; return; }
            }
        }
        if refreshed.elapsed() >= Duration::from_secs(5) {
            refreshed = Instant::now();
            let latest = read();
            if latest != shown {
                shown = latest;
                for (item, line) in lines.iter().zip(shown.lines()) { item.set_text(line); }
                if let Some(tray) = &tray { let _ = tray.set_tooltip(Some(tooltip(&shown))); }
            }
        }
        while let Ok(event) = menu_events.try_recv() {
            if event.id == *quit.id() {
                *control_flow = ControlFlow::Exit;
            } else if event.id == *details.id() {
                // On its own thread so the tray keeps responding while the box is open.
                let text = details_text(&shown);
                std::thread::spawn(move || show(text));
            }
        }
    });
}
