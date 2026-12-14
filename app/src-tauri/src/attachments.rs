//! Attachment actions beyond opening or saving a single one: saving all of
//! them at once, previewing one without saving it, and dragging one out of
//! the window as a file.
//!
//! A preview shows an image as a `data:` URL and text as text. A PDF needs
//! the web view's built-in viewer, in a frame whose page comes from the
//! `yoji-preview` scheme, which serves PDFs and nothing else.

use std::path::{Path, PathBuf};

use base64::Engine;
use tauri::http::{Request, Response, StatusCode, header};
use tauri::{AppHandle, Manager};
use yoji_store::MessageId;

use crate::lang::pick;
use crate::state::App;
use yoji_ctl::files::{file_name, mark_of_the_web};

type R<T> = Result<T, String>;

pub const SCHEME: &str = "yoji-preview";

/// An attachment read from a message.
pub struct File {
    pub name: String,
    pub content_type: String,
    pub data: Vec<u8>,
}

/// Loads the attachments at `indices` from a message, in that order.
pub fn load(app: &App, message: MessageId, indices: &[usize]) -> R<Vec<File>> {
    let raw = crate::files::raw_here(app, message)?.ok_or("这封邮件的正文还没取到")?;
    // An encrypted message's attachments are the ones inside the encryption.
    let raw = crate::crypto::shown(app, raw);
    let parsed = yoji_mime::parse(&raw, yoji_mime::Hints::cn(None)).map_err(|e| e.to_string())?;
    indices
        .iter()
        .map(|&index| {
            let meta = parsed.attachments.get(index).ok_or("没有这个附件")?;
            let data = yoji_mime::attachment_data(&raw, index).ok_or("这个附件读不出来")?;
            Ok(File { name: file_name(meta.name.as_deref()), content_type: meta.content_type.clone(), data })
        })
        .collect()
}

pub fn load_one(app: &App, message: MessageId, index: usize) -> R<File> {
    load(app, message, &[index]).map(|mut files| files.remove(0))
}

/// Returns `name`, or `name` with ` (2)`, ` (3)`… before its extension,
/// whichever comes first that `taken` reports as free.
pub fn free_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(name) {
        return name.to_owned();
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem, format!(".{ext}")),
        _ => (name, String::new()),
    };
    (2..).map(|n| format!("{stem} ({n}){ext}")).find(|c| !taken(c)).unwrap_or_default()
}

/// Saves the attachments at `indices` into a folder the user picks, without
/// overwriting any file. Returns how many were saved and the folder.
#[tauri::command]
pub async fn save_attachments(
    handle: AppHandle,
    message: MessageId,
    indices: Vec<usize>,
) -> R<Option<(usize, String)>> {
    use tauri_plugin_dialog::DialogExt;
    let files = load(&handle.state::<App>(), message, &indices)?;
    if files.is_empty() {
        return Err("这封邮件没有附件".into());
    }
    let mut dialog = handle.dialog().file().set_title(pick("把附件都存到…", "Save all attachments to…"));
    if let Ok(downloads) = handle.path().download_dir() {
        dialog = dialog.set_directory(downloads);
    }
    let picked =
        tauri::async_runtime::spawn_blocking(move || dialog.blocking_pick_folder()).await.map_err(|e| e.to_string())?;
    let Some(picked) = picked else { return Ok(None) };
    let dir = picked.into_path().map_err(|e| e.to_string())?;
    for f in &files {
        let path = dir.join(free_name(&f.name, |n| dir.join(n).exists()));
        std::fs::write(&path, &f.data).map_err(|e| format!("「{}」存不了：{e}", f.name))?;
        mark_of_the_web(&path);
    }
    Ok(Some((files.len(), dir.display().to_string())))
}

/// How an attachment preview displays the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Image,
    Pdf,
    Text,
}

const IMAGES: &[(&str, &str)] = &[
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("gif", "image/gif"),
    ("webp", "image/webp"),
    ("bmp", "image/bmp"),
    ("svg", "image/svg+xml"),
    ("ico", "image/x-icon"),
    ("avif", "image/avif"),
];

const TEXTS: &[&str] = &[
    "txt", "text", "log", "csv", "tsv", "md", "markdown", "json", "xml", "yaml", "yml", "toml", "ini", "cfg", "conf",
    "diff", "patch", "html", "htm", "css", "js", "ts", "py", "rs", "go", "java", "kt", "swift", "c", "h", "cpp", "hpp",
    "cs", "rb", "php", "sh", "sql", "vcf", "ics", "srt",
];

const TEXT_TYPES: &[&str] = &["application/json", "application/xml", "application/x-yaml", "application/yaml"];

fn extension(name: &str) -> String {
    name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default()
}

