//! Language of the text shown outside the app's window: labels the app and
//! yoji-cli share, folder names, and what yoji-cli prints. The text is
//! Chinese until the language is set.
//!
//! The app sets it from the window's language. yoji-cli on its own reads
//! `[ui] lang` from view.toml and resolves `auto` from the locale variables.

use std::sync::atomic::{AtomicBool, Ordering};

static EN: AtomicBool = AtomicBool::new(false);

/// Returns whether English is in use.
pub fn en() -> bool {
    EN.load(Ordering::Relaxed)
}

/// Switches between Chinese and English.
pub fn set_english(en: bool) {
    EN.store(en, Ordering::Relaxed);
}

/// Returns the Chinese text or the English one, by the current language.
pub fn pick<'a>(zh: &'a str, en: &'a str) -> &'a str {
    if self::en() { en } else { zh }
}

/// Formats the Chinese or the English text, by the current language. Both
/// take the same arguments.
#[macro_export]
macro_rules! pick {
    ($zh:literal, $en:literal $(, $arg:expr)* $(,)?) => {
        if $crate::lang::en() { format!($en $(, $arg)*) } else { format!($zh $(, $arg)*) }
    };
}

/// Returns whether `auto` means English, given the locale variables in the
/// order the C library reads them.
pub fn auto_is_english(vars: &[Option<String>]) -> bool {
    let locale = vars.iter().flatten().map(|v| v.trim()).find(|v| !v.is_empty());
    !locale.is_some_and(|l| l.to_ascii_lowercase().starts_with("zh"))
}

/// Returns whether English is in use for the `[ui] lang` setting `lang`
/// (`zh`, `en` or `auto`), resolving `auto` from the environment.
pub fn english_for(lang: &str) -> bool {
    match lang {
        "zh" => false,
        "en" => true,
        _ => auto_is_english(&["LC_ALL", "LC_MESSAGES", "LANG"].map(|v| std::env::var(v).ok())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_follows_first_locale_set() {
        let v = |s: &str| Some(s.to_owned());
        assert!(!auto_is_english(&[None, None, v("zh_CN.UTF-8")]));
        assert!(auto_is_english(&[v("en_US.UTF-8"), None, v("zh_CN.UTF-8")]));
        assert!(!auto_is_english(&[v(""), v("zh_TW"), None]));
        assert!(auto_is_english(&[None, None, None]));
        assert!(auto_is_english(&[None, None, v("C")]));
    }
}
