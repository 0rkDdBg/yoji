//! Filter rules from the `[[filter]]` tables of rules.toml. They decide what
//! happens to mail as it arrives in the inbox. The same rules can be run over
//! a folder's mail on demand.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use yoji_store::{AccountId, Flags, LocationId, Mailbox, MailboxId, MessageDetail, MessageId, OpKind, Role, Store};

use crate::lang::{en, pick};
use crate::rules::Rule;

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(try_from = "Raw")]
pub struct Filter {
    /// Conditions. The filter applies when any of them matches.
    when: Vec<Rule>,
    /// Address of the only account whose mail the filter applies to.
    account: Option<String>,
    dest: Option<Dest>,
    read: bool,
    star: bool,
}

/// Where a filter sends mail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dest {
    /// A folder given by its full name, or by its last component when no
    /// other folder of the account shares it.
    Folder(String),
    Archive,
    Trash,
    Junk,
}

/// A filter as written.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    when: When,
    account: Option<String>,
    #[serde(rename = "move")]
    move_to: Option<String>,
    #[serde(default)]
    archive: bool,
    #[serde(default)]
    delete: bool,
    #[serde(default)]
    junk: bool,
    #[serde(default)]
    read: bool,
    #[serde(default)]
    star: bool,
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum When {
    One(String),
    Any(Vec<String>),
}

impl TryFrom<Raw> for Filter {
    type Error = String;

    fn try_from(raw: Raw) -> Result<Filter, String> {
        let texts = match raw.when {
            When::One(t) => vec![t],
            When::Any(ts) => ts,
        };
        let shown = texts.join("」「");
        if texts.is_empty() {
            return Err("有一条过滤规则的 when 是空的".into());
        }
        let when = texts.into_iter().map(Rule::try_from).collect::<Result<Vec<_>, _>>()?;
        let mut dests = Vec::new();
        if let Some(name) = raw.move_to.map(|n| n.trim().to_owned()) {
            if name.is_empty() {
                return Err(format!("过滤规则「{shown}」的 move 是空的"));
            }
            dests.push(Dest::Folder(name));
        }
        for (on, dest) in [(raw.archive, Dest::Archive), (raw.delete, Dest::Trash), (raw.junk, Dest::Junk)] {
            if on {
                dests.push(dest);
            }
        }
        if dests.len() > 1 {
            return Err(format!("过滤规则「{shown}」写了不止一个去处（move、archive、delete、junk 只能写一个）"));
        }
        let dest = dests.pop();
        if dest.is_none() && !raw.read && !raw.star {
            return Err(format!("过滤规则「{shown}」什么也没做：写个去处，或者 read、star"));
        }
        let account = raw.account.map(|a| a.trim().to_lowercase()).filter(|a| !a.is_empty());
        Ok(Filter { when, account, dest, read: raw.read, star: raw.star })
    }
}

impl Filter {
    fn applies(&self, email: &str, m: &MessageDetail) -> bool {
        self.account.as_ref().is_none_or(|a| a.eq_ignore_ascii_case(email)) && self.when.iter().any(|r| r.matches(m))
    }

    /// Returns a one-line summary of the filter for the settings window.
    pub fn shown(&self) -> Shown {
        let mut does: Vec<String> = Vec::new();
        match &self.dest {
            Some(Dest::Folder(f)) if en() => does.push(format!("move to “{f}”")),
            Some(Dest::Folder(f)) => does.push(format!("移到「{f}」")),
            Some(Dest::Archive) => does.push(pick("归档", "archive").into()),
            Some(Dest::Trash) => does.push(pick("删除", "delete").into()),
            Some(Dest::Junk) => does.push(pick("移到垃圾邮件", "move to junk").into()),
            None => {}
        }
        if self.read {
            does.push(pick("标为已读", "mark as read").into());
        }
        if self.star {
            does.push(pick("加星标", "star").into());
        }
        Shown {
            when: self.when.iter().map(|r| r.to_string()).collect(),
            account: self.account.clone(),
            does: does.join(pick("，", ", ")),
        }
    }
}

