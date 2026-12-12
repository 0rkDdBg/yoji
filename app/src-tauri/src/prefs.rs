//! Writes from the settings window. Each setting is written on its own into
//! the user's `view.toml` or `rules.toml`, and the rest of the file stays as
//! the user left it. The files themselves can also be opened to edit by hand.

use std::path::{Path, PathBuf};

use tauri::{AppHandle, Manager, State};
use tauri_plugin_opener::OpenerExt;

use crate::state::App;
use crate::{config, keymap, rules, view};

type R<T> = Result<T, String>;

/// Returns the header that starts a file the user writes.
fn header(what: &str) -> String {
    format!(
        "# yoji 的{what}。只写跟默认不同的项，保存即生效；设置窗口里改的也写在这里。\n\
         # 每一项是什么、默认是多少：设置窗口里点「默认值」。\n\n"
    )
}

/// Looks up a file the user may write: name → (description, defaults).
fn file(name: &str) -> R<(&'static str, &'static str)> {
    match name {
        "view" => Ok(("界面设置", view::DEFAULT)),
        "rules" => Ok(("规则", rules::DEFAULT)),
        "keymap" => Ok(("键位", keymap::DEFAULT)),
        other => Err(format!("没有 {other} 这个设置文件")),
    }
}

/// Sets one setting of view.toml. `keys` is a path such as
/// `["compose", "undo_send"]`, and `null` resets it to the default. Returns
/// the settings in force afterwards.
#[tauri::command]
pub async fn set_view(app: State<'_, App>, keys: Vec<String>, value: Option<serde_json::Value>) -> R<view::Loaded> {
    config::set::<view::View>(&view::path(&app.config_dir), view::DEFAULT, &header("界面设置"), &keys, value.as_ref())?;
    Ok(view::load(&app.config_dir))
}

/// Sets one setting of rules.toml, like `set_view`. It takes effect at once.
#[tauri::command]
pub async fn set_rules(app: State<'_, App>, keys: Vec<String>, value: Option<serde_json::Value>) -> R<rules::Loaded> {
    config::set::<rules::Rules>(&rules::path(&app.config_dir), rules::DEFAULT, &header("规则"), &keys, value.as_ref())?;
    Ok(app.reload_rules())
}

/// Opens the user's `<name>.toml` in an editor, creating it with only a
/// header if it does not exist. With `defaults`, opens a copy of the built-in
/// defaults instead, which describes each setting and is only for reading.
/// Returns the path opened.
#[tauri::command]
pub async fn open_config(handle: AppHandle, name: String, defaults: bool) -> R<String> {
    let (what, text) = file(&name)?;
    let app = handle.state::<App>();
    let path = if defaults {
        let dir = app.data_dir.join("defaults");
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}：{e}", dir.display()))?;
        let path = dir.join(format!("{name}.toml"));
        let user = app.config_dir.join(format!("{name}.toml"));
        let note = format!("# yoji 自带的默认值，只供参考，改这份没用：要改的项写进 {}。\n\n", user.display());
        std::fs::write(&path, note + text).map_err(|e| format!("{}：{e}", path.display()))?;
        path
    } else {
        let path = app.config_dir.join(format!("{name}.toml"));
        made(&path, &header(what))?;
        path
    };
    open(&handle, &path)?;
    Ok(path.display().to_string())
}

/// Creates `path` containing `header` if nothing exists there.
fn made(path: &Path, header: &str) -> R<()> {
    if std::fs::symlink_metadata(path).is_ok() {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}：{e}", dir.display()))?;
    }
    std::fs::write(path, header).map_err(|e| format!("{}：{e}", path.display()))
}

/// Opens `path` with the system's app for .toml, or else a plain text editor,
/// since often no app is registered for .toml.
fn open(handle: &AppHandle, path: &PathBuf) -> R<()> {
    let shown = path.display().to_string();
    let Err(e) = handle.opener().open_path(&shown, None::<&str>) else {
        return Ok(());
    };
    #[cfg(target_os = "macos")]
    let editor = std::process::Command::new("open").arg("-t").arg(path).status();
    // Notepad is not waited for. A default exit status counts as success.
    #[cfg(windows)]
    let editor: std::io::Result<std::process::ExitStatus> =
        std::process::Command::new("notepad.exe").arg(path).spawn().map(|_| Default::default());
    #[cfg(not(any(target_os = "macos", windows)))]
    let editor: std::io::Result<std::process::ExitStatus> = Err(std::io::ErrorKind::Unsupported.into());
    match editor {
        Ok(s) if s.success() => Ok(()),
        _ => Err(format!("打不开 {shown}：{e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_view_and_rules_settings() {
        let dir = tempfile::tempdir().unwrap();
        let k = |s: &str| s.split('/').map(str::to_owned).collect::<Vec<_>>();
        let view_path = view::path(dir.path());
        let top = header("界面设置");
        config::set::<view::View>(&view_path, view::DEFAULT, &top, &k("compose/undo_send"), Some(&0.into())).unwrap();
        config::set::<view::View>(&view_path, view::DEFAULT, &top, &k("accounts/tag"), Some(&"front".into())).unwrap();
        let colors = k("accounts/colors/me@163.com");
        config::set::<view::View>(&view_path, view::DEFAULT, &top, &colors, Some(&"#D93025".into())).unwrap();
        let loaded = view::load(dir.path());
        assert_eq!(loaded.error, None);
        assert_eq!(loaded.view.compose.undo_send, 0);
        assert_eq!(loaded.view.accounts.tag, view::Tag::Front);
        assert_eq!(String::from(loaded.view.accounts.colors["me@163.com"].clone()), "#d93025");
        let text = std::fs::read_to_string(&view_path).unwrap();
        assert!(text.starts_with("# yoji 的界面设置。"), "{text}");
        assert!(text.contains("[compose]\nundo_send = 0\n"), "{text}");
        // A value that is not a color is refused.
        let wrong = config::set::<view::View>(&view_path, view::DEFAULT, &top, &colors, Some(&"blue".into()));
        assert!(wrong.unwrap_err().contains("不是颜色"));

        let rules_path = rules::path(dir.path());
        let top = header("规则");
        config::set::<rules::Rules>(&rules_path, rules::DEFAULT, &top, &k("notify/max_cards"), Some(&5.into()))
            .unwrap();
        let (rules, loaded) = rules::load(dir.path());
        assert_eq!((rules.notify.max_cards, loaded.notify.max_cards), (5, 5));
        assert_eq!(rules.never_junk.len(), 1, "what was not written keeps its default");
        assert!(loaded.filters.is_empty());
    }

    #[test]
    fn each_file_has_defaults() {
        for name in ["view", "rules", "keymap"] {
            assert!(!file(name).unwrap().1.is_empty());
        }
        assert!(file("../secrets").is_err());
    }
}
