//! Mailbox role detection (inbox, trash, sent and so on). SPECIAL-USE and
//! XLIST attributes come first, then the localized names that Chinese and
//! English servers use. Neither Thunderbird nor Mailspring does the latter.

use yoji_imap::ListEntry;
use yoji_store::{ListedMailbox, Role};

fn by_attr(e: &ListEntry) -> Option<Role> {
    let table = [
        ("\\Inbox", Role::Inbox),
        ("\\Sent", Role::Sent),
        ("\\Drafts", Role::Drafts),
        ("\\Trash", Role::Trash),
        ("\\Junk", Role::Junk),
        ("\\Spam", Role::Junk),
        ("\\Archive", Role::Archive),
        ("\\All", Role::All),
        ("\\AllMail", Role::All),
        ("\\Flagged", Role::Flagged),
        ("\\Starred", Role::Flagged),
    ];
    table.iter().find(|(a, _)| e.has_attr(a)).map(|(_, r)| *r)
}

fn by_name(name: &str) -> Option<Role> {
    let leaf = name.rsplit(['/', '.']).next().unwrap_or(name).trim();
    let lower = leaf.to_lowercase();
    Some(match lower.as_str() {
        "inbox" | "收件箱" => Role::Inbox,
        "sent" | "sent items" | "sent messages" | "sent mail" | "已发送" | "已发送邮件" | "发件箱" => {
            Role::Sent
        }
        "drafts" | "draft" | "草稿箱" | "草稿" => Role::Drafts,
        "trash" | "deleted" | "deleted items" | "deleted messages" | "bin" | "已删除" | "已删除邮件" | "废件箱" => {
            Role::Trash
        }
        "junk" | "spam" | "junk e-mail" | "junk email" | "bulk mail" | "垃圾邮件" | "垃圾箱" => Role::Junk,
        "archive" | "archives" | "归档" | "存档" => Role::Archive,
        _ => return None,
    })
}

/// Merges a mailbox listed twice (Proton Bridge, DavMail, Zoho), as a
/// repeated line or as both INBOX and Inbox, into one entry with the
/// attributes of both. Mailspring had a crash loop over this.
fn dedupe(entries: &[ListEntry]) -> Vec<ListEntry> {
    let mut out: Vec<ListEntry> = Vec::with_capacity(entries.len());
    for e in entries {
        let same = |o: &ListEntry| {
            o.wire == e.wire || (o.wire.eq_ignore_ascii_case("INBOX") && e.wire.eq_ignore_ascii_case("INBOX"))
        };
        match out.iter_mut().find(|o| same(o)) {
            Some(o) => {
                for a in &e.attrs {
                    if !o.has_attr(a) {
                        o.attrs.push(a.clone());
                    }
                }
            }
            None => out.push(e.clone()),
        }
    }
    out
}

