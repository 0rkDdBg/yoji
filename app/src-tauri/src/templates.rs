//! Templates: messages to start from. They are stored as files in
//! `templates/` in the config directory, so they can be written by hand and
//! linked to dotfiles like the other config files.
//!
//! `<name>.html` is rich text and `<name>.txt` is plain text. Lines at the
//! top such as `主题: 周报 {日期}` or `收件人: 张伟 <z@x.com>`, up to an empty
//! line, set the subject and recipients.

use std::path::{Path, PathBuf};

use tauri::State;
use yoji_store::Addr;

use crate::state::App;

type R<T> = Result<T, String>;

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct Template {
    pub name: String,
    pub subject: String,
    pub to: Vec<Addr>,
    pub cc: Vec<Addr>,
    pub bcc: Vec<Addr>,
    pub body: String,
    pub plain: bool,
}

pub fn dir(config_dir: &Path) -> PathBuf {
    config_dir.join("templates")
}

fn addrs(text: &str) -> Vec<Addr> {
    yoji_compose::parse_addresses(text)
        .unwrap_or_default()
        .into_iter()
        .map(|a| Addr { name: a.name, addr: a.addr })
        .collect()
}

/// Parses the header lines a template may start with, and finds where its
/// body starts.
fn parse(name: &str, text: &str, plain: bool) -> Template {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text).replace("\r\n", "\n");
    let mut t = Template { name: name.to_owned(), plain, ..Default::default() };
    let field = |line: &str| -> Option<(String, String)> {
        let (key, value) = line.split_once([':', '：'])?;
        let key = key.trim().to_lowercase();
        ["主题", "收件人", "抄送", "密送", "subject", "to", "cc", "bcc"]
            .contains(&key.as_str())
            .then(|| (key, value.trim().to_owned()))
    };
    // Header lines end at an empty line, which is consumed with them, or at
    // the first line that is not a header.
    let mut consumed = 0;
    for line in text.split_inclusive('\n') {
        let l = line.trim_end_matches('\n');
        if consumed > 0 && l.trim().is_empty() {
            consumed += line.len();
            break;
        }
        let Some((k, v)) = field(l) else { break };
        consumed += line.len();
        match k.as_str() {
            "主题" | "subject" => t.subject = v,
            "收件人" | "to" => t.to = addrs(&v),
            "抄送" | "cc" => t.cc = addrs(&v),
            _ => t.bcc = addrs(&v),
        }
    }
    t.body = text[consumed..].trim_end().to_owned();
    t
}

fn header(t: &Template) -> String {
    let list = |a: &[Addr]| {
        a.iter()
            .map(|a| match &a.name {
                Some(n) if !n.is_empty() => format!("{n} <{}>", a.addr),
                _ => a.addr.clone(),
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut out = String::new();
    if !t.subject.trim().is_empty() {
        out.push_str(&format!("主题: {}\n", t.subject.trim()));
    }
    for (key, a) in [("收件人", &t.to), ("抄送", &t.cc), ("密送", &t.bcc)] {
        if !a.is_empty() {
            out.push_str(&format!("{key}: {}\n", list(a)));
        }
    }
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

/// Checks that `name` is a plain file name and nothing more.
fn check_name(name: &str) -> R<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("模板要有名字".into());
    }
    if name.chars().any(|c| c.is_control() || r#"<>:"/\|?*"#.contains(c)) || name.starts_with('.') {
        return Err("模板名字里不能有 < > : \" / \\ | ? * 这些字符".into());
    }
    Ok(name.to_owned())
}

fn read_all(dir: &Path) -> Vec<Template> {
    let Ok(entries) = std::fs::read_dir(dir) else { return vec![] };
    let mut out: Vec<Template> = entries
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let plain = match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
                "html" | "htm" => false,
                "txt" | "md" => true,
                _ => return None,
            };
            let name = path.file_stem()?.to_string_lossy().into_owned();
            let text = std::fs::read_to_string(&path).ok()?;
            Some(parse(&name, &text, plain))
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

#[derive(serde::Serialize)]
pub struct Templates {
    list: Vec<Template>,
    dir: String,
}

#[tauri::command]
pub fn templates(app: State<'_, App>) -> Templates {
    let dir = dir(&app.config_dir);
    Templates { list: read_all(&dir), dir: dir.display().to_string() }
}

/// Saves a template, replacing any template with the same name.
#[tauri::command]
pub fn save_template(app: State<'_, App>, template: TemplateIn) -> R<()> {
    let name = check_name(&template.name)?;
    let dir = dir(&app.config_dir);
    std::fs::create_dir_all(&dir).map_err(|e| format!("建不了模板文件夹：{e}"))?;
    for old in read_all(&dir).into_iter().filter(|t| t.name == name) {
        let _ = std::fs::remove_file(dir.join(format!("{}.{}", old.name, if old.plain { "txt" } else { "html" })));
    }
    let t = Template {
        name: name.clone(),
        subject: template.subject,
        to: template.to,
        cc: template.cc,
        bcc: vec![],
        body: template.body,
        plain: template.plain,
    };
    let path = dir.join(format!("{name}.{}", if t.plain { "txt" } else { "html" }));
    std::fs::write(&path, format!("{}{}\n", header(&t), t.body.trim_end())).map_err(|e| format!("存不了模板：{e}"))
}

#[derive(serde::Deserialize)]
pub struct TemplateIn {
    name: String,
    subject: String,
    to: Vec<Addr>,
    cc: Vec<Addr>,
    body: String,
    plain: bool,
}

#[tauri::command]
pub fn delete_template(app: State<'_, App>, name: String, plain: bool) -> R<()> {
    let name = check_name(&name)?;
    let dir = dir(&app.config_dir);
    let exts: &[&str] = if plain { &["txt", "md"] } else { &["html", "htm"] };
    for ext in exts {
        let path = dir.join(format!("{name}.{ext}"));
        if path.exists() {
            return std::fs::remove_file(&path).map_err(|e| format!("删不了：{e}"));
        }
    }
    Err("没有这个模板".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_headers_then_body() {
        let t = parse("周报", "主题： 周报 {日期}\r\n收件人: 张伟 <z@x.com>, b@x.com\r\n\r\n<p>本周</p>\r\n", false);
        assert_eq!(t.subject, "周报 {日期}");
        assert_eq!(t.to.iter().map(|a| a.addr.as_str()).collect::<Vec<_>>(), ["z@x.com", "b@x.com"]);
        assert_eq!(t.to[0].name.as_deref(), Some("张伟"));
        assert_eq!(t.body, "<p>本周</p>");
        let t = parse("x", "Dear all:\n\nhello", true);
        assert_eq!((t.subject.as_str(), t.body.as_str()), ("", "Dear all:\n\nhello"), "not a header");
        let t = parse("x", "\u{feff}Subject: hi\nbody right away", true);
        assert_eq!((t.subject.as_str(), t.body.as_str()), ("hi", "body right away"));
    }

    #[test]
    fn saved_template_round_trips() {
        let t = Template {
            name: "回执".into(),
            subject: "收到".into(),
            to: vec![Addr { name: Some("张伟".into()), addr: "z@x.com".into() }],
            body: "<p>好的</p>".into(),
            ..Default::default()
        };
        let text = format!("{}{}\n", header(&t), t.body);
        assert_eq!(text, "主题: 收到\n收件人: 张伟 <z@x.com>\n\n<p>好的</p>\n");
        assert_eq!(parse("回执", &text, false), t);
        assert!(check_name("周报/上").is_err() && check_name(" ").is_err() && check_name("周报").is_ok());
    }
}
