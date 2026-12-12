//! Display settings. The built-in defaults are overridden key by key by the
//! user's `view.toml` in the config directory, which is reloaded when it
//! changes.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use tauri::Emitter;

pub const DEFAULT: &str = include_str!("../default-view.toml");

/// Built-in account colors, in the order accounts are assigned them. The UI
/// tunes each one for the light and the dark theme.
const PALETTE: [&str; 6] = ["orange", "teal", "purple", "magenta", "green", "brown"];

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub ui: Ui,
    pub accounts: Accounts,
    pub compose: Compose,
    pub window: Window,
    pub update: Update,
    pub cli: yoji_ctl::settings::Cli,
}

/// Interface settings.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ui {
    pub lang: Lang,
    /// What the two keys after `s` (jumping) spell.
    pub pinyin: Pinyin,
}

/// How jumping reads two keys: as full pinyin and initials, or as one
/// syllable in a double pinyin scheme.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Pinyin {
    Full,
    Xiaohe,
    Ziranma,
    Microsoft,
    Ziguang,
    Abc,
    Jiajia,
}

/// Interface language.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    /// Follows the system: Chinese when it prefers Chinese, else English.
    Auto,
    Zh,
    En,
}

/// Update check settings.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Update {
    /// Whether to check once a day while yoji is open, and shortly after it
    /// starts.
    pub check: bool,
    /// URL of the `latest.json` to check. Empty means the built-in one.
    pub url: String,
}

/// Window settings, including how yoji behaves without the window.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Window {
    /// Whether closing the window only hides it while yoji keeps running.
    /// `false` quits.
    pub background: bool,
}

/// Compose and send settings.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Compose {
    /// Seconds a sent message is held, during which sending can be undone.
    /// 0 sends at once.
    pub undo_send: u32,
    /// Whether the message body is edited with Vim keys.
    pub vim: bool,
}

/// How a list with several accounts' mail shows which account each message
/// belongs to.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Accounts {
    /// Whether to show a bar in the account's color at the start of each row.
    pub bar: bool,
    pub tag: Tag,
    /// Colors by account address. Accounts not listed take the palette's
    /// unused colors.
    pub colors: BTreeMap<String, Color>,
}

/// Where the account's short name appears in a row.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tag {
    /// Before the date, in colored text.
    Right,
    /// Before the sender, as white text on the account color.
    Front,
    None,
}

/// A palette name, or `#rgb` / `#rrggbb`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Color(String);

impl TryFrom<String> for Color {
    type Error = String;

    fn try_from(text: String) -> Result<Color, String> {
        let c = text.trim().to_ascii_lowercase();
        let hex =
            c.strip_prefix('#').is_some_and(|h| matches!(h.len(), 3 | 6) && h.chars().all(|d| d.is_ascii_hexdigit()));
        if hex || PALETTE.contains(&c.as_str()) {
            Ok(Color(c))
        } else {
            Err(format!("“{text}” 不是颜色：写 {} 之一，或者 #1e88e5 这样的色值", PALETTE.join("、")))
        }
    }
}

impl From<Color> for String {
    fn from(c: Color) -> String {
        c.0
    }
}

pub fn path(config_dir: &Path) -> PathBuf {
    config_dir.join("view.toml")
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Loaded {
    pub view: View,
    pub path: String,
    /// Reason the user's file was not used.
    pub error: Option<String>,
}

pub fn load(config_dir: &Path) -> Loaded {
    let path = path(config_dir);
    let (view, error) = crate::config::load(&path, DEFAULT);
    Loaded { view, path: path.display().to_string(), error }
}

/// Notifies the UI when the user's file changes.
pub fn watch(app: tauri::AppHandle, config_dir: PathBuf) {
    crate::watch::file(path(&config_dir), move || {
        let _ = app.emit("yoji://view", load(&config_dir));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<View, String> {
        crate::config::parse(DEFAULT, text)
    }

    #[test]
    fn defaults_and_overrides() {
        let v = parse("").unwrap();
        assert_eq!(v.ui.lang, Lang::Auto);
        assert_eq!(parse("[ui]\nlang = \"en\"\n").unwrap().ui.lang, Lang::En);
        assert!(parse("[ui]\nlang = \"fr\"\n").is_err());
        assert_eq!(v.ui.pinyin, Pinyin::Full);
        assert_eq!(parse("[ui]\npinyin = \"ziranma\"\n").unwrap().ui.pinyin, Pinyin::Ziranma);
        assert!(parse("[ui]\npinyin = \"sogou\"\n").is_err());
        assert!(v.accounts.bar);
        assert_eq!(v.accounts.tag, Tag::Right);
        assert!(v.accounts.colors.is_empty());
        assert_eq!(v.compose.undo_send, 10);
        assert!(!v.compose.vim);
        assert!(v.update.check && v.update.url.is_empty());
        assert_eq!(parse("[compose]\nundo_send = 0\n").unwrap().compose.undo_send, 0);
        let v = parse("[compose]\nvim = true\n").unwrap();
        assert!(v.compose.vim && v.compose.undo_send == 10);
        let v = parse("[update]\ncheck = false\n").unwrap();
        assert!(!v.update.check && v.update.url.is_empty(), "a table written keeps the keys it leaves out");
        let v = parse(
            "[accounts]\ntag = \"front\"\ncolors = { \"me@163.com\" = \"Teal\", \"me@gmail.com\" = \"#D93025\" }\n",
        )
        .unwrap();
        assert!(v.accounts.bar, "keys not written keep their defaults");
        assert_eq!(v.accounts.tag, Tag::Front);
        assert_eq!(String::from(v.accounts.colors["me@163.com"].clone()), "teal");
        assert_eq!(String::from(v.accounts.colors["me@gmail.com"].clone()), "#d93025");
        assert!(parse("[accounts]\ntag = \"left\"\n").is_err());
        assert!(parse("[accounts]\ncolors = { \"me@163.com\" = \"blue\" }\n").unwrap_err().contains("不是颜色"));
        assert!(parse("[accounts]\ncolors = { \"me@163.com\" = \"#12345\" }\n").is_err());
        assert!(parse("[account]\nbar = false\n").is_err());
        assert!(v.window.background);
        assert!(!parse("[window]\nbackground = false\n").unwrap().window.background);
        assert!(v.cli.confirm_send);
        assert!(!parse("[cli]\nconfirm_send = false\n").unwrap().cli.confirm_send);
    }
}
