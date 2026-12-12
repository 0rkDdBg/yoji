//! Content-Type and Content-Disposition parameters, mainly for attachment
//! names.
//!
//! RFC 2231 continuations (`name*0*=utf-8''%E7...; name*1*=...`) are joined
//! as bytes before charset decoding, because senders cut the percent-encoded
//! bytes without regard for character boundaries. Values that carry
//! RFC 2047 encoded-words or raw 8-bit bytes instead, which is common though
//! not standard, are decoded as well.

use std::collections::BTreeMap;

use encoding_rs::Encoding;

use crate::{charset, rfc2047};

/// A parameter as written, with its continuation index and whether it is
/// percent-encoded (`*` suffix).
struct Piece {
    index: Option<u32>,
    extended: bool,
    value: Vec<u8>,
}

/// Splits a header value into its leading token (`attachment`, `image/png`)
/// and its parameters, in order, with values unquoted but not decoded.
fn split(value: &[u8]) -> (String, Vec<(String, Piece)>) {
    let mut parts: Vec<Vec<u8>> = Vec::new();
    let mut current = Vec::new();
    let (mut quoted, mut escaped) = (false, false);
    for &b in value {
        match b {
            _ if escaped => {
                current.push(b);
                escaped = false;
            }
            b'\\' if quoted => {
                current.push(b);
                escaped = true;
            }
            b'"' => {
                quoted = !quoted;
                current.push(b);
            }
            b';' if !quoted => parts.push(std::mem::take(&mut current)),
            b'\r' | b'\n' => {}
            _ => current.push(b),
        }
    }
    parts.push(current);

    let mut parts = parts.into_iter();
    let first = parts.next().unwrap_or_default();
    let token = String::from_utf8_lossy(trim(&first)).to_ascii_lowercase();
    let mut params = Vec::new();
    for part in parts {
        let part = trim(&part);
        let Some(eq) = part.iter().position(|&b| b == b'=') else { continue };
        let key = String::from_utf8_lossy(trim(&part[..eq])).to_ascii_lowercase();
        let value = unquote(trim(&part[eq + 1..]));
        let (key, extended) = match key.strip_suffix('*') {
            Some(k) => (k.to_owned(), true),
            None => (key, false),
        };
        let (name, index) = match key.rsplit_once('*') {
            Some((name, n)) if n.chars().all(|c| c.is_ascii_digit()) && !n.is_empty() => {
                (name.to_owned(), n.parse().ok())
            }
            _ => (key, None),
        };
        params.push((name, Piece { index, extended, value }));
    }
    (token, params)
}

fn trim(s: &[u8]) -> &[u8] {
    let start = s.iter().position(|b| !b.is_ascii_whitespace()).unwrap_or(s.len());
    let end = s.iter().rposition(|b| !b.is_ascii_whitespace()).map_or(start, |e| e + 1);
    &s[start..end]
}

fn unquote(s: &[u8]) -> Vec<u8> {
    let Some(inner) = s.strip_prefix(b"\"").and_then(|s| s.strip_suffix(b"\"")) else {
        return s.to_vec();
    };
    let mut out = Vec::with_capacity(inner.len());
    let mut iter = inner.iter();
    while let Some(&b) = iter.next() {
        if b == b'\\' {
            if let Some(&next) = iter.next() {
                out.push(next);
            }
        } else {
            out.push(b);
        }
    }
    out
}

fn percent_decode(s: &[u8]) -> Vec<u8> {
    let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'%'
            && let (Some(h), Some(l)) = (s.get(i + 1).and_then(|&c| hex(c)), s.get(i + 2).and_then(|&c| hex(c)))
        {
            out.push(h << 4 | l);
            i += 3;
            continue;
        }
        out.push(s[i]);
        i += 1;
    }
    out
}

/// Parses and decodes the parameters of a header value. Keys are lowercase.
pub fn parse(
    value: &[u8],
    fallback: Option<&'static Encoding>,
    tld: Option<&[u8]>,
) -> (String, BTreeMap<String, String>) {
    let (token, pieces) = split(value);
    let mut grouped: BTreeMap<String, Vec<Piece>> = BTreeMap::new();
    for (name, piece) in pieces {
        grouped.entry(name).or_default().push(piece);
    }
    let mut out = BTreeMap::new();
    for (name, mut pieces) in grouped {
        // RFC 2231 takes precedence over a plain value of the same name.
        let has_2231 = pieces.iter().any(|p| p.extended || p.index.is_some());
        if has_2231 {
            pieces.retain(|p| p.extended || p.index.is_some());
            pieces.sort_by_key(|p| p.index.unwrap_or(0));
            if let Some(v) = decode_2231(&pieces, fallback, tld) {
                out.insert(name, v);
                continue;
            }
        }
        if let Some(plain) = pieces.iter().find(|p| !p.extended && p.index.is_none()) {
            out.insert(name, rfc2047::decode(&plain.value, fallback, tld));
        }
    }
    (token, out)
}

