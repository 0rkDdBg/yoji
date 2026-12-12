//! Files written out of yoji: attachments and raw messages.

use std::path::Path;

/// Returns a file name that is safe on any file system.
pub fn file_name(name: Option<&str>) -> String {
    let cleaned: String = name
        .unwrap_or("")
        .chars()
        .map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c })
        .collect();
    let cleaned = cleaned.trim().trim_end_matches(['.', ' ']).to_owned();
    if cleaned.is_empty() { "附件".into() } else { cleaned }
}

/// Marks a file as downloaded from the internet, as browsers and Outlook do,
/// so that Windows and Office open it with caution.
pub fn mark_of_the_web(path: &Path) {
    if cfg!(windows) {
        let stream = format!("{}:Zone.Identifier", path.display());
        let _ = std::fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n");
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
}
