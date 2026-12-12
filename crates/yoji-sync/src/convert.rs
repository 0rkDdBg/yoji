//! Conversion from server responses to store records.

use sha2::{Digest, Sha256};
use yoji_imap::Fetch;
use yoji_store::{Addr, Flags, Header, IngestItem, Outgoing, ServerFlags};

/// Top-level domain hint for charset detection. yoji is mostly used for
/// Chinese mail.
pub const TLD: &[u8] = b"cn";

/// Fallback item lists for when a header FETCH with the full list gets
/// nothing back. 163 replies OK with no data for some messages, probably
/// because of BODYSTRUCTURE. The last list is enough to list the message by
/// date and size. Header FETCHes never ask for ENVELOPE, because one
/// malformed envelope can stop a whole folder from syncing.
pub const LIGHTER_ITEMS: &[&str] =
    &["(UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[HEADER])", "(UID FLAGS INTERNALDATE RFC822.SIZE)"];

pub const HEADER_ITEMS: &str = "(UID FLAGS INTERNALDATE RFC822.SIZE BODYSTRUCTURE BODY.PEEK[HEADER])";

pub fn flags(names: &[String]) -> (Flags, Vec<String>) {
    let mut flags = Flags::NONE;
    let mut keywords = Vec::new();
    for name in names {
        match Flags::from_imap(name) {
            Some(f) => flags = flags.union(f),
            None if name.eq_ignore_ascii_case("\\Recent") => {}
            None => keywords.push(name.clone()),
        }
    }
    (flags, keywords)
}

pub fn server_flags(f: &Fetch) -> Option<ServerFlags> {
    let (flags, keywords) = flags(f.flags.as_deref()?);
    Some(ServerFlags { uid: f.uid?, flags, keywords })
}

fn addr(a: &yoji_mime::Address) -> Addr {
    Addr { name: a.name.clone(), addr: a.addr.clone() }
}

fn header(h: yoji_mime::Headers, raw_headers: Vec<u8>) -> Header {
    Header {
        key: h.key.to_vec(),
        msgid: h.message_id,
        references: h.references,
        date: h.date,
        from_name: h.from.as_ref().and_then(|a| a.name.clone()),
        from_addr: h.from.as_ref().map(|a| a.addr.clone()).filter(|a| !a.is_empty()),
        to: h.to.iter().map(addr).collect(),
        cc: h.cc.iter().map(addr).collect(),
        subject: h.subject,
        raw_headers,
    }
}

/// Converts a message written in yoji into the store's form, keyed the same
/// way as its server copy will be once synced.
pub fn outgoing(raw: Vec<u8>) -> Outgoing {
    let end = raw.windows(4).position(|w| w == b"\r\n\r\n").map_or(raw.len(), |i| i + 4);
    let block = raw[..end].to_vec();
    let h = yoji_mime::parse_headers(&block, Some(TLD)).unwrap_or_default();
    let (snippet, has_attachments) = body_info(&raw, None);
    Outgoing { header: header(h, block), raw, snippet, has_attachments }
}

/// Converts a header FETCH into a store item. A header that does not parse
/// still yields a message, keyed by its raw bytes, so that it shows up rather
/// than vanishing.
pub fn ingest_item(f: &Fetch, mailbox: i64, uidvalidity: u32) -> Option<IngestItem> {
    let uid = f.uid?;
    let raw = f.header.clone().unwrap_or_default();
    // An empty or garbled block yields nothing that identifies the message.
    let parsed = yoji_mime::parse_headers(&raw, Some(TLD))
        .filter(|h| h.message_id.is_some() || h.date.is_some() || h.from.is_some() || h.subject.is_some());
    let header = match parsed {
        Some(h) => header(h, raw),
        None => {
            let mut hash = Sha256::new();
            hash.update(b"unparsed");
            hash.update(mailbox.to_le_bytes());
            hash.update(uidvalidity.to_le_bytes());
            hash.update(uid.to_le_bytes());
            hash.update(&raw);
            Header {
                key: hash.finalize()[..16].to_vec(),
                msgid: None,
                references: vec![],
                date: None,
                from_name: None,
                from_addr: None,
                to: vec![],
                cc: vec![],
                subject: None,
                raw_headers: raw,
            }
        }
    };
    let (flags, keywords) = flags(f.flags.as_deref().unwrap_or_default());
    Some(IngestItem {
        uid,
        flags,
        keywords,
        internal_date: f.internal_date,
        size: f.size,
        has_attachments: f.structure.as_ref().is_some_and(|s| s.has_attachments()),
        header,
    })
}

