//! Read queries for the UI. Everything here returns the user's view: the
//! server state with the queued operations applied.

use rusqlite::{OptionalExtension, Row, params};

use crate::message::Addr;
use crate::{AccountId, Error, Flags, LocationId, MailboxId, MessageId, Result, Store};

/// One line of a mailbox's message list.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ListRow {
    pub location_id: LocationId,
    pub message_id: MessageId,
    pub thread_id: i64,
    pub mailbox_id: MailboxId,
    pub date: Option<i64>,
    pub from_name: Option<String>,
    pub from_addr: Option<String>,
    pub subject: Option<String>,
    pub snippet: Option<String>,
    pub flags: Flags,
    pub has_attachments: bool,
    /// A user action on it has not reached the server yet.
    pub pending: bool,
    /// Unread, and moved here from the inbox by someone other than this
    /// yoji ([`FROM_INBOX`]).
    pub from_inbox: bool,
    /// Size in bytes, as the server counts them.
    pub size: Option<u32>,
}

/// One line of a conversation list: the thread's newest message in the
/// list, standing in for all of them.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ThreadRow {
    /// The newest message's row. It is unread when any message is, flagged
    /// when any is, and has an attachment when any has one.
    #[serde(flatten)]
    pub row: ListRow,
    /// Number of the thread's messages in the list.
    pub count: u32,
    /// Their locations, newest first. An action on the line acts on these.
    pub members: Vec<LocationId>,
}

/// The text the store keeps for a message, decoded from its bytes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Decoded {
    pub from_name: Option<String>,
    pub to: Vec<Addr>,
    pub cc: Vec<Addr>,
    pub subject: Option<String>,
    pub snippet: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct MessageDetail {
    pub message_id: MessageId,
    pub account_id: AccountId,
    pub thread_id: i64,
    pub msgid: Option<String>,
    pub date: Option<i64>,
    pub from_name: Option<String>,
    pub from_addr: Option<String>,
    pub to: Vec<Addr>,
    pub cc: Vec<Addr>,
    pub subject: Option<String>,
    pub has_attachments: bool,
    pub body_state: i64,
    pub charset_override: Option<String>,
    /// The message's locations, as (location, mailbox, shown flags).
    pub locations: Vec<(LocationId, MailboxId, Flags)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct Counts {
    pub mailbox_id: MailboxId,
    pub total: u32,
    pub unread: u32,
    /// Of the unread, those moved here from the inbox by someone other
    /// than this yoji.
    pub from_inbox: u32,
}

pub(crate) const VISIBLE: &str = "l.hidden = 0 AND l.tombstone_at IS NULL";

/// Location `l` is the first of its message's copies in its mailbox. Lists
/// and counts show each message once per mailbox, and an action on it
/// applies to every copy (`ops::with_copies`).
pub(crate) const FIRST_COPY: &str = "NOT EXISTS (SELECT 1 FROM location c WHERE c.message_id = l.message_id
    AND c.mailbox_id = l.mailbox_id AND c.id < l.id AND c.hidden = 0 AND c.tombstone_at IS NULL)";

/// Location `l` is unread, and its message was in an inbox but no longer
/// is, without this yoji having moved it to `l`'s mailbox. In junk, this
/// means the server changed its mind: 163 files some mail in the inbox and
/// moves it to junk minutes later, after its notification card went out. A
/// move made in another yoji instance looks the same from here, which is why
/// moving to junk marks the mail read.
macro_rules! from_inbox {
    () => {
        "((l.flags & 1) = 0
    AND (SELECT inbox_at FROM message WHERE id = l.message_id) IS NOT NULL
    AND NOT EXISTS (SELECT 1 FROM location i JOIN mailbox ib ON ib.id = i.mailbox_id
                    WHERE i.message_id = l.message_id AND ib.role = 'inbox' AND i.hidden = 0 AND i.tombstone_at IS NULL)
    AND NOT EXISTS (SELECT 1 FROM location d JOIN op_target t ON t.location_id = d.id AND t.role = 'dest'
                    WHERE d.message_id = l.message_id AND d.mailbox_id = l.mailbox_id))"
    };
}
pub(crate) const FROM_INBOX: &str = from_inbox!();

/// The mailbox id that stands for every account's inbox together.
pub const UNIFIED_INBOX: MailboxId = -1;

/// The mailbox id that stands for the unread mail of every inbox, which is
/// what `in:inbox is:unread` finds.
pub const UNREAD_INBOX: MailboxId = -2;

/// The mailbox id that stands for every account's sent folder together.
pub const UNIFIED_SENT: MailboxId = -3;

/// The mailboxes a list shows: one, every inbox for [`UNIFIED_INBOX`],
/// every inbox's unread mail for [`UNREAD_INBOX`], or every sent folder
/// for [`UNIFIED_SENT`].
const LISTED: &str = "(l.mailbox_id = ?1 OR (?1 IN (-1, -2) AND l.mailbox_id IN
    (SELECT id FROM mailbox WHERE role = 'inbox' AND gone = 0) AND (?1 = -1 OR (l.flags & 1) = 0))
    OR (?1 = -3 AND l.mailbox_id IN (SELECT id FROM mailbox WHERE role = 'sent' AND gone = 0)))";

