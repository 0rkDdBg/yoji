//! New-mail notifications through the system's own notification service.
//! There is one notification per conversation. It is replaced when more mail
//! arrives in the conversation and withdrawn once that mail is read, in yoji
//! or in any other client.
//!
//! How long a notification stays and whether it plays a sound are up to the
//! system. Its notification settings have a page for yoji.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use yoji_store::{AccountId, MessageDetail, MessageId, Store};
use yoji_sync::Db;

use crate::lang::{en, pick};
use crate::rules::Rules;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as system;
#[cfg(windows)]
mod win;
#[cfg(windows)]
use win as system;

#[cfg(not(any(target_os = "macos", windows)))]
mod system {
    use super::{Card, Trouble};

    pub fn init(_: &tauri::AppHandle) {}

    pub fn show(_: &[Card]) -> Result<(), Trouble> {
        Err(Trouble::Failed("这个系统上 yoji 还不会发通知".into()))
    }

    pub fn withdraw(_: &[String]) {}
}

/// Routes notification clicks to yoji. Must run before any notification is
/// shown.
pub fn init(handle: &tauri::AppHandle) {
    system::init(handle);
}

/// Flattens `s` to one line of at most `max` characters.
fn text(s: &str, max: usize) -> String {
    let flat: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let flat = flat.trim();
    let mut out: String = flat.chars().take(max).collect();
    if flat.chars().count() > max {
        out.push('…');
    }
    out
}

fn new_mail(n: usize) -> String {
    match (en(), n) {
        (false, n) => format!("收到 {n} 封新邮件"),
        (true, 1) => "1 new message".to_owned(),
        (true, n) => format!("{n} new messages"),
    }
}

fn sender(m: &MessageDetail) -> String {
    m.from_name
        .clone()
        .filter(|n| !n.trim().is_empty())
        .or_else(|| m.from_addr.clone())
        .unwrap_or_else(|| pick("（没有发件人）", "(no sender)").into())
}

/// A notification to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    /// Notification key. A new notification replaces the one shown before
    /// with the same key.
    pub key: String,
    pub title: String,
    pub body: String,
    /// Target opened by a click.
    pub target: String,
    pub messages: Vec<MessageId>,
}

/// Where new mail came from, which sets the notification's wording.
pub enum Source<'a> {
    Inbox,
    /// Moved back out of this junk-like folder.
    Rescued(&'a str),
}

/// Returns the notifications for a batch of new mail. There is one per
/// conversation, merged with the one already shown for it, or a single
/// summary when there are too many. `up` holds what is already shown, by key.
pub fn plan(
    rules: &Rules,
    account: AccountId,
    label: Option<&str>,
    mail: &[MessageDetail],
    source: &Source<'_>,
    up: &HashMap<String, Vec<MessageId>>,
) -> Vec<Card> {
    let mut threads: BTreeMap<String, Vec<&MessageDetail>> = BTreeMap::new();
    for m in mail {
        let key = if m.thread_id != 0 {
            format!("yoji:{account}:t{}", m.thread_id)
        } else {
            format!("yoji:{account}:m{}", m.message_id)
        };
        threads.entry(key).or_default().push(m);
    }
    let title_of = |t: String| match label {
        Some(l) => format!("{t} · {l}"),
        None => t,
    };
    let mut cards = Vec::new();
    let mut plain: Vec<(String, Vec<&MessageDetail>)> = Vec::new();
    for (key, mut ms) in threads {
        ms.sort_by_key(|m| (m.date, m.message_id));
        if up.contains_key(&key) {
            cards.push(thread_card(key, &ms, source, up, &title_of));
        } else {
            plain.push((key, ms));
        }
    }
    if plain.len() > rules.notify.max_cards.max(1) {
        let mut ms: Vec<&MessageDetail> = plain.iter().flat_map(|(_, ms)| ms.iter().copied()).collect();
        ms.sort_by_key(|m| std::cmp::Reverse((m.date, m.message_id)));
        let key = format!("yoji:{account}:new");
        let mut messages: Vec<MessageId> = ms.iter().map(|m| m.message_id).collect();
        messages.extend(up.get(&key).into_iter().flatten().filter(|id| !messages.contains(id)).collect::<Vec<_>>());
        let mut names: Vec<String> = Vec::new();
        for m in &ms {
            let n = sender(m);
            if !names.contains(&n) {
                names.push(n);
            }
        }
        let shown: Vec<&str> = names.iter().take(3).map(String::as_str).collect();
        let more = if names.len() > 3 { pick(" 等", " and others") } else { "" };
        cards.push(Card {
            key,
            title: text(&title_of(new_mail(messages.len())), 80),
            body: text(&format!("{}{more}", shown.join(pick("、", ", "))), 200),
            target: format!("yoji://inbox/{account}"),
            messages,
        });
    } else {
        for (key, ms) in plain {
            cards.push(thread_card(key, &ms, source, up, &title_of));
        }
    }
    cards
}

