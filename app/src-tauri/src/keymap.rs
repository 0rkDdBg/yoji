//! Keymap. The built-in defaults are overridden line by line by the user's
//! `keymap.toml` in the config directory, which is reloaded when it changes.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use tauri::Emitter;

pub const DEFAULT: &str = include_str!("../default-keymap.toml");

#[derive(Debug, Clone, serde::Serialize)]
pub struct Keymap {
    /// mode → key sequence → command.
    pub modes: BTreeMap<String, BTreeMap<String, String>>,
    pub path: String,
    /// Reason the user's file was not used, or not fully used.
    pub error: Option<String>,
}

fn parse(text: &str) -> Result<BTreeMap<String, BTreeMap<String, String>>, String> {
    let table: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
    let mut modes = BTreeMap::new();
    for (mode, value) in table {
        let toml::Value::Table(bindings) = value else {
            return Err(format!("“{mode}” 应该是一个 [表]"));
        };
        let mut out = BTreeMap::new();
        for (keys, command) in bindings {
            let toml::Value::String(command) = command else {
                return Err(format!("[{mode}] 里的 “{keys}” 要写成字符串命令"));
            };
            out.insert(keys, command);
        }
        modes.insert(mode, out);
    }
    Ok(modes)
}

pub fn path(config_dir: &Path) -> PathBuf {
    config_dir.join("keymap.toml")
}

pub fn load(config_dir: &Path) -> Keymap {
    let mut modes = parse(DEFAULT).expect("the built-in keymap parses");
    let path = path(config_dir);
    let mut error = None;
    match std::fs::read_to_string(&path) {
        Ok(text) => match parse(&text) {
            Ok(user) => {
                for (mode, bindings) in user {
                    let target = modes.entry(mode).or_default();
                    for (keys, command) in bindings {
                        if command.is_empty() {
                            target.remove(&keys);
                        } else {
                            target.insert(keys, command);
                        }
                    }
                }
            }
            Err(e) => error = Some(format!("{}：{e}", path.display())),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => error = Some(format!("{}：{e}", path.display())),
    }
    Keymap { modes, path: path.display().to_string(), error }
}

/// Notifies the UI when the user's file changes.
pub fn watch(app: tauri::AppHandle, config_dir: PathBuf) {
    crate::watch::file(path(&config_dir), move || {
        let _ = app.emit("yoji://keymap", load(&config_dir));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_lines_override_and_unbind() {
        let dir = std::env::temp_dir().join(format!("yoji-keymap-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(path(&dir), "[list]\n\"j\" = \"list.prev\"\n\"v\" = \"\"\n").unwrap();
        let k = load(&dir);
        assert_eq!(k.error, None);
        assert_eq!(k.modes["list"]["j"], "list.prev");
        assert!(!k.modes["list"].contains_key("v"));
        assert_eq!(k.modes["list"]["k"], "list.prev");
        std::fs::write(path(&dir), "[list\n").unwrap();
        assert!(load(&dir).error.is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