/// The columns `list_row` reads, from `location l JOIN message m`.
pub(crate) const LIST_COLUMNS: &str = concat!(
    "l.id, m.id, m.thread_id, l.mailbox_id, l.date, m.from_name, m.from_addr,
    m.subject, m.snippet, l.flags, m.has_attachments,
    l.uid IS NULL OR EXISTS (SELECT 1 FROM op_target t JOIN pending_op o ON o.id = t.op_id
                             WHERE t.location_id = l.id AND o.state IN ('pending', 'running')), ",
    from_inbox!(),
    ", m.size"
);

/// Number of columns in [`LIST_COLUMNS`]. A query's own columns come after
/// them.
pub(crate) const LIST_WIDTH: usize = 14;

pub(crate) fn list_row(r: &Row<'_>) -> rusqlite::Result<ListRow> {
    Ok(ListRow {
        location_id: r.get(0)?,
        message_id: r.get(1)?,
        thread_id: r.get(2)?,
        mailbox_id: r.get(3)?,
        date: r.get(4)?,
        from_name: r.get(5)?,
        from_addr: r.get(6)?,
        subject: r.get(7)?,
        snippet: r.get(8)?,
        flags: Flags(r.get(9)?),
        has_attachments: r.get(10)?,
        pending: r.get(11)?,
        from_inbox: r.get(12)?,
        size: r.get(13)?,
    })
}

/// The key a list is sorted by. Each order ends with date, newest first,
/// then location, so a page always follows the one before.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortBy {
    #[default]
    Date,
    /// The sender's name, else address.
    From,
    /// The subject without its reply and forward prefixes.
    Subject,
    Size,
    /// Unread mail first, then by date.
    Unread,
    /// Starred mail first, then by date.
    Flagged,
}

/// A list's sort order: by `by`, smallest (oldest, A) first when
/// `ascending`. For [`SortBy::Unread`] and [`SortBy::Flagged`], the
/// direction applies to the date within each group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct Sort {
    #[serde(default)]
    pub by: SortBy,
    #[serde(default)]
    pub ascending: bool,
}

impl Sort {
    /// Returns the ORDER BY clause of a list from `location l JOIN message m`.
    /// `threads` selects a conversation list, where `g` has the thread's
    /// unread and flagged state.
    fn order_by(self, threads: bool) -> String {
        let dir = if self.ascending { "ASC" } else { "DESC" };
        let date = format!("l.date {dir}, l.id {dir}");
        let then = "l.date DESC, l.id DESC";
        match self.by {
            SortBy::Date => date,
            SortBy::From => {
                format!("coalesce(nullif(trim(m.from_name), ''), m.from_addr, '') COLLATE NOCASE {dir}, {then}")
            }
            SortBy::Subject => format!("sort_subject(m.subject) COLLATE NOCASE {dir}, {then}"),
            SortBy::Size => format!("coalesce(m.size, 0) {dir}, {then}"),
            SortBy::Unread => {
                format!("{} DESC, {date}", if threads { "g.unread" } else { "(l.flags & 1) = 0" })
            }
            SortBy::Flagged => {
                format!("{} DESC, {date}", if threads { "g.flagged" } else { "(l.flags & 4) != 0" })
            }
        }
    }
}

impl Store {
    /// Returns a page of a mailbox (or of every inbox, [`UNIFIED_INBOX`] and
    /// [`UNREAD_INBOX`], or of every sent folder, [`UNIFIED_SENT`]), newest
    /// first.
    pub fn list(&self, mailbox: MailboxId, offset: usize, limit: usize) -> Result<Vec<ListRow>> {
        self.list_sorted(mailbox, Sort::default(), offset, limit)
    }

