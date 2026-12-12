//! Charset labels and text decoding, following Thunderbird's rules.

use encoding_rs::{Encoding, UTF_8};

/// Resolves a MIME charset label. WHATWG labels come first, so gb2312, gbk
/// and x-gbk all get the full GB18030 decoder. Aliases that mail clients have
/// met in the wild come next. `None` means missing or unknown.
pub fn resolve(label: &str) -> Option<&'static Encoding> {
    let label = label.trim().trim_matches('"').trim().to_ascii_lowercase();
    if label.is_empty() || label == "0" {
        return None;
    }
    if let Some(encoding) = Encoding::for_label(label.as_bytes()) {
        // WHATWG maps HZ-GB-2312 and ISO-2022-CN/KR to "replacement", which
        // decodes everything to U+FFFD. Unknown is more useful.
        return (encoding != encoding_rs::REPLACEMENT).then_some(encoding);
    }
    let alias = match label.as_str() {
        "cp936" | "ms936" | "windows-936" | "euc_cn" | "euccn" => "gbk",
        "cp950" | "ms950" | "zh_tw-big5" | "big5_hkscs" | "big5hkscs" => "big5",
        "cp932" | "ms932" => "shift_jis",
        "iso2022jp" | "iso-2022-jp-2" => "iso-2022-jp",
        "cp949" | "ms949" => "euc-kr",
        "cp1252" => "windows-1252",
        "us_ascii" => "us-ascii",
        _ => return None,
    };
    Encoding::for_label(alias.as_bytes())
}

/// Origin of a decoded text's encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Declared,
    /// Declared as a legacy encoding, but the bytes are clearly UTF-8.
    Utf8Override,
    Detected,
}

/// Decodes a text body. `declared` is the part's charset parameter and
/// `tld` a hint for detection such as `b"cn"` (from the sender's domain or
/// the UI locale).
pub fn decode_text(bytes: &[u8], declared: Option<&str>, tld: Option<&[u8]>) -> (String, &'static Encoding, Source) {
    match declared.and_then(resolve) {
        Some(encoding) if encoding == UTF_8 => match std::str::from_utf8(bytes) {
            Ok(text) => (text.to_owned(), UTF_8, Source::Declared),
            Err(_) => {
                let (text, encoding) = detect_and_decode(bytes, tld);
                (text, encoding, Source::Detected)
            }
        },
        Some(encoding) if is_legacy(encoding) && looks_like_utf8(bytes) => {
            (String::from_utf8_lossy(bytes).into_owned(), UTF_8, Source::Utf8Override)
        }
        Some(encoding) => (decode_with(encoding, bytes), encoding, Source::Declared),
        None => {
            let (text, encoding) = detect_and_decode(bytes, tld);
            (text, encoding, Source::Detected)
        }
    }
}

/// Decodes bytes with no charset information at all. Tries strict UTF-8,
/// then `fallback` (typically the message's Content-Type charset), then
/// detection, which with a `cn` hint picks GB18030 for Chinese mail.
pub fn decode_unlabeled(bytes: &[u8], fallback: Option<&'static Encoding>, tld: Option<&[u8]>) -> String {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.to_owned();
    }
    if let Some(encoding) = fallback.filter(|e| *e != UTF_8) {
        let (text, had_errors) = encoding.decode_without_bom_handling(bytes);
        if !had_errors {
            return text.into_owned();
        }
    }
    detect_and_decode(bytes, tld).0
}

pub fn decode_with(encoding: &'static Encoding, bytes: &[u8]) -> String {
    encoding.decode_without_bom_handling(bytes).0.into_owned()
}

fn detect_and_decode(bytes: &[u8], tld: Option<&[u8]>) -> (String, &'static Encoding) {
    let mut detector = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Allow);
    // Thunderbird looks at the first 8 KB. More only slows detection down.
    let sample = &bytes[..bytes.len().min(8192)];
    detector.feed(sample, sample.len() == bytes.len());
    let encoding = detector.guess(tld, chardetng::Utf8Detection::Allow);
    (decode_with(encoding, bytes), encoding)
}

/// Returns whether the encoding is single-byte or CJK multibyte, which a
/// UTF-8 byte stream can pass through without decode errors.
fn is_legacy(encoding: &'static Encoding) -> bool {
    encoding != UTF_8 && encoding != encoding_rs::UTF_16LE && encoding != encoding_rs::UTF_16BE
}

/// Returns whether the bytes are valid UTF-8 with enough multibyte
/// sequences that they are unlikely to be a legacy encoding by accident.
fn looks_like_utf8(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes).is_ok() && bytes.iter().filter(|&&b| b >= 0xC0).count() >= 8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gb2312_and_gbk_resolve_to_gb18030() {
        for label in ["gb2312", "GB2312", "\"gbk\"", "x-gbk", "cp936", "euc_cn"] {
            assert_eq!(resolve(label).map(|e| e.name()), Some("GBK"), "{label}");
        }
        // The GBK decoder in encoding_rs is the full GB18030 decoder. A
        // four-byte GB18030 sequence decodes instead of becoming U+FFFD.
        let euro_4byte = [0x81, 0x30, 0x81, 0x30];
        assert_eq!(decode_with(resolve("gb2312").unwrap(), &euro_4byte), "\u{80}");
    }

    #[test]
    fn missing_and_replacement_labels_are_unknown() {
        assert_eq!(resolve(""), None);
        assert_eq!(resolve("0"), None);
        assert_eq!(resolve("hz-gb-2312"), None);
        assert_eq!(resolve("no-such-charset"), None);
    }

    #[test]
    fn mislabeled_utf8_is_read_as_utf8() {
        let text = "这封邮件标成了 GBK，其实是 UTF-8 编码的中文内容";
        let (decoded, encoding, source) = decode_text(text.as_bytes(), Some("gbk"), Some(b"cn"));
        assert_eq!((decoded.as_str(), encoding, source), (text, UTF_8, Source::Utf8Override));
    }

    #[test]
    fn detects_unlabeled_gbk_with_cn_hint() {
        let (bytes, _, _) = encoding_rs::GBK.encode("您好，这是一封没有声明编码的中文邮件，测试检测是否可靠。");
        let (decoded, encoding, source) = decode_text(&bytes, None, Some(b"cn"));
        assert_eq!(decoded, "您好，这是一封没有声明编码的中文邮件，测试检测是否可靠。");
        assert_eq!((encoding.name(), source), ("GBK", Source::Detected));
    }
}