/// Returns how an attachment can be previewed, judged by its content type,
/// or by its name when it is sent as generic bytes. Returns `None` when it
/// cannot be previewed. ui/src/lib/attachments.ts applies the same rules.
pub fn kind(content_type: &str, name: &str) -> Option<Kind> {
    let ct = content_type.trim().to_ascii_lowercase();
    let ext = extension(name);
    if IMAGES.iter().any(|(_, t)| *t == ct) || (ct == "image/jpg") {
        return Some(Kind::Image);
    }
    if ct == "application/pdf" {
        return Some(Kind::Pdf);
    }
    if ct.starts_with("text/") || TEXT_TYPES.contains(&ct.as_str()) {
        return Some(Kind::Text);
    }
    if ct.is_empty() || ct == "application/octet-stream" || ct == "application/x-download" {
        if IMAGES.iter().any(|(e, _)| *e == ext) {
            return Some(Kind::Image);
        }
        if ext == "pdf" {
            return Some(Kind::Pdf);
        }
        if TEXTS.contains(&ext.as_str()) {
            return Some(Kind::Text);
        }
    }
    None
}

/// Preview size limits. Larger files would preview slowly and are better
/// opened.
const MAX_IMAGE: usize = 25 << 20;
const MAX_TEXT_CHARS: usize = 400_000;

#[derive(Debug, serde::Serialize)]
pub struct Preview {
    pub name: String,
    pub kind: Kind,
    /// The image as a `data:` URL, the text, or the URL the frame loads the PDF
    /// from.
    pub src: String,
    /// Whether the text was truncated.
    pub cut: bool,
}

/// Returns the URL the preview frame loads a PDF attachment from.
fn pdf_url(message: MessageId, index: usize) -> String {
    if cfg!(any(windows, target_os = "android")) {
        format!("http://{SCHEME}.localhost/{message}/{index}")
    } else {
        format!("{SCHEME}://localhost/{message}/{index}")
    }
}

