//! MIME message construction.

use std::sync::atomic::{AtomicU64, Ordering};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use sha2::{Digest, Sha256};

use crate::{Address, header};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub name: String,
    pub content_type: String,
    pub data: Vec<u8>,
}

/// A message to send or to save as a draft.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Message {
    pub from: Address,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub bcc: Vec<Address>,
    pub subject: String,
    pub date: i64,
    /// Minutes east of UTC, for the Date header.
    pub tz_offset: i32,
    /// Without angle brackets.
    pub message_id: String,
    pub in_reply_to: Option<String>,
    /// Oldest first.
    pub references: Vec<String>,
    /// A complete HTML document or a fragment. Its `data:` images are sent as
    /// `cid:` parts, which mail clients display and webmail does not block.
    pub html: Option<String>,
    /// The text part. It is the whole message when there is no HTML, and the
    /// plain-text alternative otherwise.
    pub text: String,
    pub attachments: Vec<Attachment>,
    /// Whether to keep Bcc in the header. Set for the drafts folder, never for
    /// sending.
    pub keep_bcc: bool,
    /// Whether to request a read receipt, sent to the sender.
    pub receipt: bool,
    /// Whether to mark the message as important.
    pub priority: bool,
    /// Whether the message will be signed or encrypted. Text is then sent as
    /// quoted-printable or base64, and a forwarded message as base64. No
    /// server along the way rewrites those encodings, so a signature over
    /// them stays valid.
    pub sealed: bool,
    /// Additional header fields written verbatim, each line ending in CRLF.
    /// Used for the Autocrypt header.
    pub extra_headers: String,
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Returns 16 hex digits that differ on every call, hashed from the clock,
/// the process ID, a counter and `salt`. The value is unique, not secret.
pub(crate) fn unique(salt: &str) -> String {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let mut h = Sha256::new();
    h.update(nanos.to_le_bytes());
    h.update(std::process::id().to_le_bytes());
    h.update(COUNTER.fetch_add(1, Ordering::Relaxed).to_le_bytes());
    h.update(salt.as_bytes());
    h.finalize()[..8].iter().map(|b| format!("{b:02x}")).collect()
}

/// Returns `bytes` as a `data:` URL, the form in which the editor holds
/// pasted images.
pub fn data_url(mime: &str, bytes: &[u8]) -> String {
    format!("data:{mime};base64,{}", STANDARD.encode(bytes))
}

/// Returns a new Message-ID (without angle brackets) in the sender's domain:
/// a random-looking UUID, as other mail clients write it.
pub fn new_message_id(from_addr: &str) -> String {
    let mut h = Sha256::new();
    h.update(unique(from_addr).as_bytes());
    h.update(from_addr.as_bytes());
    let mut b: [u8; 16] = h.finalize()[..16].try_into().expect("16 bytes");
    // Version 4 and the RFC 4122 variant.
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let hex: String = b.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}-{}-{}-{}-{}@{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..], domain_of(from_addr))
}

/// Returns the domain of `addr`, or `localhost` when it has none.
fn domain_of(addr: &str) -> &str {
    addr.rsplit_once('@').map_or("localhost", |(_, d)| d)
}

