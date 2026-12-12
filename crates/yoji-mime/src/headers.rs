//! Headers stored for every message, parsed from a header block
//! (`BODY.PEEK[HEADER]`) or a whole message.

use encoding_rs::Encoding;
use mail_parser::{Header, HeaderName, Message, MessageParser};
use sha2::{Digest, Sha256};

use crate::{charset, rfc2047};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Address {
    pub name: Option<String>,
    pub addr: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Headers {
    /// Identifies the message across mailboxes. See [`message_key`].
    pub key: [u8; 16],
    /// Message-ID without angle brackets.
    pub message_id: Option<String>,
    /// In-Reply-To, then References, without angle brackets or repeats.
    pub references: Vec<String>,
    pub in_reply_to: Option<String>,
    /// The References header alone, oldest first, as a reply extends it.
    pub thread: Vec<String>,
    pub date: Option<i64>,
    pub from: Option<Address>,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    /// Present only in drafts.
    pub bcc: Vec<Address>,
    pub reply_to: Vec<Address>,
    pub subject: Option<String>,
}

/// Returns the header's value exactly as it is in the message, including
/// folding.
pub(crate) fn raw_value<'a>(raw: &'a [u8], header: &Header<'_>) -> &'a [u8] {
    raw.get(header.offset_start as usize..header.offset_end as usize).unwrap_or_default()
}

pub(crate) fn find<'h, 'x>(headers: &'h [Header<'x>], name: &HeaderName<'_>) -> Option<&'h Header<'x>> {
    headers.iter().find(|h| &h.name == name)
}

/// Returns a stable id for a message: a hash of the raw bytes of its
/// Message-ID, Date, From and Subject. Raw bytes are used so that improved
/// decoding does not change the id later. Several fields are used because
/// Message-IDs are not always unique. With neither a Message-ID nor a Date,
/// the whole header block is hashed as well.
pub fn message_key(raw: &[u8], headers: &[Header<'_>]) -> [u8; 16] {
    let field = |name: HeaderName<'_>| find(headers, &name).map(|h| unfold_trim(raw_value(raw, h)));
    let message_id = field(HeaderName::MessageId);
    let date = field(HeaderName::Date);
    let mut hash = Sha256::new();
    for (tag, value) in [
        (&b"message-id"[..], &message_id),
        (b"date", &date),
        (b"from", &field(HeaderName::From)),
        (b"subject", &field(HeaderName::Subject)),
    ] {
        hash.update(tag);
        match value {
            Some(v) => {
                hash.update(b"=");
                hash.update((v.len() as u64).to_le_bytes());
                hash.update(v);
            }
            None => hash.update(b"-"),
        }
    }
    if message_id.is_none() && date.is_none() {
        let end = headers.iter().map(|h| h.offset_end as usize).max().unwrap_or(0).min(raw.len());
        hash.update(b"block");
        hash.update(&raw[..end]);
    }
    let digest = hash.finalize();
    let mut key = [0; 16];
    key.copy_from_slice(&digest[..16]);
    key
}

fn unfold_trim(value: &[u8]) -> Vec<u8> {
    let unfolded: Vec<u8> = value.iter().copied().filter(|&b| b != b'\r' && b != b'\n').collect();
    let start = unfolded.iter().position(|b| !b.is_ascii_whitespace()).unwrap_or(unfolded.len());
    let end = unfolded.iter().rposition(|b| !b.is_ascii_whitespace()).map_or(start, |e| e + 1);
    unfolded[start..end].to_vec()
}

/// Returns every value of the header `name` (case-insensitive), raw with
/// its folding, top first. The top one was added last.
pub fn header_values(raw: &[u8], name: &str) -> Vec<Vec<u8>> {
    std::panic::catch_unwind(|| {
        let Some(message) = MessageParser::default().parse_headers(raw) else { return vec![] };
        let raw = message.raw_message();
        message
            .headers()
            .iter()
            .filter(|h| h.name.as_str().eq_ignore_ascii_case(name))
            .map(|h| raw_value(raw, h).to_vec())
            .collect()
    })
    .unwrap_or_default()
}

/// Returns the address requesting a read receipt
/// (Disposition-Notification-To, RFC 8098), from a header block or a whole
/// message.
pub fn receipt_to(raw: &[u8]) -> Option<Address> {
    let value = header_values(raw, "Disposition-Notification-To").into_iter().next()?;
    // Parse it like a To header, including names in encoded words.
    let mut block = b"To:".to_vec();
    block.extend_from_slice(&value);
    block.extend_from_slice(b"\r\n\r\n");
    parse_headers(&block, None)?.to.into_iter().next().filter(|a| a.addr.contains('@'))
}

/// Parses a header block, or a whole message, for its headers.
pub fn parse_headers(raw: &[u8], tld: Option<&[u8]>) -> Option<Headers> {
    std::panic::catch_unwind(|| {
        let message = MessageParser::default().parse_headers(raw)?;
        Some(headers_of(&message, tld, None))
    })
    .ok()
    .flatten()
}

/// `forced` is the charset the user chose for this message.
pub(crate) fn headers_of(message: &Message<'_>, tld: Option<&[u8]>, forced: Option<&'static Encoding>) -> Headers {
    let raw = message.raw_message();
    let headers = message.headers();
    // The top-level charset is the best guess for raw 8-bit header bytes.
    let fallback: Option<&'static Encoding> = mail_parser::MimeHeaders::content_type(message)
        .and_then(|ct| ct.attribute("charset"))
        .and_then(charset::resolve);

    let ids = |value: &mail_parser::HeaderValue<'_>| -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for id in value.as_text_list().unwrap_or_default() {
            let id = id.trim().trim_start_matches('<').trim_end_matches('>');
            if !id.is_empty() && !out.iter().any(|r| r == id) {
                out.push(id.to_owned());
            }
        }
        out
    };
    let in_reply_to = ids(message.in_reply_to()).into_iter().next();
    let thread = ids(message.references());
    let mut references: Vec<String> = in_reply_to.iter().cloned().collect();
    for id in &thread {
        if !references.contains(id) {
            references.push(id.clone());
        }
    }
    let message_id = message
        .message_id()
        .map(|id| id.trim().trim_start_matches('<').trim_end_matches('>').to_owned())
        .filter(|id| !id.is_empty());

    let addresses = Addresses::of(message, raw, headers, fallback, forced, tld);
    Headers {
        key: message_key(raw, headers),
        message_id,
        references,
        in_reply_to,
        thread,
        // mail-parser turns an unparsable date into the epoch.
        date: message.date().map(|d| d.to_timestamp()).filter(|&t| t > 86_400),
        from: addresses.from.into_iter().next(),
        to: addresses.to,
        cc: addresses.cc,
        bcc: addresses.bcc,
        reply_to: addresses.reply_to,
        // Folding leaves runs of whitespace that were never intended.
        subject: find(headers, &HeaderName::Subject)
            .map(|h| collapse_ascii_whitespace(&rfc2047::decode_as(raw_value(raw, h), fallback, forced, tld))),
    }
}

