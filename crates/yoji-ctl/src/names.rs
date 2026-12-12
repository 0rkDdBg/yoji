//! Folders as the user sees them.

use yoji_store::Role;

use crate::lang::pick;

/// Returns a folder's display name. A folder with a role is named after the
/// role (Gmail calls its sent folder "[Gmail]/Sent Mail", QQ "Sent
/// Messages"). Other folders show their path without Gmail's "[Gmail]/"
/// prefix.
pub fn shown_name(role: Option<Role>, name: &str) -> String {
    let by_role = match role {
        Some(Role::Inbox) => pick("收件箱", "Inbox"),
        Some(Role::Drafts) => pick("草稿箱", "Drafts"),
        Some(Role::Sent) => pick("已发送", "Sent"),
        Some(Role::Trash) => pick("已删除", "Trash"),
        Some(Role::Junk) => pick("垃圾邮件", "Junk"),
        Some(Role::Archive) => pick("归档", "Archive"),
        Some(Role::All) => pick("所有邮件", "All Mail"),
        Some(Role::Flagged) => pick("星标邮件", "Starred"),
        None => {
            let bare = ["[Gmail]/", "[Google Mail]/"].iter().find_map(|p| name.strip_prefix(p)).unwrap_or(name);
            return bare.to_owned();
        }
    };
    by_role.to_owned()
}

/// Returns where a folder goes in a list: the inbox first, then the other
/// roles, then the user's own folders.
pub fn role_rank(role: Option<Role>) -> u8 {
    match role {
        Some(Role::Inbox) => 0,
        Some(Role::Flagged) => 1,
        Some(Role::Drafts) => 2,
        Some(Role::Sent) => 3,
        Some(Role::Archive) => 4,
        Some(Role::All) => 5,
        Some(Role::Trash) => 6,
        Some(Role::Junk) => 7,
        None => 8,
    }
}
