//! Minimal MIME handling to split a message, byte for byte, where a
//! signature or encryption begins, and to reassemble it.

use std::collections::{BTreeMap, HashSet};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

/// Converts every line ending to CRLF. Signatures over MIME are computed over
/// CRLF line endings (RFC 3156 §5, RFC 8551 §3.1.1), whatever a file on disk
/// uses.
pub fn crlf(data: &[u8]) -> Vec<u8> {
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

/// Splits an entity into its header block (including the line ending of its
/// last field) and its body.
pub fn split(entity: &[u8]) -> (&[u8], &[u8]) {
    for (blank, skip) in [(&b"\r\n"[..], 2), (b"\n", 1)] {
        if entity.starts_with(blank) {
            return (&[], &entity[skip..]);
        }
    }
    if let Some(i) = find(entity, b"\r\n\r\n") {
        return (&entity[..i + 2], &entity[i + 4..]);
    }
    if let Some(i) = find(entity, b"\n\n") {
        return (&entity[..i + 1], &entity[i + 2..]);
    }
    (entity, &[])
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Returns the fields of a header block. Each lowercase name is paired with
/// its raw lines, with folding and line endings kept.
fn fields(block: &[u8]) -> Vec<(String, &[u8])> {
    let mut out: Vec<(String, std::ops::Range<usize>)> = Vec::new();
    let mut at = 0;
    while at < block.len() {
        let end = block[at..].iter().position(|&b| b == b'\n').map_or(block.len(), |i| at + i + 1);
        let line = &block[at..end];
        match (line.first(), out.last_mut()) {
            (Some(b' ' | b'\t'), Some((_, range))) => range.end = end,
            _ => {
                let name = line.iter().position(|&b| b == b':').map_or(&line[..0], |c| &line[..c]);
                out.push((String::from_utf8_lossy(name).trim().to_ascii_lowercase(), at..end));
            }
        }
        at = end;
    }
    out.into_iter().map(|(name, range)| (name, &block[range])).collect()
}

/// Returns the unfolded value of the first field named `name` (lowercase).
pub fn header(block: &[u8], name: &str) -> Option<Vec<u8>> {
    let (_, lines) = fields(block).into_iter().find(|(n, _)| n == name)?;
    let colon = lines.iter().position(|&b| b == b':')?;
    let value: Vec<u8> = lines[colon + 1..].iter().copied().filter(|&b| b != b'\r' && b != b'\n').collect();
    Some(value.trim_ascii().to_vec())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentType {
    /// `type/subtype`, lowercase.
    pub mime: String,
    /// Parameters, with lowercase keys.
    pub params: BTreeMap<String, String>,
}

impl ContentType {
    pub fn param(&self, name: &str) -> Option<&str> {
        self.params.get(name).map(|s| s.trim())
    }

    /// Returns a parameter's value in lowercase, for parameters such as
    /// `protocol` and `smime-type`.
    pub fn param_lower(&self, name: &str) -> String {
        self.param(name).unwrap_or_default().to_ascii_lowercase()
    }
}

/// Returns the Content-Type of a header block, or text/plain when it has
/// none.
pub fn content_type(block: &[u8]) -> ContentType {
    match header(block, "content-type") {
        Some(value) => {
            let (token, params) = yoji_mime::params::parse(&value, None, None);
            let mime = token.trim().to_ascii_lowercase();
            ContentType { mime: if mime.contains('/') { mime } else { "text/plain".into() }, params }
        }
        None => ContentType { mime: "text/plain".into(), params: BTreeMap::new() },
    }
}

/// Returns the parts of a multipart body, each byte for byte as it appears
/// between its delimiter lines. The line ending before a delimiter belongs
/// to the delimiter (RFC 2046 §5.1.1), not to the part.
pub fn parts<'a>(body: &'a [u8], boundary: &str) -> Vec<&'a [u8]> {
    let delimiter = format!("--{boundary}");
    let delimiter = delimiter.as_bytes();
    let mut out = Vec::new();
    // Start of the current part, set once its delimiter has been seen.
    let mut open: Option<usize> = None;
    let mut line = 0;
    while line < body.len() {
        let end = body[line..].iter().position(|&b| b == b'\n').map_or(body.len(), |i| line + i + 1);
        let text = &body[line..end];
        if let Some(rest) = text.strip_prefix(delimiter) {
            let close = rest.starts_with(b"--");
            if close || rest.iter().all(|b| b.is_ascii_whitespace()) {
                if let Some(start) = open {
                    let mut stop = line;
                    if body[..stop].ends_with(b"\r\n") {
                        stop -= 2;
                    } else if body[..stop].ends_with(b"\n") {
                        stop -= 1;
                    }
                    out.push(&body[start..stop.max(start)]);
                }
                if close {
                    return out;
                }
                open = Some(end);
            }
        }
        line = end;
    }
    // Without a closing delimiter, keep whatever there is of the last part.
    if let Some(start) = open {
        out.push(&body[start..]);
    }
    out
}

/// Returns the body of a part with its transfer encoding decoded.
pub fn decoded(block: &[u8], body: &[u8]) -> Vec<u8> {
    let cte = header(block, "content-transfer-encoding").unwrap_or_default().to_ascii_lowercase();
    match cte.as_slice() {
        b"base64" => {
            let clean: Vec<u8> = body.iter().copied().filter(|b| !b.is_ascii_whitespace()).collect();
            STANDARD.decode(clean).unwrap_or_default()
        }
        b"quoted-printable" => quoted_printable(body),
        _ => body.to_vec(),
    }
}

fn quoted_printable(body: &[u8]) -> Vec<u8> {
    let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(body.len());
    let mut i = 0;
    while i < body.len() {
        if body[i] == b'=' {
            if let (Some(h), Some(l)) = (body.get(i + 1).and_then(|&c| hex(c)), body.get(i + 2).and_then(|&c| hex(c))) {
                out.push(h << 4 | l);
                i += 3;
                continue;
            }
            // A soft line break.
            let rest = &body[i + 1..];
            let skip = rest.iter().take_while(|&&b| b == b' ' || b == b'\t').count();
            if rest[skip..].starts_with(b"\r\n") {
                i += 2 + skip + 1;
                continue;
            }
            if rest[skip..].starts_with(b"\n") {
                i += 1 + skip + 1;
                continue;
            }
        }
        out.push(body[i]);
        i += 1;
    }
    out
}

/// Encodes `data` as base64 in 76-column lines.
pub fn base64_lines(data: &[u8]) -> Vec<u8> {
    let encoded = STANDARD.encode(data);
    let mut out = Vec::with_capacity(encoded.len() + encoded.len() / 76 * 2 + 2);
    for line in encoded.as_bytes().chunks(76) {
        out.extend_from_slice(line);
        out.extend_from_slice(b"\r\n");
    }
    out
}

/// Returns `message` with its body replaced by `entity`. The message keeps
/// its own header fields except the Content-* fields and those the entity
/// carries itself (such as the subject inside an encrypted message).
pub fn rebody(message: &[u8], entity: &[u8]) -> Vec<u8> {
    let (head, _) = split(message);
    let entity = crlf(entity);
    let (inner, _) = split(&entity);
    let own: HashSet<String> = fields(inner).into_iter().map(|(n, _)| n).collect();
    let mut out = Vec::with_capacity(head.len() + entity.len());
    for (name, lines) in fields(head) {
        if name.starts_with("content-") || own.contains(&name) {
            continue;
        }
        out.extend_from_slice(&crlf(lines));
    }
    if inner.is_empty() && !entity.starts_with(b"\r\n") {
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(&entity);
    out
}

/// Builds a text/plain entity holding `text`.
pub fn text_entity(text: &str) -> Vec<u8> {
    let mut out = b"Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n".to_vec();
    out.extend_from_slice(&base64_lines(crlf(text.as_bytes()).as_slice()));
    out
}

/// Returns a multipart boundary that no text will contain by chance.
pub fn boundary() -> String {
    use rand::Rng;
    let n: u128 = rand::thread_rng().r#gen();
    format!("=_{n:032x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIGNED: &[u8] = b"From: a@example.com\r\n\
Subject: hi\r\n\
Content-Type: multipart/signed; micalg=pgp-sha256;\r\n protocol=\"application/pgp-signature\"; boundary=\"b1\"\r\n\
MIME-Version: 1.0\r\n\
\r\n\
preamble\r\n\
--b1\r\n\
Content-Type: text/plain\r\n\
\r\n\
line one\r\n\
line two\r\n\
\r\n\
--b1\r\n\
Content-Type: application/pgp-signature\r\n\
\r\n\
SIG\r\n\
--b1--\r\n\
epilogue\r\n";

    #[test]
    fn splits_multipart_byte_for_byte() {
        let (head, body) = split(SIGNED);
        let ct = content_type(head);
        assert_eq!(ct.mime, "multipart/signed");
        assert_eq!(ct.param_lower("protocol"), "application/pgp-signature");
        let parts = parts(body, ct.param("boundary").unwrap());
        assert_eq!(parts.len(), 2);
        // The empty line before the delimiter belongs to the part. The line
        // ending just before the delimiter belongs to the delimiter.
        assert_eq!(parts[0], b"Content-Type: text/plain\r\n\r\nline one\r\nline two\r\n");
        assert_eq!(parts[1], b"Content-Type: application/pgp-signature\r\n\r\nSIG");
    }

    #[test]
    fn rebody_keeps_outer_headers() {
        let entity = b"Content-Type: text/plain; charset=utf-8\r\nSubject: the real one\r\n\r\nhello\r\n";
        let out = rebody(SIGNED, entity);
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.starts_with("From: a@example.com\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n")
        );
        assert!(text.contains("Subject: the real one"));
        assert!(!text.contains("Subject: hi"));
        assert!(!text.contains("multipart/signed"));
        assert!(text.ends_with("\r\n\r\nhello\r\n"));
        // An entity without headers is treated as a bare body.
        let bare = String::from_utf8(rebody(SIGNED, b"\r\njust text")).unwrap();
        assert!(bare.ends_with("MIME-Version: 1.0\r\n\r\njust text"));
    }

    #[test]
    fn decodes_transfer_encodings() {
        assert_eq!(decoded(b"Content-Transfer-Encoding: base64\r\n", b"aGVs\r\nbG8=\r\n"), b"hello");
        assert_eq!(decoded(b"Content-Transfer-Encoding: Quoted-Printable\r\n", b"a=3Db=\r\nc"), b"a=bc");
        assert_eq!(decoded(b"", b"as is"), b"as is");
    }
}
