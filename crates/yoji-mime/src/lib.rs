//! Mail parsing. mail-parser handles the MIME structure, and headers and
//! attachment names are decoded here on top of it, because mail-parser
//! decodes split encoded-words and RFC 2231 continuations piece by piece and
//! turns raw 8-bit headers into U+FFFD.

pub mod auth;
pub mod charset;
pub mod headers;
pub mod ics;
pub mod list;
pub mod mbox;
pub mod params;
pub mod rfc2047;

use std::panic::{self, AssertUnwindSafe};

use encoding_rs::Encoding;
use mail_parser::{HeaderName, MessageParser, MimeHeaders, PartType};

pub use auth::{org_domain, reply_elsewhere, sender_checked, sender_verified};
pub use headers::{Address, Headers, header_values, parse_headers, receipt_to};
use headers::{find as find_header, raw_value};
pub use list::{Unsubscribe, unsubscribe};

#[derive(Debug, Clone, Default)]
pub struct Attachment {
    pub name: Option<String>,
    pub content_type: String,
    pub size: usize,
    /// Whether this is an image the HTML references by its Content-ID rather
    /// than a file the sender attached.
    pub inline: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Parsed {
    pub headers: Headers,
    pub text: Option<String>,
    pub html: Option<String>,
    pub attachments: Vec<Attachment>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ParseError {
    Invalid,
    /// mail-parser has panicked on malformed input before.
    Panicked,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            ParseError::Invalid => "not a message",
            ParseError::Panicked => "the MIME parser panicked",
        })
    }
}

impl std::error::Error for ParseError {}

impl Parsed {
    /// Returns the start of the text for the message list, with quoted lines
    /// and whitespace runs dropped, at most `max_chars` characters.
    pub fn snippet(&self, max_chars: usize) -> String {
        let Some(text) = &self.text else { return String::new() };
        let mut out = String::new();
        let mut count = 0;
        'lines: for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('>') {
                continue;
            }
            // The signature, or the start of a forwarded or quoted message.
            if line == "--" || line.starts_with("-----") || line.starts_with("———") {
                break;
            }
            for word in line.split_whitespace() {
                if !out.is_empty() {
                    out.push(' ');
                    count += 1;
                }
                for c in word.chars() {
                    if count >= max_chars {
                        break 'lines;
                    }
                    out.push(c);
                    count += 1;
                }
            }
        }
        out.truncate(out.trim_end().len());
        out
    }
}

/// Options that guide charset detection.
#[derive(Debug, Clone, Copy, Default)]
pub struct Hints<'a> {
    /// Detection hint such as `b"cn"`, from the UI locale.
    pub tld: Option<&'a [u8]>,
    /// The charset the user chose for this message, overriding what the
    /// message declares. Text parts are decoded with it, and so are headers
    /// that do not credibly declare their own. An unknown label counts as
    /// none.
    pub charset: Option<&'a str>,
}