/// Returns a preview of an attachment without saving it.
#[tauri::command]
pub async fn preview_attachment(handle: AppHandle, message: MessageId, index: usize) -> R<Preview> {
    tauri::async_runtime::spawn_blocking(move || {
        let f = load_one(&handle.state::<App>(), message, index)?;
        let Some(kind) = kind(&f.content_type, &f.name) else {
            return Err(format!("「{}」（{}）没法在这里看，可以打开或另存为", f.name, f.content_type));
        };
        let (src, cut) = match kind {
            Kind::Image if f.data.len() > MAX_IMAGE => return Err(format!("「{}」太大了，打开来看吧", f.name)),
            Kind::Image => {
                let ct = match f.content_type.to_ascii_lowercase().as_str() {
                    ct if ct.starts_with("image/") && ct != "image/jpg" => ct.to_owned(),
                    _ => IMAGES.iter().find(|(e, _)| *e == extension(&f.name)).map_or("image/jpeg", |(_, t)| t).into(),
                };
                (format!("data:{ct};base64,{}", base64::engine::general_purpose::STANDARD.encode(&f.data)), false)
            }
            Kind::Pdf => (pdf_url(message, index), false),
            Kind::Text => {
                let text = yoji_mime::charset::decode_unlabeled(&f.data, None, Some(b"cn"));
                let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
                match text.char_indices().nth(MAX_TEXT_CHARS) {
                    Some((at, _)) => (text[..at].to_owned(), true),
                    None => (text.to_owned(), false),
                }
            }
        };
        Ok(Preview { name: f.name, kind, src, cut })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Parses the message and attachment index from a `yoji-preview` URL path.
fn target(path: &str) -> Option<(MessageId, usize)> {
    let (message, index) = path.trim_start_matches('/').split_once('/')?;
    Some((message.parse().ok()?, index.parse().ok()?))
}

/// Handles requests from the preview frame. Serves the requested PDF and
/// nothing that is not a PDF.
pub fn serve(app: &App, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
    let found = target(request.uri().path())
        .and_then(|(message, index)| load_one(app, message, index).ok())
        .filter(|f| kind(&f.content_type, &f.name) == Some(Kind::Pdf) && f.data.starts_with(b"%PDF-"));
    let Some(f) = found else {
        return Response::builder().status(StatusCode::NOT_FOUND).body(Vec::new()).unwrap_or_default();
    };
    // Viewer title: an ASCII fallback here, the full name in filename*.
    let ascii: String =
        f.name.chars().map(|c| if c.is_ascii_graphic() && c != '"' && c != '\\' { c } else { '_' }).collect();
    let utf8: String = url::form_urlencoded::byte_serialize(f.name.as_bytes()).collect::<String>().replace('+', "%20");
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/pdf")
        .header(header::CONTENT_DISPOSITION, format!("inline; filename=\"{ascii}\"; filename*=UTF-8''{utf8}"))
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::REFERRER_POLICY, "no-referrer")
        .body(f.data)
        .unwrap_or_default()
}

/// Moves the copies that earlier runs opened or dragged out out of the way,
/// then deletes them in the background. They can be decrypted copies of
/// encrypted mail, and nothing else removes them. Called at startup, while
/// yoji holds the instance lock, so no other process is using them.
pub fn clear_opened(data_dir: &Path) {
    move_opened(data_dir);
    let data_dir = data_dir.to_owned();
    std::thread::spawn(move || remove_old_opened(&data_dir));
}

/// Name prefix of the folders [`clear_opened`] moved aside.
const OLD_OPENED: &str = "opened-old-";

fn move_opened(data_dir: &Path) {
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let _ = std::fs::rename(data_dir.join("opened"), data_dir.join(format!("{OLD_OPENED}{stamp}")));
}

fn remove_old_opened(data_dir: &Path) {
    let Ok(entries) = std::fs::read_dir(data_dir) else { return };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with(OLD_OPENED) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Writes a copy of the attachment into yoji's data folder, from which it is
/// opened or dragged out.
pub fn copy_out(app: &App, message: MessageId, index: usize, f: &File) -> R<PathBuf> {
    let dir = app.data_dir.join("opened").join(format!("{message}-{index}"));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(&f.name);
    write_once(&path, &f.data)?;
    mark_of_the_web(&path);
    Ok(path)
}

fn write_once(path: &Path, data: &[u8]) -> R<()> {
    if std::fs::read(path).is_ok_and(|had| had == data) {
        return Ok(());
    }
    std::fs::write(path, data).map_err(|e| format!("存不了：{e}"))
}

/// Image shown under the pointer while a file is dragged out.
const DRAG_IMAGE: &[u8] = include_bytes!("../icons/drag.png");

/// Starts dragging an attachment out of the window to the desktop, a folder
/// or another program, which receives it as a file. The page calls this when
/// the pointer moves after pressing on the file. The system drag then follows
/// the button that is still held down.
#[tauri::command]
pub async fn drag_attachment(handle: AppHandle, window: tauri::Window, message: MessageId, index: usize) -> R<()> {
    let app = handle.state::<App>();
    let f = load_one(&app, message, index)?;
    let path = copy_out(&app, message, index, &f)?;
    let (tx, rx) = std::sync::mpsc::channel();
    let target = window.clone();
    window
        .run_on_main_thread(move || {
            let item = drag::DragItem::Files(vec![path]);
            let image = drag::Image::Raw(DRAG_IMAGE.to_vec());
            #[cfg(target_os = "linux")]
            let started = match target.gtk_window() {
                Ok(w) => drag::start_drag(&w, item, image, |_, _| {}, drag::Options::default()),
                Err(_) => Err(drag::Error::UnsupportedWindowHandle),
            };
            #[cfg(not(target_os = "linux"))]
            let started = drag::start_drag(&target, item, image, |_, _| {}, drag::Options::default());
            let _ = tx.send(started.map_err(|e| format!("拖不出去：{e}")));
        })
        .map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || rx.recv().unwrap_or_else(|_| Err("拖不出去".into())))
        .await
        .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clears_opened_copies() {
        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join("opened").join("7-0");
        std::fs::create_dir_all(&copy).unwrap();
        std::fs::write(copy.join("contract.pdf"), b"%PDF").unwrap();
        std::fs::write(dir.path().join("store.db"), b"").unwrap();
        move_opened(dir.path());
        assert!(!dir.path().join("opened").exists());
        remove_old_opened(dir.path());
        let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, ["store.db"]);
    }

    #[test]
    fn free_name_skips_taken_names() {
        let taken = ["a.pdf", "a (2).pdf", "README", ".bashrc"];
        let free = |n: &str| free_name(n, |c| taken.contains(&c));
        assert_eq!(free("b.pdf"), "b.pdf");
        assert_eq!(free("a.pdf"), "a (3).pdf");
        assert_eq!(free("README"), "README (2)");
        assert_eq!(free(".bashrc"), ".bashrc (2)");
    }

    #[test]
    fn detects_previewable_kinds() {
        assert_eq!(kind("image/PNG", "x"), Some(Kind::Image));
        assert_eq!(kind("application/pdf", "合同"), Some(Kind::Pdf));
        assert_eq!(kind("text/csv", "a.csv"), Some(Kind::Text));
        assert_eq!(kind("application/json", "a"), Some(Kind::Text));
        // Sent as generic bytes: the extension decides.
        assert_eq!(kind("application/octet-stream", "报价.PDF"), Some(Kind::Pdf));
        assert_eq!(kind("application/octet-stream", "photo.jpeg"), Some(Kind::Image));
        assert_eq!(kind("application/octet-stream", "notes.md"), Some(Kind::Text));
        // The extension does not override a known type.
        assert_eq!(kind("application/zip", "a.pdf"), None);
        assert_eq!(kind("application/vnd.ms-excel", "a.xls"), None);
        assert_eq!(kind("application/octet-stream", "setup.exe"), None);
    }

    #[test]
    fn preview_addresses() {
        assert_eq!(target("/12/3"), Some((12, 3)));
        assert_eq!(target("12/x"), None);
        assert_eq!(target("/12"), None);
        let url = pdf_url(5, 1);
        let path = url.split_once("localhost").unwrap().1;
        assert_eq!(target(path), Some((5, 1)));
    }
}
