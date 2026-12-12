//! Mail as files. An .eml opened from disk is shown in its own window without
//! being added to any folder. Messages can be saved as .eml files and a folder
//! as an mbox, and .eml and mbox files can be imported into a folder.
//!
//! An opened file is read under a negative message id for as long as its
//! window is open. The commands that read a message take it from here instead
//! of the store.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;
use yoji_store::{Addr, Flags, ListRow, LocationId, MailboxId, MessageDetail, MessageId};

use crate::attachments::free_name;
use crate::lang::{en, pick};
use crate::state::App;
use yoji_ctl::files::mark_of_the_web;

type R<T> = Result<T, String>;

/// Largest file that is read. No single message is that large.
const MAX_FILE: u64 = 200 << 20;

/// Files opened since startup, keyed by the message id they are read under.
#[derive(Default)]
pub struct Files {
    next: AtomicI64,
    open: Mutex<HashMap<MessageId, Local>>,
}

#[derive(Clone)]
struct Local {
    name: String,
    raw: Arc<Vec<u8>>,
    charset: Option<String>,
}

impl Files {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<MessageId, Local>> {
        self.open.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn add(&self, name: String, raw: Vec<u8>) -> MessageId {
        let id = -(self.next.fetch_add(1, Ordering::Relaxed) + 1);
        self.lock().insert(id, Local { name, raw: Arc::new(raw), charset: None });
        id
    }

    fn get(&self, id: MessageId) -> Option<Local> {
        self.lock().get(&id).cloned()
    }

    /// Releases the file once its window has closed.
    pub fn forget(&self, id: MessageId) {
        self.lock().remove(&id);
    }

    /// Sets the charset the file is read in, as picked by the user.
    pub fn set_charset(&self, id: MessageId, charset: Option<String>) -> R<()> {
        self.lock().get_mut(&id).ok_or(GONE)?.charset = charset;
        Ok(())
    }
}

const GONE: &str = "这个文件已经关掉了";

/// Returns the raw message of an opened file, or the store's copy if any.
pub fn raw_here(app: &App, message: MessageId) -> R<Option<Vec<u8>>> {
    if message < 0 {
        return Ok(app.files.get(message).map(|l| l.raw.to_vec()));
    }
    app.store(|s| s.raw(message))
}

/// Returns the message details shown in the reader. For an opened file they
/// come from its headers, otherwise from the store.
pub fn detail(app: &App, message: MessageId) -> R<MessageDetail> {
    if message >= 0 {
        return app.store(|s| s.message(message));
    }
    let local = app.files.get(message).ok_or(GONE)?;
    let h = yoji_mime::parse_headers(&local.raw, Some(b"cn")).unwrap_or_default();
    let addr = |a: &yoji_mime::Address| Addr { name: a.name.clone(), addr: a.addr.clone() };
    let has_attachments = yoji_mime::parse(&local.raw, yoji_mime::Hints::cn(local.charset.as_deref()))
        .is_ok_and(|p| !p.attachments.is_empty());
    Ok(MessageDetail {
        message_id: message,
        account_id: 0,
        thread_id: 0,
        msgid: h.message_id,
        date: h.date,
        from_name: h.from.as_ref().and_then(|f| f.name.clone()),
        from_addr: h.from.as_ref().map(|f| f.addr.clone()),
        to: h.to.iter().map(addr).collect(),
        cc: h.cc.iter().map(addr).collect(),
        subject: h.subject.filter(|s| !s.trim().is_empty()).or(Some(local.name)),
        has_attachments,
        body_state: 1,
        charset_override: local.charset,
        locations: vec![],
    })
}

/// Returns an opened file as a list row, for its window.
pub fn row(app: &App, message: MessageId) -> Option<ListRow> {
    let d = detail(app, message).ok()?;
    let size = app.files.get(message).map(|l| u32::try_from(l.raw.len()).unwrap_or(u32::MAX));
    Some(ListRow {
        location_id: message,
        message_id: message,
        thread_id: 0,
        mailbox_id: 0,
        date: d.date,
        from_name: d.from_name,
        from_addr: d.from_addr,
        subject: d.subject,
        snippet: None,
        flags: Flags::SEEN,
        has_attachments: d.has_attachments,
        pending: false,
        from_inbox: false,
        size,
    })
}

/// Reads a file as one message, or as the messages of an mbox.
fn read(path: &Path) -> R<Vec<Vec<u8>>> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let len = std::fs::metadata(path).map_err(|e| format!("「{name}」打不开：{e}"))?.len();
    if len > MAX_FILE {
        return Err(format!("「{name}」太大了（{} MB）", len >> 20));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("「{name}」读不了：{e}"))?;
    Ok(if yoji_mime::mbox::is_mbox(&bytes) { yoji_mime::mbox::split(&bytes) } else { vec![bytes] })
}