impl<'a> Hints<'a> {
    /// Returns hints for Chinese mail, with the charset chosen for the
    /// message, if any.
    pub fn cn(charset: Option<&'a str>) -> Hints<'a> {
        Hints { tld: Some(b"cn"), charset }
    }
}

pub fn parse(raw: &[u8], hints: Hints<'_>) -> Result<Parsed, ParseError> {
    let parsed = panic::catch_unwind(AssertUnwindSafe(|| parse_inner(raw, hints)));
    parsed.map_err(|_| ParseError::Panicked)?.ok_or(ParseError::Invalid)
}

fn parse_inner(raw: &[u8], hints: Hints<'_>) -> Option<Parsed> {
    let message = MessageParser::default().parse(raw)?;
    let raw = message.raw_message();
    let tld = hints.tld;

    // The top-level charset is the best guess for raw 8-bit header bytes.
    let fallback: Option<&'static Encoding> =
        message.content_type().and_then(|ct| ct.attribute("charset")).and_then(charset::resolve);

    let forced = hints.charset.and_then(charset::resolve);
    let parsed_headers = headers::headers_of(&message, tld, forced);

    let attachments = message
        .attachments()
        .map(|part| {
            let disposition = find_header(&part.headers, &HeaderName::ContentDisposition).map(|h| raw_value(raw, h));
            let content_type = find_header(&part.headers, &HeaderName::ContentType).map(|h| raw_value(raw, h));
            Attachment {
                name: params::filename(disposition, content_type, forced.or(fallback), tld)
                    .or_else(|| part.attachment_name().map(str::to_owned)),
                content_type: part
                    .content_type()
                    .map(|ct| match ct.subtype() {
                        Some(sub) => format!("{}/{}", ct.ctype(), sub),
                        None => ct.ctype().to_owned(),
                    })
                    .unwrap_or_default()
                    .to_ascii_lowercase(),
                size: part.len(),
                inline: part.content_id().is_some()
                    && !part.content_disposition().is_some_and(|d| d.ctype().eq_ignore_ascii_case("attachment")),
            }
        })
        .collect();

    if let Some(encoding) = forced {
        // Decode the text again from its bytes, ignoring the part's charset.
        let body = |ids: &[u32]| {
            let part = message.parts.get(*ids.first()? as usize)?;
            let bytes = raw.get(part.offset_body as usize..part.offset_end as usize)?;
            let bytes = match part.encoding {
                mail_parser::Encoding::Base64 => mail_parser::decoders::base64::base64_decode(bytes)?,
                mail_parser::Encoding::QuotedPrintable => {
                    mail_parser::decoders::quoted_printable::quoted_printable_decode(bytes)?
                }
                mail_parser::Encoding::None => bytes.to_vec(),
            };
            Some((charset::decode_with(encoding, &bytes), matches!(part.body, PartType::Html(_))))
        };
        let text = match body(&message.text_body) {
            Some((html, true)) => Some(mail_parser::decoders::html::html_to_text(&html)),
            Some((text, false)) => Some(text),
            None => message.body_text(0).map(|s| s.into_owned()),
        };
        let html = body(&message.html_body).filter(|(_, is_html)| *is_html).map(|(html, _)| html);
        return Some(Parsed { headers: parsed_headers, text, html, attachments });
    }

    Some(Parsed {
        headers: parsed_headers,
        text: message.body_text(0).map(|s| s.into_owned()),
        // mail-parser converts a text part to HTML when asked for HTML. Only
        // a real text/html part counts here.
        html: message
            .html_part(0)
            .filter(|p| p.content_type().and_then(|ct| ct.subtype()).is_some_and(|s| s.eq_ignore_ascii_case("html")))
            .and_then(|_| message.body_html(0))
            .map(|s| s.into_owned()),
        attachments,
    })
}

/// Returns the iCalendar data a message carries (an invitation, a reply to
/// one, a cancellation): its first text/calendar part, or else an .ics file.
pub fn calendar(raw: &[u8]) -> Option<String> {
    panic::catch_unwind(AssertUnwindSafe(|| {
        let message = MessageParser::default().parse(raw)?;
        let typed = |p: &&mail_parser::MessagePart<'_>, ctype: &str, sub: &str| {
            p.content_type().is_some_and(|ct| {
                ct.ctype().eq_ignore_ascii_case(ctype) && ct.subtype().is_some_and(|s| s.eq_ignore_ascii_case(sub))
            })
        };
        let part = message.parts.iter().find(|p| typed(p, "text", "calendar")).or_else(|| {
            message.parts.iter().find(|p| {
                !matches!(p.body, PartType::Multipart(_) | PartType::Message(_))
                    && (typed(p, "application", "ics")
                        || p.attachment_name().is_some_and(|n| n.to_ascii_lowercase().ends_with(".ics")))
            })
        })?;
        let text = String::from_utf8_lossy(part.contents()).into_owned();
        text.to_ascii_uppercase().contains("BEGIN:VCALENDAR").then_some(text)
    }))
    .ok()
    .flatten()
}

