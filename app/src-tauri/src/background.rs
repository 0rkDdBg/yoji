//! Running in the background with the window closed: mail keeps arriving,
//! notifications keep showing, and scheduled mail is sent. The window hides
//! instead of closing, and the tray icon (Windows, Linux) or the Dock icon
//! (macOS) brings it back. The launch-at-login setting is stored by the
//! system: a LaunchAgent on macOS and a Run key on Windows.

use tauri::{AppHandle, Manager};

/// Returns whether yoji was started by the system at login, in which case
/// the window stays hidden. Returns false when yoji restarts itself into a
/// new version, even though it keeps the arguments it was started with.
pub fn started_hidden(data_dir: &std::path::Path) -> bool {
    if std::fs::remove_file(data_dir.join(SHOW_NEXT)).is_ok() {
        return false;
    }
    std::env::args().any(|a| a == HIDDEN)
}

const HIDDEN: &str = "--hidden";

const SHOW_NEXT: &str = "show-window-next-start";

/// Makes the next start show the window, regardless of the arguments.
pub fn show_next_start(data_dir: &std::path::Path) {
    let _ = std::fs::write(data_dir.join(SHOW_NEXT), b"");
}

/// Shows the window and gives it keyboard focus.
pub fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Handles a request to close the window. With `[window] background` on,
/// the window only hides and this returns `true`.
pub fn closing(window: &tauri::Window) -> bool {
    let app = window.app_handle();
    let Some(state) = app.try_state::<crate::state::App>() else { return false };
    if window.label() != "main" || !crate::view::load(&state.config_dir).view.window.background {
        return false;
    }
    let _ = window.hide();
    state.focus(false);
    true
}

