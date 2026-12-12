//! Toast notifications on Windows. A toast's tag is its card's key, so a
//! newer one for the same conversation replaces the old one. A click opens
//! the card's yoji:// link, which Windows passes to yoji like any other link.
//!
//! Windows shows toasts only for an app id it knows. yoji's identifier is
//! written to the user's registry with a name and an icon at every start,
//! together with the yoji:// scheme.

use std::path::Path;
use std::sync::OnceLock;

use tauri::{AppHandle, Manager};
use windows::Data::Xml::Dom::XmlDocument;
use windows::UI::Notifications::{NotificationSetting, ToastNotification, ToastNotificationManager};
use windows::core::HSTRING;
use windows_registry::CURRENT_USER;

use super::{Card, Trouble};

const GROUP: &str = "yoji";

const ICON: &[u8] = include_bytes!("../../icons/icon.png");

static APP_ID: OnceLock<String> = OnceLock::new();

pub fn init(handle: &AppHandle) {
    // Mail is announced from whichever thread receives it. In the process's
    // multithreaded apartment, any thread can make the toast calls.
    // SAFETY: no preconditions. The apartment lasts as long as the process.
    let _ = unsafe { windows::Win32::System::Com::CoIncrementMTAUsage() };
    let id = handle.config().identifier.clone();
    let registered = handle.path().app_local_data_dir().map_err(|e| e.to_string()).and_then(|dir| register(&id, &dir));
    if let Err(e) = registered {
        eprintln!("notifications: {e}");
    }
    let _ = APP_ID.set(id);
}

fn register(id: &str, data_dir: &Path) -> Result<(), String> {
    let icon = data_dir.join("notification-icon.png");
    if std::fs::read(&icon).ok().as_deref() != Some(ICON) {
        std::fs::write(&icon, ICON).map_err(|e| format!("{}：{e}", icon.display()))?;
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let set = |key: &str, name: &str, value: &str| {
        CURRENT_USER.create(key).and_then(|k| k.set_string(name, value)).map_err(|e| format!("{key}：{e}"))
    };
    let app = format!(r"Software\Classes\AppUserModelId\{id}");
    set(&app, "DisplayName", "yoji")?;
    set(&app, "IconUri", &icon.display().to_string())?;
    set(r"Software\Classes\yoji", "", "URL:yoji")?;
    set(r"Software\Classes\yoji", "URL Protocol", "")?;
    set(r"Software\Classes\yoji\shell\open\command", "", &format!("\"{}\" \"%1\"", exe.display()))
}

pub fn show(cards: &[Card]) -> Result<(), Trouble> {
    let failed = |e: windows::core::Error| Trouble::Failed(e.message());
    let id = APP_ID.get().ok_or_else(|| Trouble::Failed("通知还没准备好".into()))?;
    let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(id.as_str())).map_err(failed)?;
    if notifier.Setting().map_err(failed)? != NotificationSetting::Enabled {
        return Err(Trouble::Denied);
    }
    for card in cards {
        let xml = XmlDocument::new().map_err(failed)?;
        xml.LoadXml(&HSTRING::from(toast(card))).map_err(failed)?;
        let toast = ToastNotification::CreateToastNotification(&xml).map_err(failed)?;
        toast.SetTag(&HSTRING::from(card.key.as_str())).map_err(failed)?;
        toast.SetGroup(&HSTRING::from(GROUP)).map_err(failed)?;
        notifier.Show(&toast).map_err(failed)?;
    }
    Ok(())
}

/// Returns the toast XML with the title and up to two lines of the body. A
/// click opens the target.
fn toast(card: &Card) -> String {
    let lines: String = std::iter::once(card.title.as_str())
        .chain(card.body.lines().take(2))
        .map(|l| format!("<text>{}</text>", escape(l)))
        .collect();
    format!(
        r#"<toast launch="{}" activationType="protocol"><visual><binding template="ToastGeneric">{lines}</binding></visual></toast>"#,
        escape(&card.target)
    )
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

pub fn withdraw(keys: &[String]) {
    let (Some(id), Ok(history)) = (APP_ID.get(), ToastNotificationManager::History()) else { return };
    for key in keys {
        let _ = history.RemoveGroupedTagWithId(
            &HSTRING::from(key.as_str()),
            &HSTRING::from(GROUP),
            &HSTRING::from(id.as_str()),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toast_opens_target() {
        let card = Card {
            key: "yoji:1:t7".into(),
            title: "张伟 <a&b>".into(),
            body: "会议\n已从「垃圾邮件」移回收件箱".into(),
            target: "yoji://msg/2".into(),
            messages: vec![2],
        };
        assert_eq!(
            toast(&card),
            "<toast launch=\"yoji://msg/2\" activationType=\"protocol\"><visual><binding template=\"ToastGeneric\">\
             <text>张伟 &lt;a&amp;b&gt;</text><text>会议</text><text>已从「垃圾邮件」移回收件箱</text>\
             </binding></visual></toast>"
        );
    }
}