/// Returns the snippet and attachment flag of a raw message. `charset` is the
/// charset the user chose for it. Attachments are the files the reader lists.
/// An image the HTML shows by its Content-ID is not an attachment, as with
/// the BODYSTRUCTURE flag, unless there is no HTML to show it. Signatures are
/// not attachments, nor is the calendar of an invitation, which is shown as
/// the invitation. The contents of an encrypted message show only once it is
/// opened.
pub fn body_info(raw: &[u8], charset: Option<&str>) -> (Option<String>, bool) {
    match yoji_mime::parse(raw, yoji_mime::Hints { tld: Some(TLD), charset }) {
        Ok(p) => {
            let snippet = p.snippet(200);
            let signature = |ct: &str| {
                matches!(
                    ct.to_ascii_lowercase().as_str(),
                    "application/pgp-signature" | "application/pkcs7-signature" | "application/x-pkcs7-signature"
                )
            };
            let calendar = |a: &yoji_mime::Attachment| {
                matches!(a.content_type.to_ascii_lowercase().as_str(), "text/calendar" | "application/ics")
                    || a.name.as_deref().is_some_and(|n| n.to_ascii_lowercase().ends_with(".ics"))
            };
            let invite = p.attachments.iter().any(calendar)
                && yoji_mime::calendar(raw).and_then(|c| yoji_mime::ics::parse(&c)).is_some();
            let files = !sealed_whole(raw)
                && p.attachments.iter().any(|a| {
                    (!a.inline || p.html.is_none()) && !signature(&a.content_type) && !(invite && calendar(a))
                });
            ((!snippet.is_empty()).then_some(snippet), files)
        }
        Err(_) => (None, false),
    }
}

/// Returns whether the message as a whole is encrypted, or is a single S/MIME
/// part that is signed or encrypted. Nothing in it can be seen before it is
/// opened.
fn sealed_whole(raw: &[u8]) -> bool {
    let (head, _) = yoji_crypto::entity::split(raw);
    matches!(
        yoji_crypto::entity::content_type(head).mime.as_str(),
        "multipart/encrypted" | "application/pkcs7-mime" | "application/x-pkcs7-mime"
    )
}

