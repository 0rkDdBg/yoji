//! Mail not written in the composer: a message passed on unchanged
//! (redirected), and a read receipt.

use crate::message::{Part, crlf_bytes, text_part, unique};
use crate::{Address, header};

/// Headers that the delivering server added for this mailbox. They are not
/// part of the message as sent, and Delivered-To makes the next server think
/// the message is looping.
const DELIVERY: &[&str] = &["return-path", "delivered-to", "x-original-to", "bcc"];

/// Redirects the message `raw` to `to` unchanged (RFC 5322 §3.6.6). From,
/// Reply-To, Subject and body stay the sender's, so replies go to the sender
/// and their signatures remain valid. Resent- headers on top record who
/// passed it on, when, and to whom.
pub fn redirect(raw: &[u8], by: &Address, to: &[Address], date: i64, tz_offset: i32, message_id: &str) -> Vec<u8> {
    let raw = crlf_bytes(raw);
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").map_or(raw.len(), |at| at + 2);
    let (head, body) = raw.split_at(split);

    let mut out = Vec::with_capacity(raw.len() + 512);
    out.extend_from_slice(header::addresses("Resent-From", std::slice::from_ref(by)).as_bytes());
    out.extend_from_slice(format!("Resent-Date: {}\r\n", crate::rfc5322_date(date, tz_offset)).as_bytes());
    out.extend_from_slice(header::addresses("Resent-To", to).as_bytes());
    out.extend_from_slice(header::ids("Resent-Message-ID", &[message_id.to_owned()]).as_bytes());

    let mut keep = true;
    for line in head.split_inclusive(|&b| b == b'\n') {
        if !matches!(line.first(), Some(b' ' | b'\t')) {
            let name = line.split(|&b| b == b':').next().unwrap_or_default();
            let name = String::from_utf8_lossy(name).trim().to_ascii_lowercase();
            keep = !DELIVERY.contains(&name.as_str());
        }
        if keep {
            out.extend_from_slice(line);
        }
    }
    out.extend_from_slice(body);
    out
}

/// A read receipt (RFC 8098), sent manually. The message the user opened
/// requested one, and the user agreed to send it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receipt {
    pub from: Address,
    /// The requester, from the message's Disposition-Notification-To.
    pub to: Address,
    /// The user's address that received the message.
    pub recipient: String,
    /// The message's subject.
    pub subject: String,
    /// The message's Message-ID, without angle brackets.
    pub original_id: Option<String>,
    pub date: i64,
    /// Minutes east of UTC.
    pub tz_offset: i32,
    pub message_id: String,
}

impl Receipt {
    /// Returns the receipt. The subject is in the interface language, and the
    /// text is in both languages.
    pub fn to_bytes(&self) -> Vec<u8> {
        self.to_bytes_in(crate::english())
    }

    fn to_bytes_in(&self, en: bool) -> Vec<u8> {
        let salt = &self.message_id;
        let subject = self.subject.trim();
        let mut head = String::new();
        head.push_str(&format!("Date: {}\r\n", crate::rfc5322_date(self.date, self.tz_offset)));
        head.push_str(&header::addresses("From", std::slice::from_ref(&self.from)));
        head.push_str(&header::addresses("To", std::slice::from_ref(&self.to)));
        let read = if en { "Read: " } else { "已读：" };
        head.push_str(&header::unstructured("Subject", &format!("{read}{subject}")));
        head.push_str(&header::ids("Message-ID", std::slice::from_ref(&self.message_id)));
        if let Some(id) = &self.original_id {
            head.push_str(&header::ids("In-Reply-To", std::slice::from_ref(id)));
            head.push_str(&header::ids("References", std::slice::from_ref(id)));
        }
        head.push_str("MIME-Version: 1.0\r\n");
        let boundary = format!("=_{}", unique(salt));
        head.push_str(&format!(
            "Content-Type: multipart/report; report-type=disposition-notification;\r\n boundary=\"{boundary}\"\r\n\r\n"
        ));

        let text = format!(
            "你发给 {to} 的邮件「{subject}」已经被打开。\n\n\
             The message you sent to {to} with the subject \"{subject}\" was displayed. \
             This does not say it was read or understood.\n",
            to = self.recipient,
        );
        let mut fields = format!("Final-Recipient: rfc822; {}\r\n", self.recipient);
        if let Some(id) = &self.original_id {
            fields.push_str(&format!("Original-Message-ID: <{id}>\r\n"));
        }
        fields.push_str("Disposition: manual-action/MDN-sent-manually; displayed\r\n");
        let report =
            Part::Leaf { headers: "Content-Type: message/disposition-notification\r\n".into(), body: fields.into() };

        let mut out = head.into_bytes();
        for part in [text_part("plain", &text), report] {
            out.extend_from_slice(format!("\r\n--{boundary}\r\n").as_bytes());
            part.write(&mut out, salt);
        }
        out.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        out
    }
}

