//! Text output of yoji-cli: replies formatted for reading in a terminal or
//! by an agent. `--json` prints the replies as they are instead.

use std::fmt::Write as _;

use serde::de::DeserializeOwned;
use yoji_ctl::lang::pick;
use yoji_ctl::pick;
use yoji_ctl::proto::{self, Outcome};

use crate::Command;

fn parse<T: DeserializeOwned>(value: serde_json::Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(|e| e.to_string())
}

/// Returns whether a reply reports success. A send that failed is a failure.
pub fn succeeded(value: &serde_json::Value) -> bool {
    value.get("status").and_then(|s| s.as_str()) != Some("failed")
}

/// Formats a reply to `command` as text.
pub fn text(command: &Command, value: serde_json::Value) -> Result<String, String> {
    let mut out = String::new();
    match command {
        Command::Status => status(&mut out, parse(value)?),
        Command::Folders { .. } => {
            for f in parse::<Vec<proto::Folder>>(value)? {
                let counts = if f.junk_like {
                    pick!("{} 封，{} 封来自收件箱", "{} messages, {} from the inbox", f.total, f.from_inbox)
                } else {
                    pick!("{} 封，{} 封未读", "{} messages, {} unread", f.total, f.unread)
                };
                let role = f.role.map(|r| format!(" [{r}]")).unwrap_or_default();
                let _ = writeln!(out, "{:>5}  {}{role} · {}  ({counts})", f.id, f.name, f.account);
            }
        }
        Command::List { .. } | Command::Search { .. } | Command::Thread { .. } => listing(&mut out, parse(value)?),
        Command::Show { .. } => message(&mut out, parse(value)?),
        Command::Act { .. } => {
            let a: proto::Acted = parse(value)?;
            let _ = writeln!(out, "{}", a.label);
        }
        Command::Sync { .. } => {
            let s: proto::Synced = parse(value)?;
            if !s.done {
                let _ = writeln!(out, "{}", pick("有的账号还没查完", "Some accounts have not finished"));
            }
            accounts(&mut out, &s.accounts);
        }
        Command::Write(_) | Command::Draft { .. } => draft(&mut out, &parse(value)?),
        Command::Outbox => {
            let drafts: Vec<proto::DraftInfo> = parse(value)?;
            if drafts.is_empty() {
                let _ = writeln!(out, "{}", pick("发件箱是空的", "The outbox is empty"));
            }
            for d in drafts {
                let when = d.send_at.map(|t| format!(" {t}")).unwrap_or_default();
                let error = d.error.map(|e| format!("  {e}")).unwrap_or_default();
                let _ = writeln!(out, "{:>5}  {}{when}  {}  {}{error}", d.id, d.state, d.to.join(", "), d.subject);
            }
        }
        Command::Discard { .. } | Command::Send { .. } | Command::Wait { .. } => {
            let s: proto::Sending = parse(value)?;
            let _ = writeln!(out, "{} {}: {}", pick("草稿", "Draft"), s.draft, outcome(&s.outcome));
        }
        Command::Raw { .. } | Command::Attachment { .. } => {}
    }
    Ok(out)
}

fn outcome(o: &Outcome) -> String {
    match o {
        Outcome::Sent => pick("已发出", "sent").into(),
        Outcome::Failed { error, unsure: false } => pick!("没发出去：{}", "not sent: {}", error),
        Outcome::Failed { error, unsure: true } => pick!("不确定发出去没有：{}", "maybe sent: {}", error),
        Outcome::Retry { at, error } => {
            pick!("没发出去，{} 再试（{}）", "not sent, retried at {} ({})", at, error)
        }
        Outcome::Discarded => pick("已丢弃", "discarded").into(),
        Outcome::Kept => pick("没发，留作草稿", "not sent, kept as a draft").into(),
        Outcome::Scheduled { at } => pick!("定时在 {} 发出", "scheduled for {}", at),
        Outcome::Pending { why } => pick!("还没有结果：{}", "no outcome yet: {}", why),
    }
}

fn accounts(out: &mut String, accounts: &[proto::AccountStatus]) {
    for a in accounts {
        let error = a.error.as_ref().map(|e| format!("  {e}")).unwrap_or_default();
        let checked = match &a.inbox_checked {
            Some(t) => pick!("，收件箱 {} 查过", ", inbox checked {}", t),
            None => String::new(),
        };
        let _ = writeln!(out, "{:>3}  {}  {}{checked}{error}", a.id, a.email, a.state);
    }
}

fn status(out: &mut String, s: proto::Status) {
    let by = match s.by.as_str() {
        "app" => pick("yoji 开着，由它回答", "yoji is running and answered"),
        _ => pick("yoji 没开着，yoji-cli 自己读的数据", "yoji is not running. yoji-cli read the data itself"),
    };
    let _ = writeln!(out, "{by}");
    let _ = writeln!(out, "{}: {}", pick("数据", "Data"), s.data_dir);
    let confirm = if s.confirm_send {
        pick("发信要你在 yoji 里确认（[cli] confirm_send）", "Sending waits for the user in yoji ([cli] confirm_send)")
    } else {
        pick("发信不用确认", "Sending needs no confirmation")
    };
    let _ = writeln!(out, "{confirm}");
    accounts(out, &s.accounts);
}

