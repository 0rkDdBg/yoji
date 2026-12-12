//! Encoding of header fields for the wire. Fields are ASCII, folded under 78
//! columns where possible. Anything else is written as RFC 2047 encoded words
//! or RFC 2231 parameters.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use crate::Address;

/// Bytes of text per encoded word. It is a multiple of 3, so the encoding
/// needs no padding, and small enough that `Subject: ` plus one word stays
/// under 78 columns.
const WORD_BYTES: usize = 39;

/// Encodes `text` as encoded words, never splitting a character between words.
pub(crate) fn encoded_words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chunk = String::new();
    for c in text.chars() {
        if chunk.len() + c.len_utf8() > WORD_BYTES {
            out.push(format!("=?UTF-8?B?{}?=", STANDARD.encode(&chunk)));
            chunk.clear();
        }
        chunk.push(c);
    }
    if !chunk.is_empty() {
        out.push(format!("=?UTF-8?B?{}?=", STANDARD.encode(&chunk)));
    }
    out
}

/// Returns whether `text` can go into a header unencoded.
fn plain(text: &str) -> bool {
    text.bytes().all(|b| (0x20..0x7f).contains(&b)) && !text.contains("=?")
}

/// Joins `pieces` with spaces into `Name: …\r\n`, folding before any piece
/// that would exceed 78 columns.
fn fold(name: &str, pieces: &[String], sep: &str) -> String {
    let mut out = format!("{name}:");
    let mut col = out.len();
    for (i, piece) in pieces.iter().enumerate() {
        let lead = if i == 0 { " " } else { sep };
        if i > 0 && col + lead.len() + piece.len() > 78 {
            out.push_str(lead.trim_end());
            out.push_str("\r\n ");
            col = 1;
        } else {
            out.push_str(lead);
            col += lead.len();
        }
        out.push_str(piece);
        col += piece.len();
    }
    out.push_str("\r\n");
    out
}

/// Formats an unstructured field such as Subject.
pub(crate) fn unstructured(name: &str, value: &str) -> String {
    let value: String = value.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    if plain(&value) {
        let words: Vec<String> = value.split(' ').map(str::to_owned).collect();
        fold(name, &words, " ")
    } else {
        fold(name, &encoded_words(&value), " ")
    }
}

/// Returns whether `c` may appear in an unquoted display name (atext and
/// spaces).
fn atext(c: char) -> bool {
    c.is_ascii_alphanumeric() || " !#$%&'*+-/=?^_`{|}~".contains(c)
}

/// Formats one mailbox as `name <addr>`, with the name quoted or encoded as
/// needed.
pub(crate) fn mailbox(a: &Address) -> String {
    let name = a.name.as_deref().map(str::trim).filter(|n| !n.is_empty());
    match name {
        None => a.addr.clone(),
        Some(n) if n.chars().all(atext) && plain(n) => format!("{n} <{}>", a.addr),
        Some(n) if plain(n) => format!("\"{}\" <{}>", n.replace('\\', "\\\\").replace('"', "\\\""), a.addr),
        Some(n) => format!("{} <{}>", encoded_words(n).join(" "), a.addr),
    }
}

pub(crate) fn addresses(name: &str, list: &[Address]) -> String {
    let pieces: Vec<String> = list.iter().map(mailbox).collect();
    fold(name, &pieces, ", ")
}

/// Formats a field of Message-IDs, each in angle brackets.
pub(crate) fn ids(name: &str, ids: &[String]) -> String {
    let pieces: Vec<String> = ids.iter().map(|id| format!("<{id}>")).collect();
    fold(name, &pieces, " ")
}

/// Returns whether RFC 2231 leaves `b` unescaped (attribute-char).
fn attribute_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&b)
}

/// Returns whether `value` is a token, which can be a parameter value without
/// quotes.
fn token(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_graphic() && !b"()<>@,;:\\\"/[]?=".contains(&b))
}