#[cfg(test)]
mod tests {
    use mail_parser::{MessageParser, MimeHeaders};

    use super::*;

    fn me() -> Address {
        Address { name: Some("李雷".into()), addr: "lilei@163.com".into() }
    }

    #[test]
    fn redirects_unchanged() {
        let raw = b"Return-Path: <bounce@shop.com>\r\nDelivered-To: lilei@163.com\r\nFrom: Shop <a@shop.com>\r\n\
To: lilei@163.com\r\nSubject: =?UTF-8?B?5Y+R56Wo?=\r\nX-Long: one\r\n two\r\nDKIM-Signature: v=1; d=shop.com;\r\n b=abc\r\n\r\n\
body line\r\n";
        let to = [Address { name: Some("韩梅梅".into()), addr: "hmm@example.com".into() }];
        let out = redirect(raw, &me(), &to, 1_792_281_600, 480, "r1@163.com");
        let text = String::from_utf8(out.clone()).unwrap();
        assert!(text.starts_with("Resent-From: =?UTF-8?B?"), "{text}");
        assert!(text.contains("Resent-To: =?UTF-8?B?6Z+p5qKF5qKF?= <hmm@example.com>\r\n"), "{text}");
        assert!(text.contains("Resent-Message-ID: <r1@163.com>\r\n"));
        assert!(text.contains("Resent-Date: Sun, 18 Oct 2026 08:00:00 +0800\r\n"), "{text}");
        assert!(!text.contains("Return-Path") && !text.contains("Delivered-To"), "{text}");
        assert!(
            text.contains("X-Long: one\r\n two\r\nDKIM-Signature: v=1; d=shop.com;\r\n b=abc\r\n\r\nbody line\r\n")
        );
        let m = MessageParser::default().parse(&out).unwrap();
        assert_eq!(m.from().unwrap().first().unwrap().address(), Some("a@shop.com"), "From stays the sender's");
        assert_eq!(m.subject(), Some("发票"));
        // Bare line endings become CRLF.
        let out = redirect(b"From: a@b.c\nSubject: x\n\nhi\n", &me(), &to, 0, 0, "r2@163.com");
        assert!(out.ends_with(b"Subject: x\r\n\r\nhi\r\n"));
    }

    #[test]
    fn builds_read_receipt() {
        let r = Receipt {
            from: me(),
            to: Address { name: None, addr: "boss@example.com".into() },
            recipient: "lilei@163.com".into(),
            subject: "季度报告".into(),
            original_id: Some("orig@example.com".into()),
            date: 1_792_281_600,
            tz_offset: 480,
            message_id: "mdn1@163.com".into(),
        };
        let english = r.to_bytes_in(true);
        assert_eq!(MessageParser::default().parse(&english).unwrap().subject(), Some("Read: 季度报告"));
        let out = r.to_bytes_in(false);
        let m = MessageParser::default().parse(&out).unwrap();
        assert_eq!(m.subject(), Some("已读：季度报告"));
        let ct = m.content_type().unwrap();
        assert_eq!((ct.ctype(), ct.subtype()), ("multipart", Some("report")));
        assert_eq!(ct.attribute("report-type"), Some("disposition-notification"));
        assert!(m.body_text(0).unwrap().contains("「季度报告」已经被打开"));
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains(
            "Content-Type: message/disposition-notification\r\n\r\n\
             Final-Recipient: rfc822; lilei@163.com\r\nOriginal-Message-ID: <orig@example.com>\r\n"
        ));
        assert!(text.contains("Disposition: manual-action/MDN-sent-manually; displayed\r\n"));
        assert!(text.contains("In-Reply-To: <orig@example.com>\r\n"));
    }
}
