//! User-edited config files in the config directory (`rules.toml`,
//! `view.toml`). The user's file is layered over built-in defaults, so it
//! holds only what the user changed.

use std::path::Path;

use serde::de::DeserializeOwned;

/// Merges the user's keys over the defaults. A [table] in the user's file
/// replaces only the keys it contains. Any other key replaces the default
/// entirely.
fn merge(defaults: &str, user: toml::Table) -> toml::Table {
    let mut out: toml::Table = toml::from_str(defaults).expect("the built-in defaults parse");
    for (key, value) in user {
        match (out.get_mut(&key), value) {
            (Some(toml::Value::Table(base)), toml::Value::Table(over)) => base.extend(over),
            (_, value) => {
                out.insert(key, value);
            }
        }
    }
    out
}

/// Parses the user's file `text` layered over `defaults`.
pub fn parse<T: DeserializeOwned>(defaults: &str, text: &str) -> Result<T, String> {
    let user: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
    toml::Value::Table(merge(defaults, user)).try_into().map_err(|e: toml::de::Error| e.to_string())
}

/// Loads the effective config: the user's file at `path` over `defaults`, or
/// the defaults alone when the file is missing or invalid, along with the
/// reason when it is invalid.
pub fn load<T: DeserializeOwned>(path: &Path, defaults: &str) -> (T, Option<String>) {
    let plain = || parse(defaults, "").expect("the built-in defaults are valid");
    match std::fs::read_to_string(path) {
        Ok(text) => match parse(defaults, &text) {
            Ok(t) => (t, None),
            Err(e) => (plain(), Some(format!("{}：{e}", path.display()))),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (plain(), None),
        Err(e) => (plain(), Some(format!("{}：{e}", path.display()))),
    }
}

/// Writes one setting into the user's file at `path`, keeping the rest of
/// the file intact (comments, order, spacing). `keys` names the setting, as
/// in `["compose", "undo_send"]`. `None` removes it, restoring the default.
/// An invalid file is left untouched, as is a file the change would make
/// invalid. A default value that is not already in the file is not written.
/// A new file starts with `header`. Returns whether the file changed.
pub fn set<T: DeserializeOwned>(
    path: &Path,
    defaults: &str,
    header: &str,
    keys: &[String],
    value: Option<&serde_json::Value>,
) -> Result<bool, String> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{}：{e}", path.display())),
    };
    let wrong = |e: String| format!("{name} 现在有错，先改好它再在这里改：{e}");
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| wrong(e.to_string()))?;
    parse::<T>(defaults, &text).map_err(wrong)?;
    let (last, parents) = keys.split_last().ok_or("没说改哪一项")?;
    match value {
        None => {
            if let Some(t) = table_at(&mut doc, parents, false)? {
                t.remove(last);
            }
        }
        Some(v) => {
            let fresh = edit_value(v)?;
            if !written(&doc, keys) && default_at(defaults, keys) == toml::Value::try_from(v).ok() {
                return Ok(false);
            }
            let t = table_at(&mut doc, parents, true)?.expect("made when missing");
            match t.get_mut(last).and_then(|i| i.as_value_mut()) {
                // Keep the trailing comment and the surrounding whitespace.
                Some(old) => {
                    let decor = old.decor().clone();
                    *old = fresh;
                    *old.decor_mut() = decor;
                }
                None => {
                    t.insert(last, toml_edit::Item::Value(fresh));
                }
            }
        }
    }
    let mut out = doc.to_string();
    if text.is_empty() && !out.is_empty() {
        out = format!("{header}{out}");
    }
    if out == text {
        return Ok(false);
    }
    parse::<T>(defaults, &out).map_err(|e| format!("这样改 {name} 就不对了：{e}"))?;
    write(path, &out).map_err(|e| format!("{}：{e}", path.display()))?;
    Ok(true)
}

/// Returns the table `keys` names in `doc`, creating it when missing if
/// `make` is set: a [table] at the top level, inline tables below it.
fn table_at<'a>(
    doc: &'a mut toml_edit::DocumentMut,
    keys: &[String],
    make: bool,
) -> Result<Option<&'a mut dyn toml_edit::TableLike>, String> {
    let mut t: &mut dyn toml_edit::TableLike = doc.as_table_mut();
    for (depth, k) in keys.iter().enumerate() {
        if t.get(k).is_none() {
            if !make {
                return Ok(None);
            }
            let fresh = if depth == 0 {
                toml_edit::Item::Table(toml_edit::Table::new())
            } else {
                toml_edit::Item::Value(toml_edit::Value::InlineTable(toml_edit::InlineTable::new()))
            };
            t.insert(k, fresh);
        }
        t = t.get_mut(k).and_then(|i| i.as_table_like_mut()).ok_or_else(|| format!("{k} 不是一个表"))?;
    }
    Ok(Some(t))
}

fn written(doc: &toml_edit::DocumentMut, keys: &[String]) -> bool {
    let mut item = doc.as_item();
    for k in keys {
        match item.as_table_like().and_then(|t| t.get(k)) {
            Some(i) => item = i,
            None => return false,
        }
    }
    true
}