/// Converts the LIST result into the store's form. When two mailboxes claim
/// a role, the one with the attribute wins over the one matched by name.
///
/// Gmail's Important folder is not synced. It repeats the inbox, sorted by
/// Gmail's guess, and would only double the work.
pub fn interpret(entries: &[ListEntry]) -> Vec<ListedMailbox> {
    let mut out: Vec<ListedMailbox> = dedupe(entries)
        .iter()
        .map(|e| {
            let selectable = !e.has_attr("\\Noselect") && !e.has_attr("\\NonExistent") && !e.has_attr("\\Important");
            let role = if e.wire.eq_ignore_ascii_case("INBOX") { Some(Role::Inbox) } else { by_attr(e) };
            ListedMailbox {
                path_wire: e.wire.clone(),
                name: if e.wire.eq_ignore_ascii_case("INBOX") { "INBOX".into() } else { e.name.clone() },
                delimiter: e.delimiter.clone(),
                role,
                attrs: e.attrs.clone(),
                selectable,
            }
        })
        .collect();
    for i in 0..out.len() {
        if out[i].role.is_some() {
            continue;
        }
        if let Some(role) =
            by_name(&out[i].name).filter(|r| out[i].selectable && out.iter().all(|m| m.role != Some(*r)))
        {
            out[i].role = Some(role);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(attrs: &[&str], wire: &str, name: &str) -> ListEntry {
        ListEntry {
            attrs: attrs.iter().map(|a| a.to_string()).collect(),
            delimiter: Some("/".into()),
            wire: wire.into(),
            name: name.into(),
        }
    }

    #[test]
    fn reads_163_list() {
        let listed = interpret(&[
            e(&[], "INBOX", "INBOX"),
            e(&["\\Drafts"], "&g0l6P3ux-", "草稿箱"),
            e(&["\\Sent"], "&XfJT0ZAB-", "已发送"),
            e(&["\\Trash"], "&XfJSIJZk-", "已删除"),
            e(&["\\Junk"], "&V4NXPpCuTvY-", "垃圾邮件"),
            e(&[], "&Xn9USpCuTvY-", "广告邮件"),
            e(&[], "Archives", "Archives"),
        ]);
        let roles: Vec<Option<Role>> = listed.iter().map(|m| m.role).collect();
        assert_eq!(
            roles,
            [
                Some(Role::Inbox),
                Some(Role::Drafts),
                Some(Role::Sent),
                Some(Role::Trash),
                Some(Role::Junk),
                None,
                Some(Role::Archive)
            ]
        );
    }

    #[test]
    fn reads_gmail_list() {
        let listed = interpret(&[
            e(&["\\HasNoChildren"], "INBOX", "INBOX"),
            e(&["\\HasChildren", "\\Noselect"], "[Gmail]", "[Gmail]"),
            e(&["\\All", "\\HasNoChildren"], "[Gmail]/All Mail", "[Gmail]/All Mail"),
            e(&["\\Drafts"], "[Gmail]/Drafts", "[Gmail]/Drafts"),
            e(&["\\Important"], "[Gmail]/Important", "[Gmail]/Important"),
            e(&["\\Sent"], "[Gmail]/Sent Mail", "[Gmail]/Sent Mail"),
            e(&["\\Junk"], "[Gmail]/Spam", "[Gmail]/Spam"),
            e(&["\\Flagged"], "[Gmail]/Starred", "[Gmail]/Starred"),
            e(&["\\Trash"], "[Gmail]/Trash", "[Gmail]/Trash"),
            e(&[], "Receipts", "Receipts"),
        ]);
        let synced: Vec<(&str, Option<Role>)> =
            listed.iter().filter(|m| m.selectable).map(|m| (m.path_wire.as_str(), m.role)).collect();
        assert_eq!(
            synced,
            [
                ("INBOX", Some(Role::Inbox)),
                ("[Gmail]/All Mail", Some(Role::All)),
                ("[Gmail]/Drafts", Some(Role::Drafts)),
                ("[Gmail]/Sent Mail", Some(Role::Sent)),
                ("[Gmail]/Spam", Some(Role::Junk)),
                ("[Gmail]/Starred", Some(Role::Flagged)),
                ("[Gmail]/Trash", Some(Role::Trash)),
                ("Receipts", None),
            ]
        );
    }

    #[test]
    fn merges_duplicate_listings() {
        // Proton Bridge.
        let listed = interpret(&[
            e(&[], "INBOX", "INBOX"),
            e(&["\\Sent"], "Sent", "Sent"),
            e(&[], "Inbox", "Inbox"),
            e(&["\\HasNoChildren"], "Sent", "Sent"),
            e(&["\\Noselect"], "Folders", "Folders"),
            e(&[], "Folders/工作", "Folders/工作"),
        ]);
        assert_eq!(
            listed.iter().map(|m| m.path_wire.as_str()).collect::<Vec<_>>(),
            ["INBOX", "Sent", "Folders", "Folders/工作"]
        );
        assert_eq!(listed[1].attrs, ["\\Sent", "\\HasNoChildren"]);
        assert_eq!(listed[1].role, Some(Role::Sent));
    }

    #[test]
    fn names_fill_in_only_missing_roles() {
        let listed = interpret(&[
            e(&["\\Noselect"], "[Gmail]", "[Gmail]"),
            e(&["\\Trash"], "Bin2", "Bin2"),
            e(&[], "Trash", "Trash"),
        ]);
        assert!(!listed[0].selectable);
        assert_eq!(listed[1].role, Some(Role::Trash));
        assert_eq!(listed[2].role, None);
        assert_eq!(interpret(&[e(&[], "INBOX.已发送邮件", "INBOX.已发送邮件")])[0].role, Some(Role::Sent));
    }
}
