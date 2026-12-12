//! RFC 2047 encoded-words, decoded leniently the way Thunderbird does.
//!
//! Senders split long values into several encoded-words without regard for
//! character boundaries, so adjacent words in the same charset are joined as
//! bytes before charset decoding. A word in an unknown charset is kept as
//! written rather than turned into U+FFFD.

use encoding_rs::Encoding;

use crate::charset;

enum Segment {
    /// Bytes outside any encoded-word.
    Raw(Vec<u8>),
    /// The transfer-decoded bytes of one or more adjacent encoded-words.
    Encoded { charset: String, bytes: Vec<u8>, written: Vec<u8> },
}

/// Decodes an unstructured header value given as raw bytes, unfolding it
/// first. Raw 8-bit text outside encoded-words goes through
/// [`charset::decode_unlabeled`] with `fallback`.
pub fn decode(raw: &[u8], fallback: Option<&'static Encoding>, tld: Option<&[u8]>) -> String {
    decode_as(raw, fallback, None, tld)
}

/// Like [`decode`], with the charset the user chose for this message
/// (`forced`). Raw 8-bit text is decoded with it, and so is an encoded-word
/// whose own label cannot be right (see [`word`]).
pub fn decode_as(
    raw: &[u8],
    fallback: Option<&'static Encoding>,
    forced: Option<&'static Encoding>,
    tld: Option<&[u8]>,
) -> String {
    let mut out = String::new();
    for segment in segments(raw) {
        match segment {
            Segment::Raw(bytes) => out.push_str(&charset::decode_unlabeled(&bytes, forced.or(fallback), tld)),
            Segment::Encoded { charset: label, bytes, written } => match word(&label, &bytes, forced) {
                Some(text) => out.push_str(&text),
                None => out.push_str(&String::from_utf8_lossy(&written)),
            },
        }
    }
    out
}

/// Decodes an encoded-word's bytes in the charset it names. The charset the
/// user chose for the message takes over when the label is unknown, when the
/// bytes are not valid in the named charset, or when the named charset is a
/// Western single-byte one (in which any bytes are valid, and which
/// mislabeled Chinese mail usually declares) and the bytes are valid in the
/// chosen one. Returns `None` when there is no charset to decode with.
fn word(label: &str, bytes: &[u8], forced: Option<&'static Encoding>) -> Option<String> {
    let declared = charset::resolve(label);
    let clean = |e: &'static Encoding| {
        let (text, bad) = e.decode_without_bom_handling(bytes);
        (!bad).then(|| text.into_owned())
    };
    if let Some(f) = forced {
        let takes_over = match declared {
            None => true,
            Some(d) if d == f => false,
            Some(d) => d.is_single_byte() && !bytes.is_ascii() || clean(d).is_none(),
        };
        if takes_over && let Some(text) = clean(f) {
            return Some(text);
        }
    }
    declared.map(|e| charset::decode_with(e, bytes))
}

/// Rewrites a structured header value (such as an address list) so that a
/// parser which decodes encoded-words one by one gets it right. Each run of
/// adjacent encoded-words becomes a single UTF-8 one, and raw 8-bit text
/// becomes UTF-8. The structure is left intact, so a decoded name containing
/// a comma or a quote cannot split an address.
pub fn normalize(raw: &[u8], fallback: Option<&'static Encoding>, tld: Option<&[u8]>) -> String {
    normalize_as(raw, fallback, None, tld)
}

/// Like [`normalize`], with the charset the user chose for this message.
pub fn normalize_as(
    raw: &[u8],
    fallback: Option<&'static Encoding>,
    forced: Option<&'static Encoding>,
    tld: Option<&[u8]>,
) -> String {
    let mut out = String::new();
    for segment in segments(raw) {
        match segment {
            Segment::Raw(bytes) => out.push_str(&charset::decode_unlabeled(&bytes, forced.or(fallback), tld)),
            Segment::Encoded { charset: label, bytes, written } => match word(&label, &bytes, forced) {
                Some(text) => {
                    out.push_str("=?utf-8?b?");
                    out.push_str(&base64(text.as_bytes()));
                    out.push_str("?=");
                }
                None => out.push_str(&String::from_utf8_lossy(&written)),
            },
        }
    }
    out
}