/// Collapses runs of ASCII whitespace (including tabs and newlines) into one
/// space and trims. Other spaces, like U+200A, are the sender's choice.
fn collapse_ascii_whitespace(s: &str) -> String {
    s.split(|c: char| c.is_ascii_whitespace()).filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ")
}

#[derive(Default)]
struct Addresses {
    from: Vec<Address>,
    to: Vec<Address>,
    cc: Vec<Address>,
    bcc: Vec<Address>,
    reply_to: Vec<Address>,
}

impl Addresses {
    /// Extracts the address headers. mail-parser decodes each encoded-word
    /// of a display name separately and turns raw 8-bit names into U+FFFD.
    /// A value with either is normalized and parsed again.
    fn of(
        message: &Message<'_>,
        raw: &[u8],
        headers: &[Header<'_>],
        fallback: Option<&'static Encoding>,
        forced: Option<&'static Encoding>,
        tld: Option<&[u8]>,
    ) -> Addresses {
        let names = [HeaderName::From, HeaderName::To, HeaderName::Cc, HeaderName::Bcc, HeaderName::ReplyTo];
        let needs_help = names.iter().any(|name| {
            find(headers, name).is_some_and(|h| {
                let v = raw_value(raw, h);
                std::str::from_utf8(v).is_err() || v.windows(2).any(|w| w == b"=?")
            })
        });
        if !needs_help {
            return Addresses {
                from: list(message.from()),
                to: list(message.to()),
                cc: list(message.cc()),
                bcc: list(message.bcc()),
                reply_to: list(message.reply_to()),
            };
        }
        let mut block = String::new();
        for name in &names {
            if let Some(h) = find(headers, name) {
                block.push_str(name.as_str());
                block.push_str(": ");
                block.push_str(&rfc2047::normalize_as(raw_value(raw, h), fallback, forced, tld));
                block.push_str("\r\n");
            }
        }
        block.push_str("\r\n");
        let Some(again) = MessageParser::default().parse_headers(block.as_bytes()) else {
            return Addresses::default();
        };
        Addresses {
            from: list(again.from()),
            to: list(again.to()),
            cc: list(again.cc()),
            bcc: list(again.bcc()),
            reply_to: list(again.reply_to()),
        }
    }
}

fn list(address: Option<&mail_parser::Address<'_>>) -> Vec<Address> {
    let Some(address) = address else { return vec![] };
    address
        .iter()
        .filter_map(|a| {
            let addr = a.address().map(str::trim).unwrap_or_default();
            let name = a.name().map(str::trim).filter(|n| !n.is_empty() && *n != addr).map(str::to_owned);
            // `"Name" <>` occurs in practice. The name is still worth showing.
            (!addr.is_empty() || name.is_some()).then(|| Address { name, addr: addr.to_owned() })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b64(s: &[u8]) -> String {
        crate::rfc2047::base64(s)
    }

    #[test]
    fn parses_receipt_requester() {
        let raw = b"From: boss@example.com\r\nDisposition-Notification-To: =?UTF-8?B?6ICB5p2/?=\r\n <boss@example.com>\r\n\r\n";
        let who = receipt_to(raw).unwrap();
        assert_eq!((who.name.as_deref(), who.addr.as_str()), (Some("老板"), "boss@example.com"));
        assert_eq!(receipt_to(b"From: a@b.c\r\n\r\n"), None);
        assert_eq!(receipt_to(b"Disposition-Notification-To: nobody\r\n\r\n"), None);
    }

    #[test]
    fn parses_imap_header_block() {
        let raw = b"Message-ID: <abc@mail.example.com>\r\n\
Date: Sat, 17 Oct 2026 09:30:00 +0800\r\n\
From: =?UTF-8?B?5byg5LyfIA==?= <zw@example.com>\r\n\
To: a@example.com, \"B\" <b@example.com>\r\n\
In-Reply-To: <parent@example.com>\r\n\
References: <root@example.com>\r\n <parent@example.com>\r\n\
Subject: =?gb2312?B?u+HS6c2o1qo=?=\r\n\
\r\n";
        let h = parse_headers(raw, Some(b"cn")).unwrap();
        assert_eq!(h.message_id.as_deref(), Some("abc@mail.example.com"));
        assert_eq!(h.references, ["parent@example.com", "root@example.com"]);
        assert_eq!(h.date, Some(1_792_200_600));
        assert_eq!(h.from, Some(Address { name: Some("张伟".into()), addr: "zw@example.com".into() }));
        assert_eq!(h.to.len(), 2);
        assert_eq!(h.to[1].name.as_deref(), Some("B"));
        assert_eq!(h.subject.as_deref(), Some("会议通知"));
    }

    #[test]
    fn decodes_split_and_raw_gbk_names() {
        let name = "诸葛孔明".as_bytes();
        let (a, b) = name.split_at(10);
        let mut raw =
            format!("From: =?UTF-8?B?{}?=\r\n =?UTF-8?B?{}?= <d@example.com>\r\nCc: ", b64(a), b64(b)).into_bytes();
        let (gbk, _, _) = encoding_rs::GBK.encode("\"李四，财务部\" <ls@example.com>");
        raw.extend_from_slice(&gbk);
        raw.extend_from_slice(b"\r\nContent-Type: text/plain; charset=gbk\r\n\r\n");
        let h = parse_headers(&raw, None).unwrap();
        assert_eq!(h.from.unwrap().name.as_deref(), Some("诸葛孔明"));
        assert_eq!(h.cc, [Address { name: Some("李四，财务部".into()), addr: "ls@example.com".into() }]);
    }

    #[test]
    fn key_depends_only_on_identity_fields() {
        let a = b"Message-ID: <x@y>\r\nDate: Sat, 17 Oct 2026 09:30:00 +0800\r\nSubject: hi\r\nX-Folder: INBOX\r\n\r\n";
        let b =
            b"X-CM-Extra: 1\r\nMessage-ID:\r\n <x@y>\r\nDate: Sat, 17 Oct 2026 09:30:00 +0800\r\nSubject: hi\r\n\r\n";
        let c = b"Message-ID: <x@y>\r\nDate: Sat, 17 Oct 2026 09:30:00 +0800\r\nSubject: hi again\r\n\r\n";
        let key = |raw: &[u8]| parse_headers(raw, None).unwrap().key;
        assert_eq!(key(a), key(b));
        assert_ne!(key(a), key(c));
        // Without Message-ID and Date the whole block counts.
        assert_ne!(key(b"Subject: hi\r\nX-A: 1\r\n\r\n"), key(b"Subject: hi\r\nX-A: 2\r\n\r\n"));
    }

    #[test]
    fn keeps_name_with_empty_address() {
        let h = parse_headers(b"From: \"Zhang Wei\" <>\r\nSubject: a,\r\n   b\r\n\r\n", None).unwrap();
        assert_eq!(h.from, Some(Address { name: Some("Zhang Wei".into()), addr: String::new() }));
        assert_eq!(h.subject.as_deref(), Some("a, b"));
    }

    #[test]
    fn invalid_date_is_none() {
        let h = parse_headers(b"Date: yesterday-ish\r\nSubject: x\r\n\r\n", None).unwrap();
        assert_eq!(h.date, None);
    }
}