pub(crate) enum Part {
    Leaf { headers: String, body: Vec<u8> },
    Multi { subtype: &'static str, parts: Vec<Part> },
}

impl Part {
    pub(crate) fn write(&self, out: &mut Vec<u8>, salt: &str) {
        match self {
            Part::Leaf { headers, body } => {
                out.extend_from_slice(headers.as_bytes());
                out.extend_from_slice(b"\r\n");
                out.extend_from_slice(body);
            }
            Part::Multi { subtype, parts } => {
                let boundary = format!("=_{}", unique(salt));
                out.extend_from_slice(
                    format!("Content-Type: multipart/{subtype};\r\n boundary=\"{boundary}\"\r\n\r\n").as_bytes(),
                );
                out.extend_from_slice(b"This is a multi-part message in MIME format.\r\n");
                for part in parts {
                    out.extend_from_slice(format!("\r\n--{boundary}\r\n").as_bytes());
                    part.write(out, salt);
                }
                out.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
            }
        }
    }
}

/// Encodes `data` as base64 in 76-column lines.
fn base64_lines(data: &[u8]) -> Vec<u8> {
    let encoded = STANDARD.encode(data);
    let mut out = Vec::with_capacity(encoded.len() + encoded.len() / 76 * 2 + 2);
    for line in encoded.as_bytes().chunks(76) {
        out.extend_from_slice(line);
        out.extend_from_slice(b"\r\n");
    }
    out
}

/// Encodes `text` as quoted-printable (RFC 2045 §6.7) in lines of at most 76
/// columns.
fn quoted_printable(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() * 3 / 2);
    for (i, line) in text.split("\r\n").enumerate() {
        if i > 0 {
            out.extend_from_slice(b"\r\n");
        }
        let bytes = line.as_bytes();
        let mut col = 0;
        for (j, &b) in bytes.iter().enumerate() {
            let last = j + 1 == bytes.len();
            // Some mailboxes along the way turn "From " at the start of a
            // line into ">From ".
            let from = j == 0 && bytes.starts_with(b"From ");
            let literal = ((b'!'..=b'~').contains(&b) && b != b'=' || (b == b' ' || b == b'\t') && !last) && !from;
            let piece = if literal { vec![b] } else { format!("={b:02X}").into_bytes() };
            if col + piece.len() > 75 {
                out.extend_from_slice(b"=\r\n");
                col = 0;
            }
            out.extend_from_slice(&piece);
            col += piece.len();
        }
    }
    out.extend_from_slice(b"\r\n");
    out
}

/// Converts every line break to CRLF.
fn crlf(text: &str) -> String {
    let unix = text.replace("\r\n", "\n").replace('\r', "\n");
    unix.replace('\n', "\r\n")
}

/// Builds a text part in the transfer encoding that suits it. Short ASCII
/// lines get none, mostly Chinese text gets base64 (a third the size of
/// quoted-printable), and anything else gets quoted-printable.
pub(crate) fn text_part(subtype: &str, text: &str) -> Part {
    text_part_for(subtype, text, false)
}

/// Builds a text part. With `sealed` set, 7bit is never used, because a
/// server may strip trailing spaces from it.
fn text_part_for(subtype: &str, text: &str, sealed: bool) -> Part {
    let text = crlf(text);
    let long_line = text.split("\r\n").any(|l| l.len() > 998);
    let non_ascii = text.bytes().filter(|b| !b.is_ascii()).count();
    let (cte, body) = if non_ascii == 0 && !long_line && !sealed {
        let mut body = text.into_bytes();
        body.extend_from_slice(b"\r\n");
        ("7bit", body)
    } else if non_ascii * 4 > text.len() {
        ("base64", base64_lines(text.as_bytes()))
    } else {
        ("quoted-printable", quoted_printable(&text))
    };
    Part::Leaf {
        headers: format!("Content-Type: text/{subtype}; charset=utf-8\r\nContent-Transfer-Encoding: {cte}\r\n"),
        body,
    }
}

/// Builds a text part for `text/calendar; method=REPLY` and similar types.
/// The method stays in the Content-Type, which is what calendars rely on.
fn calendar_part(a: &Attachment, sealed: bool) -> Part {
    let params: String = a
        .content_type
        .split(';')
        .skip(1)
        .map(str::trim)
        .filter(|p| !p.is_empty() && !p.to_ascii_lowercase().starts_with("charset="))
        .map(|p| format!("; {p}"))
        .collect();
    text_part_for(&format!("calendar{params}"), &String::from_utf8_lossy(&a.data), sealed)
}

