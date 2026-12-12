//! Lenient BODYSTRUCTURE parsing into a tree, used to tell whether a
//! message has attachments before its body is fetched.

use crate::value::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BodyStructure {
    Multipart {
        subtype: String,
        parts: Vec<BodyStructure>,
    },
    Single {
        ctype: String,
        subtype: String,
        params: Vec<(String, String)>,
        id: Option<String>,
        size: Option<u32>,
        disposition: Option<(String, Vec<(String, String)>)>,
        /// Structure of the message inside a message/rfc822 part.
        message: Option<Box<BodyStructure>>,
    },
}

fn pairs(v: Option<&Value>) -> Vec<(String, String)> {
    let Some(list) = v.and_then(Value::as_list) else { return vec![] };
    list.chunks(2)
        .filter_map(|p| Some((p.first()?.as_text()?.to_ascii_lowercase(), p.get(1)?.as_text().unwrap_or_default())))
        .collect()
}

fn disposition(v: Option<&Value>) -> Option<(String, Vec<(String, String)>)> {
    let list = v?.as_list()?;
    Some((list.first()?.as_text()?.to_ascii_lowercase(), pairs(list.get(1))))
}

impl BodyStructure {
    pub(crate) fn parse(list: &[Value]) -> Option<BodyStructure> {
        Self::parse_depth(list, 0)
    }

    fn parse_depth(list: &[Value], depth: usize) -> Option<BodyStructure> {
        if depth > 32 {
            return None;
        }
        if list.first().is_some_and(|v| v.as_list().is_some()) {
            let parts: Vec<BodyStructure> =
                list.iter().map_while(Value::as_list).filter_map(|l| Self::parse_depth(l, depth + 1)).collect();
            let subtype = list.iter().find_map(|v| v.as_text()).unwrap_or_default().to_ascii_lowercase();
            return Some(BodyStructure::Multipart { subtype, parts });
        }
        let ctype = list.first().and_then(Value::as_text).unwrap_or_else(|| "application".into()).to_ascii_lowercase();
        let subtype =
            list.get(1).and_then(Value::as_text).unwrap_or_else(|| "octet-stream".into()).to_ascii_lowercase();
        // Fields: type subtype params id description encoding size, then
        // per type "lines" for text and "envelope body lines" for
        // message/rfc822. Extension data follows: md5 disposition language
        // location.
        let (message, ext) = match (ctype.as_str(), subtype.as_str()) {
            ("text", _) => (None, 8),
            ("message", "rfc822" | "global") => {
                let inner = list.get(8).and_then(Value::as_list).and_then(|l| Self::parse_depth(l, depth + 1));
                (inner.map(Box::new), 10)
            }
            _ => (None, 7),
        };
        Some(BodyStructure::Single {
            params: pairs(list.get(2)),
            id: list.get(3).and_then(Value::as_text),
            size: list.get(6).and_then(Value::as_u32),
            // Some servers omit the md5, which moves the disposition one
            // position earlier.
            disposition: disposition(list.get(ext + 1)).or_else(|| disposition(list.get(ext))),
            ctype,
            subtype,
            message,
        })
    }

    /// Returns whether the message has what the user would call an
    /// attachment: a part with an attachment disposition or a file name, or
    /// a part that is neither text nor an inline image of an HTML body.
    ///
    /// Calendar parts do not count. Most belong to an invitation, which the
    /// reader shows as such. A calendar file that is not an invitation counts
    /// once the body has been fetched.
    pub fn has_attachments(&self) -> bool {
        self.has_attachments_in(None)
    }