fn default_at(defaults: &str, keys: &[String]) -> Option<toml::Value> {
    let mut value = toml::Value::Table(toml::from_str(defaults).ok()?);
    for k in keys {
        value = value.as_table_mut()?.remove(k)?;
    }
    Some(value)
}

fn edit_value(v: &serde_json::Value) -> Result<toml_edit::Value, String> {
    use serde_json::Value as J;
    Ok(match v {
        J::Bool(b) => (*b).into(),
        J::Number(n) => match n.as_i64() {
            Some(i) => i.into(),
            None => n.as_f64().ok_or_else(|| format!("{n} 写不进去"))?.into(),
        },
        J::String(s) => s.as_str().into(),
        J::Array(items) => {
            let mut a = toml_edit::Array::new();
            for x in items {
                a.push(edit_value(x)?);
            }
            toml_edit::Value::Array(a)
        }
        J::Object(map) => {
            let mut t = toml_edit::InlineTable::new();
            for (k, x) in map {
                t.insert(k, edit_value(x)?);
            }
            toml_edit::Value::InlineTable(t)
        }
        J::Null => return Err("空值写不进 TOML".into()),
    })
}

/// Replaces the file atomically. When `path` is a symlink (into a dotfiles
/// repository, say), the file it points to is replaced.
fn write(path: &Path, text: &str) -> std::io::Result<()> {
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = target.clone().into_os_string();
    tmp.push(".yoji-new");
    let tmp = std::path::PathBuf::from(tmp);
    std::fs::write(&tmp, text)?;
    if let Ok(m) = std::fs::metadata(&target) {
        let _ = std::fs::set_permissions(&tmp, m.permissions());
    }
    std::fs::rename(&tmp, &target).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEFAULTS: &str = "[a]\nn = 10\non = true\nmap = {}\n\n[b]\nlist = []\n";

    #[derive(Debug, serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct Conf {
        a: A,
        b: B,
    }

    #[derive(Debug, serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct A {
        n: u32,
        on: bool,
        map: std::collections::BTreeMap<String, String>,
    }

    #[derive(Debug, serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct B {
        list: Vec<String>,
    }

    fn keys(k: &str) -> Vec<String> {
        k.split('/').map(str::to_owned).collect()
    }

    fn set_in(path: &Path, k: &str, v: Option<serde_json::Value>) -> Result<bool, String> {
        set::<Conf>(path, DEFAULTS, "# mine\n\n", &keys(k), v.as_ref())
    }

    #[test]
    fn set_changes_only_its_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("view.toml");
        let mine = "# my notes\n[a]\n# how long\nn = 3   # seconds\n\n[b]\nlist = [\"x\"]\n";
        std::fs::write(&path, mine).unwrap();
        assert!(set_in(&path, "a/n", Some(20.into())).unwrap());
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, mine.replace("n = 3 ", "n = 20 "), "comments and spacing stay");
        // A new key goes into its table. A default value is not written.
        assert!(!set_in(&path, "a/on", Some(true.into())).unwrap());
        assert!(set_in(&path, "a/on", Some(false.into())).unwrap());
        assert!(std::fs::read_to_string(&path).unwrap().contains("n = 20   # seconds\non = false\n"));
        // Into a map, keyed by an address.
        assert!(set_in(&path, "a/map/me@163.com", Some("teal".into())).unwrap());
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains(r#"map = { "me@163.com" = "teal" }"#), "{text}");
        let conf: Conf = parse(DEFAULTS, &text).unwrap();
        assert_eq!(conf.a.map["me@163.com"], "teal");
        // Resetting to the default removes the key.
        assert!(set_in(&path, "a/map/me@163.com", None).unwrap());
        assert!(set_in(&path, "a/on", None).unwrap());
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("on =") && !text.contains("163"), "{text}");
        assert!(text.starts_with("# my notes\n[a]\n# how long\nn = 20   # seconds\n"), "{text}");
    }

    #[test]
    fn handles_new_and_invalid_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("view.toml");
        assert!(!set_in(&path, "a/n", Some(10.into())).unwrap(), "the default: no file made");
        assert!(!path.exists());
        assert!(set_in(&path, "b/list", Some(serde_json::json!(["a", "b"]))).unwrap());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "# mine\n\n[b]\nlist = [\"a\", \"b\"]\n");

        // An invalid value is refused and the file stays unchanged.
        let before = std::fs::read_to_string(&path).unwrap();
        assert!(set_in(&path, "a/n", Some("ten".into())).unwrap_err().contains("就不对了"));
        assert!(set_in(&path, "a/nope", Some(1.into())).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        // A file that is already invalid is left for the user to fix.
        std::fs::write(&path, "[a\n").unwrap();
        assert!(set_in(&path, "a/n", Some(1.into())).unwrap_err().contains("先改好它"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "[a\n");
    }

    #[cfg(unix)]
    #[test]
    fn writes_through_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("dotfiles-view.toml");
        std::fs::write(&real, "[a]\nn = 1\n").unwrap();
        let link = dir.path().join("view.toml");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(set_in(&link, "a/n", Some(2.into())).unwrap());
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "[a]\nn = 2\n");
        let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(left.len(), 2, "no temporary file left");
    }
}