/// Formats `; name=value` for a Content-Type. The value is quoted, or written
/// as encoded words inside the quotes. That form is in no standard, but every
/// client reads it.
pub(crate) fn param_2047(name: &str, value: &str) -> String {
    if token(value) {
        format!(";\r\n {name}={value}")
    } else if plain(value) {
        format!(";\r\n {name}=\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        format!(";\r\n {name}=\"{}\"", encoded_words(value).join("\r\n "))
    }
}

/// Formats `; name=value` for a Content-Disposition. Values that are not
/// plain ASCII use RFC 2231, split into numbered sections to keep lines short.
pub(crate) fn param_2231(name: &str, value: &str) -> String {
    if plain(value) {
        return param_2047(name, value);
    }
    let mut escaped = Vec::new();
    for b in value.bytes() {
        if attribute_char(b) { escaped.push((b as char).to_string()) } else { escaped.push(format!("%{b:02X}")) }
    }
    let mut sections = vec![String::from("UTF-8''")];
    for piece in escaped {
        if sections.last().is_some_and(|s| s.len() + piece.len() > 60) {
            sections.push(String::new());
        }
        sections.last_mut().expect("never empty").push_str(&piece);
    }
    if sections.len() == 1 {
        return format!(";\r\n {name}*={}", sections[0]);
    }
    sections.iter().enumerate().map(|(i, s)| format!(";\r\n {name}*{i}*={s}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addr(name: Option<&str>, addr: &str) -> Address {
        Address { name: name.map(str::to_owned), addr: addr.to_owned() }
    }

    #[test]
    fn encoded_words_keep_characters_whole() {
        let words = encoded_words(&"会议通知".repeat(10));
        assert!(words.len() > 1);
        for w in &words {
            assert!(w.len() <= 75, "{w}");
            let b64 = w.trim_start_matches("=?UTF-8?B?").trim_end_matches("?=");
            String::from_utf8(STANDARD.decode(b64).unwrap()).unwrap();
        }
    }

    #[test]
    fn subjects() {
        assert_eq!(unstructured("Subject", "Hello there"), "Subject: Hello there\r\n");
        let s = unstructured("Subject", "Re: 下周的会议");
        assert!(s.starts_with("Subject: =?UTF-8?B?"), "{s}");
        assert!(s.lines().all(|l| l.len() <= 78));
        // Text that looks like an encoded word but is not one gets encoded.
        assert!(unstructured("Subject", "=?x?=").contains("=?UTF-8?B?"));
        let long = unstructured("Subject", &"word ".repeat(30));
        assert!(long.lines().all(|l| l.len() <= 78), "{long}");
    }

    #[test]
    fn mailboxes() {
        assert_eq!(mailbox(&addr(None, "a@b.com")), "a@b.com");
        assert_eq!(mailbox(&addr(Some("Ann Lee"), "a@b.com")), "Ann Lee <a@b.com>");
        assert_eq!(mailbox(&addr(Some("Lee, Ann"), "a@b.com")), "\"Lee, Ann\" <a@b.com>");
        assert_eq!(mailbox(&addr(Some("张伟"), "z@163.com")), "=?UTF-8?B?5byg5Lyf?= <z@163.com>");
        let many: Vec<Address> = (0..8).map(|i| addr(Some("某某"), &format!("user{i}@example.com"))).collect();
        let h = addresses("To", &many);
        assert!(h.lines().all(|l| l.len() <= 78), "{h}");
        assert_eq!(h.matches('@').count(), 8);
    }

    #[test]
    fn parameters() {
        assert_eq!(param_2047("name", "a.pdf"), ";\r\n name=a.pdf");
        assert_eq!(param_2047("name", "a b.pdf"), ";\r\n name=\"a b.pdf\"");
        assert_eq!(param_2231("filename", "报告.pdf"), ";\r\n filename*=UTF-8''%E6%8A%A5%E5%91%8A.pdf");
        let long = param_2231("filename", &format!("{}.docx", "很长的文件名".repeat(6)));
        assert!(long.contains("filename*0*=UTF-8''") && long.contains("filename*1*="), "{long}");
        assert!(long.lines().all(|l| l.len() <= 78));
    }
}