/// A filter as listed in the settings window.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Shown {
    /// Conditions. The filter applies when any of them matches.
    pub when: Vec<String>,
    pub account: Option<String>,
    pub does: String,
}

/// Combined effect of the filters on one message.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Effect {
    pub read: bool,
    pub star: bool,
    pub dest: Option<Dest>,
}

/// Returns the combined effect of `filters` on a message. Matching filters
/// are applied in order and their actions add up. The first one with a
/// destination is the last one considered.
pub fn effect(filters: &[Filter], email: &str, m: &MessageDetail) -> Effect {
    let mut e = Effect::default();
    for f in filters.iter().filter(|f| f.applies(email, m)) {
        e.read |= f.read;
        e.star |= f.star;
        if f.dest.is_some() {
            e.dest = f.dest.clone();
            break;
        }
    }
    e
}

/// Resolves `dest` to one of the account's folders.
fn folder(dest: &Dest, boxes: &[Mailbox], email: &str) -> Result<MailboxId, String> {
    let by_role = |roles: &[Role], what: &str| {
        roles
            .iter()
            .find_map(|&r| boxes.iter().find(|b| b.role == Some(r) && b.selectable))
            .map(|b| b.id)
            .ok_or_else(|| format!("{email} 没有{what}文件夹"))
    };
    match dest {
        Dest::Archive => by_role(&[Role::Archive, Role::All], "归档"),
        Dest::Trash => by_role(&[Role::Trash], "已删除"),
        Dest::Junk => by_role(&[Role::Junk], "垃圾邮件"),
        Dest::Folder(name) => {
            let selectable = || boxes.iter().filter(|b| b.selectable);
            if let Some(b) = selectable().find(|b| b.name == *name || b.name.eq_ignore_ascii_case(name)) {
                return Ok(b.id);
            }
            let leaf = |b: &Mailbox| match b.delimiter.as_deref().filter(|d| !d.is_empty()) {
                Some(d) => b.name.rsplit(d).next().unwrap_or(&b.name).to_owned(),
                None => b.name.clone(),
            };
            let found: Vec<&Mailbox> = selectable().filter(|b| leaf(b).eq_ignore_ascii_case(name)).collect();
            match found.as_slice() {
                [b] => Ok(b.id),
                [] => Err(format!("{email} 没有叫「{name}」的文件夹")),
                _ => Err(format!("{email} 有好几个叫「{name}」的文件夹，写完整名字")),
            }
        }
    }
}

/// A message to run the filters on, with its location.
pub struct Target {
    pub location: LocationId,
    pub mailbox: MailboxId,
    pub flags: Flags,
    pub message: MessageDetail,
}

/// Summary of what running the filters queued.
#[derive(Debug, Default)]
pub struct Outcome {
    /// Number of messages that were changed.
    pub count: usize,
    /// Messages that need no notification because they were moved or marked
    /// read.
    pub handled: HashSet<MessageId>,
    pub accounts: BTreeSet<AccountId>,
    /// Missing folders, each reported once.
    pub problems: BTreeSet<String>,
}