fn flags(r: &proto::Row) -> String {
    let mut f = String::new();
    f.push(if r.unread { 'U' } else { ' ' });
    f.push(if r.flagged { '*' } else { ' ' });
    f.push(if r.answered { 'R' } else { ' ' });
    f.push(if r.attachments { '@' } else { ' ' });
    f.push(if r.pending { '~' } else { ' ' });
    f
}

fn listing(out: &mut String, l: proto::Listing) {
    let _ = writeln!(out, "{} ({})", l.what, l.rows.len());
    for p in &l.problems {
        let _ = writeln!(out, "{}: {p}", pick("没看懂", "Not understood"));
    }
    for r in &l.rows {
        let date = r.date.as_deref().unwrap_or("");
        let _ = writeln!(out, "{:>7}  {date:<16}  {}  {}  {}  [{}]", r.id, flags(r), r.from, r.subject, r.folder);
    }
    if !l.rows.is_empty() {
        let _ = writeln!(
            out,
            "{}",
            pick(
                "U 未读  * 星标  R 已回复  @ 附件  ~ 还没同步到服务器",
                "U unread  * starred  R answered  @ attachments  ~ not on the server yet"
            )
        );
    }
}

fn header(out: &mut String, name: &str, value: &str) {
    if !value.is_empty() {
        let _ = writeln!(out, "{name}: {value}");
    }
}

fn message(out: &mut String, m: proto::Message) {
    header(out, "From", m.from.as_deref().unwrap_or(""));
    header(out, "Reply-To", &m.reply_to.join(", "));
    header(out, "To", &m.to.join(", "));
    header(out, "Cc", &m.cc.join(", "));
    header(out, "Date", m.date.as_deref().unwrap_or(""));
    header(out, "Subject", m.subject.as_deref().unwrap_or(""));
    header(out, pick("账号", "Account"), &m.account);
    header(out, pick("文件夹", "Folders"), &m.folders.join(", "));
    let mut state = Vec::new();
    if m.unread {
        state.push(pick("未读", "unread"));
    }
    if m.flagged {
        state.push(pick("星标", "starred"));
    }
    if m.answered {
        state.push(pick("已回复", "answered"));
    }
    header(out, pick("状态", "Flags"), &state.join(", "));
    header(out, pick("会话", "Thread"), &m.thread.to_string());
    for a in &m.attachments {
        let name = a.name.as_deref().unwrap_or("");
        let inline = if a.inline { pick("（正文里的图）", " (inline image)") } else { "" };
        let _ = writeln!(
            out,
            "{} {}: {name}  {}  {}{inline}",
            pick("附件", "Attachment"),
            a.index,
            a.content_type,
            size(a.size)
        );
    }
    if let Some(e) = &m.error {
        let _ = writeln!(out, "\n{e}");
    }
    if let Some(body) = &m.body {
        let _ = writeln!(out, "\n{}", body.trim_end());
    }
}

fn size(bytes: usize) -> String {
    match bytes {
        b if b < 1024 => format!("{b} B"),
        b if b < 1024 * 1024 => format!("{} KB", b.div_ceil(1024)),
        b => format!("{:.1} MB", b as f64 / (1024.0 * 1024.0)),
    }
}

fn draft(out: &mut String, d: &proto::DraftInfo) {
    let _ = writeln!(out, "{} {} ({}, {})", pick("草稿", "Draft"), d.id, d.kind, d.state);
    header(out, "From", &d.from);
    header(out, "To", &d.to.join(", "));
    header(out, "Cc", &d.cc.join(", "));
    header(out, "Bcc", &d.bcc.join(", "));
    header(out, "Subject", &d.subject);
    if let Some(e) = &d.error {
        header(out, pick("出错", "Error"), e);
    }
    if let Some(t) = &d.send_at {
        header(out, pick("发出时间", "Send at"), t);
    }
    for a in &d.attachments {
        let _ = writeln!(out, "{}: {}  {}", pick("附件", "Attachment"), a.name, size(a.size.max(0) as usize));
    }
    let format = if d.plain { pick("纯文本", "plain text") } else { pick("富文本", "rich text") };
    let quote = if d.quote { pick("，附原文", ", quoting the original") } else { "" };
    let _ = writeln!(out, "({format}{quote})\n\n{}", d.body.trim_end());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_send_is_failure() {
        let sent = serde_json::json!({ "draft": 3, "status": "sent" });
        let failed = serde_json::json!({ "draft": 3, "status": "failed", "error": "x", "unsure": false });
        assert!(succeeded(&sent));
        assert!(!succeeded(&failed));
        assert!(succeeded(&serde_json::json!([{ "status": "failed" }])), "only a send reply counts");
    }

    #[test]
    fn row_flags_line_up() {
        let row = proto::Row {
            id: 1,
            thread: 1,
            account: String::new(),
            folder: String::new(),
            date: None,
            from: String::new(),
            subject: String::new(),
            snippet: None,
            unread: true,
            flagged: false,
            answered: true,
            attachments: true,
            pending: false,
        };
        assert_eq!(flags(&row), "U R@ ");
    }

    #[test]
    fn sizes_read_well() {
        assert_eq!(size(10), "10 B");
        assert_eq!(size(1500), "2 KB");
        assert_eq!(size(3 * 1024 * 1024), "3.0 MB");
    }
}