/// Creates the tray icon, which brings a hidden yoji back. macOS uses the
/// Dock icon for that and gets no tray icon.
pub fn tray(app: &AppHandle) -> tauri::Result<()> {
    if cfg!(target_os = "macos") {
        return Ok(());
    }
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    let Some(icon) = app.default_window_icon().cloned() else { return Ok(()) };
    TrayIconBuilder::with_id(TRAY)
        .icon(icon)
        .tooltip("yoji")
        .menu(&tray_menu(app)?)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show" => show(app),
            "sync" => {
                if let Some(state) = app.try_state::<crate::state::App>() {
                    state.sync_now();
                }
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                show(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

const TRAY: &str = "main";

fn tray_menu(app: &AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use crate::lang::pick;
    use tauri::menu::{MenuBuilder, MenuItemBuilder};
    MenuBuilder::new(app)
        .item(&MenuItemBuilder::with_id("show", pick("打开 yoji", "Open yoji")).build(app)?)
        .item(&MenuItemBuilder::with_id("sync", pick("立即同步", "Sync now")).build(app)?)
        .separator()
        .item(&MenuItemBuilder::with_id("quit", pick("退出", "Quit")).build(app)?)
        .build()
}

/// Rebuilds the tray menu in the current language.
pub fn relabel(app: &AppHandle) {
    if let Some(tray) = app.tray_by_id(TRAY)
        && let Ok(menu) = tray_menu(app)
    {
        let _ = tray.set_menu(Some(menu));
    }
}

/// Shows on the tray icon how many messages arrived while the window was in
/// the background.
pub fn tray_count(app: &AppHandle, away: usize) {
    if let Some(tray) = app.tray_by_id(TRAY) {
        let tip = match away {
            0 => "yoji".to_owned(),
            1 if crate::lang::en() => "yoji: 1 new message".to_owned(),
            n if crate::lang::en() => format!("yoji: {n} new messages"),
            n => format!("yoji：{n} 封新邮件"),
        };
        let _ = tray.set_tooltip(Some(tip));
    }
}

/// Returns whether the system starts yoji at login.
pub fn autostart() -> bool {
    imp::enabled()
}

/// Enables or disables starting this yoji executable, hidden, at login.
pub fn set_autostart(on: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe = exe.to_str().ok_or("yoji 所在的路径不是合法的文字")?;
    if on { imp::enable(exe) } else { imp::disable() }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::path::PathBuf;

    const LABEL: &str = "io.github.0rkddbg.yoji.login";

    fn path() -> Option<PathBuf> {
        Some(PathBuf::from(std::env::var_os("HOME")?).join("Library/LaunchAgents").join(format!("{LABEL}.plist")))
    }

    pub fn enabled() -> bool {
        path().is_some_and(|p| p.exists())
    }

    pub fn enable(exe: &str) -> Result<(), String> {
        let path = path().ok_or("找不到主目录")?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        std::fs::write(&path, super::launch_agent(LABEL, exe)).map_err(|e| format!("{}：{e}", path.display()))
    }

    pub fn disable() -> Result<(), String> {
        let Some(path) = path() else { return Ok(()) };
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("{}：{e}", path.display())),
        }
    }
}

#[cfg(windows)]
mod imp {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    const NAME: &str = "yoji";
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    fn reg(args: &[&str]) -> Result<bool, String> {
        let status = Command::new("reg.exe")
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map_err(|e| format!("reg.exe：{e}"))?;
        Ok(status.success())
    }

    pub fn enabled() -> bool {
        reg(&["query", KEY, "/v", NAME]).unwrap_or(false)
    }

    pub fn enable(exe: &str) -> Result<(), String> {
        let value = super::run_value(exe);
        match reg(&["add", KEY, "/v", NAME, "/t", "REG_SZ", "/d", &value, "/f"])? {
            true => Ok(()),
            false => Err("没能写进注册表的启动项".into()),
        }
    }

    pub fn disable() -> Result<(), String> {
        if enabled() && !reg(&["delete", KEY, "/v", NAME, "/f"])? {
            return Err("没能从注册表的启动项里删掉".into());
        }
        Ok(())
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod imp {
    use std::path::PathBuf;

    fn path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".config")))?;
        Some(base.join("autostart/yoji.desktop"))
    }

    pub fn enabled() -> bool {
        path().is_some_and(|p| p.exists())
    }

    pub fn enable(exe: &str) -> Result<(), String> {
        let path = path().ok_or("找不到主目录")?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let entry = format!("[Desktop Entry]\nType=Application\nName=yoji\nExec=\"{exe}\" {}\n", super::HIDDEN);
        std::fs::write(&path, entry).map_err(|e| format!("{}：{e}", path.display()))
    }

    pub fn disable() -> Result<(), String> {
        let Some(path) = path() else { return Ok(()) };
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("{}：{e}", path.display())),
        }
    }
}

/// Returns a LaunchAgent that starts `exe` hidden when the user logs in.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn launch_agent(label: &str, exe: &str) -> String {
    let xml = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\"><dict>\n\
         \x20 <key>Label</key><string>{}</string>\n\
         \x20 <key>ProgramArguments</key><array><string>{}</string><string>{HIDDEN}</string></array>\n\
         \x20 <key>RunAtLoad</key><true/>\n\
         \x20 <key>ProcessType</key><string>Interactive</string>\n\
         </dict></plist>\n",
        xml(label),
        xml(exe),
    )
}

/// Returns the Run key's command line. The path is quoted because it may
/// contain spaces.
#[cfg_attr(not(windows), allow(dead_code))]
fn run_value(exe: &str) -> String {
    format!("\"{exe}\" {HIDDEN}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_agent_starts_hidden() {
        let plist =
            launch_agent("io.github.0rkddbg.yoji.login", "/Users/a&b/Applications/yoji.app/Contents/MacOS/yoji");
        assert!(plist.contains("<string>/Users/a&amp;b/Applications/yoji.app/Contents/MacOS/yoji</string>"));
        assert!(plist.contains("<string>--hidden</string>"));
        assert!(plist.contains("<key>RunAtLoad</key><true/>"));
    }

    #[test]
    fn run_key_quotes_path() {
        assert_eq!(run_value(r"C:\Program Files\yoji\yoji.exe"), "\"C:\\Program Files\\yoji\\yoji.exe\" --hidden");
    }
}
