//! Decoding regression over a local mbox of real mail.
//!
//!   cargo run --release -p yoji-mime --example corpus -- <mbox> [report-file]
//!
//! Prints aggregate counts only. Per-message findings, which quote headers,
//! go to the report file, so keep it outside the repo.

use std::{collections::BTreeMap, fmt::Write as _, panic};

use mail_parser::{MessageParser, MimeHeaders};

const REPLACEMENT: char = '\u{FFFD}';

/// Splits an mbox on envelope lines. Thunderbird writes `From - <date>`,
/// other tools `From <sender> <weekday> ...`. Body lines starting with
/// "From " are escaped by the writer, but a few slip through, hence the check.
fn split_mbox(data: &[u8]) -> Vec<&[u8]> {
    let is_envelope = |line: &[u8]| {
        line.starts_with(b"From - ")
            || (line.starts_with(b"From ")
                && [b"Mon ", b"Tue ", b"Wed ", b"Thu ", b"Fri ", b"Sat ", b"Sun "]
                    .iter()
                    .any(|d| line.windows(4).any(|w| w == *d)))
    };
    let mut starts = Vec::new();
    let mut at = 0;
    for line in data.split_inclusive(|&b| b == b'\n') {
        if is_envelope(line) {
            starts.push(at);
        }
        at += line.len();
    }
    starts.push(data.len());
    starts
        .windows(2)
        .map(|w| {
            let msg = &data[w[0]..w[1]];
            // Drop the envelope line itself.
            msg.iter().position(|&b| b == b'\n').map_or(msg, |p| &msg[p + 1..])
        })
        .filter(|m| !m.is_empty())
        .collect()
}

#[derive(Default)]
struct Field {
    checked: usize,
    missing: usize,
    replacement: usize,
    raw_encoded_word: usize,
    latin1_mojibake: usize,
}

impl Field {
    fn check(&mut self, value: Option<&str>) -> Option<&'static str> {
        self.checked += 1;
        let Some(v) = value else {
            self.missing += 1;
            return None;
        };
        if v.contains(REPLACEMENT) {
            self.replacement += 1;
            return Some("U+FFFD");
        }
        if v.contains("=?") && v.contains("?=") {
            self.raw_encoded_word += 1;
            return Some("raw encoded-word");
        }
        let high_latin = v.chars().filter(|c| ('\u{C0}'..='\u{FF}').contains(c)).count();
        let cjk = v.chars().filter(|c| ('\u{4E00}'..='\u{9FFF}').contains(c)).count();
        if high_latin >= 3 && cjk == 0 {
            self.latin1_mojibake += 1;
            return Some("latin-1 mojibake");
        }
        None
    }

    fn line(&self, name: &str) -> String {
        format!(
            "{name:<24} checked {:>5}  missing {:>5}  U+FFFD {:>4}  raw =?..?= {:>4}  latin-1 mojibake {:>4}",
            self.checked, self.missing, self.replacement, self.raw_encoded_word, self.latin1_mojibake
        )
    }
}