/// Decodes again the fields the store keeps decoded (the subject, the names
/// and the snippet), in the charset the user chose, or the one the message
/// declares when `charset` is `None`. Returns `None` when the message cannot
/// be parsed.
pub fn redecoded(raw: &[u8], charset: Option<&str>) -> Option<yoji_store::Decoded> {
    let parsed = yoji_mime::parse(raw, yoji_mime::Hints { tld: Some(TLD), charset }).ok()?;
    let snippet = parsed.snippet(200);
    let h = parsed.headers;
    Some(yoji_store::Decoded {
        from_name: h.from.as_ref().and_then(|a| a.name.clone()),
        to: h.to.iter().map(addr).collect(),
        cc: h.cc.iter().map(addr).collect(),
        subject: h.subject,
        snippet: (!snippet.is_empty()).then_some(snippet),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_flags_and_drops_recent() {
        let (f, k) = flags(&["\\Seen".into(), "\\Recent".into(), "$Forwarded".into(), "\\FLAGGED".into()]);
        assert_eq!(f, Flags::SEEN.union(Flags::FLAGGED));
        assert_eq!(k, ["$Forwarded"]);
    }

    #[test]
    fn inline_html_image_is_not_attachment() {
        let related = |extra: &str| {
            format!(
                "From: a@b.c\r\nSubject: chart\r\nMIME-Version: 1.0\r\n\
                 Content-Type: multipart/related; boundary=\"r\"\r\n\r\n\
                 --r\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>see</p><img src=\"cid:c1@x\">\r\n\
                 --r\r\nContent-Type: image/png; name=\"chart.png\"\r\nContent-Transfer-Encoding: base64\r\n\
                 Content-Disposition: inline; filename=\"chart.png\"\r\nContent-ID: <c1@x>\r\n\r\niVBORw0KGgo=\r\n\
                 {extra}--r--\r\n"
            )
        };
        assert!(!body_info(related("").as_bytes(), None).1);
        let file = "--r\r\nContent-Type: application/pdf; name=\"a.pdf\"\r\nContent-Disposition: attachment; \
                    filename=\"a.pdf\"\r\nContent-Transfer-Encoding: base64\r\n\r\nJVBERg==\r\n";
        assert!(body_info(related(file).as_bytes(), None).1);
    }

    #[test]
    fn signed_and_encrypted_mail_have_no_files() {
        let signed = "From: a@b.c\r\nSubject: s\r\nMIME-Version: 1.0\r\n\
             Content-Type: multipart/signed; protocol=\"application/pkcs7-signature\"; micalg=sha-256; boundary=\"s\"\r\n\r\n\
             --s\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nhello\r\n\
             --s\r\nContent-Type: application/pkcs7-signature; name=\"smime.p7s\"\r\n\
             Content-Disposition: attachment; filename=\"smime.p7s\"\r\nContent-Transfer-Encoding: base64\r\n\r\nMIIB\r\n\
             --s--\r\n";
        let (snippet, files) = body_info(signed.as_bytes(), None);
        assert_eq!(snippet.as_deref(), Some("hello"));
        assert!(!files);
        let encrypted = "From: a@b.c\r\nSubject: e\r\nMIME-Version: 1.0\r\n\
             Content-Type: multipart/encrypted; protocol=\"application/pgp-encrypted\"; boundary=\"e\"\r\n\r\n\
             --e\r\nContent-Type: application/pgp-encrypted\r\n\r\nVersion: 1\r\n\
             --e\r\nContent-Type: application/octet-stream; name=\"encrypted.asc\"\r\n\
             Content-Disposition: inline; filename=\"encrypted.asc\"\r\n\r\n\
             -----BEGIN PGP MESSAGE-----\r\n\r\nhQEM\r\n-----END PGP MESSAGE-----\r\n\
             --e--\r\n";
        assert!(!body_info(encrypted.as_bytes(), None).1);
    }

    #[test]
    fn invitation_is_not_attachment() {
        let ics = "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:x\r\nSUMMARY:meetup\r\n\
                   DTSTART:20261205T120000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let mail = |calendar: &str, extra: &str| {
            format!(
                "From: a@b.c\r\nSubject: meetup\r\nMIME-Version: 1.0\r\n\
                 Content-Type: multipart/mixed; boundary=\"m\"\r\n\r\n\
                 --m\r\nContent-Type: multipart/alternative; boundary=\"a\"\r\n\r\n\
                 --a\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nCome.\r\n\
                 --a\r\nContent-Type: text/calendar; charset=utf-8; method=REQUEST\r\n\r\n{calendar}\
                 --a--\r\n\
                 --m\r\nContent-Type: application/ics; name=\"invite.ics\"\r\n\
                 Content-Disposition: attachment; filename=\"invite.ics\"\r\n\r\n{calendar}\
                 {extra}--m--\r\n"
            )
        };
        // Outlook's layout: the invitation twice, shown as the reader's card.
        assert!(!body_info(mail(ics, "").as_bytes(), None).1);
        let pdf = "--m\r\nContent-Type: application/pdf; name=\"agenda.pdf\"\r\n\
                   Content-Disposition: attachment; filename=\"agenda.pdf\"\r\n\r\n%PDF\r\n";
        assert!(body_info(mail(ics, pdf).as_bytes(), None).1);
        // Without an event there is no card, so the reader lists the files.
        assert!(body_info(mail("BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n", "").as_bytes(), None).1);
    }

    #[test]
    fn unparsable_header_still_ingested() {
        let f = Fetch { uid: Some(5), header: Some(vec![]), ..Default::default() };
        let a = ingest_item(&f, 1, 1).unwrap();
        let b = ingest_item(&Fetch { uid: Some(6), ..f.clone() }, 1, 1).unwrap();
        assert_ne!(a.header.key, b.header.key, "two broken messages are not merged");
    }
}
