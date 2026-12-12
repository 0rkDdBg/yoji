//! Interface language for what yoji shows outside its window: the tray menu,
//! new-mail notifications, folder names, the print page, the line above a
//! quoted reply, and yoji-cli's replies. The window sets it after resolving
//! `auto` against the system languages. Until then it is Chinese.

use tauri::AppHandle;

pub use yoji_ctl::lang::{en, pick};

/// Sets the language, `zh` or `en`, as resolved by the window.
#[tauri::command]
pub fn set_lang(app: AppHandle, lang: String) {
    let en = lang == "en";
    yoji_compose::set_english(en);
    if yoji_ctl::lang::en() != en {
        yoji_ctl::lang::set_english(en);
        crate::background::relabel(&app);
    }
}
