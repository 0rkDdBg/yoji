//! Lenient parsing of server responses. A line that cannot be parsed
//! becomes [`Untagged::Unparsed`] and the session continues.

use crate::fetch::Fetch;
use crate::mutf7;
use crate::value::{LITERAL_MARK, Value, tokenize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    No,
    Bad,
    PreAuth,
    Bye,
}

impl Status {
    fn parse(s: &str) -> Option<Status> {
        Some(match s.to_ascii_uppercase().as_str() {
            "OK" => Status::Ok,
            "NO" => Status::No,
            "BAD" => Status::Bad,
            "PREAUTH" => Status::PreAuth,
            "BYE" => Status::Bye,
            _ => return None,
        })
    }
}

/// Response code, the bracketed part of a status response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Code {
    UidValidity(u32),
    UidNext(u32),
    Unseen(u32),
    HighestModSeq(u64),
    PermanentFlags(Vec<String>),
    ReadOnly,
    ReadWrite,
    TryCreate,
    Alert,
    Capability(Vec<String>),
    /// COPYUID: destination UIDVALIDITY and (source, destination) pairs.
    CopyUid(u32, Vec<(u32, u32)>),
    AppendUid(u32, u32),
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListEntry {
    pub attrs: Vec<String>,
    pub delimiter: Option<String>,
    /// The name as the server sent it, for use in commands.
    pub wire: String,
    /// The name decoded from modified UTF-7.
    pub name: String,
}