/// Opens an .eml file in its own window.
pub fn open_path(handle: &AppHandle, path: &Path) -> R<()> {
    let app = handle.try_state::<App>().ok_or("yoji 还没准备好，稍后再打开")?;
    let mut messages = read(path)?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if messages.len() != 1 {
        return Err(format!(
            "「{name}」里有 {} 封邮件：在侧栏的文件夹上点右键，「导入邮件…」把它们放进去再看",
            messages.len()
        ));
    }
    let id = app.files.add(name, messages.remove(0));
    crate::solo::build(handle, id).inspect_err(|_| app.files.forget(id))
}

/// Lets the user pick an .eml file (or opens `path`) and shows it in its own
/// window. Returns false when the user cancelled.
#[tauri::command]
pub async fn open_eml(handle: AppHandle, path: Option<String>) -> R<bool> {
    let path = match path {
        Some(p) => PathBuf::from(p),
        None => {
            let dialog = handle
                .dialog()
                .file()
                .set_title(pick("打开邮件文件", "Open message file"))
                .add_filter(pick("邮件", "Mail"), &["eml", "msg", "txt"]);
            let picked = tauri::async_runtime::spawn_blocking(move || dialog.blocking_pick_file())
                .await
                .map_err(|e| e.to_string())?;
            let Some(picked) = picked else { return Ok(false) };
            picked.into_path().map_err(|e| e.to_string())?
        }
    };
    open_path(&handle, &path)?;
    Ok(true)
}

/// Returns the .eml files among the startup arguments. Windows and Linux pass
/// a file opened with yoji this way.
pub fn args(args: &[String]) -> Vec<PathBuf> {
    args.iter()
        .skip(1)
        .filter(|a| a.to_ascii_lowercase().ends_with(".eml"))
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .collect()
}

/// Asks the user where to save, suggesting `name` and `ext`. Returns None when
/// cancelled.
async fn save_as(handle: &AppHandle, title: &str, name: &str, ext: &str) -> R<Option<PathBuf>> {
    let mut dialog = handle.dialog().file().set_title(title).set_file_name(name).add_filter(ext, &[ext]);
    if let Ok(dir) = handle.path().download_dir() {
        dialog = dialog.set_directory(dir);
    }
    let picked =
        tauri::async_runtime::spawn_blocking(move || dialog.blocking_save_file()).await.map_err(|e| e.to_string())?;
    picked.map(|p| p.into_path().map_err(|e| e.to_string())).transpose()
}

/// Saves the messages at `locations` as .eml files, one per message, into a
/// folder the user picks, without overwriting existing files. An opened file
/// is given by its own id. Bodies not downloaded yet are fetched. Returns the
/// count and the destination.
#[tauri::command]
pub async fn export_messages(handle: AppHandle, locations: Vec<LocationId>) -> R<Option<(usize, String)>> {
    let app = handle.state::<App>();
    let mut messages: Vec<MessageId> = Vec::new();
    for l in locations {
        let m = if l < 0 { Some(l) } else { app.store(|s| s.location(l))?.map(|(m, _)| m) };
        if let Some(m) = m.filter(|m| !messages.contains(m)) {
            messages.push(m);
        }
    }
    if messages.is_empty() {
        return Err("没有选中邮件".into());
    }
    if messages.len() == 1 {
        let d = detail(&app, messages[0])?;
        let name = yoji_sync::eml_name(d.subject.as_deref().unwrap_or_default());
        let Some(path) = save_as(&handle, pick("存为 .eml 文件", "Save as .eml file"), &name, "eml").await? else {
            return Ok(None);
        };
        let raw = crate::commands::raw_of(&app, &d).await?;
        std::fs::write(&path, raw).map_err(|e| format!("存不了：{e}"))?;
        mark_of_the_web(&path);
        return Ok(Some((1, path.display().to_string())));
    }
    let mut dialog = handle.dialog().file().set_title(match en() {
        false => format!("把这 {} 封邮件存到…", messages.len()),
        true => format!("Save these {} messages to…", messages.len()),
    });
    if let Ok(dir) = handle.path().download_dir() {
        dialog = dialog.set_directory(dir);
    }
    let picked =
        tauri::async_runtime::spawn_blocking(move || dialog.blocking_pick_folder()).await.map_err(|e| e.to_string())?;
    let Some(picked) = picked else { return Ok(None) };
    let dir = picked.into_path().map_err(|e| e.to_string())?;
    for &m in &messages {
        let d = detail(&app, m)?;
        let raw = crate::commands::raw_of(&app, &d).await?;
        let name = free_name(&yoji_sync::eml_name(d.subject.as_deref().unwrap_or_default()), |n| dir.join(n).exists());
        std::fs::write(dir.join(&name), raw).map_err(|e| format!("「{name}」存不了：{e}"))?;
        mark_of_the_web(&dir.join(&name));
    }
    Ok(Some((messages.len(), dir.display().to_string())))
}

