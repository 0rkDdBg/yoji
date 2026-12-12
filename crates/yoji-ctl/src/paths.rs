//! Directories the app keeps its files in. Tauri derives them from the app
//! identifier, and yoji-cli finds the same ones with the `dirs` crate.

use std::path::PathBuf;

/// The app identifier, as in `tauri.conf.json`. It also names the entries
/// in the system credential store.
pub const IDENTIFIER: &str = "io.github.0rkddbg.yoji";

/// Returns the data directory (yoji.db, raw/, sync.log): under
/// `%LOCALAPPDATA%` on Windows, `~/Library/Application Support` on macOS and
/// `~/.local/share` on Linux.
pub fn data_dir() -> Option<PathBuf> {
    dirs::data_local_dir().map(|d| d.join(IDENTIFIER))
}

/// Returns the config directory (rules.toml, view.toml, keymap.toml,
/// templates/): under `%APPDATA%` on Windows, `~/.config` on Linux, and the
/// same as the data directory on macOS.
pub fn config_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join(IDENTIFIER))
}

#[cfg(test)]
mod tests {
    #[test]
    fn identifier_matches_tauri_config() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../../../app/src-tauri/tauri.conf.json")).unwrap();
        assert_eq!(conf["identifier"], super::IDENTIFIER);
    }
}