/// Returns the decoded contents of attachment `index`, in the order of
/// [`Parsed::attachments`].
pub fn attachment_data(raw: &[u8], index: usize) -> Option<Vec<u8>> {
    panic::catch_unwind(AssertUnwindSafe(|| {
        let message = MessageParser::default().parse(raw)?;
        message.attachments().nth(index).map(|part| part.contents().to_vec())
    }))
    .ok()
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_invitation_calendar() {
        let raw = b"From: z@example.com\r\nTo: l@163.com\r\nSubject: =?UTF-8?B?6YKA6K+3?=\r\nMIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=\"m\"\r\n\r\n--m\r\nContent-Type: multipart/alternative; boundary=\"a\"\r\n\r\n\
--a\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nCome.\r\n--a\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>Come.</p>\r\n\
--a\r\nContent-Type: text/calendar; charset=utf-8; method=REQUEST\r\nContent-Transfer-Encoding: base64\r\n\r\n\
QkVHSU46VkNBTEVOREFSDQpNRVRIT0Q6UkVRVUVTVA0KQkVHSU46VkVWRU5UDQpVSUQ6eA0KU1VNTUFSWTrkvJoNCkVORDpWRVZFTlQNCkVORDpWQ0FMRU5EQVINCg==\r\n\
--a--\r\n--m\r\nContent-Type: application/ics; name=\"invite.ics\"\r\nContent-Disposition: attachment; filename=\"invite.ics\"\r\n\r\n\
BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nEND:VCALENDAR\r\n--m--\r\n";
        let cal = calendar(raw).unwrap();
        assert!(cal.contains("SUMMARY:会"), "the text/calendar part first: {cal}");
        let parsed = parse(raw, Hints::default()).unwrap();
        let types: Vec<&str> = parsed.attachments.iter().map(|a| a.content_type.as_str()).collect();
        assert_eq!(types, ["text/calendar", "application/ics"]);
        assert!(calendar(b"From: a@b.com\r\nSubject: x\r\n\r\nBEGIN:VCALENDAR\r\n").is_none());
    }
    #[test]
    fn decodes_subject_and_attachment_name_from_raw_headers() {
        let raw = b"From: =?utf-8?b?5byg5LyfIA==?= <zw@example.com>\r\n\
Subject: =?UTF-8?B?5Lit5paH5qCH?=\r\n =?UTF-8?B?6aKY?=\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=b\r\n\
\r\n\
--b\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
\r\n\
hello\r\n\
--b\r\n\
Content-Type: application/epub+zip;\r\n name*0*=utf-8''%E7%94%A8%E6%88%B7%E6%89%8B%E5;\r\n name*1*=%86%8C.epub\r\n\
Content-Disposition: attachment;\r\n filename*0*=utf-8''%E7%94%A8%E6%88%B7%E6%89%8B%E5;\r\n filename*1*=%86%8C.epub\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
aGk=\r\n\
--b--\r\n";
        let parsed = parse(raw, Hints::cn(None)).unwrap();
        assert_eq!(parsed.headers.subject.as_deref(), Some("中文标题"));
        assert_eq!(parsed.headers.from.as_ref().map(|a| a.addr.as_str()), Some("zw@example.com"));
        assert_eq!(parsed.headers.from.as_ref().and_then(|a| a.name.as_deref()), Some("张伟"));
        assert_eq!(parsed.text.as_deref().map(str::trim), Some("hello"));
        assert_eq!(parsed.attachments.len(), 1);
        assert_eq!(parsed.attachments[0].name.as_deref(), Some("用户手册.epub"));
        assert_eq!(parsed.attachments[0].content_type, "application/epub+zip");
        assert!(!parsed.attachments[0].inline);
        assert_eq!(attachment_data(raw, 0).as_deref(), Some(&b"hi"[..]));
        assert_eq!(attachment_data(raw, 1), None);
    }

    #[test]
    fn snippet_skips_quotes_and_stops_at_signature() {
        let parsed = Parsed {
            text: Some("你好，\n\n> 之前写的\n明天   开会。\n-- \n签名".into()),
            ..Default::default()
        };
        assert_eq!(parsed.snippet(100), "你好， 明天 开会。");
        assert_eq!(parsed.snippet(4), "你好，");
    }

    #[test]
    fn text_only_message_has_no_html() {
        let parsed = parse(b"Content-Type: text/plain; charset=utf-8\r\n\r\n<b>x</b>\r\n", Hints::default()).unwrap();
        assert_eq!(parsed.html, None);
        assert_eq!(parsed.text.as_deref().map(str::trim), Some("<b>x</b>"));
    }

    #[test]
    fn forced_charset_rereads_text_and_wrong_headers() {
        let gbk = |s: &str| encoding_rs::GBK.encode(s).0.into_owned();
        let b64 = |b: &[u8]| {
            const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            let mut out = String::new();
            for c in b.chunks(3) {
                let n = u32::from(c[0]) << 16
                    | u32::from(*c.get(1).unwrap_or(&0)) << 8
                    | u32::from(*c.get(2).unwrap_or(&0));
                for i in 0..4 {
                    out.push(if i <= c.len() { T[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
                }
            }
            out
        };
        // Everything is GBK, but the body and the subject's encoded-word
        // claim iso-8859-1. The sender's name really is UTF-8.
        let mut raw = format!(
            "From: =?utf-8?b?{}?= <zw@example.com>\r\nSubject: =?iso-8859-1?B?{}?=\r\nMIME-Version: 1.0\r\n\
Content-Type: multipart/alternative; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain; charset=iso-8859-1\r\n\
Content-Transfer-Encoding: base64\r\n\r\n{}\r\n--b\r\nContent-Type: text/html; charset=iso-8859-1\r\n\r\n<p>",
            b64("张伟".as_bytes()),
            b64(&gbk("会议通知")),
            b64(&gbk("明天开会")),
        )
        .into_bytes();
        raw.extend_from_slice(&gbk("明天<b>开会</b>"));
        raw.extend_from_slice(b"</p>\r\n--b--\r\n");

        let wrong = parse(&raw, Hints::default()).unwrap();
        assert_ne!(wrong.headers.subject.as_deref(), Some("会议通知"));
        assert!(!wrong.text.unwrap().contains("明天开会"));

        let right = parse(&raw, Hints { tld: None, charset: Some("gbk") }).unwrap();
        assert_eq!(right.headers.subject.as_deref(), Some("会议通知"));
        assert_eq!(
            right.headers.from.as_ref().and_then(|a| a.name.as_deref()),
            Some("张伟"),
            "a label that holds stays"
        );
        assert_eq!(right.text.as_deref().map(str::trim), Some("明天开会"));
        assert_eq!(right.html.as_deref().map(str::trim), Some("<p>明天<b>开会</b></p>"));
        assert_eq!(right.headers.key, wrong.headers.key, "the same message");
        // An unknown label changes nothing.
        let unknown = parse(&raw, Hints { tld: None, charset: Some("klingon") }).unwrap();
        assert_eq!(unknown.headers.subject, parse(&raw, Hints::default()).unwrap().headers.subject);
    }

    #[test]
    fn raw_gbk_subject_uses_top_level_charset() {
        let (subject, _, _) = encoding_rs::GBK.encode("会议通知");
        let mut raw = b"Subject: ".to_vec();
        raw.extend_from_slice(&subject);
        raw.extend_from_slice(b"\r\nContent-Type: text/plain; charset=gb2312\r\n\r\nbody\r\n");
        assert_eq!(parse(&raw, Hints::default()).unwrap().headers.subject.as_deref(), Some("会议通知"));
    }
}