fn segments(raw: &[u8]) -> Vec<Segment> {
    let unfolded = unfold(raw);
    let mut segments: Vec<Segment> = Vec::new();
    let mut rest = unfolded.as_slice();
    while !rest.is_empty() {
        let Some(start) = find(rest, b"=?") else {
            push_raw(&mut segments, rest);
            break;
        };
        match parse_word(&rest[start..]) {
            Some((charset, bytes, len)) => {
                let before = &rest[..start];
                // Whitespace between two encoded-words is not part of the text.
                let joins_previous = matches!(segments.last(), Some(Segment::Encoded { .. }))
                    && before.iter().all(|b| b.is_ascii_whitespace());
                if !joins_previous {
                    push_raw(&mut segments, before);
                }
                let written = rest[start..start + len].to_vec();
                match segments.last_mut() {
                    Some(Segment::Encoded { charset: c, bytes: b, written: w })
                        if joins_previous && c.eq_ignore_ascii_case(&charset) =>
                    {
                        b.extend_from_slice(&bytes);
                        w.extend_from_slice(&written);
                    }
                    _ => segments.push(Segment::Encoded { charset, bytes, written }),
                }
                rest = &rest[start + len..];
            }
            None => {
                push_raw(&mut segments, &rest[..start + 2]);
                rest = &rest[start + 2..];
            }
        }
    }
    segments
}

pub(crate) fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn push_raw(segments: &mut Vec<Segment>, bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    match segments.last_mut() {
        Some(Segment::Raw(prev)) => prev.extend_from_slice(bytes),
        _ => segments.push(Segment::Raw(bytes.to_vec())),
    }
}