fn file_part(a: &Attachment, disposition: &str, cid: Option<&str>) -> Part {
    let ct = if a.content_type.contains('/') { a.content_type.as_str() } else { "application/octet-stream" };
    let mut headers = format!("Content-Type: {ct}{}\r\n", header::param_2047("name", &a.name));
    headers.push_str(&format!("Content-Disposition: {disposition}{}\r\n", header::param_2231("filename", &a.name)));
    if let Some(cid) = cid {
        headers.push_str(&format!("Content-ID: <{cid}>\r\n"));
    }
    headers.push_str("Content-Transfer-Encoding: base64\r\n");
    Part::Leaf { headers, body: base64_lines(&a.data) }
}

/// Converts every line ending to CRLF in bytes that need not be UTF-8.
pub fn crlf_bytes(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + data.len() / 40);
    let mut i = 0;
    while i < data.len() {
        match data[i] {
            b'\r' if data.get(i + 1) == Some(&b'\n') => {
                out.extend_from_slice(b"\r\n");
                i += 1;
            }
            b'\r' | b'\n' => out.extend_from_slice(b"\r\n"),
            b => out.push(b),
        }
        i += 1;
    }
    out
}

/// Builds the part for one attachment. A whole message (forwarded as an
/// attachment) is sent unchanged, as RFC 2046 requires for message/rfc822,
/// using 8bit when it has non-ASCII bytes. A message that SMTP cannot carry
/// that way (lines over 998 bytes, NULs) is sent as a base64 file instead.
/// So is a message with non-ASCII bytes inside a message to be signed
/// (`sealed`).
fn attachment_part(a: &Attachment, sealed: bool) -> Part {
    let ct = a.content_type.to_ascii_lowercase();
    if !ct.starts_with("message/rfc822") {
        return file_part(a, "attachment", None);
    }
    let mut body = crlf_bytes(&a.data);
    if !body.ends_with(b"\r\n") {
        body.extend_from_slice(b"\r\n");
    }
    if body.contains(&0) || body.split(|&b| b == b'\n').any(|l| l.len() > 999) || sealed && !body.is_ascii() {
        let file = Attachment { content_type: "application/octet-stream".into(), ..a.clone() };
        return file_part(&file, "attachment", None);
    }
    let cte = if body.is_ascii() { "7bit" } else { "8bit" };
    let mut headers = format!("Content-Type: message/rfc822{}\r\n", header::param_2047("name", &a.name));
    headers.push_str(&format!("Content-Disposition: attachment{}\r\n", header::param_2231("filename", &a.name)));
    headers.push_str(&format!("Content-Transfer-Encoding: {cte}\r\n"));
    Part::Leaf { headers, body }
}

/// Moves the `data:image/…;base64,…` sources out of `html`, putting `cid:`
/// references in their place. An image used twice becomes a single part.
fn extract_images(html: &str, salt: &str) -> (String, Vec<(String, Attachment)>) {
    let mut out = String::with_capacity(html.len());
    let mut images: Vec<(String, Attachment)> = Vec::new();
    let mut seen: Vec<(u64, String)> = Vec::new();
    let mut rest = html;
    while let Some(at) = rest.find("data:image/") {
        let quote = rest[..at].chars().next_back();
        let (head, tail) = rest.split_at(at);
        out.push_str(head);
        let end = match quote {
            Some(q @ ('"' | '\'')) => tail.find(q),
            _ => tail.find(|c: char| c.is_whitespace() || c == '>'),
        }
        .unwrap_or(tail.len());
        let url = &tail[..end];
        rest = &tail[end..];
        let parsed = url.split_once(";base64,").and_then(|(mime, data)| {
            let data: String = data.chars().filter(|c| !c.is_whitespace()).collect();
            Some((mime.trim_start_matches("data:").to_ascii_lowercase(), STANDARD.decode(data).ok()?))
        });
        let Some((mime, bytes)) = parsed else {
            out.push_str(url);
            continue;
        };
        let hash = {
            let d = Sha256::digest(&bytes);
            u64::from_le_bytes(d[..8].try_into().expect("8 bytes"))
        };
        let cid = match seen.iter().find(|(h, _)| *h == hash) {
            Some((_, cid)) => cid.clone(),
            None => {
                let n = images.len() + 1;
                let cid = format!("image{n}.{}@{}", unique(salt), domain_of(salt));
                let ext = mime.trim_start_matches("image/").split(['+', ';']).next().unwrap_or("png").to_owned();
                let ext = if ext == "jpeg" { "jpg".to_owned() } else { ext };
                images.push((
                    cid.clone(),
                    Attachment { name: format!("image{n}.{ext}"), content_type: mime, data: bytes },
                ));
                seen.push((hash, cid.clone()));
                cid
            }
        };
        out.push_str("cid:");
        out.push_str(&cid);
    }
    out.push_str(rest);
    (out, images)
}