/// Returns the operations the filters ask for, flag changes before moves.
fn plan(
    filters: &[Filter],
    targets: &[Target],
    email: impl Fn(AccountId) -> String,
    mut boxes: impl FnMut(AccountId) -> Vec<Mailbox>,
) -> (Vec<(OpKind, Vec<LocationId>)>, Outcome) {
    let mut out = Outcome::default();
    let mut folders: HashMap<AccountId, Vec<Mailbox>> = HashMap::new();
    let mut flags: BTreeMap<u32, Vec<LocationId>> = BTreeMap::new();
    let mut moves: BTreeMap<MailboxId, Vec<LocationId>> = BTreeMap::new();
    for t in targets {
        let account = t.message.account_id;
        let address = email(account);
        let e = effect(filters, &address, &t.message);
        let dest = e.dest.as_ref().and_then(|d| {
            let boxes = folders.entry(account).or_insert_with(|| boxes(account));
            match folder(d, boxes, &address) {
                Ok(id) => (id != t.mailbox).then_some(id),
                Err(problem) => {
                    out.problems.insert(problem);
                    None
                }
            }
        });
        let mut add = Flags::NONE;
        // Mark mail moved to junk as read, as a manual move to junk does.
        if e.read || (dest.is_some() && e.dest == Some(Dest::Junk)) {
            add = add.union(Flags::SEEN);
        }
        if e.star {
            add = add.union(Flags::FLAGGED);
        }
        let add = add.difference(t.flags);
        if !add.is_empty() {
            flags.entry(add.0).or_default().push(t.location);
        }
        if let Some(d) = dest {
            moves.entry(d).or_default().push(t.location);
        }
        if !add.is_empty() || dest.is_some() {
            out.count += 1;
            out.accounts.insert(account);
        }
        if dest.is_some() || e.read {
            out.handled.insert(t.message.message_id);
        }
    }
    let parts = flags
        .into_iter()
        .map(|(add, locs)| (OpKind::Flags { add: Flags(add), remove: Flags::NONE }, locs))
        .chain(moves.into_iter().map(|(dest, locs)| (OpKind::Move { dest }, locs)))
        .collect();
    (parts, out)
}

/// Runs `filters` over `targets` and queues the result as one action. A single
/// undo reverts it, except with `quiet` (yoji ran the filters on its own).
pub fn run(store: &mut Store, filters: &[Filter], targets: &[Target], quiet: bool) -> yoji_store::Result<Outcome> {
    let accounts = store.accounts()?;
    let email = |id: AccountId| accounts.iter().find(|a| a.id == id).map(|a| a.email.clone()).unwrap_or_default();
    let (parts, outcome) = plan(filters, targets, email, |id| store.mailboxes(id).unwrap_or_default());
    if !parts.is_empty() {
        let label = format!("过滤规则（{} 封）", outcome.count);
        if quiet {
            store.enqueue_quiet(&label, &parts)?;
        } else {
            store.enqueue_many(&label, &parts)?;
        }
    }
    Ok(outcome)
}

/// Returns new mail in an inbox as filter targets.
pub fn new_in(store: &Store, mailbox: MailboxId, messages: &[MessageId]) -> Vec<Target> {
    messages
        .iter()
        .filter_map(|&id| {
            let message = store.message(id).ok()?;
            let &(location, mailbox, flags) = message.locations.iter().find(|l| l.1 == mailbox)?;
            Some(Target { location, mailbox, flags, message })
        })
        .collect()
}

