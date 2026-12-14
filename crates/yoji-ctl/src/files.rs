//! Files written out of yoji: attachments and raw messages.

use std::path::Path;

/// Returns a file name that is safe on any file system. Bidirectional
/// formatting characters are dropped, because they can make
/// `invoice\u{202E}fdp.exe` display as `invoiceexe.pdf`.
pub fn file_name(name: Option<&str>) -> String {
    let cleaned: String = name
        .unwrap_or("")
        .chars()
        .filter(|c| !matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'))
        .map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c })
        .collect();
    let cleaned = cleaned.trim().trim_end_matches(['.', ' ']).to_owned();
    if cleaned.is_empty() { "附件".into() } else { cleaned }
}

/// Marks a file as downloaded from the internet, as browsers and mail apps
/// do. On Windows this writes the Zone.Identifier stream that Windows and
/// Office check. On macOS it sets the quarantine attribute, so that
/// Gatekeeper checks an app before it first runs. Archive Utility passes the
/// attribute on to the files it extracts.
pub fn mark_of_the_web(path: &Path) {
    if cfg!(windows) {
        let stream = format!("{}:Zone.Identifier", path.display());
        let _ = std::fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n");
    }
    #[cfg(target_os = "macos")]
    quarantine(path);
}

#[cfg(target_os = "macos")]
fn quarantine(path: &Path) {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else { return };
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    // The fields are flags (0001 marks a download), the time in hex, the
    // agent and an optional event id.
    let value = format!("0001;{secs:08x};yoji;");
    // SAFETY: both strings are NUL-terminated and `value` outlives the call.
    unsafe {
        libc::setxattr(path.as_ptr(), c"com.apple.quarantine".as_ptr(), value.as_ptr().cast(), value.len(), 0, 0);
    }
}

/// An attachment read from a message.
#[derive(Debug, Clone, PartialEq)]
pub struct File {
    /// Safe to write as is. See [`file_name`].
    pub name: String,
    pub content_type: String,
    pub data: Vec<u8>,
}

/// Reads attachment `index` of the raw message `raw`.
pub fn attachment(raw: &[u8], index: usize) -> Result<File, String> {
    let parsed = yoji_mime::parse(raw, yoji_mime::Hints::cn(None)).map_err(|e| e.to_string())?;
    let meta = parsed.attachments.get(index).ok_or("没有这个附件")?;
    let data = yoji_mime::attachment_data(raw, index).ok_or("这个附件读不出来")?;
    Ok(File { name: file_name(meta.name.as_deref()), content_type: meta.content_type.clone(), data })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_for_files() {
        assert_eq!(file_name(Some("报告：终版?.pdf")), "报告：终版_.pdf", "a full-width colon is fine");
        assert_eq!(file_name(Some("..\\..\\evil.exe")), ".._.._evil.exe");
        assert_eq!(file_name(Some(" . ")), "附件");
        assert_eq!(file_name(None), "附件");
    }

    #[test]
    fn names_drop_bidi_controls() {
        assert_eq!(file_name(Some("invoice\u{202E}fdp.exe")), "invoicefdp.exe");
        assert_eq!(file_name(Some("a\u{2066}b\u{2069}\u{200F}.txt")), "ab.txt");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn quarantines_written_files() {
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("invoice.zip");
        std::fs::write(&path, b"PK").unwrap();
        mark_of_the_web(&path);
        let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        let mut buf = [0u8; 128];
        // SAFETY: both strings are NUL-terminated and `buf` is writable for
        // its whole length.
        let n = unsafe {
            libc::getxattr(c_path.as_ptr(), c"com.apple.quarantine".as_ptr(), buf.as_mut_ptr().cast(), buf.len(), 0, 0)
        };
        assert!(n > 0, "no quarantine attribute");
        assert!(buf[..n as usize].starts_with(b"0001;"));
    }
}