fn thread_card(
    key: String,
    ms: &[&MessageDetail],
    source: &Source<'_>,
    up: &HashMap<String, Vec<MessageId>>,
    title_of: &dyn Fn(String) -> String,
) -> Card {
    let last = ms.last().expect("a thread has a message");
    let mut messages: Vec<MessageId> = up.get(&key).cloned().unwrap_or_default();
    for m in ms {
        if !messages.contains(&m.message_id) {
            messages.push(m.message_id);
        }
    }
    let subject = last
        .subject
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| pick("（没有标题）", "(no subject)").into());
    let mut body = text(&subject, 200);
    if messages.len() > 1 {
        body.push_str(&match en() {
            false => format!("（这个会话 {} 封未读）", messages.len()),
            true => format!(" ({} unread in this conversation)", messages.len()),
        });
    }
    if let Source::Rescued(folder) = source {
        body.push_str(&match en() {
            false => format!("\n已从「{folder}」移回收件箱"),
            true => format!("\nMoved back to the inbox from “{folder}”"),
        });
    }
    Card {
        key,
        title: text(&title_of(sender(last)), 80),
        body,
        target: format!("yoji://msg/{}", last.message_id),
        messages,
    }
}

/// Why a notification could not be shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouble {
    /// The system settings do not allow yoji to show notifications.
    Denied,
    Failed(String),
}

/// Shows the notifications, except in end-to-end tests. Those run where
/// nobody can answer the system when it asks whether yoji may notify.
fn post(cards: &[Card]) -> Result<(), Trouble> {
    if cfg!(feature = "e2e") {
        return Ok(());
    }
    system::show(cards)
}

#[derive(Default)]
struct Inner {
    /// Notifications currently shown, by key, with the messages each covers.
    up: HashMap<String, Vec<MessageId>>,
    /// Messages already announced, so that none is announced twice. A
    /// message moved back into the inbox looks new to the inbox.
    announced: HashSet<MessageId>,
}

pub struct Notifier {
    /// File that records the notifications shown. The system keeps them
    /// after yoji quits, and they must still be withdrawn once their mail is
    /// read.
    file: PathBuf,
    inner: Mutex<Inner>,
}

impl Notifier {
    pub fn new(data_dir: &Path) -> Notifier {
        let file = data_dir.join("notifications.json");
        let up = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Notifier { file, inner: Mutex::new(Inner { up, announced: HashSet::new() }) }
    }

    fn save(&self, inner: &Inner) {
        if let Ok(json) = serde_json::to_vec(&inner.up) {
            let _ = std::fs::write(&self.file, json);
        }
    }

    /// Shows notifications for new mail. Mail that is already read or was
    /// announced before gets none. Returns the new mail and whether its
    /// notifications were shown. The store is locked only for reading.
    pub fn announce(
        &self,
        db: &Db,
        rules: &Rules,
        account: AccountId,
        label: Option<&str>,
        messages: &[MessageId],
        source: Source<'_>,
    ) -> (Vec<MessageId>, Result<(), Trouble>) {
        if !rules.notify.enabled {
            return (Vec::new(), Ok(()));
        }
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.announced.len() > 10_000 {
            inner.announced.clear();
        }
        let fresh: Vec<MessageId> = messages.iter().copied().filter(|m| !inner.announced.contains(m)).collect();
        let mail: Vec<MessageDetail> = {
            let store = lock(db);
            match store.unread_in_inbox(&fresh) {
                Ok(unread) => unread.iter().filter_map(|&m| store.message(m).ok()).collect(),
                Err(e) => return (Vec::new(), Err(Trouble::Failed(e.to_string()))),
            }
        };
        inner.announced.extend(fresh);
        if mail.is_empty() {
            return (Vec::new(), Ok(()));
        }
        let cards = plan(rules, account, label, &mail, &source, &inner.up);
        (mail.iter().map(|m| m.message_id).collect(), self.show(&mut inner, cards))
    }

    /// Shows a notification for one message, read or not, to check that
    /// notifications work. It is withdrawn like any other once the message is
    /// read.
    pub fn test(&self, db: &Db, rules: &Rules, message: MessageId) -> Result<(), Trouble> {
        let detail = lock(db).message(message).map_err(|e| Trouble::Failed(e.to_string()))?;
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let cards = plan(rules, detail.account_id, None, &[detail], &Source::Inbox, &HashMap::new());
        self.show(&mut inner, cards)
    }