fn snippet(raw: &[u8], name: &str) -> String {
    // The raw header line as bytes, escaped, for the report.
    let lower = name.to_ascii_lowercase();
    for line in raw.split(|&b| b == b'\n').take_while(|l| !l.is_empty() && *l != b"\r") {
        if line.len() > name.len()
            && line[..name.len()].eq_ignore_ascii_case(lower.as_bytes())
            && line[name.len()] == b':'
        {
            return line.iter().take(200).flat_map(|&b| std::ascii::escape_default(b)).map(char::from).collect();
        }
    }
    String::new()
}

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().expect("usage: corpus <mbox> [report-file]");
    let report_path = args.next();
    let data = std::fs::read(&path).expect("read mbox");
    let messages = split_mbox(&data);
    let hints = yoji_mime::Hints::cn(None);

    // [0] = mail-parser alone, [1] = yoji_mime::parse.
    let mut subject = [Field::default(), Field::default()];
    let mut from = [Field::default(), Field::default()];
    let mut attach = [Field::default(), Field::default()];
    let (mut text, mut html) = (Field::default(), Field::default());
    let (mut parse_failed, mut panicked, mut differ) = ([0, 0], [0, 0], 0);
    let mut charsets: BTreeMap<String, usize> = BTreeMap::new();
    let mut report = String::new();
    panic::set_hook(Box::new(|_| {}));

    for (i, raw) in messages.iter().enumerate() {
        let base = match panic::catch_unwind(|| MessageParser::default().parse(*raw).map(|m| m.into_owned())) {
            Ok(Some(m)) => Some(m),
            Ok(None) => {
                parse_failed[0] += 1;
                None
            }
            Err(_) => {
                panicked[0] += 1;
                None
            }
        };
        let ours = match yoji_mime::parse(raw, hints) {
            Ok(p) => Some(p),
            Err(yoji_mime::ParseError::Invalid) => {
                parse_failed[1] += 1;
                None
            }
            Err(yoji_mime::ParseError::Panicked) => {
                panicked[1] += 1;
                None
            }
        };
        let note = |report: &mut String, field: &str, which: &str, problem: Option<&'static str>, header: &str| {
            if let Some(p) = problem {
                let _ = writeln!(report, "#{i} [{which}] {field}: {p}  raw: {}", snippet(raw, header));
            }
        };
        if let Some(msg) = &base {
            note(&mut report, "subject", "mail-parser", subject[0].check(msg.subject()), "Subject");
            let name = msg.from().and_then(|a| a.first()).and_then(|a| a.name());
            if name.is_some() {
                note(&mut report, "from-name", "mail-parser", from[0].check(name), "From");
            }
            for part in msg.text_bodies() {
                let cs =
                    part.content_type().and_then(|ct| ct.attribute("charset")).unwrap_or("(none)").to_ascii_lowercase();
                *charsets.entry(cs).or_default() += 1;
            }
            if let Some(body) = msg.body_text(0) {
                note(
                    &mut report,
                    "text-body",
                    "mail-parser",
                    text.check(Some(&body)).filter(|p| *p == "U+FFFD"),
                    "Content-Type",
                );
            }
            if let Some(body) = msg.body_html(0) {
                note(
                    &mut report,
                    "html-body",
                    "mail-parser",
                    html.check(Some(&body)).filter(|p| *p == "U+FFFD"),
                    "Content-Type",
                );
            }
            for part in msg.attachments() {
                if let Some(p) = attach[0].check(part.attachment_name()) {
                    let _ =
                        writeln!(report, "#{i} [mail-parser] attachment-name: {p}  name: {:?}", part.attachment_name());
                }
            }
        }
        if let Some(p) = &ours {
            note(&mut report, "subject", "yoji", subject[1].check(p.headers.subject.as_deref()), "Subject");
            let from_name = p.headers.from.as_ref().and_then(|a| a.name.as_deref());
            if from_name.is_some() {
                note(&mut report, "from-name", "yoji", from[1].check(from_name), "From");
            }
            for a in &p.attachments {
                if let Some(problem) = attach[1].check(a.name.as_deref()) {
                    let _ = writeln!(report, "#{i} [yoji] attachment-name: {problem}  name: {:?}", a.name);
                }
            }
        }
        // Report every disagreement between the two for manual review.
        if let (Some(b), Some(o)) = (&base, &ours) {
            let base_names: Vec<Option<String>> =
                b.attachments().map(|a| a.attachment_name().map(str::to_owned)).collect();
            let our_names: Vec<Option<String>> = o.attachments.iter().map(|a| a.name.clone()).collect();
            if b.subject() != o.headers.subject.as_deref() {
                differ += 1;
                let _ = writeln!(
                    report,
                    "#{i} DIFF subject\n    mail-parser: {:?}\n    yoji:        {:?}",
                    b.subject(),
                    o.headers.subject
                );
            }
            let base_from = b.from().and_then(|a| a.first());
            let base_name = base_from.and_then(|a| a.name()).map(str::trim).filter(|n| !n.is_empty());
            let our_from = o.headers.from.as_ref();
            // yoji drops a display name that only repeats the address.
            let same_as_addr = base_name.is_some_and(|n| Some(n) == base_from.and_then(|a| a.address()));
            if !same_as_addr && base_name != our_from.and_then(|a| a.name.as_deref()) {
                differ += 1;
                let _ = writeln!(
                    report,
                    "#{i} DIFF from\n    mail-parser: {base_name:?}\n    yoji:        {:?}",
                    our_from.and_then(|a| a.name.as_deref())
                );
            }
            if base_names != our_names {
                differ += 1;
                let _ = writeln!(
                    report,
                    "#{i} DIFF attachments\n    mail-parser: {base_names:?}\n    yoji:        {our_names:?}"
                );
            }
        }
    }

    println!("messages {}", messages.len());
    println!("parse failed  mail-parser {}  yoji {}", parse_failed[0], parse_failed[1]);
    println!("panicked      mail-parser {}  yoji {}", panicked[0], panicked[1]);
    for (name, pair) in [("subject", &subject), ("from name", &from), ("attachment name", &attach)] {
        println!("{}", pair[0].line(&format!("{name} [mp]")));
        println!("{}", pair[1].line(&format!("{name} [yoji]")));
    }
    println!("{}", text.line("text body [mp]"));
    println!("{}", html.line("html body [mp]"));
    println!("differences between the two: {differ}");
    let mut cs: Vec<_> = charsets.into_iter().collect();
    cs.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    println!("text part charsets: {}", cs.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" "));
    if let Some(p) = report_path {
        std::fs::write(&p, report).expect("write report");
        println!("findings: {p}");
    }
}
