//! Initial content of a reply or forward: subject, recipients, threading
//! headers, and the quoted original.

use crate::Address;

/// The message being replied to or forwarded, as the reader displays it.
#[derive(Debug, Clone, Default)]
pub struct Original {
    pub from: Option<Address>,
    pub reply_to: Vec<Address>,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub date: Option<i64>,
    pub subject: String,
    pub message_id: Option<String>,
    /// Its References header, oldest first.
    pub references: Vec<String>,
    /// Its HTML, if any, already sanitized by yoji-render.
    pub html: Option<String>,
    pub text: String,
}

/// Prefixes that mark a reply or forward, in the forms Chinese and English
/// clients write them. They match case-insensitively, with either an ASCII or
/// a full-width colon.
const PREFIXES: &[&str] = &["re", "fw", "fwd", "aw", "回复", "答复", "转发", "回覆"];

/// Returns the subject without leading reply and forward prefixes, including
/// counted ones such as `Re[2]:`. For example, "Re: 回复：x" becomes "x".
pub fn strip_prefixes(subject: &str) -> &str {
    let mut s = subject.trim_start();
    'outer: loop {
        for p in PREFIXES {
            let Some(head) = s.get(..p.len()) else { continue };
            if !head.eq_ignore_ascii_case(p) {
                continue;
            }
            let mut rest = s[p.len()..].trim_start();
            if let Some(r) = rest.strip_prefix('[').or_else(|| rest.strip_prefix('(')) {
                let digits = r.find(|c: char| !c.is_ascii_digit()).unwrap_or(r.len());
                if digits > 0 && matches!(r[digits..].chars().next(), Some(']' | ')')) {
                    rest = r[digits + 1..].trim_start();
                }
            }
            if let Some(r) = rest.strip_prefix(':').or_else(|| rest.strip_prefix('：')) {
                s = r.trim_start();
                continue 'outer;
            }
        }
        return s;
    }
}

pub fn reply_subject(subject: &str) -> String {
    format!("Re: {}", strip_prefixes(subject))
}

pub fn forward_subject(subject: &str) -> String {
    format!("Fw: {}", strip_prefixes(subject))
}

fn mine(addr: &str, me: &[String]) -> bool {
    me.iter().any(|m| m.eq_ignore_ascii_case(addr))
}

fn push_unique(list: &mut Vec<Address>, a: &Address, me: &[String]) {
    if !mine(&a.addr, me) && !list.iter().any(|x| x.addr.eq_ignore_ascii_case(&a.addr)) {
        list.push(a.clone());
    }
}

/// Returns the To and Cc of a reply. `me` holds the user's own addresses,
/// which are never added. A reply to the user's own message goes to its
/// recipients.
pub fn reply_recipients(o: &Original, me: &[String], all: bool) -> (Vec<Address>, Vec<Address>) {
    let author: Vec<Address> =
        if !o.reply_to.is_empty() { o.reply_to.clone() } else { o.from.iter().cloned().collect() };
    let own = author.iter().all(|a| mine(&a.addr, me));
    let mut to = Vec::new();
    let mut cc = Vec::new();
    if own {
        for a in &o.to {
            push_unique(&mut to, a, me);
        }
        if all {
            for a in &o.cc {
                push_unique(&mut cc, a, me);
            }
        }
        if to.is_empty() {
            // The user sent the message to their own address.
            to = author;
        }
        return (to, cc);
    }
    for a in &author {
        push_unique(&mut to, a, me);
    }
    if all {
        for a in &o.to {
            push_unique(&mut to, a, me);
        }
        for a in &o.cc {
            if !to.iter().any(|t| t.addr.eq_ignore_ascii_case(&a.addr)) {
                push_unique(&mut cc, a, me);
            }
        }
    }
    (to, cc)
}