    /// Returns a page of the list in the order `sort`.
    pub fn list_sorted(&self, mailbox: MailboxId, sort: Sort, offset: usize, limit: usize) -> Result<Vec<ListRow>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {LIST_COLUMNS}
             FROM location l JOIN message m ON m.id = l.message_id
             WHERE {LISTED} AND {VISIBLE} AND {FIRST_COPY}
             ORDER BY {} LIMIT ?2 OFFSET ?3",
            sort.order_by(false)
        ))?;
        let rows = stmt.query_map(params![mailbox, limit as i64, offset as i64], list_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Returns a page of the same list by conversation: each thread once, at
    /// its newest message, newest first. A message with no thread is a
    /// thread of its own. Threads contain only the list's own mail. Replies
    /// kept in the sent folder are in the reader's thread, not here.
    pub fn list_threads(&self, mailbox: MailboxId, offset: usize, limit: usize) -> Result<Vec<ThreadRow>> {
        self.list_threads_sorted(mailbox, Sort::default(), offset, limit)
    }

    /// Returns a page of the conversation list in the order `sort`. A thread
    /// sorts where its newest message would, and is unread or starred if
    /// any of its messages is.
    pub fn list_threads_sorted(
        &self,
        mailbox: MailboxId,
        sort: Sort,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<ThreadRow>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "WITH v AS (
                 SELECT l.id AS lid, l.flags AS f, m.has_attachments AS a,
                     CASE WHEN m.thread_id = 0 THEN -m.id ELSE m.thread_id END AS t,
                     row_number() OVER (PARTITION BY CASE WHEN m.thread_id = 0 THEN -m.id ELSE m.thread_id END
                                        ORDER BY l.date DESC, l.id DESC) AS n
                 FROM location l JOIN message m ON m.id = l.message_id
                 WHERE {LISTED} AND {VISIBLE} AND {FIRST_COPY}
             ), g AS (
                 SELECT max(CASE WHEN n = 1 THEN lid END) AS head, count(*) AS count,
                     max((f & 1) = 0) AS unread, max((f & 4) != 0) AS flagged, max(a) AS attached,
                     group_concat(lid, ',' ORDER BY n) AS members
                 FROM v GROUP BY t
             )
             SELECT {LIST_COLUMNS}, g.count, g.unread, g.flagged, g.attached, g.members
             FROM g JOIN location l ON l.id = g.head JOIN message m ON m.id = l.message_id
             ORDER BY {} LIMIT ?2 OFFSET ?3",
            sort.order_by(true)
        ))?;
        let rows = stmt.query_map(params![mailbox, limit as i64, offset as i64], |r| {
            let mut row = list_row(r)?;
            if r.get::<_, bool>(LIST_WIDTH + 1)? {
                row.flags.0 &= !Flags::SEEN.0;
            }
            if r.get::<_, bool>(LIST_WIDTH + 2)? {
                row.flags.0 |= Flags::FLAGGED.0;
            }
            row.has_attachments |= r.get::<_, bool>(LIST_WIDTH + 3)?;
            let members = r.get::<_, String>(LIST_WIDTH + 4)?.split(',').filter_map(|id| id.parse().ok()).collect();
            Ok(ThreadRow { row, count: r.get(LIST_WIDTH)?, members })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Returns the unread mail a list of `mailbox` shows (including the
    /// unified lists), for marking all of it read at once.
    pub fn unread_locations(&self, mailbox: MailboxId) -> Result<Vec<LocationId>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT l.id FROM location l WHERE {LISTED} AND {VISIBLE} AND {FIRST_COPY} AND (l.flags & 1) = 0
             ORDER BY l.id"
        ))?;
        Ok(stmt.query_map([mailbox], |r| r.get(0))?.collect::<Result<_, _>>()?)
    }

    /// Returns the total and unread counts of all inboxes together.
    pub fn unified_counts(&self) -> Result<Counts> {
        Ok(self.conn.query_row(
            &format!(
                "SELECT count(l.id), coalesce(sum((l.flags & 1) = 0), 0)
                 FROM location l JOIN mailbox b ON b.id = l.mailbox_id
                 WHERE b.role = 'inbox' AND b.gone = 0 AND {VISIBLE} AND {FIRST_COPY}"
            ),
            [],
            |r| Ok(Counts { mailbox_id: UNIFIED_INBOX, total: r.get(0)?, unread: r.get(1)?, from_inbox: 0 }),
        )?)
    }

    /// Returns the total and unread counts per mailbox of an account, as
    /// shown.
    pub fn counts(&self, account: AccountId) -> Result<Vec<Counts>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT b.id, count(l.id), coalesce(sum(l.id IS NOT NULL AND (l.flags & 1) = 0), 0),
                 coalesce(sum(l.id IS NOT NULL AND {FROM_INBOX}), 0)
             FROM mailbox b LEFT JOIN location l ON l.mailbox_id = b.id AND {VISIBLE} AND {FIRST_COPY}
             WHERE b.account_id = ?1 AND b.gone = 0 GROUP BY b.id ORDER BY b.id"
        ))?;
        let rows = stmt.query_map([account], |r| {
            Ok(Counts { mailbox_id: r.get(0)?, total: r.get(1)?, unread: r.get(2)?, from_inbox: r.get(3)? })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn message(&self, id: MessageId) -> Result<MessageDetail> {
        let mut detail = self
            .conn
            .query_row(
                "SELECT id, account_id, thread_id, msgid, date, from_name, from_addr, to_json, cc_json, subject,
                     has_attachments, body_state, charset_override
                 FROM message WHERE id = ?1",
                [id],
                |r| {
                    let addrs = |i: usize| -> rusqlite::Result<Vec<Addr>> {
                        Ok(serde_json::from_str(&r.get::<_, String>(i)?).unwrap_or_default())
                    };
                    Ok(MessageDetail {
                        message_id: r.get(0)?,
                        account_id: r.get(1)?,
                        thread_id: r.get(2)?,
                        msgid: r.get(3)?,
                        date: r.get(4)?,
                        from_name: r.get(5)?,
                        from_addr: r.get(6)?,
                        to: addrs(7)?,
                        cc: addrs(8)?,
                        subject: r.get(9)?,
                        has_attachments: r.get(10)?,
                        body_state: r.get(11)?,
                        charset_override: r.get(12)?,
                        locations: vec![],
                    })
                },
            )
            .optional()?
            .ok_or(Error::NotFound("message"))?;
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT l.id, l.mailbox_id, l.flags FROM location l WHERE l.message_id = ?1 AND {VISIBLE} ORDER BY l.id"
        ))?;
        detail.locations =
            stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, Flags(r.get(2)?))))?.collect::<Result<_, _>>()?;
        Ok(detail)
    }

    /// Returns the visible locations of the messages of `thread` in `mailbox`.
    pub fn thread_locations(&self, mailbox: MailboxId, thread: i64) -> Result<Vec<LocationId>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT l.id FROM location l JOIN message m ON m.id = l.message_id
             WHERE {LISTED} AND m.thread_id = ?2 AND {VISIBLE} ORDER BY l.date"
        ))?;
        Ok(stmt.query_map(params![mailbox, thread], |r| r.get(0))?.collect::<Result<_, _>>()?)
    }

    /// Returns the messages of `message`'s thread, oldest first, each once,
    /// including the user's replies in the sent folder. Each is shown where
    /// it is in `mailbox` (any inbox for [`UNIFIED_INBOX`] and
    /// [`UNREAD_INBOX`], any sent folder for [`UNIFIED_SENT`]), else in the
    /// inbox, else wherever it is. Deleted mail, spam and drafts are left
    /// out, unless that is where `message` itself is.
    pub fn thread(&self, message: MessageId, mailbox: MailboxId) -> Result<Vec<ListRow>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {LIST_COLUMNS}, b.role FROM message o
             JOIN message m ON m.account_id = o.account_id
                 AND (m.thread_id = o.thread_id AND o.thread_id != 0 OR m.id = o.id)
             JOIN location l ON l.message_id = m.id
             JOIN mailbox b ON b.id = l.mailbox_id
             WHERE o.id = ?1 AND {VISIBLE} AND b.gone = 0
               AND (coalesce(b.role, '') NOT IN ('trash', 'junk', 'drafts') OR m.id = o.id)
             ORDER BY coalesce(m.date, m.internal_date, 0), m.id
             LIMIT 2000"
        ))?;
        let rows = stmt.query_map([message], |r| Ok((list_row(r)?, r.get::<_, Option<String>>(LIST_WIDTH)?)))?;
        let rank = |row: &ListRow, role: Option<&str>| match role {
            _ if row.mailbox_id == mailbox => 0,
            Some("inbox") if mailbox == UNIFIED_INBOX || mailbox == UNREAD_INBOX => 0,
            Some("sent") if mailbox == UNIFIED_SENT => 0,
            Some("inbox") => 1,
            None => 2,
            Some("sent") => 3,
            Some("archive") => 4,
            Some("all") => 5,
            _ => 6,
        };
        let mut out: Vec<(ListRow, u8)> = Vec::new();
        for r in rows {
            let (row, role) = r?;
            let rank = rank(&row, role.as_deref());
            match out.last_mut() {
                Some(last) if last.0.message_id == row.message_id => {
                    if rank < last.1 {
                        *last = (row, rank);
                    }
                }
                _ => out.push((row, rank)),
            }
        }
        Ok(out.into_iter().map(|(row, _)| row).collect())
    }

    /// Returns those of `messages` that are still unread in an inbox, which
    /// are the ones a new-mail card is still about.
    pub fn unread_in_inbox(&self, messages: &[MessageId]) -> Result<Vec<MessageId>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT EXISTS (SELECT 1 FROM location l JOIN mailbox b ON b.id = l.mailbox_id
                            WHERE l.message_id = ?1 AND b.role = 'inbox' AND b.gone = 0 AND {VISIBLE}
                              AND (l.flags & 1) = 0)"
        ))?;
        let mut out = Vec::new();
        for &m in messages {
            if stmt.query_row([m], |r| r.get::<_, bool>(0))? {
                out.push(m);
            }
        }
        Ok(out)
    }

    /// Returns a location's message and mailbox, if it still exists.
    pub fn location(&self, id: LocationId) -> Result<Option<(MessageId, MailboxId)>> {
        Ok(self
            .conn
            .query_row("SELECT message_id, mailbox_id FROM location WHERE id = ?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?)
    }

    /// Returns the list row of the message at `location`. Once that copy is
    /// gone (moved or deleted), returns the message's row where it is now,
    /// if anywhere.
    pub fn list_row(&self, location: LocationId) -> Result<Option<ListRow>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {LIST_COLUMNS} FROM location l JOIN message m ON m.id = l.message_id
             WHERE l.message_id = (SELECT message_id FROM location WHERE id = ?1) AND {VISIBLE}
             ORDER BY l.id != ?1, l.id LIMIT 1"
        ))?;
        Ok(stmt.query_row([location], list_row).optional()?)
    }

    /// Returns the message a Message-ID names (with or without its angle
    /// brackets), as long as some copy of it is still visible.
    pub fn message_by_msgid(&self, msgid: &str) -> Result<Option<MessageId>> {
        let msgid = msgid.trim().trim_start_matches('<').trim_end_matches('>');
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT m.id FROM message m WHERE m.msgid = ?1 AND EXISTS
                     (SELECT 1 FROM location l WHERE l.message_id = m.id AND {VISIBLE}) ORDER BY m.id LIMIT 1"
                ),
                [msgid],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Returns the charset the user chose for a message, which overrides the
    /// one the message declares.
    pub fn charset_override(&self, message: MessageId) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT charset_override FROM message WHERE id = ?1", [message], |r| r.get(0))
            .optional()?
            .flatten())
    }

    /// Sets a message's charset (`None` for the one it declares) and stores
    /// the text decoded again with it. The index is updated to match.
    pub fn set_charset_override(
        &self,
        message: MessageId,
        charset: Option<&str>,
        decoded: Option<&Decoded>,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE message SET charset_override = ?2, index_due = 1 WHERE id = ?1",
            params![message, charset],
        )?;
        if let Some(d) = decoded {
            let json = |a: &[Addr]| serde_json::to_string(a).map_err(|e| crate::Error::Invalid(e.to_string()));
            self.conn.execute(
                "UPDATE message SET from_name = ?2, to_json = ?3, cc_json = ?4, subject = ?5, snippet = ?6 WHERE id = ?1",
                params![message, d.from_name, json(&d.to)?, json(&d.cc)?, d.subject, d.snippet],
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::mailbox::{CursorUpdate, ListedMailbox, Role, SelectState};
    use crate::testutil::{fixture, item};
    use crate::{Flags, OpKind};

    #[test]
    fn counts_and_pages_follow_the_queue() {
        let mut f = fixture();
        let listed = ListedMailbox {
            path_wire: "INBOX".into(),
            name: "INBOX".into(),
            delimiter: None,
            role: Some(Role::Inbox),
            attrs: vec![],
            selectable: true,
        };
        let inbox = f.store.sync_mailbox_list(f.account, &[listed]).unwrap()[0].id;
        f.store
            .record_select(inbox, &SelectState { uidvalidity: 1, uidnext: None, highestmodseq: None, exists: 3 })
            .unwrap();
        let got = f
            .store
            .ingest(
                inbox,
                1,
                &[item(1, Flags::NONE), item(2, Flags::SEEN), item(3, Flags::NONE)],
                CursorUpdate::default(),
            )
            .unwrap();
        let c = f.store.counts(f.account).unwrap()[0];
        assert_eq!((c.total, c.unread), (3, 2));

        let rows = f.store.list(inbox, 0, 2).unwrap();
        assert_eq!(rows.iter().map(|r| r.subject.clone().unwrap()).collect::<Vec<_>>(), ["subject 3", "subject 2"]);
        assert_eq!(f.store.list(inbox, 2, 2).unwrap().len(), 1);

        f.store
            .enqueue("read", OpKind::Flags { add: Flags::SEEN, remove: Flags::NONE }, &[got[0].location_id])
            .unwrap();
        let c = f.store.counts(f.account).unwrap()[0];
        assert_eq!(c.unread, 1);
        let ids: Vec<_> = got.iter().map(|g| g.message_id).collect();
        assert_eq!(f.store.unread_in_inbox(&ids).unwrap(), [ids[2]], "read here, read elsewhere, unread");
        let detail = f.store.message(got[0].message_id).unwrap();
        assert_eq!(detail.locations, [(got[0].location_id, inbox, Flags::SEEN)]);
        let named = |m: &str| f.store.message_by_msgid(m).unwrap();
        assert_eq!((named("<m1@example.com>"), named(" m2@example.com")), (Some(ids[0]), Some(ids[1])));
        assert_eq!(named("m9@example.com"), None);
        assert!(f.store.list(inbox, 2, 1).unwrap()[0].pending);
    }

    #[test]
    fn unified_inbox_spans_accounts() {
        let mut f = fixture();
        let second = f
            .store
            .add_account(&crate::NewAccount {
                email: "me@gmail.com".into(),
                display_name: "Me".into(),
                imap_host: "imap.gmail.com".into(),
                imap_port: 993,
                imap_security: crate::Security::Tls,
                smtp_host: None,
                smtp_port: None,
                smtp_security: crate::Security::StartTls,
                username: "me@gmail.com".into(),
                auth: crate::Auth::Password,
            })
            .unwrap();
        let listed = |path: &str, role| ListedMailbox {
            path_wire: path.into(),
            name: path.into(),
            delimiter: None,
            role,
            attrs: vec![],
            selectable: true,
        };
        let (mut inboxes, mut sents) = (vec![], vec![]);
        for (account, base) in [(f.account, 1), (second, 10)] {
            let boxes = f
                .store
                .sync_mailbox_list(
                    account,
                    &[listed("INBOX", Some(Role::Inbox)), listed("Other", None), listed("Sent", Some(Role::Sent))],
                )
                .unwrap();
            let (inbox, other, sent) = (boxes[0].id, boxes[1].id, boxes[2].id);
            for mb in [inbox, other, sent] {
                f.store
                    .record_select(mb, &SelectState { uidvalidity: 1, uidnext: None, highestmodseq: None, exists: 1 })
                    .unwrap();
            }
            f.store.ingest(inbox, 1, &[item(base, Flags::NONE)], CursorUpdate::default()).unwrap();
            f.store.ingest(other, 1, &[item(base + 1, Flags::NONE)], CursorUpdate::default()).unwrap();
            f.store.ingest(sent, 1, &[item(base + 2, Flags::SEEN)], CursorUpdate::default()).unwrap();
            inboxes.push(inbox);
            sents.push(sent);
        }
        let rows = f.store.list(super::UNIFIED_INBOX, 0, 10).unwrap();
        assert_eq!(rows.iter().map(|r| r.mailbox_id).collect::<Vec<_>>(), [inboxes[1], inboxes[0]], "newest first");
        let c = f.store.unified_counts().unwrap();
        assert_eq!((c.total, c.unread), (2, 2));
        // The unread list has the inboxes' unread mail as shown, so it
        // reflects a queued read too.
        f.store
            .enqueue("read", OpKind::Flags { add: Flags::SEEN, remove: Flags::NONE }, &[rows[1].location_id])
            .unwrap();
        let unread = f.store.list(super::UNREAD_INBOX, 0, 10).unwrap();
        assert_eq!(unread.iter().map(|r| r.location_id).collect::<Vec<_>>(), [rows[0].location_id]);
        let sent = f.store.list(super::UNIFIED_SENT, 0, 10).unwrap();
        assert_eq!(sent.iter().map(|r| r.mailbox_id).collect::<Vec<_>>(), [sents[1], sents[0]], "every sent folder");
        let accounts = f.store.accounts().unwrap();
        assert_eq!(accounts[1].smtp_security, crate::Security::StartTls);

        f.store.save_raw(rows[0].message_id, b"Subject: x\r\n\r\nhi", None, false).unwrap();
        let raw_dir = f.store.raw_dir.join(second.to_string());
        assert!(raw_dir.exists());
        f.store.remove_account(second).unwrap();
        assert_eq!(f.store.accounts().unwrap().len(), 1);
        assert_eq!(f.store.list(super::UNIFIED_INBOX, 0, 10).unwrap().len(), 1);
        assert!(!raw_dir.exists());
        assert!(f.store.remove_account(second).is_err());
    }

    #[test]
    fn thread_has_replies_from_all_folders_once() {
        let mut f = fixture();
        let listed = |path: &str, role| ListedMailbox {
            path_wire: path.into(),
            name: path.into(),
            delimiter: None,
            role: Some(role),
            attrs: vec![],
            selectable: true,
        };
        let roles = [Role::Inbox, Role::Sent, Role::All, Role::Trash];
        let boxes: Vec<_> = f
            .store
            .sync_mailbox_list(f.account, &roles.map(|r| listed(&format!("{r:?}"), r)))
            .unwrap()
            .iter()
            .map(|b| b.id)
            .collect();
        let (inbox, sent, all, trash) = (boxes[0], boxes[1], boxes[2], boxes[3]);
        let reply = |uid: u32| {
            let mut i = item(uid, Flags::NONE);
            i.header.references = vec!["m1@example.com".into()];
            i
        };
        for mb in [inbox, sent, all, trash] {
            f.store
                .record_select(mb, &SelectState { uidvalidity: 1, uidnext: None, highestmodseq: None, exists: 1 })
                .unwrap();
        }
        let first = f.store.ingest(inbox, 1, &[item(1, Flags::SEEN), reply(3)], CursorUpdate::default()).unwrap();
        f.store.ingest(sent, 1, &[reply(2)], CursorUpdate::default()).unwrap();
        // The same messages under Gmail's All Mail, and one deleted.
        f.store.ingest(all, 1, &[item(1, Flags::SEEN), reply(2), reply(3)], CursorUpdate::default()).unwrap();
        let deleted = f.store.ingest(trash, 1, &[reply(4)], CursorUpdate::default()).unwrap()[0].message_id;

        let thread = f.store.thread(first[0].message_id, inbox).unwrap();
        let got: Vec<_> = thread.iter().map(|r| (r.subject.clone().unwrap(), r.mailbox_id)).collect();
        let want = [("subject 1", inbox), ("subject 2", sent), ("subject 3", inbox)];
        assert_eq!(got, want.map(|(s, m)| (s.to_owned(), m)));
        // From All Mail, its own copies first.
        let from_all = f.store.thread(first[1].message_id, all).unwrap();
        assert!(from_all.iter().all(|r| r.mailbox_id == all));
        // Opened from the trash, the thread includes the deleted one.
        let from_trash = f.store.thread(deleted, trash).unwrap();
        assert_eq!(from_trash.len(), 4);
        assert_eq!(from_trash[3].mailbox_id, trash);
    }

    #[test]
    fn conversation_list_has_each_thread_once() {
        let mut f = fixture();
        let ids = boxes(&mut f, &[("INBOX", Role::Inbox), ("Sent", Role::Sent)]);
        let (inbox, sent) = (ids[0], ids[1]);
        let reply = |uid: u32| {
            let mut i = item(uid, Flags::NONE);
            i.header.references = vec!["m1@example.com".into()];
            i
        };
        let got = f
            .store
            .ingest(
                inbox,
                1,
                &[
                    item(1, Flags(Flags::SEEN.0 | Flags::FLAGGED.0)),
                    reply(3),
                    item(5, Flags::SEEN),
                    item(6, Flags::SEEN),
                ],
                CursorUpdate::default(),
            )
            .unwrap();
        f.store.ingest(sent, 1, &[reply(2)], CursorUpdate::default()).unwrap();
        // Mail from before threads were kept: each message stands alone.
        for g in &got[2..] {
            f.store.conn.execute("UPDATE message SET thread_id = 0 WHERE id = ?1", [g.message_id]).unwrap();
        }

        let rows = f.store.list_threads(inbox, 0, 10).unwrap();
        let heads: Vec<_> = rows.iter().map(|r| (r.row.location_id, r.count)).collect();
        assert_eq!(heads, [(got[3].location_id, 1), (got[2].location_id, 1), (got[1].location_id, 2)]);
        let thread = &rows[2];
        assert_eq!(thread.members, [got[1].location_id, got[0].location_id], "the newest first, the sent reply not");
        assert_eq!(thread.row.flags, Flags::FLAGGED, "unread as one of them is, flagged as one of them is");
        assert_eq!(rows[0].members, [got[3].location_id]);
        let page: Vec<_> = f.store.list_threads(inbox, 2, 10).unwrap().iter().map(|r| r.row.location_id).collect();
        assert_eq!(page, [got[1].location_id]);
        // Once read, the conversation is read.
        f.store
            .enqueue("read", OpKind::Flags { add: Flags::SEEN, remove: Flags::NONE }, &[got[1].location_id])
            .unwrap();
        assert_eq!(f.store.list_threads(inbox, 2, 1).unwrap()[0].row.flags, Flags(Flags::SEEN.0 | Flags::FLAGGED.0));
        let json = serde_json::to_value(&rows[2]).unwrap();
        assert_eq!((json["count"].as_u64(), json["location_id"].as_i64()), (Some(2), Some(got[1].location_id)));
    }

    #[test]
    fn sorts_list() {
        use crate::{Sort, SortBy};
        let mut f = fixture();
        let inbox = boxes(&mut f, &[("INBOX", Role::Inbox)])[0];
        // uid: (from, subject, size, flags). Dates increase with the uid.
        let mail = [
            (1, "王五", "Re: 回复：季度报告", 500, Flags::SEEN),
            (2, "", "账单", 9000, Flags::NONE),
            (3, "alice", "re: Agenda", 20, Flags(Flags::SEEN.0 | Flags::FLAGGED.0)),
            (4, "Bob", "Fw: agenda", 700, Flags::SEEN),
        ];
        let items: Vec<_> = mail
            .iter()
            .map(|&(uid, from, subject, size, flags)| {
                let mut i = item(uid, flags);
                i.header.from_name = Some(from.into());
                i.header.from_addr = Some(format!("z{uid}@example.com"));
                i.header.subject = Some(subject.into());
                i.size = Some(size);
                i
            })
            .collect();
        let got = f.store.ingest(inbox, 1, &items, CursorUpdate::default()).unwrap();
        let uid = |id: crate::LocationId| got.iter().position(|g| g.location_id == id).unwrap() + 1;
        let order = |by: SortBy, ascending: bool| -> Vec<usize> {
            let rows = f.store.list_sorted(inbox, Sort { by, ascending }, 0, 10).unwrap();
            let threads = f.store.list_threads_sorted(inbox, Sort { by, ascending }, 0, 10).unwrap();
            let folded: Vec<_> = threads.iter().map(|t| uid(t.row.location_id)).collect();
            let flat: Vec<_> = rows.iter().map(|r| uid(r.location_id)).collect();
            assert_eq!(flat, folded, "each message is a thread of its own here");
            flat
        };
        assert_eq!(order(SortBy::Date, false), [4, 3, 2, 1]);
        assert_eq!(order(SortBy::Date, true), [1, 2, 3, 4]);
        // Without a name, the address is used. Case is ignored.
        assert_eq!(order(SortBy::From, true), [3, 4, 2, 1]);
        // Prefixes are ignored. Equal subjects sort newest first.
        assert_eq!(order(SortBy::Subject, true), [4, 3, 1, 2]);
        assert_eq!(order(SortBy::Subject, false), [2, 1, 4, 3]);
        assert_eq!(order(SortBy::Size, false), [2, 4, 1, 3]);
        assert_eq!(order(SortBy::Unread, false), [2, 4, 3, 1]);
        assert_eq!(order(SortBy::Flagged, true), [3, 1, 2, 4]);
        assert_eq!(f.store.list(inbox, 0, 10).unwrap()[0].size, Some(700));
        // Pages follow each other.
        let page = f.store.list_sorted(inbox, Sort { by: SortBy::Size, ascending: false }, 1, 2).unwrap();
        assert_eq!(page.iter().map(|r| uid(r.location_id)).collect::<Vec<_>>(), [4, 1]);
        let sort: Sort = serde_json::from_str(r#"{"by":"unread"}"#).unwrap();
        assert_eq!(sort, Sort { by: SortBy::Unread, ascending: false });
    }

    #[test]
    fn row_follows_message() {
        let mut f = fixture();
        let ids = boxes(&mut f, &[("INBOX", Role::Inbox), ("Archive", Role::Archive)]);
        let got = f.store.ingest(ids[0], 1, &[item(1, Flags::NONE)], CursorUpdate::default()).unwrap();
        let at = got[0].location_id;
        assert_eq!(f.store.list_row(at).unwrap().map(|r| (r.location_id, r.mailbox_id)), Some((at, ids[0])));
        f.store.enqueue("archive", OpKind::Move { dest: ids[1] }, &[at]).unwrap();
        let moved = f.store.list_row(at).unwrap().unwrap();
        assert_eq!(moved.mailbox_id, ids[1]);
        assert_ne!(moved.location_id, at);
        assert_eq!(f.store.list_row(at + 1000).unwrap(), None);
    }

    fn boxes(f: &mut crate::testutil::Fixture, roles: &[(&str, Role)]) -> Vec<crate::MailboxId> {
        let listed: Vec<_> = roles
            .iter()
            .map(|(path, role)| ListedMailbox {
                path_wire: (*path).into(),
                name: (*path).into(),
                delimiter: None,
                role: Some(*role),
                attrs: vec![],
                selectable: true,
            })
            .collect();
        let ids: Vec<_> = f.store.sync_mailbox_list(f.account, &listed).unwrap().iter().map(|b| b.id).collect();
        for &mb in &ids {
            f.store
                .record_select(mb, &SelectState { uidvalidity: 1, uidnext: None, highestmodseq: None, exists: 1 })
                .unwrap();
        }
        ids
    }

    #[test]
    fn copies_in_folder_count_once() {
        let mut f = fixture();
        let junk = boxes(&mut f, &[("Junk", Role::Junk)])[0];
        // 163 files some junk two to four times, under UIDs close together.
        let mut copy = item(1, Flags::NONE);
        copy.uid = 2;
        let got = f
            .store
            .ingest(junk, 1, &[item(1, Flags::NONE), copy, item(3, Flags::NONE)], CursorUpdate::default())
            .unwrap();
        assert_eq!(got[0].message_id, got[1].message_id);
        let c = f.store.counts(f.account).unwrap()[0];
        assert_eq!((c.total, c.unread), (2, 2));
        let rows = f.store.list(junk, 0, 10).unwrap();
        assert_eq!(rows.iter().map(|r| r.location_id).collect::<Vec<_>>(), [got[2].location_id, got[0].location_id]);
        // An action on the copy that is shown applies to both.
        f.store
            .enqueue("read", OpKind::Flags { add: Flags::SEEN, remove: Flags::NONE }, &[got[0].location_id])
            .unwrap();
        let shown = f.store.message(got[0].message_id).unwrap().locations;
        assert_eq!(shown.iter().map(|l| l.2).collect::<Vec<_>>(), [Flags::SEEN, Flags::SEEN]);
        assert_eq!(f.store.counts(f.account).unwrap()[0].unread, 1);
    }

    #[test]
    fn junk_marks_mail_taken_from_inbox() {
        let mut f = fixture();
        let ids = boxes(&mut f, &[("INBOX", Role::Inbox), ("Junk", Role::Junk)]);
        let (inbox, junk) = (ids[0], ids[1]);
        let arrived = f
            .store
            .ingest(
                inbox,
                1,
                &[item(1, Flags::NONE), item(2, Flags::NONE), item(3, Flags::NONE)],
                CursorUpdate::default(),
            )
            .unwrap();
        // The user moves 2 to junk. The server moves 1 there on its own, and
        // has a copy of 3 there while 3 is still in the inbox.
        f.store.enqueue("junk", OpKind::Move { dest: junk }, &[arrived[1].location_id]).unwrap();
        f.store.reconcile(inbox, 1, &[], 1, 1, crate::now()).unwrap();
        let mut moved = item(1, Flags::NONE);
        moved.uid = 7;
        let mut also = item(3, Flags::NONE);
        also.uid = 8;
        // 9 went straight to junk.
        let got = f.store.ingest(junk, 1, &[moved, also, item(9, Flags::NONE)], CursorUpdate::default()).unwrap();

        let c = f.store.counts(f.account).unwrap().into_iter().find(|c| c.mailbox_id == junk).unwrap();
        assert_eq!((c.total, c.unread, c.from_inbox), (4, 4, 1));
        let rows = f.store.list(junk, 0, 10).unwrap();
        let flagged: Vec<_> = rows.iter().filter(|r| r.from_inbox).map(|r| r.location_id).collect();
        assert_eq!(flagged, [got[0].location_id]);
        // Once read, it no longer counts as news.
        f.store
            .enqueue("read", OpKind::Flags { add: Flags::SEEN, remove: Flags::NONE }, &[got[0].location_id])
            .unwrap();
        let c = f.store.counts(f.account).unwrap().into_iter().find(|c| c.mailbox_id == junk).unwrap();
        assert_eq!(c.from_inbox, 0);
    }

    #[test]
    fn move_to_inbox_counts_as_inbox() {
        let mut f = fixture();
        let ids = boxes(&mut f, &[("INBOX", Role::Inbox), ("Junk", Role::Junk)]);
        let (inbox, junk) = (ids[0], ids[1]);
        let got = f.store.ingest(junk, 1, &[item(1, Flags::NONE)], CursorUpdate::default()).unwrap();
        f.store.enqueue("not junk", OpKind::Move { dest: inbox }, &[got[0].location_id]).unwrap();
        let at: Option<i64> = f
            .store
            .conn
            .query_row("SELECT inbox_at FROM message WHERE id = ?1", [got[0].message_id], |r| r.get(0))
            .unwrap();
        assert!(at.is_some());
    }
}