/// Removes folding: CRLF (or a bare LF) followed by whitespace.
fn unfold(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        match raw[i] {
            b'\r' if raw.get(i + 1) == Some(&b'\n') => i += 2,
            b'\n' => i += 1,
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    while out.last().is_some_and(|b| b.is_ascii_whitespace()) {
        out.pop();
    }
    // The space after "Subject:" belongs to the syntax, not the value.
    let lead = out.iter().take_while(|b| b.is_ascii_whitespace()).count();
    out.drain(..lead);
    out
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Parses `=?charset[*lang]?B|Q?text?=` at the start of `s`. Returns the
/// charset, the transfer-decoded bytes and the length consumed.
fn parse_word(s: &[u8]) -> Option<(String, Vec<u8>, usize)> {
    let body = s.strip_prefix(b"=?")?;
    let q1 = body.iter().position(|&b| b == b'?')?;
    let charset = std::str::from_utf8(&body[..q1]).ok()?;
    let charset = charset.split('*').next()?.to_owned();
    if charset.is_empty() || charset.bytes().any(|b| b.is_ascii_whitespace()) {
        return None;
    }
    let after = &body[q1 + 1..];
    let (&kind, after) = after.split_first()?;
    let text = after.strip_prefix(b"?")?;
    let end = find(text, b"?=")?;
    let text = &text[..end];
    if text.iter().any(|b| *b == b' ' || *b == b'\t') {
        return None;
    }
    let bytes = match kind.to_ascii_uppercase() {
        b'B' => base64_lenient(text),
        b'Q' => q_decode(text),
        _ => return None,
    };
    // "=?" + charset + "?" + kind + "?" + text + "?="
    Some((charset, bytes, 2 + q1 + 1 + 1 + 1 + end + 2))
}

/// Decodes Base64, skipping characters outside the alphabet and tolerating
/// missing or stray padding.
fn base64_lenient(text: &[u8]) -> Vec<u8> {
    let value = |c: u8| match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    };
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for v in text.iter().filter_map(|&c| value(c)) {
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    out
}

fn q_decode(text: &[u8]) -> Vec<u8> {
    let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        match text[i] {
            b'_' => out.push(b' '),
            b'=' => match (text.get(i + 1).and_then(|&c| hex(c)), text.get(i + 2).and_then(|&c| hex(c))) {
                (Some(h), Some(l)) => {
                    out.push(h << 4 | l);
                    i += 2;
                }
                // A stray "=" stays as written.
                _ => out.push(b'='),
            },
            b => out.push(b),
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(raw: &str) -> String {
        decode(raw.as_bytes(), None, Some(b"cn"))
    }

    fn b64(bytes: &[u8]) -> String {
        base64(bytes)
    }

    #[test]
    fn character_split_across_words_survives() {
        let text = "邮件客户端说明.pdf".as_bytes();
        // Split in the middle of 户 (three UTF-8 bytes).
        let (a, b) = text.split_at(10);
        let raw = format!("=?UTF-8?B?{}?=\r\n =?UTF-8?B?{}?=", b64(a), b64(b));
        assert_eq!(d(&raw), "邮件客户端说明.pdf");
    }

    #[test]
    fn gbk_split_across_words_and_mixed_b_and_q() {
        let (bytes, _, _) = encoding_rs::GBK.encode("中文标题");
        let (a, b) = bytes.split_at(3);
        let q: String = b.iter().map(|x| format!("={x:02X}")).collect();
        assert_eq!(d(&format!("=?gb2312?B?{}?= =?GB2312?Q?{q}?=", b64(a))), "中文标题");
    }

    #[test]
    fn whitespace_dropped_only_between_words() {
        assert_eq!(d("=?utf-8?q?a?= =?utf-8?q?b?= c =?utf-8?q?d?="), "ab c d");
        assert_eq!(d("Re: =?utf-8?b?5L2g5aW9?="), "Re: 你好");
    }

    #[test]
    fn unknown_charset_kept_verbatim() {
        assert_eq!(d("=?x-unknown?q?abc?="), "=?x-unknown?q?abc?=");
    }

    #[test]
    fn lenient_with_padding_and_stray_equals() {
        assert_eq!(d("=?utf-8?b?5L2g5aW9?="), "你好");
        assert_eq!(d("=?utf-8?b?5L2g5aW9=?="), "你好");
        assert_eq!(d("=?utf-8?q?100=?="), "100=");
        assert_eq!(d("=?utf-8*zh?q?ok?="), "ok");
    }

    #[test]
    fn raw_8bit_gbk_header_is_decoded() {
        let (bytes, _, _) = encoding_rs::GBK.encode("没有编码的中文标题，直接用 GBK 字节发出来");
        assert_eq!(decode(&bytes, None, Some(b"cn")), "没有编码的中文标题，直接用 GBK 字节发出来");
    }

    #[test]
    fn normalize_joins_split_words_and_keeps_structure() {
        let text = "张, 伟".as_bytes();
        let (a, b) = text.split_at(2);
        let raw = format!("\"=?UTF-8?B?{}?= =?UTF-8?B?{}?=\" <zw@example.com>, x@example.com", b64(a), b64(b));
        let normalized = normalize(raw.as_bytes(), None, None);
        assert_eq!(normalized, format!("\"=?utf-8?b?{}?=\" <zw@example.com>, x@example.com", b64(text)));
        let (gbk, _, _) = encoding_rs::GBK.encode("王五 <w@example.com>");
        assert_eq!(normalize(&gbk, None, Some(b"cn")), "王五 <w@example.com>");
    }

    #[test]
    fn non_encoded_words_stay_literal() {
        assert_eq!(d("a =? b ?= c"), "a =? b ?= c");
        assert_eq!(d("=?utf-8?x?abc?="), "=?utf-8?x?abc?=");
    }
}
