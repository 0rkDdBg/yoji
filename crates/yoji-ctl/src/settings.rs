//! Settings yoji-cli reads from the app's config files: `[cli]` and
//! `[ui] lang` in `view.toml`, and the never-junk list in `rules.toml`. The
//! user's files are layered over the defaults, as the app does.

use std::path::Path;

use yoji_sync::SenderRule;

use crate::config;

const DEFAULT_VIEW: &str = include_str!("../../../app/src-tauri/default-view.toml");
const DEFAULT_RULES: &str = include_str!("../../../app/src-tauri/default-rules.toml");

/// `[cli]` in view.toml.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cli {
    /// Mail that yoji-cli sends waits in the composer until the user sends
    /// it.
    pub confirm_send: bool,
}

#[derive(serde::Deserialize)]
struct ViewPart {
    ui: UiPart,
    cli: Cli,
}

#[derive(serde::Deserialize)]
struct UiPart {
    lang: String,
}

#[derive(serde::Deserialize)]
struct RulesPart {
    never_junk: Vec<SenderRule>,
}

/// Returns the `[cli]` settings in force, and the reason the user's file was
/// not used, if it was not. The defaults then apply, which confirm sending.
pub fn cli(config_dir: &Path) -> (Cli, Option<String>) {
    let (view, error): (ViewPart, _) = config::load(&config_dir.join("view.toml"), DEFAULT_VIEW);
    (view.cli, error)
}

/// Returns `[ui] lang` from view.toml: `zh`, `en` or `auto`.
pub fn lang(config_dir: &Path) -> String {
    let (view, _): (ViewPart, _) = config::load(&config_dir.join("view.toml"), DEFAULT_VIEW);
    view.ui.lang
}

/// Returns the senders whose mail is never left in junk.
pub fn never_junk(config_dir: &Path) -> Vec<SenderRule> {
    let (rules, _): (RulesPart, _) = config::load(&config_dir.join("rules.toml"), DEFAULT_RULES);
    rules.never_junk
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirms_unless_turned_off() {
        let dir = tempfile::tempdir().unwrap();
        assert!(cli(dir.path()).0.confirm_send, "no file");
        std::fs::write(dir.path().join("view.toml"), "[compose]\nundo_send = 0\n").unwrap();
        assert!(cli(dir.path()).0.confirm_send, "a file without [cli]");
        std::fs::write(dir.path().join("view.toml"), "[cli]\nconfirm_send = false\n").unwrap();
        assert!(!cli(dir.path()).0.confirm_send);
        std::fs::write(dir.path().join("view.toml"), "[cli]\nconfirm_send = nope\n").unwrap();
        let (c, error) = cli(dir.path());
        assert!(c.confirm_send && error.is_some(), "a broken file confirms");
    }

    #[test]
    fn lang_defaults_to_auto() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(lang(dir.path()), "auto");
        std::fs::write(dir.path().join("view.toml"), "[ui]\nlang = \"en\"\n").unwrap();
        assert_eq!(lang(dir.path()), "en");
    }

    #[test]
    fn never_junk_from_defaults_or_file() {
        let dir = tempfile::tempdir().unwrap();
        let senders = |d: &Path| never_junk(d).iter().map(|r| r.as_str().to_owned()).collect::<Vec<_>>();
        assert_eq!(senders(dir.path()), ["notifications@github.com"]);
        std::fs::write(dir.path().join("rules.toml"), "never_junk = [\"@example.com\"]\n").unwrap();
        assert_eq!(senders(dir.path()), ["@example.com"]);
    }
}