/// Returns In-Reply-To and References for a reply to `o`. When the chain
/// gets long, References keeps the first ID and the latest ones.
pub fn threading(o: &Original) -> (Option<String>, Vec<String>) {
    let Some(id) = o.message_id.clone() else { return (None, o.references.clone()) };
    let mut refs: Vec<String> = o.references.iter().filter(|r| **r != id).cloned().collect();
    refs.push(id.clone());
    if refs.len() > 20 {
        let mut kept = vec![refs[0].clone()];
        kept.extend(refs[refs.len() - 19..].iter().cloned());
        refs = kept;
    }
    (Some(id), refs)
}

fn who(a: &Address) -> String {
    match a.name.as_deref().filter(|n| !n.trim().is_empty()) {
        Some(n) => format!("{n} <{}>", a.addr),
        None => a.addr.clone(),
    }
}

fn list(addrs: &[Address], en: bool) -> String {
    addrs.iter().map(who).collect::<Vec<_>>().join(if en { ", " } else { "，" })
}

fn date(unix: i64, tz_offset: i32, en: bool) -> String {
    if en { crate::english_date(unix, tz_offset) } else { crate::chinese_date(unix, tz_offset) }
}

/// Returns the attribution line, such as
/// `2026年10月18日 15:30，张伟 <z@163.com> 写道：`, or in English
/// `On Sun, Oct 18, 2026 at 15:30, 张伟 <z@163.com> wrote:`.
pub fn attribution(o: &Original, tz_offset: i32) -> String {
    attribution_in(o, tz_offset, crate::english())
}

fn attribution_in(o: &Original, tz_offset: i32, en: bool) -> String {
    let from = o.from.as_ref().map(who).unwrap_or_else(|| if en { "the sender" } else { "对方" }.into());
    match (o.date, en) {
        (Some(d), false) => format!("{}，{from} 写道：", date(d, tz_offset, en)),
        (Some(d), true) => format!("On {}, {from} wrote:", date(d, tz_offset, en)),
        (None, false) => format!("{from} 写道："),
        (None, true) => format!("{from} wrote:"),
    }
}

/// Escapes `text` as HTML, with line breaks as `<br>`.
pub fn text_to_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    for (i, line) in text.lines().enumerate() {
        if i > 0 {
            out.push_str("<br>\n");
        }
        for c in line.chars() {
            match c {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                _ => out.push(c),
            }
        }
    }
    out
}