    fn show(&self, inner: &mut Inner, cards: Vec<Card>) -> Result<(), Trouble> {
        let result = post(&cards);
        if result != Err(Trouble::Denied) {
            for card in cards {
                inner.up.insert(card.key, card.messages);
            }
            self.save(inner);
        }
        result
    }

    /// Withdraws the notifications whose mail has all been read or moved out
    /// of the inbox.
    pub fn review(&self, db: &Db) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.up.is_empty() {
            return;
        }
        let mut done = Vec::new();
        {
            let store = lock(db);
            for (key, messages) in inner.up.iter_mut() {
                match store.unread_in_inbox(messages) {
                    Ok(left) if left.is_empty() => done.push(key.clone()),
                    Ok(left) => *messages = left,
                    Err(_) => {}
                }
            }
        }
        if done.is_empty() {
            return;
        }
        for key in &done {
            inner.up.remove(key);
        }
        self.save(&inner);
        system::withdraw(&done);
    }
}

fn lock(db: &Db) -> std::sync::MutexGuard<'_, Store> {
    db.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(text: &str) -> Rules {
        crate::rules::parse(text).unwrap()
    }

    fn mail(id: i64, thread: i64, from: &str, subject: &str) -> MessageDetail {
        MessageDetail {
            message_id: id,
            account_id: 1,
            thread_id: thread,
            msgid: None,
            date: Some(1_792_281_600 + id),
            from_name: Some(from.into()),
            from_addr: Some(format!("{id}@example.com")),
            to: vec![],
            cc: vec![],
            subject: Some(subject.into()),
            has_attachments: false,
            body_state: 0,
            charset_override: None,
            locations: vec![],
        }
    }

    #[test]
    fn thread_card_merges_with_shown() {
        let r = rules("");
        let up = HashMap::new();
        let cards =
            plan(&r, 1, None, &[mail(1, 7, "张伟", "会议"), mail(2, 7, "李雷", "Re: 会议")], &Source::Inbox, &up);
        assert_eq!(cards.len(), 1);
        let c = &cards[0];
        assert_eq!((c.key.as_str(), c.title.as_str(), c.target.as_str()), ("yoji:1:t7", "李雷", "yoji://msg/2"));
        assert!(c.body.starts_with("Re: 会议") && c.body.contains("2 封"), "{}", c.body);

        let up = HashMap::from([("yoji:1:t7".to_owned(), vec![1, 2])]);
        let cards = plan(&r, 1, Some("me@163.com"), &[mail(3, 7, "韩梅梅", "Re: 会议")], &Source::Inbox, &up);
        assert_eq!(cards[0].messages, [1, 2, 3]);
        assert_eq!(cards[0].title, "韩梅梅 · me@163.com");
    }

    #[test]
    fn summarizes_many_threads_except_shown() {
        let r = rules("[notify]\nmax_cards = 3\n");
        let mail: Vec<_> =
            (1..=5).map(|i| mail(i, i, if i == 5 { "李雷" } else { "张伟" }, &format!("事 {i}"))).collect();
        let up = HashMap::from([("yoji:1:t5".to_owned(), vec![9])]);
        let cards = plan(&r, 1, None, &mail, &Source::Inbox, &up);
        assert_eq!(cards.len(), 2);
        assert_eq!((cards[0].key.as_str(), &cards[0].messages[..]), ("yoji:1:t5", &[9, 5][..]));
        let summary = &cards[1];
        assert_eq!((summary.title.as_str(), summary.body.as_str()), ("收到 4 封新邮件", "张伟"));
        assert_eq!(summary.target, "yoji://inbox/1");
    }

    #[test]
    fn rescued_mail_names_folder_and_flattens_text() {
        let r = rules("");
        let cards =
            plan(&r, 1, None, &[mail(1, 0, "张伟\n", "会议\r\n纪要")], &Source::Rescued("垃圾邮件"), &HashMap::new());
        let c = &cards[0];
        assert_eq!((c.key.as_str(), c.title.as_str()), ("yoji:1:m1", "张伟"));
        assert_eq!(c.body, "会议  纪要\n已从「垃圾邮件」移回收件箱");
    }

    #[test]
    fn shown_notifications_survive_restart() {
        let dir = tempfile::tempdir().unwrap();
        let n = Notifier::new(dir.path());
        let mut inner = n.inner.lock().unwrap();
        inner.up.insert("yoji:1:t7".into(), vec![1, 2]);
        n.save(&inner);
        drop(inner);
        let again = Notifier::new(dir.path());
        assert_eq!(again.inner.lock().unwrap().up["yoji:1:t7"], [1, 2]);
    }
}