/// Returns everything a folder's list shows as filter targets, including
/// unified folders.
pub fn listed_in(store: &Store, mailbox: MailboxId) -> yoji_store::Result<Vec<Target>> {
    let rows = store.list(mailbox, 0, 1_000_000)?;
    Ok(rows
        .into_iter()
        .filter_map(|r| {
            let message = store.message(r.message_id).ok()?;
            Some(Target { location: r.location_id, mailbox: r.mailbox_id, flags: r.flags, message })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use yoji_store::Addr;

    fn filters(text: &str) -> Result<Vec<Filter>, String> {
        crate::rules::parse(text).map(|r| r.filter)
    }

    #[test]
    fn shows_filter_in_one_line() {
        let f = filters(
            "[[filter]]\nwhen = [\"From:@GitHub.com subject:CI\", \"octocat\"]\naccount = \"Me@a.com\"\nmove = \"GitHub\"\nread = true\n\
             [[filter]]\nwhen = \"to:boss\"\nstar = true\n",
        )
        .unwrap();
        let shown: Vec<_> = f.iter().map(Filter::shown).collect();
        assert_eq!(shown[0].when, ["from:@github.com subject:ci", "octocat"]);
        assert_eq!(
            (shown[0].account.as_deref(), shown[0].does.as_str()),
            (Some("me@a.com"), "移到「GitHub」，标为已读")
        );
        assert_eq!((shown[1].when.join(""), shown[1].does.as_str()), ("to:boss".into(), "加星标"));
    }

    fn message(id: MessageId, account: AccountId, from: &str, subject: &str) -> MessageDetail {
        MessageDetail {
            message_id: id,
            account_id: account,
            thread_id: id,
            msgid: None,
            date: None,
            from_name: None,
            from_addr: Some(from.into()),
            to: vec![Addr { name: None, addr: "me@example.com".into() }],
            cc: vec![],
            subject: Some(subject.into()),
            has_attachments: false,
            body_state: 0,
            charset_override: None,
            locations: vec![],
        }
    }

    fn mailbox(id: MailboxId, name: &str, role: Option<Role>) -> Mailbox {
        Mailbox {
            id,
            account_id: 1,
            path_wire: name.into(),
            name: name.into(),
            delimiter: Some("/".into()),
            role,
            selectable: true,
            uidvalidity: None,
            uidnext: None,
            highestmodseq: None,
            exists_count: None,
            server_unseen: None,
            lowest_uid: None,
            highest_uid: None,
            backfill_done: false,
            last_new_check: None,
            last_flag_sweep: None,
            last_full_sweep: None,
        }
    }

    #[test]
    fn parses_and_validates_filters() {
        assert_eq!(filters("").unwrap(), []);
        let f = filters(
            "[[filter]]\nwhen = \"from:github\"\nmove = \"GitHub\"\nread = true\n\
             [[filter]]\nwhen = [\"subject:发票\", \"from:billing\"]\naccount = \"Me@Example.com\"\nstar = true\n",
        )
        .unwrap();
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].dest, Some(Dest::Folder("GitHub".into())));
        assert_eq!(f[1].when.len(), 2);
        assert_eq!(f[1].account.as_deref(), Some("me@example.com"));
        let wrong = |text: &str, says: &str| {
            let e = filters(text).unwrap_err();
            assert!(e.contains(says), "{e}");
        };
        wrong("[[filter]]\nwhen = \"x\"\nmove = \"A\"\njunk = true\n", "不止一个去处");
        wrong("[[filter]]\nwhen = \"x\"\n", "什么也没做");
        wrong("[[filter]]\nwhen = \"form:x\"\nread = true\n", "form");
        wrong("[[filter]]\nwhen = []\nread = true\n", "空的");
        wrong("[[filter]]\nwhen = \"x\"\nmove = \" \"\n", "move 是空的");
        wrong("[[filter]]\nwhen = \"x\"\ncopy = \"A\"\n", "copy");
    }

    #[test]
    fn effects_add_up_until_first_destination() {
        let f = filters(
            "[[filter]]\nwhen = \"github\"\nstar = true\n\
             [[filter]]\nwhen = \"subject:ci\"\narchive = true\n\
             [[filter]]\nwhen = \"github\"\nread = true\ndelete = true\n\
             [[filter]]\nwhen = \"github\"\njunk = true\n",
        )
        .unwrap();
        let ci = message(1, 1, "notifications@github.com", "ci failed");
        assert_eq!(effect(&f, "me@example.com", &ci), Effect { read: false, star: true, dest: Some(Dest::Archive) });
        let pr = message(2, 1, "notifications@github.com", "new PR");
        assert_eq!(effect(&f, "me@example.com", &pr), Effect { read: true, star: true, dest: Some(Dest::Trash) });
        assert_eq!(effect(&f, "me@example.com", &message(4, 1, "boss@example.com", "hi")), Effect::default());
        let only = filters("[[filter]]\nwhen = \"github\"\naccount = \"other@example.com\"\njunk = true\n").unwrap();
        assert_eq!(effect(&only, "Other@Example.com", &ci).dest, Some(Dest::Junk));
        assert_eq!(effect(&only, "me@example.com", &ci), Effect::default());
    }

    #[test]
    fn resolves_folder_by_name_or_leaf() {
        let boxes = [
            mailbox(1, "INBOX", Some(Role::Inbox)),
            mailbox(2, "Work/GitHub", None),
            mailbox(3, "Work/Reports", None),
            mailbox(4, "Old/Reports", None),
            mailbox(5, "[Gmail]/All Mail", Some(Role::All)),
            mailbox(6, "[Gmail]/Trash", Some(Role::Trash)),
        ];
        let at = |d: Dest| folder(&d, &boxes, "me@example.com");
        assert_eq!(at(Dest::Folder("Work/GitHub".into())), Ok(2));
        assert_eq!(at(Dest::Folder("github".into())), Ok(2));
        assert_eq!(at(Dest::Folder("Old/Reports".into())), Ok(4));
        assert!(at(Dest::Folder("Reports".into())).unwrap_err().contains("好几个"));
        assert!(at(Dest::Folder("Bills".into())).unwrap_err().contains("「Bills」"));
        assert_eq!(at(Dest::Archive), Ok(5), "Gmail archives into All Mail");
        assert_eq!(at(Dest::Trash), Ok(6));
        assert!(at(Dest::Junk).unwrap_err().contains("垃圾邮件"));
    }

    #[test]
    fn plan_flags_before_moves() {
        let f = filters(
            "[[filter]]\nwhen = \"from:github\"\nmove = \"GitHub\"\n\
             [[filter]]\nwhen = \"from:spam\"\njunk = true\n\
             [[filter]]\nwhen = \"subject:invoice\"\nread = true\nstar = true\n\
             [[filter]]\nwhen = \"from:boss\"\nstar = true\n\
             [[filter]]\nwhen = \"from:lost\"\nmove = \"Nowhere\"\n",
        )
        .unwrap();
        let boxes = vec![
            mailbox(1, "INBOX", Some(Role::Inbox)),
            mailbox(2, "GitHub", None),
            mailbox(3, "Junk", Some(Role::Junk)),
        ];
        let target = |id: i64, from: &str, subject: &str, flags: Flags| Target {
            location: id * 10,
            mailbox: 1,
            flags,
            message: message(id, 1, from, subject),
        };
        let targets = [
            target(1, "notifications@github.com", "PR", Flags::NONE),
            target(2, "spam@x.com", "win", Flags::NONE),
            target(3, "shop@x.com", "invoice", Flags::NONE),
            // Already starred, so nothing is left to do.
            target(4, "boss@example.com", "hi", Flags::FLAGGED),
            target(5, "friend@x.com", "hi", Flags::NONE),
            target(6, "lost@x.com", "hi", Flags::NONE),
        ];
        let mut asked = 0;
        let (parts, out) = plan(
            &f,
            &targets,
            |_| "me@example.com".into(),
            |_| {
                asked += 1;
                boxes.clone()
            },
        );
        assert_eq!(asked, 1, "an account's folders are read once");
        assert_eq!(
            parts,
            [
                (OpKind::Flags { add: Flags::SEEN, remove: Flags::NONE }, vec![20]),
                (OpKind::Flags { add: Flags::SEEN.union(Flags::FLAGGED), remove: Flags::NONE }, vec![30]),
                (OpKind::Move { dest: 2 }, vec![10]),
                (OpKind::Move { dest: 3 }, vec![20]),
            ]
        );
        assert_eq!(out.count, 3);
        assert_eq!(out.handled, HashSet::from([1, 2, 3]));
        assert_eq!(out.problems.into_iter().collect::<Vec<_>>(), ["me@example.com 没有叫「Nowhere」的文件夹"]);
        // Mail already in the destination folder stays where it is.
        let there = Target { mailbox: 2, ..target(7, "notifications@github.com", "PR", Flags::SEEN) };
        let (parts, out) = plan(&f, &[there], |_| "me@example.com".into(), |_| boxes.clone());
        assert!(parts.is_empty());
        assert_eq!(out.count, 0);
    }
}