/// Prefixes each line with `> `, as plain-text mail quotes.
pub fn quote_lines(text: &str) -> String {
    let text = text.trim_end();
    let mut out = String::with_capacity(text.len() + text.len() / 8);
    for line in text.lines() {
        if line.starts_with('>') {
            out.push('>');
        } else if !line.is_empty() {
            out.push_str("> ");
        } else {
            out.push('>');
            out.push('\n');
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn original_html(o: &Original) -> String {
    match &o.html {
        Some(h) => h.clone(),
        None => text_to_html(&o.text),
    }
}

/// Returns the quoted original under a reply, as (HTML, text).
pub fn reply_quote(o: &Original, tz_offset: i32) -> (String, String) {
    let line = attribution_in(o, tz_offset, crate::english());
    let html = format!(
        "<div class=\"gmail_quote\"><div class=\"gmail_attr\">{}</div>\n<blockquote class=\"gmail_quote\" type=\"cite\" style=\"margin:0 0 0 .8ex;border-left:2px solid #ccc;padding-left:1ex\">\n{}\n</blockquote></div>",
        text_to_html(&line),
        original_html(o)
    );
    let text = format!("{line}\n{}", quote_lines(&o.text));
    (html, text)
}

/// Returns the forwarded original, headers first, as (HTML, text).
pub fn forward_quote(o: &Original, tz_offset: i32) -> (String, String) {
    forward_quote_in(o, tz_offset, crate::english())
}

fn forward_quote_in(o: &Original, tz_offset: i32, en: bool) -> (String, String) {
    let top = if en { "---------- Forwarded message ----------" } else { "---------- 转发的邮件 ----------" };
    let mut lines = vec![top.to_owned()];
    lines.extend(header_lines(o, tz_offset, en));
    let head = lines.join("\n");
    let html = format!(
        "<div class=\"gmail_quote\"><div class=\"gmail_attr\">{}</div>\n{}\n</div>",
        text_to_html(&head),
        original_html(o)
    );
    let text = format!("{head}\n\n{}", o.text.trim_end());
    (html, text)
}

/// Returns the whole message as text for pasting elsewhere. It contains the
/// headers a forward shows, the text, and then the names of the attachments.
pub fn as_text(o: &Original, attachments: &[String], tz_offset: i32) -> String {
    as_text_in(o, attachments, tz_offset, crate::english())
}

fn as_text_in(o: &Original, attachments: &[String], tz_offset: i32, en: bool) -> String {
    let mut out = header_lines(o, tz_offset, en).join("\n");
    out.push_str("\n\n");
    out.push_str(o.text.trim_start_matches('\n').trim_end());
    if !attachments.is_empty() {
        out.push_str(if en { "\n\nAttachments: " } else { "\n\n附件：" });
        out.push_str(&attachments.join(if en { ", " } else { "，" }));
    }
    out.push('\n');
    out
}

fn header_lines(o: &Original, tz_offset: i32, en: bool) -> Vec<String> {
    let label = |zh: &'static str, english: &'static str| if en { format!("{english}: ") } else { format!("{zh}：") };
    let mut lines = Vec::new();
    if let Some(f) = &o.from {
        lines.push(format!("{}{}", label("发件人", "From"), who(f)));
    }
    if let Some(d) = o.date {
        lines.push(format!("{}{}", label("日期", "Date"), date(d, tz_offset, en)));
    }
    if !o.to.is_empty() {
        lines.push(format!("{}{}", label("收件人", "To"), list(&o.to, en)));
    }
    if !o.cc.is_empty() {
        lines.push(format!("{}{}", label("抄送", "Cc"), list(&o.cc, en)));
    }
    lines.push(format!("{}{}", label("主题", "Subject"), o.subject));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(name: Option<&str>, addr: &str) -> Address {
        Address { name: name.map(str::to_owned), addr: addr.into() }
    }

    #[test]
    fn prefixes_do_not_pile_up() {
        for s in [
            "会议",
            "Re: 会议",
            "RE：会议",
            "回复：Re: 会议",
            "答复: 会议",
            "Fw: 转发：会议",
            "Re[2]: 会议",
            "re (3)：会议",
        ] {
            assert_eq!(strip_prefixes(s), "会议", "{s}");
        }
        assert_eq!(reply_subject("回复：会议"), "Re: 会议");
        assert_eq!(forward_subject("Re: 会议"), "Fw: 会议");
        // Words that only start like a prefix.
        assert_eq!(strip_prefixes("Rebase: done"), "Rebase: done");
        assert_eq!(strip_prefixes("Fwiw: x"), "Fwiw: x");
        assert_eq!(strip_prefixes("Re:"), "");
    }

    fn original() -> Original {
        Original {
            from: Some(a(Some("张伟"), "z@example.com")),
            reply_to: vec![],
            to: vec![a(None, "me@163.com"), a(None, "b@example.com")],
            cc: vec![a(None, "c@example.com"), a(None, "Z@example.com")],
            date: Some(1_792_281_600),
            subject: "会议".into(),
            message_id: Some("m3@example.com".into()),
            references: vec!["m1@example.com".into(), "m2@example.com".into()],
            html: None,
            text: "下周三开会。\n\n> 之前的话".into(),
        }
    }

    #[test]
    fn picks_reply_recipients() {
        let me = vec!["ME@163.com".to_owned()];
        let o = original();
        assert_eq!(reply_recipients(&o, &me, false), (vec![a(Some("张伟"), "z@example.com")], vec![]));
        let (to, cc) = reply_recipients(&o, &me, true);
        assert_eq!(to, [a(Some("张伟"), "z@example.com"), a(None, "b@example.com")]);
        assert_eq!(cc, [a(None, "c@example.com")], "the sender is not copied twice");
        let o2 = Original { reply_to: vec![a(None, "list@example.com")], ..original() };
        assert_eq!(reply_recipients(&o2, &me, false).0, [a(None, "list@example.com")]);
        // A reply to the user's own message goes to its recipients.
        let sent = Original { from: Some(a(None, "me@163.com")), to: vec![a(None, "x@example.com")], ..original() };
        assert_eq!(reply_recipients(&sent, &me, false).0, [a(None, "x@example.com")]);
        let to_self = Original { from: Some(a(None, "me@163.com")), to: vec![a(None, "me@163.com")], ..original() };
        assert_eq!(reply_recipients(&to_self, &me, false).0, [a(None, "me@163.com")]);
    }

    #[test]
    fn threading_headers() {
        let (parent, refs) = threading(&original());
        assert_eq!(parent.as_deref(), Some("m3@example.com"));
        assert_eq!(refs, ["m1@example.com", "m2@example.com", "m3@example.com"]);
        let long = Original { references: (0..30).map(|i| format!("r{i}@x")).collect(), ..original() };
        let (_, refs) = threading(&long);
        assert_eq!(refs.len(), 20);
        assert_eq!(refs[0], "r0@x");
        assert_eq!(refs.last().unwrap(), "m3@example.com");
    }

    #[test]
    fn quotes() {
        let (html, text) = reply_quote(&original(), 480);
        assert!(
            text.starts_with("2026年10月18日 08:00，张伟 <z@example.com> 写道：\n> 下周三开会。\n>\n>> 之前的话"),
            "{text}"
        );
        assert!(html.contains("<blockquote") && html.contains("下周三开会。<br>"), "{html}");
        assert!(html.contains("张伟 &lt;z@example.com&gt;"));
        let (html, text) = forward_quote(&original(), 480);
        assert!(
            text.contains(
                "发件人：张伟 <z@example.com>\n日期：2026年10月18日 08:00\n收件人：me@163.com，b@example.com"
            )
        );
        assert!(text.ends_with("> 之前的话"));
        assert!(html.contains("转发的邮件"));
    }

    #[test]
    fn as_text_includes_headers_and_attachments() {
        let o = Original { cc: vec![], text: "\n下周三开会。\n\n".into(), ..original() };
        assert_eq!(
            as_text(&o, &["议程.docx".into(), "a.pdf".into()], 480),
            "发件人：张伟 <z@example.com>\n日期：2026年10月18日 08:00\n收件人：me@163.com，b@example.com\n\
主题：会议\n\n下周三开会。\n\n附件：议程.docx，a.pdf\n"
        );
        assert!(as_text(&original(), &[], 480).contains("\n抄送：c@example.com，Z@example.com\n主题："));
        assert!(!as_text(&original(), &[], 480).contains("附件"));
    }

    #[test]
    fn in_english() {
        assert_eq!(
            attribution_in(&original(), 480, true),
            "On Sun, Oct 18, 2026 at 08:00, 张伟 <z@example.com> wrote:"
        );
        let o = Original { from: None, date: None, ..original() };
        assert_eq!(attribution_in(&o, 480, true), "the sender wrote:");
        let (html, text) = forward_quote_in(&original(), 480, true);
        assert!(
            text.starts_with(
                "---------- Forwarded message ----------\nFrom: 张伟 <z@example.com>\n\
Date: Sun, Oct 18, 2026 at 08:00\nTo: me@163.com, b@example.com\nCc: c@example.com, Z@example.com\nSubject: 会议\n"
            ),
            "{text}"
        );
        assert!(html.contains("Forwarded message"));
        let o = Original { cc: vec![], ..original() };
        assert!(
            as_text_in(&o, &["a.pdf".into(), "b.pdf".into()], 480, true).ends_with("\n\nAttachments: a.pdf, b.pdf\n")
        );
    }
}
