//! FETCH responses.

use crate::structure::BodyStructure;
use crate::value::Value;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Fetch {
    pub seq: u32,
    pub uid: Option<u32>,
    pub flags: Option<Vec<String>>,
    /// Unix time.
    pub internal_date: Option<i64>,
    pub size: Option<u32>,
    pub structure: Option<BodyStructure>,
    /// `BODY[HEADER]` or `RFC822.HEADER`.
    pub header: Option<Vec<u8>>,
    /// `BODY[]` or `RFC822`.
    pub body: Option<Vec<u8>>,
    /// Other sections, keyed by their name as sent (`BODY[1.MIME]`).
    pub sections: Vec<(String, Vec<u8>)>,
    pub modseq: Option<u64>,
    pub gmail_labels: Option<Vec<String>>,
    pub gmail_thread: Option<u64>,
    pub gmail_msgid: Option<u64>,
}

impl Fetch {
    pub(crate) fn parse(seq: u32, items: &[Value]) -> Fetch {
        let mut f = Fetch { seq, ..Default::default() };
        let mut i = 0;
        while i + 1 < items.len() {
            let (key, value) = (&items[i], &items[i + 1]);
            i += 2;
            let Some(key) = key.as_atom() else { continue };
            let upper = key.to_ascii_uppercase();
            let atoms = |v: &Value| v.as_list().map(|l| l.iter().filter_map(Value::as_text).collect::<Vec<_>>());
            match upper.as_str() {
                "UID" => f.uid = value.as_u32(),
                "FLAGS" => f.flags = atoms(value),
                "INTERNALDATE" => f.internal_date = value.as_text().and_then(|d| parse_internal_date(&d)),
                "RFC822.SIZE" => f.size = value.as_u32(),
                "BODYSTRUCTURE" | "BODY" => f.structure = value.as_list().and_then(BodyStructure::parse),
                "MODSEQ" => f.modseq = value.as_list().and_then(|l| l.first()).and_then(Value::as_u64),
                "X-GM-LABELS" => f.gmail_labels = atoms(value),
                "X-GM-THRID" => f.gmail_thread = value.as_u64(),
                "X-GM-MSGID" => f.gmail_msgid = value.as_u64(),
                "ENVELOPE" => {}
                _ => {
                    let bytes = value.as_bytes().map(<[u8]>::to_vec);
                    let section = upper.split('<').next().unwrap_or_default();
                    match (section, bytes) {
                        ("BODY[HEADER]" | "RFC822.HEADER", b) => f.header = Some(b.unwrap_or_default()),
                        ("BODY[]" | "RFC822", b) => f.body = Some(b.unwrap_or_default()),
                        (_, Some(b))
                            if upper.starts_with("BODY[")
                                || upper.starts_with("BINARY[")
                                || upper.starts_with("RFC822") =>
                        {
                            f.sections.push((key.to_owned(), b))
                        }
                        _ => {}
                    }
                }
            }
        }
        f
    }

    pub fn has_flag(&self, flag: &str) -> bool {
        self.flags.as_ref().is_some_and(|f| f.iter().any(|x| x.eq_ignore_ascii_case(flag)))
    }
}

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// Parses an INTERNALDATE such as `17-Oct-2026 21:00:00 +0800` (the day may
/// be space-padded) into Unix time.
pub fn parse_internal_date(s: &str) -> Option<i64> {
    let mut parts = s.split_whitespace();
    let date = parts.next()?;
    let time = parts.next()?;
    let zone = parts.next().unwrap_or("+0000");
    let mut d = date.split('-');
    let day: i64 = d.next()?.parse().ok()?;
    let month = d.next()?.to_ascii_lowercase();
    let month = MONTHS.iter().position(|&m| m == month)? as i64 + 1;
    let year: i64 = d.next()?.parse().ok()?;
    let mut t = time.split(':');
    let (h, mi, se): (i64, i64, i64) =
        (t.next()?.parse().ok()?, t.next()?.parse().ok()?, t.next().unwrap_or("0").parse().ok()?);
    let sign = if zone.starts_with('-') { -1 } else { 1 };
    let z: i64 = zone.get(1..)?.parse().ok()?;
    let offset = sign * ((z / 100) * 3600 + (z % 100) * 60);
    Some(days_from_civil(year, month, day) * 86_400 + h * 3600 + mi * 60 + se - offset)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::response::{Response, Untagged, parse};
    use crate::value::LITERAL_MARK;

    #[test]
    fn parses_header_fetch() {
        let mut line = b"* 7 FETCH (UID 1000 INTERNALDATE \"17-Oct-2026 21:00:00 +0800\" FLAGS (\\Seen) BODYSTRUCTURE ((\"text\" \"plain\" (\"charset\" \"utf-8\") NIL NIL \"7bit\" 1200 30 NIL NIL NIL)(\"text\" \"html\" (\"charset\" \"utf-8\") NIL NIL \"7bit\" 2400 40 NIL NIL NIL) \"alternative\" (\"boundary\" \"==b==\") NIL NIL) RFC822.SIZE 4096 BODY[HEADER] ".to_vec();
        line.extend_from_slice(&[LITERAL_MARK, b'0', LITERAL_MARK]);
        line.extend_from_slice(b")");
        let Response::Untagged(Untagged::Fetch(f)) = parse(&line, &[b"Subject: hi\r\n\r\n".to_vec()]) else { panic!() };
        assert_eq!((f.seq, f.uid, f.size), (7, Some(1000), Some(4096)));
        assert!(f.has_flag("\\seen"));
        assert_eq!(f.internal_date, Some(1_792_242_000));
        assert_eq!(f.header.as_deref(), Some(&b"Subject: hi\r\n\r\n"[..]));
        assert!(!f.structure.unwrap().has_attachments());
    }

    #[test]
    fn parses_padded_dates_and_negative_zones() {
        assert_eq!(
            parse_internal_date(" 4-Oct-2026 07:00:00 -0700"),
            parse_internal_date("04-Oct-2026 14:00:00 +0000")
        );
        assert_eq!(parse_internal_date("garbage"), None);
    }

    #[test]
    fn parses_gmail_attributes_and_partial_sections() {
        let mut line = b"* 3 FETCH (X-GM-THRID 1278455344230334865 X-GM-LABELS (\\Inbox \"\\\\Important\" \"\xe5\xb7\xa5\xe4\xbd\x9c\") UID 9 BODY[]<0> ".to_vec();
        line.extend_from_slice(&[LITERAL_MARK, b'0', LITERAL_MARK, b')']);
        let Response::Untagged(Untagged::Fetch(f)) = parse(&line, &[b"abc".to_vec()]) else { panic!() };
        assert_eq!(f.gmail_thread, Some(1_278_455_344_230_334_865));
        assert_eq!(f.gmail_labels.unwrap(), ["\\Inbox", "\\Important", "工作"]);
        assert_eq!(f.body.as_deref(), Some(&b"abc"[..]));
    }
}