/// Saves a folder's mail, oldest first, as one mbox file the user names.
/// Returns how many messages were written, how many could not be fetched, and
/// the path.
#[tauri::command]
pub async fn export_mailbox(handle: AppHandle, mailbox: MailboxId) -> R<Option<(usize, usize, String)>> {
    let app = handle.state::<App>();
    let mb = app.store(|s| s.mailbox(mailbox))?;
    let name: String =
        mb.name.chars().map(|c| if r#"<>:"/\|?*"#.contains(c) || c.is_control() { '_' } else { c }).collect();
    let Some(path) =
        save_as(&handle, pick("把文件夹存为 mbox", "Save folder as mbox"), &format!("{name}.mbox"), "mbox").await?
    else {
        return Ok(None);
    };
    let mut rows = app.store(|s| s.list(mailbox, 0, 10_000_000))?;
    rows.reverse();
    let file = std::fs::File::create(&path).map_err(|e| format!("建不了文件：{e}"))?;
    let mut out = std::io::BufWriter::new(file);
    let (mut done, mut failed) = (0, 0);
    for row in rows {
        let d = app.store(|s| s.message(row.message_id))?;
        match crate::commands::raw_of(&app, &d).await {
            Ok(raw) => {
                let entry =
                    yoji_mime::mbox::entry(&raw, d.from_addr.as_deref().unwrap_or_default(), d.date.unwrap_or(0));
                out.write_all(&entry).map_err(|e| format!("写不进去：{e}"))?;
                done += 1;
            }
            Err(_) => failed += 1,
        }
    }
    out.flush().map_err(|e| format!("写不进去：{e}"))?;
    Ok(Some((done, failed, path.display().to_string())))
}

/// Imports mail into `mailbox`, either the opened `file` or .eml and mbox
/// files the user picks. Returns the number of messages, or None when
/// cancelled.
#[tauri::command]
pub async fn import_messages(handle: AppHandle, mailbox: MailboxId, file: Option<MessageId>) -> R<Option<usize>> {
    let app = handle.state::<App>();
    let messages = match file {
        Some(id) => vec![raw_here(&app, id)?.ok_or(GONE)?],
        None => {
            let dialog = handle
                .dialog()
                .file()
                .set_title(pick("导入邮件", "Import mail"))
                .add_filter(pick("邮件", "Mail"), &["eml", "mbox", "mbx"]);
            let picked = tauri::async_runtime::spawn_blocking(move || dialog.blocking_pick_files())
                .await
                .map_err(|e| e.to_string())?;
            let Some(picked) = picked else { return Ok(None) };
            let mut all = Vec::new();
            for p in picked {
                all.extend(read(&p.into_path().map_err(|e| e.to_string())?)?);
            }
            all
        }
    };
    if messages.is_empty() {
        return Err("文件里没有邮件".into());
    }
    let db = app.db.clone();
    let (account, n) = tauri::async_runtime::spawn_blocking(move || yoji_sync::import(&db, mailbox, messages))
        .await
        .map_err(|e| e.to_string())??;
    if let Some(sender) = app.sender(account) {
        sender.send(yoji_sync::Command::OpsQueued);
    }
    Ok(Some(n))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_eml_args() {
        let dir = tempfile::tempdir().unwrap();
        let eml = dir.path().join("信.EML");
        std::fs::write(&eml, "Subject: x\r\n\r\n").unwrap();
        let args = ["yoji".to_owned(), eml.display().to_string(), "--hidden".into(), "missing.eml".into()];
        assert_eq!(super::args(&args), [eml]);
    }

    #[test]
    fn reads_mbox_messages() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.mbox");
        let mut file = yoji_mime::mbox::entry(b"Subject: a\r\n\r\n1\r\n", "x@y.z", 0);
        file.extend(yoji_mime::mbox::entry(b"Subject: b\r\n\r\n2\r\n", "x@y.z", 0));
        std::fs::write(&path, file).unwrap();
        assert_eq!(read(&path).unwrap().len(), 2);
        let eml = dir.path().join("a.eml");
        std::fs::write(&eml, "Subject: c\n\nFrom me\n").unwrap();
        assert_eq!(read(&eml).unwrap(), [b"Subject: c\n\nFrom me\n".to_vec()]);
    }
}
