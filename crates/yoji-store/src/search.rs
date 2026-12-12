//! The full-text index and search.
//!
//! Text terms go to FTS5. A term made of letters may also be pinyin. Such
//! terms are checked against names and subjects in Rust as candidate
//! messages are scanned, newest first, so `zw` finds 张伟 without pinyin in
//! the index.

use rusqlite::{OptionalExtension, params, params_from_iter};
use yoji_search::pinyin::{Matcher, could_be_pinyin};
use yoji_search::{Field, Query, index_text};

use crate::message::Addr;
use crate::query::{LIST_COLUMNS, VISIBLE, list_row};
use crate::{AccountId, ListRow, MailboxId, MessageId, Result, Role, Store};

/// A message whose index entry is missing or out of date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexJob {
    pub message_id: MessageId,
    /// The body is on disk and should be indexed too.
    pub has_body: bool,
}

/// Words that match a folder by its role, in both languages.
const ROLE_WORDS: &[(Role, &[&str])] = &[
    (Role::Inbox, &["inbox", "收件箱"]),
    (Role::Sent, &["sent", "已发送"]),
    (Role::Drafts, &["drafts", "draft", "草稿箱", "草稿"]),
    (Role::Trash, &["trash", "已删除", "垃圾桶"]),
    (Role::Junk, &["junk", "spam", "垃圾邮件", "垃圾箱"]),
    (Role::Archive, &["archive", "归档"]),
];

fn names(json: &str) -> Vec<String> {
    serde_json::from_str::<Vec<Addr>>(json).unwrap_or_default().into_iter().filter_map(|a| a.name).collect()
}