fn decode_2231(pieces: &[Piece], fallback: Option<&'static Encoding>, tld: Option<&[u8]>) -> Option<String> {
    let first = pieces.first()?;
    let mut label = None;
    let mut bytes = Vec::new();
    for (i, piece) in pieces.iter().enumerate() {
        let mut value = piece.value.as_slice();
        if i == 0 && first.extended {
            // charset'language'value
            let mut fields = value.splitn(3, |&b| b == b'\'');
            let (cs, _lang, rest) = (fields.next()?, fields.next(), fields.next());
            match rest {
                Some(rest) => {
                    label = Some(String::from_utf8_lossy(cs).into_owned());
                    value = rest;
                }
                None => value = piece.value.as_slice(),
            }
        }
        if piece.extended {
            bytes.extend(percent_decode(value));
        } else {
            bytes.extend_from_slice(value);
        }
    }
    let text = match label.as_deref().and_then(charset::resolve) {
        Some(encoding) => {
            let (text, had_errors) = encoding.decode_without_bom_handling(&bytes);
            // Wrong declared charset: retry as UTF-8 rather than lose the name.
            if had_errors && std::str::from_utf8(&bytes).is_ok() {
                String::from_utf8_lossy(&bytes).into_owned()
            } else {
                text.into_owned()
            }
        }
        None => charset::decode_unlabeled(&bytes, fallback, tld),
    };
    Some(text)
}

/// Returns the attachment's file name: `filename` from Content-Disposition,
/// or else `name` from Content-Type.
pub fn filename(
    disposition: Option<&[u8]>,
    content_type: Option<&[u8]>,
    fallback: Option<&'static Encoding>,
    tld: Option<&[u8]>,
) -> Option<String> {
    let from = |value: Option<&[u8]>, key: &str| {
        value.and_then(|v| parse(v, fallback, tld).1.remove(key)).filter(|s| !s.trim().is_empty())
    };
    from(disposition, "filename").or_else(|| from(content_type, "name"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc2231_continuation_split_mid_character() {
        // "用户手册.epub" with the bytes of 册 split across two segments.
        let raw = b"attachment;\r\n filename*0*=utf-8''%E7%94%A8%E6%88%B7%E6%89%8B%E5;\r\n filename*1*=%86%8C.epub;\r\n size=12";
        assert_eq!(filename(Some(raw), None, None, Some(b"cn")).as_deref(), Some("用户手册.epub"));
    }

    #[test]
    fn rfc2231_wins_over_plain_value() {
        let raw = b"attachment; filename=\"fallback.txt\"; filename*=UTF-8''%E6%8A%A5%E5%91%8A.txt";
        assert_eq!(filename(Some(raw), None, None, None).as_deref(), Some("报告.txt"));
    }

    #[test]
    fn rfc2047_quoted_name_split_mid_character() {
        // 风景照.jpg split inside 景.
        let raw = b"image/jpeg;\r\n\tname=\"=?UTF-8?B?6aOO5pk=?=\r\n =?UTF-8?B?r+eFpy5qcGc=?=\"";
        assert_eq!(filename(None, Some(raw), None, None).as_deref(), Some("风景照.jpg"));
    }

    #[test]
    fn raw_gbk_name_and_disposition_before_type() {
        let (gbk, _, _) = encoding_rs::GBK.encode("名单.xlsx");
        let mut ct = b"application/octet-stream; name=\"".to_vec();
        ct.extend_from_slice(&gbk);
        ct.push(b'"');
        assert_eq!(filename(None, Some(&ct), None, Some(b"cn")).as_deref(), Some("名单.xlsx"));
        assert_eq!(filename(Some(b"inline; filename=a.png"), Some(&ct), None, None).as_deref(), Some("a.png"));
    }

    #[test]
    fn quoted_semicolons_and_escapes() {
        let (token, params) = parse(br#"Attachment; filename="a;b \"c\".txt"; size=3"#, None, None);
        assert_eq!(token, "attachment");
        assert_eq!(params.get("filename").map(String::as_str), Some(r#"a;b "c".txt"#));
        assert_eq!(params.get("size").map(String::as_str), Some("3"));
    }

    #[test]
    fn unknown_declared_charset_retries_as_utf8() {
        let raw = b"attachment; filename*=x-bogus''%E6%8A%A5%E5%91%8A.txt";
        assert_eq!(filename(Some(raw), None, None, None).as_deref(), Some("报告.txt"));
    }
}