/// Wraps a fragment in a document with a charset, which some clients need to
/// display non-ASCII text correctly.
fn html_document(html: &str) -> String {
    let lower = html.trim_start().get(..15).map(str::to_ascii_lowercase).unwrap_or_default();
    if lower.starts_with("<!doctype") || lower.starts_with("<html") {
        html.to_owned()
    } else {
        format!("<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"></head><body>\n{html}\n</body></html>")
    }
}

impl Message {
    /// Returns every recipient address, each once, in order.
    pub fn recipients(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for a in self.to.iter().chain(&self.cc).chain(&self.bcc) {
            if !out.iter().any(|o| o.eq_ignore_ascii_case(&a.addr)) {
                out.push(a.addr.clone());
            }
        }
        out
    }

    /// Returns the message as sent on the wire, with CRLF line endings.
    pub fn to_bytes(&self) -> Vec<u8> {
        let (mut out, body) = self.to_parts();
        out.extend_from_slice(&body);
        out
    }

    /// Returns the message split in two: its header fields except
    /// Content-Type, and its body as a MIME entity starting with Content-Type.
    /// A signature or encryption wraps the second.
    pub fn to_parts(&self) -> (Vec<u8>, Vec<u8>) {
        let salt = &self.message_id;
        let mut head = String::new();
        head.push_str(&format!("Date: {}\r\n", crate::rfc5322_date(self.date, self.tz_offset)));
        head.push_str(&header::addresses("From", std::slice::from_ref(&self.from)));
        if !self.to.is_empty() {
            head.push_str(&header::addresses("To", &self.to));
        }
        if !self.cc.is_empty() {
            head.push_str(&header::addresses("Cc", &self.cc));
        }
        if self.keep_bcc && !self.bcc.is_empty() {
            head.push_str(&header::addresses("Bcc", &self.bcc));
        }
        head.push_str(&header::unstructured("Subject", &self.subject));
        head.push_str(&header::ids("Message-ID", std::slice::from_ref(&self.message_id)));
        if let Some(parent) = &self.in_reply_to {
            head.push_str(&header::ids("In-Reply-To", std::slice::from_ref(parent)));
        }
        if !self.references.is_empty() {
            head.push_str(&header::ids("References", &self.references));
        }
        if self.receipt {
            head.push_str(&header::addresses("Disposition-Notification-To", std::slice::from_ref(&self.from)));
        }
        if self.priority {
            // X-Priority for Outlook, Thunderbird and Foxmail, Importance
            // for Exchange and Gmail.
            head.push_str("X-Priority: 1 (Highest)\r\nImportance: high\r\n");
        }
        head.push_str(&self.extra_headers);
        head.push_str("MIME-Version: 1.0\r\n");
        let text = |subtype: &str, text: &str| text_part_for(subtype, text, self.sealed);

        // A reply to an invitation (text/calendar with a method) goes next to
        // the text, as Outlook and Thunderbird send it. Calendars look for it
        // there, not among the attachments.
        let (calendars, files): (Vec<&Attachment>, Vec<&Attachment>) = self.attachments.iter().partition(|a| {
            let ct = a.content_type.to_ascii_lowercase();
            ct.starts_with("text/calendar") && ct.contains("method=")
        });
        let body = match &self.html {
            None if calendars.is_empty() => text("plain", &self.text),
            None => Part::Multi { subtype: "alternative", parts: vec![text("plain", &self.text)] },
            Some(html) => {
                let (html, images) = extract_images(html, salt);
                let html = text("html", &html_document(&html));
                let html = if images.is_empty() {
                    html
                } else {
                    let mut parts = vec![html];
                    parts.extend(images.iter().map(|(cid, a)| file_part(a, "inline", Some(cid))));
                    Part::Multi { subtype: "related", parts }
                };
                Part::Multi { subtype: "alternative", parts: vec![text("plain", &self.text), html] }
            }
        };
        let body = match body {
            Part::Multi { subtype: "alternative", mut parts } => {
                parts.extend(calendars.iter().map(|a| calendar_part(a, self.sealed)));
                Part::Multi { subtype: "alternative", parts }
            }
            body => body,
        };
        let root = if files.is_empty() {
            body
        } else {
            let mut parts = vec![body];
            parts.extend(files.iter().map(|a| attachment_part(a, self.sealed)));
            Part::Multi { subtype: "mixed", parts }
        };
        let mut body = Vec::new();
        root.write(&mut body, salt);
        (head.into_bytes(), body)
    }
}

#[cfg(test)]
mod tests {
    use mail_parser::{MessageParser, MimeHeaders};

    use super::*;

    fn me() -> Address {
        Address { name: Some("李雷".into()), addr: "lilei@163.com".into() }
    }

    fn msg() -> Message {
        Message {
            from: me(),
            to: vec![Address { name: Some("韩梅梅".into()), addr: "hmm@example.com".into() }],
            cc: vec![Address { name: None, addr: "cc@example.com".into() }],
            bcc: vec![Address { name: None, addr: "secret@example.com".into() }],
            subject: "Re: 下周的会议安排".into(),
            date: 1_792_281_600,
            tz_offset: 480,
            message_id: new_message_id("lilei@163.com"),
            in_reply_to: Some("parent@example.com".into()),
            references: vec!["root@example.com".into(), "parent@example.com".into()],
            html: None,
            text: "好的，周三见。\n\n> 下周三开会？".into(),
            attachments: vec![],
            keep_bcc: false,
            receipt: false,
            priority: false,
            sealed: false,
            extra_headers: String::new(),
        }
    }

    #[test]
    fn invitation_reply_beside_text() {
        let mut m = msg();
        let ics = "BEGIN:VCALENDAR\r\nMETHOD:REPLY\r\nEND:VCALENDAR\r\n";
        m.attachments = vec![
            Attachment {
                name: "invite.ics".into(),
                content_type: "text/calendar; method=REPLY".into(),
                data: ics.into(),
            },
            Attachment { name: "a.pdf".into(), content_type: "application/pdf".into(), data: b"%PDF".to_vec() },
        ];
        let raw = m.to_bytes();
        let parsed = MessageParser::default().parse(&raw).unwrap();
        let types: Vec<String> = parsed
            .parts
            .iter()
            .filter_map(|p| p.content_type().map(|c| format!("{}/{}", c.ctype(), c.subtype().unwrap_or(""))))
            .collect();
        assert_eq!(
            types,
            ["multipart/mixed", "multipart/alternative", "text/plain", "text/calendar", "application/pdf"]
        );
        let cal = parsed
            .parts
            .iter()
            .find(|p| p.content_type().is_some_and(|c| c.ctype() == "text" && c.subtype() == Some("calendar")))
            .unwrap();
        assert_eq!(cal.content_type().unwrap().attribute("method"), Some("REPLY"));
        assert_eq!(String::from_utf8_lossy(cal.contents()).trim_end(), ics.trim_end());
    }

    #[test]
    fn plain_text_reads_back() {
        let m = msg();
        let raw = m.to_bytes();
        let text = String::from_utf8(raw.clone()).unwrap();
        assert!(!text.contains("secret@"), "no Bcc when sending");
        assert!(text.lines().all(|l| l.len() <= 78), "{text}");
        assert!(text.contains("\r\n"));
        let parsed = yoji_mime::parse(&raw, yoji_mime::Hints::default()).unwrap();
        let h = &parsed.headers;
        assert_eq!(h.subject.as_deref(), Some("Re: 下周的会议安排"));
        assert_eq!(h.from.as_ref().unwrap().name.as_deref(), Some("李雷"));
        assert_eq!(h.to[0].name.as_deref(), Some("韩梅梅"));
        assert_eq!(h.message_id.as_deref(), Some(m.message_id.as_str()));
        assert_eq!(h.references, ["parent@example.com", "root@example.com"]);
        assert_eq!(parsed.text.as_deref().map(str::trim_end), Some("好的，周三见。\r\n\r\n> 下周三开会？"));
        assert_eq!(parsed.html, None);
        assert_eq!(m.recipients(), ["hmm@example.com", "cc@example.com", "secret@example.com"]);
        assert!(String::from_utf8(Message { keep_bcc: true, ..msg() }.to_bytes()).unwrap().contains("Bcc: secret@"));
    }

    #[test]
    fn receipt_and_importance_on_request() {
        let text = String::from_utf8(msg().to_bytes()).unwrap();
        assert!(!text.contains("Disposition-Notification-To") && !text.contains("X-Priority"));
        let text = String::from_utf8(Message { receipt: true, priority: true, ..msg() }.to_bytes()).unwrap();
        assert!(text.contains("Disposition-Notification-To: =?UTF-8?B?"), "{text}");
        assert!(text.contains("<lilei@163.com>\r\nX-Priority: 1 (Highest)\r\nImportance: high\r\n"), "{text}");
    }

    #[test]
    fn html_with_pasted_image_and_attachments() {
        let png = [0x89, b'P', b'N', b'G', 1, 2, 3, 4];
        let url = format!("data:image/png;base64,{}", STANDARD.encode(png));
        let m = Message {
            html: Some(format!("<p>见附件</p><p><img src=\"{url}\"><img src=\"{url}\"></p>")),
            text: "见附件".into(),
            attachments: vec![
                Attachment {
                    name: "季度报告（终版）.pdf".into(),
                    content_type: "application/pdf".into(),
                    data: vec![7; 5000],
                },
                Attachment { name: "notes.txt".into(), content_type: "text/plain".into(), data: b"hi".to_vec() },
            ],
            ..msg()
        };
        let raw = m.to_bytes();
        let text = String::from_utf8(raw.clone()).unwrap();
        assert!(text.lines().all(|l| l.len() <= 78), "{text}");
        let parsed = yoji_mime::parse(&raw, yoji_mime::Hints::default()).unwrap();
        let names: Vec<_> = parsed.attachments.iter().map(|a| a.name.clone().unwrap_or_default()).collect();
        assert!(names.contains(&"季度报告（终版）.pdf".to_owned()), "{names:?}");
        assert!(names.contains(&"notes.txt".to_owned()));
        let html = parsed.html.unwrap();
        assert!(!html.contains("data:image"), "{html}");
        assert_eq!(html.matches("cid:image1.").count(), 2, "one part for the same image twice");

        let message = MessageParser::default().parse(&raw).unwrap();
        let inline: Vec<_> = message.parts.iter().filter(|p| p.content_id().is_some()).collect();
        assert_eq!(inline.len(), 1);
        assert_eq!(inline[0].contents(), png);
        let pdf = message.parts.iter().find(|p| p.content_type().is_some_and(|c| c.subtype() == Some("pdf"))).unwrap();
        assert_eq!(pdf.contents(), &[7; 5000][..]);
    }

    #[test]
    fn sealed_message_stays_seven_bit() {
        let m = Message {
            text: "line with a space at the end \nFrom here on\n".into(),
            attachments: vec![Attachment {
                name: "fw.eml".into(),
                content_type: "message/rfc822".into(),
                data: "Subject: 你好\r\n\r\n正文\r\n".as_bytes().to_vec(),
            }],
            sealed: true,
            extra_headers: "Autocrypt: addr=lilei@163.com; keydata=AAAA\r\n".into(),
            ..msg()
        };
        let (head, body) = m.to_parts();
        let (head, body) = (String::from_utf8(head).unwrap(), String::from_utf8(body).unwrap());
        assert!(!head.contains("Content-Type") && head.contains("Autocrypt: addr=lilei@163.com"), "{head}");
        assert!(head.ends_with("MIME-Version: 1.0\r\n"), "{head}");
        assert!(body.starts_with("Content-Type: multipart/mixed"), "{body}");
        assert!(body.is_ascii() && !body.contains("7bit") && !body.contains("8bit"), "{body}");
        assert!(body.contains("end=20\r\n=46rom here on"), "{body}");
        let parsed = yoji_mime::parse(&m.to_bytes(), yoji_mime::Hints::default()).unwrap();
        assert_eq!(parsed.text.unwrap().trim_end(), "line with a space at the end \r\nFrom here on");
    }

    #[test]
    fn transfer_encodings() {
        let ascii = text_part("plain", "hello\nworld");
        let Part::Leaf { headers, body } = ascii else { panic!() };
        assert!(headers.contains("7bit"));
        assert_eq!(body, b"hello\r\nworld\r\n");
        let Part::Leaf { headers, .. } = text_part("plain", "全是中文的一段话") else { panic!() };
        assert!(headers.contains("base64"));
        let Part::Leaf { headers, body } = text_part("plain", &format!("mostly ascii {} with é", "x".repeat(200)))
        else {
            panic!()
        };
        assert!(headers.contains("quoted-printable"));
        let body = String::from_utf8(body).unwrap();
        assert!(body.lines().all(|l| l.len() <= 76), "{body}");
        assert!(body.contains("=C3=A9"));
        assert_eq!(quoted_printable("a = b \r\nc"), b"a =3D b=20\r\nc\r\n");
    }

    #[test]
    fn message_ids_unique_in_sender_domain() {
        let a = new_message_id("x@163.com");
        let (id, domain) = a.split_once('@').unwrap();
        assert_eq!(domain, "163.com");
        assert_eq!(id.split('-').map(str::len).collect::<Vec<_>>(), [8, 4, 4, 4, 12], "{a}");
        assert_eq!(&id[14..15], "4", "{a}");
        assert!(new_message_id("nobody").ends_with("@localhost"));
        assert_ne!(a, new_message_id("x@163.com"));
    }

    #[test]
    fn forwarded_message_attached_unchanged() {
        let mut m = msg();
        let original = "From: a@shop.com\nSubject: 发票\n\n你好\n".as_bytes().to_vec();
        m.attachments =
            vec![Attachment { name: "发票.eml".into(), content_type: "message/rfc822".into(), data: original }];
        let out = m.to_bytes();
        let text = String::from_utf8(out.clone()).unwrap();
        assert!(text.contains("Content-Type: message/rfc822;"), "{text}");
        assert!(
            text.contains("Content-Transfer-Encoding: 8bit\r\n\r\nFrom: a@shop.com\r\nSubject: 发票\r\n\r\n你好\r\n"),
            "{text}"
        );
        let parsed = MessageParser::default().parse(&out).unwrap();
        let inner = parsed.attachment(0).and_then(|a| a.message()).expect("a message inside");
        assert_eq!(inner.subject(), Some("发票"));

        // A line too long for SMTP makes it a base64 file.
        let long = format!("From: a@b.c\r\n\r\n{}\r\n", "x".repeat(1200)).into_bytes();
        m.attachments = vec![Attachment { name: "a.eml".into(), content_type: "message/rfc822".into(), data: long }];
        let text = String::from_utf8(m.to_bytes()).unwrap();
        assert!(text.contains("Content-Type: application/octet-stream;") && text.contains("base64"), "{text}");
    }
}