fn people(json: &str) -> String {
    serde_json::from_str::<Vec<Addr>>(json)
        .unwrap_or_default()
        .into_iter()
        .map(|a| match a.name {
            Some(n) => format!("{n} {}", a.addr),
            None => a.addr,
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The headers the index takes from the store: from name, from address, To,
/// Cc and subject.
type IndexedHeaders = (Option<String>, Option<String>, String, String, Option<String>);

/// A term that may be pinyin, checked in Rust.
struct Pinyin {
    column: usize,
    field: Field,
    negated: bool,
    names: Matcher,
    /// Full pinyin for subjects, where initials would match too much.
    subject: Option<Matcher>,
}

impl Store {
    /// Returns messages due for indexing.
    pub fn index_due(&self, limit: usize) -> Result<Vec<IndexJob>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT id, body_state = 1 FROM message WHERE index_due = 1 ORDER BY id DESC LIMIT ?1")?;
        let rows = stmt.query_map([limit as i64], |r| Ok(IndexJob { message_id: r.get(0)?, has_body: r.get(1)? }))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Writes index entries: the headers from the store, `body` as given
    /// (the text of the message and its attachment names). A message whose
    /// body arrived since `index_due` stays due.
    pub fn write_index(&mut self, docs: &[(IndexJob, Option<String>)]) -> Result<()> {
        let tx = self.conn.transaction()?;
        for (job, body) in docs {
            let row: Option<IndexedHeaders> = tx
                .query_row(
                    "SELECT from_name, from_addr, to_json, cc_json, subject FROM message WHERE id = ?1",
                    [job.message_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()?;
            let Some((from_name, from_addr, to, cc, subject)) = row else { continue };
            let sender = format!("{} {}", from_name.unwrap_or_default(), from_addr.unwrap_or_default());
            let recipients = format!("{} {}", people(&to), people(&cc));
            tx.execute("DELETE FROM search WHERE rowid = ?1", [job.message_id])?;
            tx.execute(
                "INSERT INTO search (rowid, sender, recipients, subject, body) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    job.message_id,
                    index_text(&sender),
                    index_text(&recipients),
                    index_text(subject.as_deref().unwrap_or_default()),
                    index_text(body.as_deref().unwrap_or_default()),
                ],
            )?;
            tx.execute(
                "UPDATE message SET index_due = 0 WHERE id = ?1 AND (body_state = 1) = ?2",
                params![job.message_id, job.has_body],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Returns the folders that `in:` names, matched by name, by role in
    /// either language, or by the pinyin of the name.
    fn folders(&self, wanted: &[String]) -> Result<Vec<MailboxId>> {
        let mut stmt =
            self.conn.prepare_cached("SELECT id, name, role FROM mailbox WHERE gone = 0 AND selectable = 1")?;
        let all: Vec<(MailboxId, String, Option<String>)> =
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
        let mut out = Vec::new();
        for w in wanted {
            let lower = w.to_lowercase();
            let by_role: Vec<Role> =
                ROLE_WORDS.iter().filter(|(_, words)| words.contains(&lower.as_str())).map(|(r, _)| *r).collect();
            let pinyin = could_be_pinyin(w).then(|| Matcher::names(w));
            for (id, name, role) in &all {
                let role = role.as_deref().and_then(Role::parse);
                let shown = if role == Some(Role::Inbox) { "收件箱" } else { name.as_str() };
                let hit = role.is_some_and(|r| by_role.contains(&r))
                    || shown.to_lowercase().contains(&lower)
                    || name.to_lowercase().contains(&lower)
                    || pinyin.as_ref().is_some_and(|p| p.is_match(shown));
                if hit && !out.contains(id) {
                    out.push(*id);
                }
            }
        }
        Ok(out)
    }

    /// Returns messages matching `q`, newest first, at most `limit`. Each
    /// message appears once, at its inbox location if it has one. The trash
    /// is left out unless `in:` names it, so that what the user deleted,
    /// including from the results, does not keep turning up.
    pub fn search(&self, q: &Query, limit: usize) -> Result<Vec<ListRow>> {
        self.search_in(q, limit, None)
    }

    /// Returns the mailboxes of `account` worth a server-side search for `q`:
    /// those `in:` names, else all but the trash, and of them only those
    /// with a message whose body is not stored locally (the index covers the
    /// rest). Where one folder holds all the mail (as in Gmail), it stands
    /// in for the others.
    pub fn server_search_mailboxes(&self, account: AccountId, q: &Query) -> Result<Vec<MailboxId>> {
        let named = if q.folders.is_empty() { None } else { Some(self.folders(&q.folders)?) };
        let mut stmt = self.conn.prepare_cached(
            "SELECT b.id, b.role FROM mailbox b
             WHERE b.account_id = ?1 AND b.gone = 0 AND b.selectable = 1
               AND EXISTS (SELECT 1 FROM location l JOIN message m ON m.id = l.message_id
                           WHERE l.mailbox_id = b.id AND l.uid IS NOT NULL AND l.hidden = 0
                             AND l.tombstone_at IS NULL AND m.body_state != 1)
             ORDER BY b.role = 'inbox' DESC, b.id",
        )?;
        let all: Vec<(MailboxId, Option<String>)> =
            stmt.query_map([account], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
        let role = |r: &Option<String>| r.as_deref().and_then(Role::parse);
        Ok(match named {
            Some(ids) => all.into_iter().filter(|(id, _)| ids.contains(id)).map(|(id, _)| id).collect(),
            None => match all.iter().find(|(_, r)| role(r) == Some(Role::All)) {
                Some((id, _)) => vec![*id],
                None => all.into_iter().filter(|(_, r)| role(r) != Some(Role::Trash)).map(|(id, _)| id).collect(),
            },
        })
    }

    /// Returns the rows for the `hits` of a server-side search (mailbox,
    /// UIDVALIDITY, UIDs), newest first. The server matched the text of `q`.
    /// Its folders, flags and dates are applied locally.
    pub fn search_server_hits(
        &self,
        q: &Query,
        hits: &[(MailboxId, u32, Vec<u32>)],
        limit: usize,
    ) -> Result<Vec<ListRow>> {
        let mut messages: Vec<MessageId> = Vec::new();
        let mut stmt = self.conn.prepare_cached(
            "SELECT message_id FROM location WHERE mailbox_id = ?1 AND uidvalidity = ?2 AND uid = ?3",
        )?;
        for (mailbox, uidvalidity, uids) in hits {
            for uid in uids {
                if let Some(id) = stmt.query_row(params![mailbox, uidvalidity, uid], |r| r.get(0)).optional()? {
                    messages.push(id);
                }
            }
        }
        messages.sort_unstable();
        messages.dedup();
        if messages.is_empty() {
            return Ok(vec![]);
        }
        self.search_in(q, limit, Some(&messages))
    }

    /// Searches for `q`. With `among`, only these messages are considered,
    /// because their text was already matched elsewhere.
    fn search_in(&self, q: &Query, limit: usize, among: Option<&[MessageId]>) -> Result<Vec<ListRow>> {
        if q.is_empty() {
            return Ok(vec![]);
        }
        // Everything inlined below is a number produced here, not user text.
        let mut location = format!("{VISIBLE} AND b.gone = 0");
        if !q.folders.is_empty() {
            let ids = self.folders(&q.folders)?;
            if ids.is_empty() {
                return Ok(vec![]);
            }
            let list: Vec<String> = ids.iter().map(i64::to_string).collect();
            // The `+` keeps SQLite from looking up locations by mailbox
            // here. Per message, that would walk the whole folder.
            location.push_str(&format!(" AND +l.mailbox_id IN ({})", list.join(",")));
        } else {
            location.push_str(" AND coalesce(b.role, '') != 'trash'");
        }
        match q.unread {
            Some(true) => location.push_str(" AND (l.flags & 1) = 0"),
            Some(false) => location.push_str(" AND (l.flags & 1) != 0"),
            None => {}
        }
        match q.flagged {
            Some(true) => location.push_str(" AND (l.flags & 4) != 0"),
            Some(false) => location.push_str(" AND (l.flags & 4) = 0"),
            None => {}
        }
        let mut message = String::from("m.orphan_since IS NULL");
        if let Some(t) = q.after {
            message.push_str(&format!(" AND m.date >= {t}"));
        }
        if let Some(t) = q.before {
            message.push_str(&format!(" AND m.date < {t}"));
        }
        if let Some(a) = q.attachment {
            message.push_str(if a { " AND m.has_attachments = 1" } else { " AND m.has_attachments = 0" });
        }

        let mut columns = String::from("m.id, m.from_name, m.to_json, m.cc_json, m.subject");
        let mut column_params: Vec<String> = Vec::new();
        let mut where_params: Vec<String> = Vec::new();
        let mut pinyin: Vec<Pinyin> = Vec::new();
        if let Some(ids) = among {
            let list: Vec<String> = ids.iter().map(i64::to_string).collect();
            message.push_str(&format!(" AND m.id IN ({})", list.join(",")));
        }
        for term in q.terms.iter().filter(|_| among.is_none()) {
            let fts = term.fts();
            let may_be_pinyin = could_be_pinyin(&term.text) && term.field != Field::Body;
            if may_be_pinyin {
                match fts {
                    Some(f) => {
                        columns.push_str(", m.id IN (SELECT rowid FROM search WHERE search MATCH ?)");
                        column_params.push(f);
                    }
                    None => columns.push_str(", 0"),
                }
                let long = term.text.chars().count() >= 3 || term.field == Field::Subject;
                pinyin.push(Pinyin {
                    column: 5 + pinyin.len(),
                    field: term.field,
                    negated: term.negated,
                    names: Matcher::names(&term.text),
                    subject: long.then(|| Matcher::full(&term.text)),
                });
            } else if let Some(f) = fts {
                let not = if term.negated { "NOT " } else { "" };
                message.push_str(&format!(" AND m.id {not}IN (SELECT rowid FROM search WHERE search MATCH ?)"));
                where_params.push(f);
            } else if !term.negated {
                // The term has nothing searchable, so nothing can match it.
                return Ok(vec![]);
            }
        }
        let sql = format!(
            "SELECT {columns} FROM message m
             WHERE {message}
               AND EXISTS (SELECT 1 FROM location l JOIN mailbox b ON b.id = l.mailbox_id
                           WHERE l.message_id = m.id AND {location})
             ORDER BY m.date DESC, m.id DESC"
        );
        let mut found: Vec<MessageId> = Vec::new();
        {
            let mut stmt = self.conn.prepare(&sql)?;
            let mut rows = stmt.query(params_from_iter(column_params.iter().chain(&where_params)))?;
            while let Some(r) = rows.next()? {
                let ok = pinyin.iter().try_fold(true, |all, p| -> rusqlite::Result<bool> {
                    if !all {
                        return Ok(false);
                    }
                    let text_hit: bool = r.get(p.column)?;
                    let hit = text_hit || {
                        let from: Option<String> = r.get(1)?;
                        let subject: Option<String> = r.get(4)?;
                        let name_hit = |n: &str| p.names.is_match(n);
                        let from_hit = || from.as_deref().is_some_and(name_hit);
                        let to_hit = || -> rusqlite::Result<bool> {
                            let to: String = r.get(2)?;
                            let cc: String = r.get(3)?;
                            Ok(names(&to).iter().chain(&names(&cc)).any(|n| name_hit(n)))
                        };
                        let subject_hit =
                            || p.subject.as_ref().is_some_and(|m| subject.as_deref().is_some_and(|s| m.is_match(s)));
                        match p.field {
                            Field::From => from_hit(),
                            Field::To => to_hit()?,
                            Field::Subject => subject_hit(),
                            Field::Any => from_hit() || subject_hit() || to_hit()?,
                            Field::Body => false,
                        }
                    };
                    Ok(hit != p.negated)
                })?;
                if ok {
                    found.push(r.get(0)?);
                    if found.len() >= limit {
                        break;
                    }
                }
            }
        }
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {LIST_COLUMNS} FROM location l JOIN message m ON m.id = l.message_id
             JOIN mailbox b ON b.id = l.mailbox_id
             WHERE l.message_id = ?1 AND {location}
             ORDER BY b.role = 'inbox' DESC, coalesce(b.role IN ('trash', 'junk'), 0), l.id LIMIT 1"
        ))?;
        let mut out = Vec::with_capacity(found.len());
        for id in found {
            if let Some(row) = stmt.query_row([id], list_row).optional()? {
                out.push(row);
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use crate::mailbox::{CursorUpdate, ListedMailbox, Role, SelectState};
    use crate::message::Addr;
    use crate::testutil::{fixture, item};
    use crate::{Flags, IndexJob};

    fn search(f: &crate::testutil::Fixture, q: &str) -> Vec<String> {
        let q = yoji_search::parse(q, 1_792_281_600, 8 * 3600);
        f.store.search(&q, 100).unwrap().into_iter().map(|r| r.subject.unwrap_or_default()).collect()
    }

    #[test]
    fn chinese_pinyin_fields_and_filters() {
        let mut f = fixture();
        let boxes = |name: &str, role| ListedMailbox {
            path_wire: name.into(),
            name: name.into(),
            delimiter: None,
            role,
            attrs: vec![],
            selectable: true,
        };
        let listed = f
            .store
            .sync_mailbox_list(
                f.account,
                &[boxes("INBOX", Some(Role::Inbox)), boxes("广告邮件", None), boxes("已删除", Some(Role::Trash))],
            )
            .unwrap();
        let (inbox, ads, trash) = (listed[0].id, listed[1].id, listed[2].id);
        for m in [inbox, ads, trash] {
            f.store
                .record_select(m, &SelectState { uidvalidity: 1, uidnext: None, highestmodseq: None, exists: 3 })
                .unwrap();
        }
        let mut mail = |mailbox, uid, from: &str, subject: &str, flags| {
            let mut it = item(uid, flags);
            it.header.from_name = Some(from.into());
            it.header.subject = Some(subject.into());
            it.header.to = vec![Addr { name: Some("李娜".into()), addr: "lina@example.com".into() }];
            f.store.ingest(mailbox, 1, &[it], CursorUpdate::default()).unwrap()[0].message_id
        };
        let a = mail(inbox, 1, "张伟", "关于下周的会议安排", Flags::NONE);
        let b = mail(inbox, 2, "GitHub", "[octo-org/octo-repo] Fix idle timeout", Flags::SEEN);
        let c = mail(ads, 3, "京东", "双十一邮件地址变更", Flags::NONE);
        let d = mail(trash, 4, "张伟", "已经删掉的会议纪要", Flags::NONE);
        let due = f.store.index_due(10).unwrap();
        assert_eq!(due.len(), 4);
        let body = |id| (IndexJob { message_id: id, has_body: false }, None);
        let mut docs = vec![body(a), body(b), body(c), body(d)];
        docs[1].1 = Some("IDLE 超时导致的问题".into());
        f.store.write_index(&docs).unwrap();
        assert!(f.store.index_due(10).unwrap().is_empty());

        assert_eq!(search(&f, "会议"), ["关于下周的会议安排"]);
        assert_eq!(search(&f, "地址"), ["双十一邮件地址变更"]);
        assert_eq!(search(&f, "址"), ["双十一邮件地址变更"], "one character, at the end of a word");
        assert_eq!(search(&f, "超时"), ["[octo-org/octo-repo] Fix idle timeout"], "the body");
        assert_eq!(search(&f, "timeo"), ["[octo-org/octo-repo] Fix idle timeout"], "a prefix");
        assert_eq!(search(&f, "zw"), ["关于下周的会议安排"], "initials of the sender");
        assert_eq!(search(&f, "from:zhangwei"), ["关于下周的会议安排"]);
        assert_eq!(search(&f, "huiyi"), ["关于下周的会议安排"], "full pinyin in the subject");
        assert_eq!(search(&f, "to:李娜").len(), 3);
        assert_eq!(search(&f, "to:ln").len(), 3);
        assert_eq!(search(&f, "from:github -octo"), Vec::<String>::new());
        assert_eq!(search(&f, "is:unread").len(), 2);
        assert_eq!(search(&f, "in:广告"), ["双十一邮件地址变更"]);
        assert_eq!(search(&f, "in:inbox is:unread"), ["关于下周的会议安排"]);
        assert_eq!(search(&f, "in:sjx").len(), 2, "the inbox by the pinyin of 收件箱");
        assert_eq!(search(&f, "in:nowhere"), Vec::<String>::new());
        assert_eq!(search(&f, "in:trash 会议"), ["已经删掉的会议纪要"], "the trash only when asked for");
        assert_eq!(search(&f, "#"), Vec::<String>::new());
        assert_eq!(search(&f, ""), Vec::<String>::new());

        // A server-side search covers the folders with a body not stored
        // locally, and not the trash unless it is named.
        let q = |text: &str| yoji_search::parse(text, 1_792_281_600, 8 * 3600);
        assert_eq!(f.store.server_search_mailboxes(f.account, &q("预算")).unwrap(), [inbox, ads]);
        assert_eq!(f.store.server_search_mailboxes(f.account, &q("in:trash 预算")).unwrap(), [trash]);
        // The server found the text in two inbox messages and one trash
        // message (plus a UID not stored locally yet). The rest of the query
        // is applied locally.
        let hits = [(inbox, 1, vec![1, 2, 99]), (trash, 1, vec![4]), (ads, 7, vec![3])];
        let found = |text: &str| {
            let rows = f.store.search_server_hits(&q(text), &hits, 100).unwrap();
            let mut subjects: Vec<String> = rows.into_iter().map(|r| r.subject.unwrap_or_default()).collect();
            subjects.sort();
            subjects
        };
        assert_eq!(found("预算"), ["[octo-org/octo-repo] Fix idle timeout", "关于下周的会议安排"]);
        assert_eq!(found("预算 is:unread"), ["关于下周的会议安排"]);
        assert_eq!(found("in:trash 预算"), ["已经删掉的会议纪要"]);

        // Once the body arrives, the message is due again and is found by
        // its text after indexing.
        f.store.save_raw(a, b"Subject: x\r\n\r\nbody", None, false).unwrap();
        let due = f.store.index_due(10).unwrap();
        assert_eq!(due, [IndexJob { message_id: a, has_body: true }]);
        f.store.write_index(&[(due[0], Some("预算表在附件里".into()))]).unwrap();
        assert_eq!(search(&f, "预算"), ["关于下周的会议安排"]);
        assert_eq!(search(&f, "会议"), ["关于下周的会议安排"], "headers still indexed");

        // A manually chosen charset keeps the re-decoded headers and makes
        // the message due for indexing.
        let decoded = crate::Decoded { subject: Some("改过编码的标题".into()), ..Default::default() };
        f.store.set_charset_override(a, Some("gbk"), Some(&decoded)).unwrap();
        assert_eq!(f.store.charset_override(a).unwrap().as_deref(), Some("gbk"));
        assert_eq!(f.store.message(a).unwrap().subject.as_deref(), Some("改过编码的标题"));
        assert_eq!(f.store.index_due(10).unwrap().len(), 1);
        f.store.set_charset_override(a, None, None).unwrap();
        assert_eq!(f.store.charset_override(a).unwrap(), None);
    }
}