impl ListEntry {
    pub fn has_attr(&self, attr: &str) -> bool {
        self.attrs.iter().any(|a| a.eq_ignore_ascii_case(attr))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Untagged {
    Status {
        status: Status,
        code: Option<Code>,
        text: String,
    },
    Capability(Vec<String>),
    List(ListEntry),
    MailboxStatus {
        wire: String,
        items: Vec<(String, u64)>,
    },
    Exists(u32),
    Recent(u32),
    Expunge(u32),
    Flags(Vec<String>),
    Search(Vec<u32>),
    Fetch(Box<Fetch>),
    Other(String),
    /// A line that did not parse, kept for the log.
    Unparsed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Response {
    Tagged { tag: String, status: Status, code: Option<Code>, text: String },
    Untagged(Untagged),
    Continue(String),
}

/// Decodes human-readable text from the server. Coremail and others
/// sometimes send GBK rather than UTF-8.
pub(crate) fn text(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_owned(),
        Err(_) => encoding_rs::GB18030.decode_without_bom_handling(bytes).0.into_owned(),
    }
}

/// Formats a line for the log, showing literals by size only.
pub(crate) fn printable(line: &[u8], literals: &[Vec<u8>]) -> String {
    let mut out = String::new();
    let mut parts = line.split(|&b| b == LITERAL_MARK);
    out.push_str(&text(parts.next().unwrap_or_default()));
    while let (Some(index), Some(rest)) = (parts.next(), parts.next()) {
        let n: Option<usize> = std::str::from_utf8(index).ok().and_then(|i| i.parse().ok());
        let size = n.and_then(|n| literals.get(n)).map_or(0, Vec::len);
        out.push_str(&format!("{{{size} bytes}}"));
        out.push_str(&text(rest));
    }
    out
}

fn split_word(s: &[u8]) -> (&[u8], &[u8]) {
    match s.iter().position(|&b| b == b' ') {
        Some(i) => (&s[..i], &s[i + 1..]),
        None => (s, &[]),
    }
}

/// Parses `[CODE args] text`.
fn resp_text(s: &[u8], literals: &[Vec<u8>]) -> (Option<Code>, String) {
    let s = s.strip_prefix(b" ").unwrap_or(s);
    if s.first() != Some(&b'[') {
        return (None, text(s).trim().to_owned());
    }
    let Some(close) = s.iter().position(|&b| b == b']') else { return (None, text(s).trim().to_owned()) };
    let inner = &s[1..close];
    let rest = &s[close + 1..];
    (Some(code(inner, literals)), text(rest).trim().to_owned())
}

fn code(inner: &[u8], literals: &[Vec<u8>]) -> Code {
    let (name, args) = split_word(inner);
    let name = text(name).to_ascii_uppercase();
    let values = tokenize(args, literals);
    let num = |i: usize| values.get(i).and_then(Value::as_u64);
    let atoms = |v: &[Value]| v.iter().filter_map(Value::as_text).collect::<Vec<_>>();
    let parsed = match name.as_str() {
        "UIDVALIDITY" => num(0).and_then(|n| u32::try_from(n).ok()).map(Code::UidValidity),
        "UIDNEXT" => num(0).and_then(|n| u32::try_from(n).ok()).map(Code::UidNext),
        "UNSEEN" => num(0).and_then(|n| u32::try_from(n).ok()).map(Code::Unseen),
        "HIGHESTMODSEQ" => num(0).map(Code::HighestModSeq),
        "PERMANENTFLAGS" => values.first().and_then(Value::as_list).map(|l| Code::PermanentFlags(atoms(l))),
        "READ-ONLY" => Some(Code::ReadOnly),
        "READ-WRITE" => Some(Code::ReadWrite),
        "TRYCREATE" => Some(Code::TryCreate),
        "ALERT" => Some(Code::Alert),
        "CAPABILITY" => Some(Code::Capability(atoms(&values))),
        "COPYUID" => {
            let validity = num(0).and_then(|n| u32::try_from(n).ok());
            let src = values.get(1).and_then(Value::as_text).and_then(|s| expand_set(&s));
            let dst = values.get(2).and_then(Value::as_text).and_then(|s| expand_set(&s));
            match (validity, src, dst) {
                (Some(v), Some(src), Some(dst)) if src.len() == dst.len() => {
                    Some(Code::CopyUid(v, src.into_iter().zip(dst).collect()))
                }
                _ => None,
            }
        }
        "APPENDUID" => match (num(0), num(1)) {
            (Some(v), Some(u)) => Some(Code::AppendUid(v as u32, u as u32)),
            _ => None,
        },
        _ => None,
    };
    parsed.unwrap_or_else(|| Code::Other(text(inner)))
}

/// Expands a UID set such as `3:5,9` in the order written, since COPYUID
/// pairs source and destination sets by position. Rejects huge ranges.
pub fn expand_set(s: &str) -> Option<Vec<u32>> {
    let mut out = Vec::new();
    for part in s.split(',') {
        match part.split_once(':') {
            Some((a, b)) => {
                let (a, b): (u32, u32) = (a.parse().ok()?, b.parse().ok()?);
                if a.abs_diff(b) > 100_000 {
                    return None;
                }
                if a <= b {
                    out.extend(a..=b);
                } else {
                    out.extend((b..=a).rev());
                }
            }
            None => out.push(part.parse().ok()?),
        }
    }
    Some(out)
}

pub(crate) fn parse(line: &[u8], literals: &[Vec<u8>]) -> Response {
    if let Some(rest) = line.strip_prefix(b"+") {
        return Response::Continue(text(rest).trim().to_owned());
    }
    let (tag, rest) = split_word(line);
    if tag != b"*" {
        let (status, rest) = split_word(rest);
        return match Status::parse(&text(status)) {
            Some(status) => {
                let (code, text) = resp_text(rest, literals);
                Response::Tagged { tag: text_lossy(tag), status, code, text }
            }
            None => Response::Untagged(Untagged::Unparsed(printable(line, literals))),
        };
    }
    Response::Untagged(untagged(rest, literals).unwrap_or_else(|| Untagged::Unparsed(printable(line, literals))))
}

fn text_lossy(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn untagged(s: &[u8], literals: &[Vec<u8>]) -> Option<Untagged> {
    let (word, rest) = split_word(s);
    let word_text = text(word).to_ascii_uppercase();
    if let Some(status) = Status::parse(&word_text) {
        let (code, text) = resp_text(rest, literals);
        return Some(Untagged::Status { status, code, text });
    }
    let values = || tokenize(rest, literals);
    let atoms = |v: &[Value]| v.iter().filter_map(Value::as_text).collect::<Vec<_>>();
    Some(match word_text.as_str() {
        "CAPABILITY" => Untagged::Capability(atoms(&values())),
        "LIST" | "XLIST" | "LSUB" => {
            let v = values();
            let attrs = atoms(v.first()?.as_list()?);
            let delimiter = v.get(1).and_then(Value::as_text);
            let wire = v.get(2)?.as_text()?;
            Untagged::List(ListEntry { attrs, delimiter, name: mutf7::decode(&wire), wire })
        }
        "STATUS" => {
            let v = values();
            let wire = v.first()?.as_text()?;
            let list = v.get(1).and_then(Value::as_list).unwrap_or_default();
            let items = list
                .chunks(2)
                .filter_map(|p| Some((p.first()?.as_text()?.to_ascii_uppercase(), p.get(1)?.as_u64()?)))
                .collect();
            Untagged::MailboxStatus { wire, items }
        }
        // Numbers only. A trailing (MODSEQ n) is ignored.
        "SEARCH" => Untagged::Search(values().iter().filter_map(Value::as_u32).collect()),
        "FLAGS" => Untagged::Flags(values().first().and_then(Value::as_list).map(atoms).unwrap_or_default()),
        "ID" | "ENABLED" | "NAMESPACE" | "ESEARCH" | "VANISHED" | "QUOTA" | "QUOTAROOT" => {
            Untagged::Other(printable(s, literals))
        }
        _ => {
            let n: u32 = std::str::from_utf8(word).ok()?.parse().ok()?;
            let (kind, data) = split_word(rest);
            match text(kind).to_ascii_uppercase().as_str() {
                "EXISTS" => Untagged::Exists(n),
                "RECENT" => Untagged::Recent(n),
                "EXPUNGE" => Untagged::Expunge(n),
                "FETCH" => {
                    let v = tokenize(data, literals);
                    Untagged::Fetch(Box::new(Fetch::parse(n, v.first()?.as_list()?)))
                }
                _ => Untagged::Other(printable(s, literals)),
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(line: &str) -> Response {
        parse(line.as_bytes(), &[])
    }

    #[test]
    fn parses_163_responses() {
        assert_eq!(
            p("Y20 OK [READ-ONLY] Examine completed"),
            Response::Tagged {
                tag: "Y20".into(),
                status: Status::Ok,
                code: Some(Code::ReadOnly),
                text: "Examine completed".into()
            }
        );
        assert_eq!(
            p("* OK [UIDVALIDITY 1] UIDs valid"),
            Response::Untagged(Untagged::Status {
                status: Status::Ok,
                code: Some(Code::UidValidity(1)),
                text: "UIDs valid".into()
            })
        );
        assert_eq!(
            p("* STATUS \"INBOX\" ()"),
            Response::Untagged(Untagged::MailboxStatus { wire: "INBOX".into(), items: vec![] })
        );
        let Response::Untagged(Untagged::List(l)) = p("* LIST (\\Drafts) \"/\" \"&g0l6P3ux-\"") else { panic!() };
        assert_eq!((l.name.as_str(), l.wire.as_str(), l.delimiter.as_deref()), ("草稿箱", "&g0l6P3ux-", Some("/")));
        assert!(l.has_attr("\\drafts"));
        assert_eq!(p("* SEARCH 1000459"), Response::Untagged(Untagged::Search(vec![1_000_459])));
        assert_eq!(p("* SEARCH"), Response::Untagged(Untagged::Search(vec![])));
        assert_eq!(
            p("Y5 NO EXAMINE Unsafe Login. Please contact kefu@188.com for help"),
            Response::Tagged {
                tag: "Y5".into(),
                status: Status::No,
                code: None,
                text: "EXAMINE Unsafe Login. Please contact kefu@188.com for help".into()
            }
        );
        assert_eq!(
            p("+ Ready for additional command text"),
            Response::Continue("Ready for additional command text".into())
        );
    }

    #[test]
    fn copyuid_pairs_follow_set_order() {
        let Response::Tagged { code, .. } = p("A1 OK [COPYUID 4 10:12,20 900:903] done") else { panic!() };
        assert_eq!(code, Some(Code::CopyUid(4, vec![(10, 900), (11, 901), (12, 902), (20, 903)])));
        // Mismatched sets are not trusted.
        let Response::Tagged { code, .. } = p("A1 OK [COPYUID 4 10:12 900] done") else { panic!() };
        assert!(matches!(code, Some(Code::Other(_))));
    }

    #[test]
    fn parses_unspaced_code_text_and_gbk() {
        // imap-proto#210 panics on this.
        let Response::Tagged { code, text, .. } = p("A1 OK [ALERT]é") else { panic!() };
        assert_eq!((code, text.as_str()), (Some(Code::Alert), "é"));
        let (gbk, _, _) = encoding_rs::GBK.encode("A2 NO 密码错误");
        let Response::Tagged { text, .. } = parse(&gbk, &[]) else { panic!() };
        assert_eq!(text, "密码错误");
    }

    #[test]
    fn unparsable_lines_are_kept() {
        assert!(matches!(p("* 12 WHATEVER x"), Response::Untagged(Untagged::Other(_))));
        assert!(matches!(p("* LIST garbage"), Response::Untagged(Untagged::Unparsed(_))));
        assert!(matches!(p("A1 MAYBE"), Response::Untagged(Untagged::Unparsed(_))));
    }
}
