//! Operations a user action queues for a set of locations. Each location
//! goes to its own account's trash, archive or inbox.

use std::collections::BTreeMap;

use yoji_store::{AccountId, Flags, LocationId, MailboxId, OpKind, Role, Store};

use crate::lang::{en, pick};
use crate::names::shown_name;

/// The actions, as the UI and yoji-cli name them.
pub const ACTIONS: &[&str] =
    &["read", "unread", "flag", "unflag", "delete", "archive", "junk", "not_junk", "move", "copy"];

/// Returns whether `action` changes flags only. Such an action applies to
/// every location of a message rather than to one copy of it.
pub fn flags_only(action: &str) -> bool {
    matches!(action, "read" | "unread" | "flag" | "unflag")
}

/// Returns whether `action` needs a destination folder.
pub fn needs_folder(action: &str) -> bool {
    matches!(action, "move" | "copy")
}

/// Operations planned for one action.
#[derive(Debug, Clone, PartialEq)]
pub struct Planned {
    /// Name shown for undo and failures, such as "删除（3 封）".
    pub label: String,
    pub parts: Vec<(OpKind, Vec<LocationId>)>,
    /// Accounts whose tasks must run the operations.
    pub accounts: Vec<AccountId>,
}

/// Plans `action` on `locations`, which can span several mailboxes and
/// accounts. `dest` is the folder for `move` and `copy`.
pub fn plan(store: &Store, action: &str, locations: &[LocationId], dest: Option<MailboxId>) -> Result<Planned, String> {
    let e = |e: yoji_store::Error| e.to_string();
    let mut by_mailbox: BTreeMap<MailboxId, Vec<LocationId>> = BTreeMap::new();
    for &l in locations {
        if let Some((_, mailbox)) = store.location(l).map_err(e)? {
            by_mailbox.entry(mailbox).or_default().push(l);
        }
    }
    if by_mailbox.is_empty() {
        return Err("这封邮件已经不在了".into());
    }
    let dest_mb = match dest {
        Some(d) => Some(store.mailbox(d).map_err(e)?),
        None => None,
    };
    let flags = |add: Flags, remove: Flags| OpKind::Flags { add, remove };
    let mut label = String::new();
    let mut parts = Vec::new();
    let mut accounts = Vec::new();
    for (mailbox, locs) in by_mailbox {
        let mb = store.mailbox(mailbox).map_err(e)?;
        let account = mb.account_id;
        let by_role = |roles: &[Role], what: &str| -> Result<MailboxId, String> {
            for &role in roles {
                if let Some(m) = store.mailbox_by_role(account, role).map_err(e)? {
                    return Ok(m.id);
                }
            }
            Err(format!("这个账号没有{what}文件夹"))
        };
        let mut to_junk = action == "junk";
        let (l, kind) = match action {
            "read" => (pick("标为已读", "Mark as read").to_owned(), flags(Flags::SEEN, Flags::NONE)),
            "unread" => (pick("标为未读", "Mark as unread").to_owned(), flags(Flags::NONE, Flags::SEEN)),
            "flag" => (pick("加星标", "Star").to_owned(), flags(Flags::FLAGGED, Flags::NONE)),
            "unflag" => (pick("去掉星标", "Unstar").to_owned(), flags(Flags::NONE, Flags::FLAGGED)),
            "delete" if mb.role == Some(Role::Trash) => {
                (pick("彻底删除", "Delete forever").to_owned(), OpKind::Expunge)
            }
            "delete" => (pick("删除", "Delete").to_owned(), OpKind::Move { dest: by_role(&[Role::Trash], "已删除")? }),
            // Gmail has no archive folder. Archived mail is mail that is only
            // in All Mail.
            "archive" => (
                pick("归档", "Archive").to_owned(),
                OpKind::Move { dest: by_role(&[Role::Archive, Role::All], "归档")? },
            ),
            "junk" => (
                pick("移到垃圾邮件", "Move to junk").to_owned(),
                OpKind::Move { dest: by_role(&[Role::Junk], "垃圾邮件")? },
            ),
            "not_junk" => (
                pick("移回收件箱", "Move back to inbox").to_owned(),
                OpKind::Move { dest: by_role(&[Role::Inbox], "收件")? },
            ),
            "move" => {
                let d = dest_mb.as_ref().ok_or("没有选目标文件夹")?;
                if d.account_id != account {
                    return Err("邮件不能移到另一个账号的文件夹".into());
                }
                to_junk = d.junk_like();
                let to = shown_name(d.role, &d.name);
                let l = if en() { format!("Move to “{to}”") } else { format!("移动到「{to}」") };
                (l, OpKind::Move { dest: d.id })
            }
            "copy" => {
                let d = dest_mb.as_ref().ok_or("没有选目标文件夹")?;
                if d.account_id != account {
                    return Err("邮件不能复制到另一个账号的文件夹".into());
                }
                let to = shown_name(d.role, &d.name);
                let l = if en() { format!("Copy to “{to}”") } else { format!("复制到「{to}」") };
                (l, OpKind::Copy { dest: d.id })
            }
            other => return Err(format!("不认识的操作 {other}")),
        };
        label = l;
        // Mark as read when moving to junk. A yoji on another machine sees the
        // message leave the inbox for junk just as when the server reclassifies
        // it, and counts only unread mail (yoji_store's FROM_INBOX).
        if to_junk {
            parts.push((flags(Flags::SEEN, Flags::NONE), locs.clone()));
        }
        parts.push((kind, locs));
        if !accounts.contains(&account) {
            accounts.push(account);
        }
    }
    let label = match locations.len() {
        0 | 1 => label,
        n if en() => format!("{label} ({n} messages)"),
        n => format!("{label}（{n} 封）"),
    };
    Ok(Planned { label, parts, accounts })
}