    fn has_attachments_in(&self, parent: Option<&str>) -> bool {
        match self {
            // The contents are only known once it is decrypted.
            BodyStructure::Multipart { subtype, .. } if subtype == "encrypted" => false,
            BodyStructure::Multipart { subtype, parts } => parts.iter().any(|p| p.has_attachments_in(Some(subtype))),
            BodyStructure::Single { ctype, subtype, params, id, disposition, .. } => {
                match (ctype.as_str(), subtype.as_str()) {
                    // Signatures are not attachments, even when sent as a
                    // file (smime.p7s, attachment).
                    ("application", "pgp-signature" | "pkcs7-signature" | "x-pkcs7-signature") => return false,
                    // A whole S/MIME message, signed or encrypted.
                    ("application", "pkcs7-mime" | "x-pkcs7-mime") if parent.is_none() => return false,
                    ("text", "calendar") | ("application", "ics") => return false,
                    _ => {}
                }
                let file_name = params
                    .iter()
                    .chain(disposition.iter().flat_map(|(_, p)| p))
                    .find(|(k, _)| k == "name" || k == "filename")
                    .map(|(_, v)| v.to_ascii_lowercase());
                if file_name.as_deref().is_some_and(|n| n.ends_with(".ics")) {
                    return false;
                }
                let named = file_name.is_some();
                match disposition.as_ref().map(|(d, _)| d.as_str()) {
                    Some("attachment") => return true,
                    Some("inline") if ctype != "text" && !(ctype == "image" && id.is_some()) && named => return true,
                    _ => {}
                }
                match (ctype.as_str(), subtype.as_str()) {
                    ("text", _) => named && disposition.is_none() && parent != Some("alternative"),
                    ("multipart", _) => false,
                    // A forwarded message counts.
                    ("message", "rfc822" | "global") => true,
                    // Images referenced from the HTML by cid:.
                    ("image", _) if parent == Some("related") && id.is_some() => false,
                    _ => true,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::tokenize;

    fn bs(s: &str) -> BodyStructure {
        let v = tokenize(s.as_bytes(), &[]);
        BodyStructure::parse(v[0].as_list().unwrap()).unwrap()
    }

    #[test]
    fn alternative_has_no_attachments() {
        let s = bs(
            r#"(("text" "plain" ("charset" "UTF-8" "format" "flowed") NIL NIL "base64" 2400 31 NIL NIL NIL)("text" "html" ("charset" "UTF-8") NIL NIL "quoted-printable" 18000 300 NIL NIL NIL) "alternative" ("boundary" "x") NIL NIL)"#,
        );
        assert!(
            matches!(&s, BodyStructure::Multipart { subtype, parts } if subtype == "alternative" && parts.len() == 2)
        );
        assert!(!s.has_attachments());
    }

    #[test]
    fn pdf_and_named_text_are_attachments() {
        let pdf = bs(
            r#"(("text" "plain" ("charset" "utf-8") NIL NIL "7bit" 2 1 NIL NIL NIL NIL)("application" "pdf" ("name" "a.pdf") NIL NIL "base64" 4 NIL ("attachment" ("filename" "a.pdf")) NIL NIL) "mixed" ("boundary" "b") NIL NIL)"#,
        );
        assert!(pdf.has_attachments());
        let txt = bs(
            r#"(("text" "plain" NIL NIL NIL "7bit" 2 1)("text" "plain" ("name" "log.txt") NIL NIL "7bit" 9 1) "mixed")"#,
        );
        assert!(txt.has_attachments());
    }

    #[test]
    fn related_images_and_signatures_are_not_attachments() {
        let related = bs(
            r#"(("text" "html" ("charset" "utf-8") NIL NIL "7bit" 10 1)("image" "png" ("name" "logo.png") "<logo@x>" NIL "base64" 100 NIL ("inline" ("filename" "logo.png")) NIL) "related")"#,
        );
        assert!(!related.has_attachments());
        let signed = bs(
            r#"(("text" "plain" NIL NIL NIL "7bit" 2 1)("application" "pgp-signature" ("name" "signature.asc") NIL NIL "7bit" 300 NIL NIL NIL) "signed")"#,
        );
        assert!(!signed.has_attachments());
        // Apple Mail's S/MIME signature, a file by its disposition.
        let p7s = bs(
            r#"(("text" "plain" NIL NIL NIL "7bit" 2 1)("application" "pkcs7-signature" ("name" "smime.p7s") NIL NIL "base64" 3000 NIL ("attachment" ("filename" "smime.p7s")) NIL) "signed")"#,
        );
        assert!(!p7s.has_attachments());
    }

    #[test]
    fn encrypted_messages_have_no_attachments() {
        let pgp = bs(
            r#"(("application" "pgp-encrypted" NIL NIL NIL "7bit" 10 NIL NIL NIL)("application" "octet-stream" ("name" "encrypted.asc") NIL NIL "7bit" 900 NIL ("inline" ("filename" "encrypted.asc")) NIL) "encrypted")"#,
        );
        assert!(!pgp.has_attachments());
        let smime = bs(
            r#"("application" "pkcs7-mime" ("smime-type" "enveloped-data" "name" "smime.p7m") NIL NIL "base64" 9000 NIL ("attachment" ("filename" "smime.p7m")) NIL)"#,
        );
        assert!(!smime.has_attachments());
        // As a part inside another message, it is a file.
        let inside = bs(
            r#"(("text" "plain" NIL NIL NIL "7bit" 2 1)("application" "pkcs7-mime" ("name" "smime.p7m") NIL NIL "base64" 9000 NIL ("attachment" ("filename" "smime.p7m")) NIL) "mixed")"#,
        );
        assert!(inside.has_attachments());
    }

    #[test]
    fn invitations_have_no_attachments() {
        // Outlook sends the calendar in the alternative and again as a file.
        let outlook = bs(
            r#"((("text" "plain" ("charset" "utf-8") NIL NIL "7bit" 5 1)("text" "calendar" ("charset" "utf-8" "method" "REQUEST") NIL NIL "base64" 900 12) "alternative")("application" "ics" ("name" "invite.ics") NIL NIL "base64" 900 NIL ("attachment" ("filename" "invite.ics")) NIL) "mixed")"#,
        );
        assert!(!outlook.has_attachments());
        let octet = bs(
            r#"(("text" "plain" NIL NIL NIL "7bit" 2 1)("application" "octet-stream" ("name" "Meeting.ICS") NIL NIL "base64" 900 NIL ("attachment" ("filename" "Meeting.ICS")) NIL) "mixed")"#,
        );
        assert!(!octet.has_attachments());
        let agenda = bs(
            r#"(("text" "calendar" ("method" "REQUEST") NIL NIL "7bit" 900 12)("application" "pdf" ("name" "agenda.pdf") NIL NIL "base64" 4 NIL ("attachment" ("filename" "agenda.pdf")) NIL) "mixed")"#,
        );
        assert!(agenda.has_attachments());
    }

    #[test]
    fn tolerates_missing_md5_and_garbage() {
        // Disposition directly after the size, with no md5 before it.
        let s = bs(r#"("application" "zip" NIL NIL NIL "base64" 9 ("attachment" ("filename" "x.zip")))"#);
        assert!(matches!(&s, BodyStructure::Single { disposition: Some((d, _)), .. } if d == "attachment"));
        let junk = bs(r#"(NIL NIL NIL)"#);
        assert!(junk.has_attachments(), "unknown parts count as attachments rather than hiding them");
    }
}
