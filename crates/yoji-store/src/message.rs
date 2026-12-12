//! Messages and their locations: ingesting headers, threading, reconciling
//! with the server's view, and raw message files.

use std::collections::BTreeSet;

use rusqlite::{OptionalExtension, Transaction, params};

use crate::mailbox::{CursorUpdate, apply_cursor};
use crate::{Error, Flags, LocationId, MailboxId, MessageId, Result, Store, now, ops};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Addr {
    pub name: Option<String>,
    pub addr: String,
}

/// A message's headers, decoded by yoji-mime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    /// Identifies the message within the account (yoji-mime's message key).
    pub key: Vec<u8>,
    /// Message-ID without the angle brackets.
    pub msgid: Option<String>,
    /// In-Reply-To and References, without angle brackets.
    pub references: Vec<String>,
    pub date: Option<i64>,
    pub from_name: Option<String>,
    pub from_addr: Option<String>,
    pub to: Vec<Addr>,
    pub cc: Vec<Addr>,
    pub subject: Option<String>,
    pub raw_headers: Vec<u8>,
}

/// One message as returned by a header FETCH.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IngestItem {
    pub uid: u32,
    pub flags: Flags,
    pub keywords: Vec<String>,
    pub internal_date: Option<i64>,
    pub size: Option<u32>,
    pub has_attachments: bool,
    pub header: Header,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ingested {
    pub uid: u32,
    pub message_id: MessageId,
    pub location_id: LocationId,
    /// The message was not known in any mailbox before.
    pub new_message: bool,
    /// The UID was not known before (it may still be a known message).
    pub new_location: bool,
}

/// A location the server knows about, as last seen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownUid {
    pub uid: u32,
    pub location_id: LocationId,
    pub server_flags: Flags,
    pub keywords: String,
    pub tombstone: bool,
}

/// One message's flags as the server reports them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerFlags {
    pub uid: u32,
    pub flags: Flags,
    pub keywords: Vec<String>,
}

/// A change in what the UI shows, caused by the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlagChange {
    pub location_id: LocationId,
    pub message_id: MessageId,
    pub old: Flags,
    pub new: Flags,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reconciled {
    pub flag_changes: Vec<FlagChange>,
    /// Messages that lost a location because the server no longer has it.
    pub removed: Vec<MessageId>,
    pub resurrected: usize,
    /// UIDs in the range that the server has and the store does not, whose
    /// headers were refused or skipped before. In ascending order.
    pub unknown: Vec<u32>,
}

fn keywords_text(keywords: &[String]) -> String {
    let set: BTreeSet<&str> = keywords.iter().map(String::as_str).collect();
    set.into_iter().collect::<Vec<_>>().join(" ")
}

impl Store {
    /// Stores fetched headers and moves the cursors, atomically. Ingesting
    /// the same UID again is harmless. A tombstoned UID is not brought back.
    pub fn ingest(
        &mut self,
        mailbox: MailboxId,
        uidvalidity: u32,
        items: &[IngestItem],
        cursor: CursorUpdate,
    ) -> Result<Vec<Ingested>> {
        let tx = self.conn.transaction()?;
        let (account, inbox): (i64, bool) =
            tx.query_row("SELECT account_id, role IS 'inbox' FROM mailbox WHERE id = ?1", [mailbox], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
        let mut out = Vec::with_capacity(items.len());
        for item in items {
            let got = ingest_one(&tx, account, mailbox, uidvalidity, item)?;
            if inbox {
                seen_in_inbox(&tx, got.message_id)?;
            }
            out.push(got);
        }
        apply_cursor(&tx, mailbox, &cursor)?;
        tx.commit()?;
        Ok(out)
    }

    /// Moves the cursors without new data, e.g. when a search found nothing.
    pub fn advance_cursor(&mut self, mailbox: MailboxId, cursor: CursorUpdate) -> Result<()> {
        let tx = self.conn.transaction()?;
        apply_cursor(&tx, mailbox, &cursor)?;
        tx.commit()?;
        Ok(())
    }

    /// Returns the stored UIDs of a mailbox, from `from_uid` up.
    pub fn known_uids(&self, mailbox: MailboxId, uidvalidity: u32, from_uid: u32) -> Result<Vec<KnownUid>> {
        let mut stmt = self.conn.prepare(
            "SELECT uid, id, server_flags, keywords, tombstone_at IS NOT NULL FROM location
             WHERE mailbox_id = ?1 AND uidvalidity = ?2 AND uid >= ?3 ORDER BY uid",
        )?;
        let rows = stmt.query_map(params![mailbox, uidvalidity, from_uid], |r| {
            Ok(KnownUid {
                uid: r.get(0)?,
                location_id: r.get(1)?,
                server_flags: Flags(r.get(2)?),
                keywords: r.get(3)?,
                tombstone: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Brings the locations with UIDs in `low..=high` in sync with the
    /// server's complete answer for that range. Flags are updated, and UIDs
    /// the server no longer has are dropped. A tombstoned UID the server
    /// still has comes back only if the tombstone predates `listed_at`, the
    /// time the server's answer was requested.
    pub fn reconcile(
        &mut self,
        mailbox: MailboxId,
        uidvalidity: u32,
        server: &[ServerFlags],
        low: u32,
        high: u32,
        listed_at: i64,
    ) -> Result<Reconciled> {
        let tx = self.conn.transaction()?;
        let mut by_uid: std::collections::HashMap<u32, &ServerFlags> = std::collections::HashMap::new();
        for s in server.iter().filter(|s| (low..=high).contains(&s.uid)) {
            by_uid.insert(s.uid, s);
        }
        struct Local {
            location: LocationId,
            message: MessageId,
            uid: u32,
            server_flags: u32,
            keywords: String,
            tombstone_at: Option<i64>,
            shown: u32,
        }
        let local: Vec<Local> = {
            let mut stmt = tx.prepare(
                "SELECT id, message_id, uid, server_flags, keywords, tombstone_at, flags FROM location
                 WHERE mailbox_id = ?1 AND uidvalidity = ?2 AND uid BETWEEN ?3 AND ?4",
            )?;
            stmt.query_map(params![mailbox, uidvalidity, low, high], |r| {
                Ok(Local {
                    location: r.get(0)?,
                    message: r.get(1)?,
                    uid: r.get(2)?,
                    server_flags: r.get(3)?,
                    keywords: r.get(4)?,
                    tombstone_at: r.get(5)?,
                    shown: r.get(6)?,
                })
            })?
            .collect::<Result<_, _>>()?
        };
        let mut result = Reconciled::default();
        let known: std::collections::HashSet<u32> = local.iter().map(|l| l.uid).collect();
        result.unknown = by_uid.keys().copied().filter(|u| !known.contains(u)).collect();
        result.unknown.sort_unstable();
        let mut touched = Vec::new();
        for Local { location, message, uid, server_flags, keywords, tombstone_at, shown } in local {
            let Some(s) = by_uid.get(&uid) else {
                tx.execute("DELETE FROM location WHERE id = ?1", [location])?;
                result.removed.push(message);
                continue;
            };
            if let Some(at) = tombstone_at {
                if at < listed_at {
                    tx.execute("UPDATE location SET tombstone_at = NULL WHERE id = ?1", [location])?;
                    result.resurrected += 1;
                } else {
                    continue;
                }
            }
            let kw = keywords_text(&s.keywords);
            if s.flags.0 != server_flags || kw != keywords || tombstone_at.is_some() {
                tx.execute(
                    "UPDATE location SET server_flags = ?2, keywords = ?3 WHERE id = ?1",
                    params![location, s.flags.0, kw],
                )?;
                touched.push((location, message, Flags(shown)));
            }
        }
        for (location, message, old) in touched {
            let new = ops::recompute(&tx, location)?;
            if new != old {
                result.flag_changes.push(FlagChange { location_id: location, message_id: message, old, new });
            }
        }
        mark_orphans(&tx, &result.removed, now())?;
        tx.commit()?;
        Ok(result)
    }

    /// Like [`Store::reconcile`], but for specific UIDs only. `server` is the
    /// answer for exactly these and says nothing about the UIDs between them.
    pub fn reconcile_uids(
        &mut self,
        mailbox: MailboxId,
        uidvalidity: u32,
        server: &[ServerFlags],
        uids: &[u32],
        listed_at: i64,
    ) -> Result<Reconciled> {
        let mut all = Reconciled::default();
        for &uid in uids {
            let r = self.reconcile(mailbox, uidvalidity, server, uid, uid, listed_at)?;
            all.flag_changes.extend(r.flag_changes);
            all.removed.extend(r.removed);
            all.resurrected += r.resurrected;
        }
        Ok(all)
    }

    /// Deletes messages that have had no location for longer than
    /// `grace_secs`, with their raw files. Returns how many were deleted.
    pub fn collect_orphans(&mut self, grace_secs: i64) -> Result<usize> {
        let cutoff = now() - grace_secs;
        let doomed: Vec<(MessageId, i64, Vec<u8>)> = {
            let mut stmt = self.conn.prepare(
                "SELECT id, account_id, key FROM message m WHERE orphan_since IS NOT NULL AND orphan_since <= ?1
                 AND NOT EXISTS (SELECT 1 FROM location l WHERE l.message_id = m.id)",
            )?;
            stmt.query_map([cutoff], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?
        };
        for (id, account, key) in &doomed {
            match std::fs::remove_file(self.raw_path(*account, key)) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
            self.conn.execute("DELETE FROM search WHERE rowid = ?1", [id])?;
            self.conn.execute("DELETE FROM message WHERE id = ?1", [id])?;
        }
        Ok(doomed.len())
    }

    /// Saves a raw message (BODY[]) and what was learned from parsing it.
    pub fn save_raw(&self, message: MessageId, raw: &[u8], snippet: Option<&str>, has_attachments: bool) -> Result<()> {
        let (account, key): (i64, Vec<u8>) =
            self.conn.query_row("SELECT account_id, key FROM message WHERE id = ?1", [message], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
        let path = self.raw_path(account, &key);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("eml.tmp");
        std::fs::write(&tmp, self.sealed(raw)?)?;
        std::fs::rename(&tmp, &path)?;
        self.conn.execute(
            "UPDATE message SET body_state = 1, snippet = ?2, has_attachments = ?3, fail_reason = NULL, index_due = 1
             WHERE id = ?1",
            params![message, snippet, has_attachments],
        )?;
        Ok(())
    }

    /// Returns the header block as the server sent it.
    pub fn raw_headers(&self, message: MessageId) -> Result<Vec<u8>> {
        self.conn
            .query_row("SELECT coalesce(raw_headers, x'') FROM message WHERE id = ?1", [message], |r| r.get(0))
            .optional()?
            .ok_or(Error::NotFound("message"))
    }

    /// Returns the raw message, if it has been fetched.
    pub fn raw(&self, message: MessageId) -> Result<Option<Vec<u8>>> {
        let (account, key, state): (i64, Vec<u8>, i64) = self
            .conn
            .query_row("SELECT account_id, key, body_state FROM message WHERE id = ?1", [message], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()?
            .ok_or(Error::NotFound("message"))?;
        if state != 1 {
            return Ok(None);
        }
        match std::fs::read(self.raw_path(account, &key)) {
            Ok(bytes) => Ok(Some(self.unsealed(bytes)?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // The file went missing. Fetch it again next time.
                self.conn.execute("UPDATE message SET body_state = 0 WHERE id = ?1", [message])?;
                Ok(None)
            }
            Err(e) => Err(e.into()),
        }
    }

    /// Records a failed body fetch so it is not retried in a loop.
    pub fn body_failed(&self, message: MessageId, reason: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE message SET fetch_attempts = fetch_attempts + 1, fail_reason = ?2,
                 body_state = CASE WHEN fetch_attempts + 1 >= 3 THEN 2 ELSE body_state END
             WHERE id = ?1",
            params![message, reason],
        )?;
        Ok(())
    }

    /// Returns where to fetch a message's body from: a live location with a
    /// UID.
    pub fn fetch_source(&self, message: MessageId) -> Result<Option<(MailboxId, u32, u32)>> {
        Ok(self
            .conn
            .query_row(
                "SELECT l.mailbox_id, l.uidvalidity, l.uid FROM location l JOIN mailbox b ON b.id = l.mailbox_id
                 WHERE l.message_id = ?1 AND l.uid IS NOT NULL AND l.tombstone_at IS NULL AND b.gone = 0
                     AND b.uidvalidity = l.uidvalidity
                 ORDER BY (b.role = 'inbox') DESC, l.id LIMIT 1",
                [message],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?)
    }

    /// Returns the UIDs in `mailbox` whose bodies should be prefetched:
    /// newest first, dated after `since`, not yet fetched and not given up
    /// on. Returns at most `limit` of them and no more than `bytes` in total
    /// (but always one), so that a body the user is waiting for is not stuck
    /// behind a long round.
    pub fn bodies_to_prefetch(
        &self,
        mailbox: MailboxId,
        since: i64,
        max_size: u32,
        limit: usize,
        bytes: u64,
    ) -> Result<Vec<(MessageId, u32)>> {
        let mut stmt = self.conn.prepare(
            "SELECT m.id, l.uid, coalesce(m.size, 0) FROM location l JOIN message m ON m.id = l.message_id
                 JOIN mailbox b ON b.id = l.mailbox_id
             WHERE l.mailbox_id = ?1 AND l.uid IS NOT NULL AND l.tombstone_at IS NULL AND l.uidvalidity = b.uidvalidity
                 AND m.body_state = 0 AND coalesce(m.date, m.internal_date, 0) >= ?2 AND coalesce(m.size, 0) <= ?3
             ORDER BY l.uid DESC LIMIT ?4",
        )?;
        let rows = stmt.query_map(params![mailbox, since, max_size, limit as i64], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)?.max(0) as u64))
        })?;
        let mut out = Vec::new();
        let mut total = 0;
        for row in rows {
            let (message, uid, size) = row?;
            if !out.is_empty() && total + size > bytes {
                break;
            }
            total += size;
            out.push((message, uid));
        }
        Ok(out)
    }
}

fn ingest_one(
    tx: &Transaction<'_>,
    account: i64,
    mailbox: MailboxId,
    uidvalidity: u32,
    item: &IngestItem,
) -> Result<Ingested> {
    let h = &item.header;
    let existing: Option<MessageId> = tx
        .query_row("SELECT id FROM message WHERE account_id = ?1 AND key = ?2", params![account, h.key], |r| r.get(0))
        .optional()?;
    let (message, new_message) = match existing {
        Some(id) => {
            tx.execute(
                "UPDATE message SET orphan_since = NULL, internal_date = coalesce(internal_date, ?2),
                     size = coalesce(size, ?3), has_attachments = max(has_attachments, ?4) WHERE id = ?1",
                params![id, item.internal_date, item.size, item.has_attachments],
            )?;
            (id, false)
        }
        None => (insert_message(tx, account, item)?, true),
    };

    let date = h.date.or(item.internal_date);
    let keywords = keywords_text(&item.keywords);
    let found: Option<(LocationId, Option<i64>)> = tx
        .query_row(
            "SELECT id, tombstone_at FROM location WHERE mailbox_id = ?1 AND uidvalidity = ?2 AND uid = ?3",
            params![mailbox, uidvalidity, item.uid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let (location, new_location) = match found {
        Some((id, Some(_))) => (id, false),
        Some((id, None)) => {
            tx.execute(
                "UPDATE location SET message_id = ?2, server_flags = ?3, keywords = ?4 WHERE id = ?1",
                params![id, message, item.flags.0, keywords],
            )?;
            ops::recompute(tx, id)?;
            (id, false)
        }
        None => {
            // A finished move that did not learn the new UID left a
            // placeholder location here. This message fills it.
            let placeholder: Option<LocationId> = tx
                .query_row(
                    "SELECT l.id FROM location l
                     JOIN op_target t ON t.location_id = l.id AND t.role = 'dest'
                     JOIN pending_op o ON o.id = t.op_id AND o.state = 'done'
                     WHERE l.mailbox_id = ?1 AND l.message_id = ?2 AND l.uid IS NULL LIMIT 1",
                    params![mailbox, message],
                    |r| r.get(0),
                )
                .optional()?;
            match placeholder {
                Some(id) => {
                    tx.execute(
                        "UPDATE location SET uidvalidity = ?2, uid = ?3, server_flags = ?4, keywords = ?5 WHERE id = ?1",
                        params![id, uidvalidity, item.uid, item.flags.0, keywords],
                    )?;
                    ops::recompute(tx, id)?;
                    (id, false)
                }
                None => {
                    tx.execute(
                        "INSERT INTO location (message_id, mailbox_id, uidvalidity, uid, server_flags, keywords, flags, date)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?5, ?7)",
                        params![message, mailbox, uidvalidity, item.uid, item.flags.0, keywords, date],
                    )?;
                    (tx.last_insert_rowid(), true)
                }
            }
        }
    };
    Ok(Ingested { uid: item.uid, message_id: message, location_id: location, new_message, new_location })
}

pub(crate) fn insert_message(tx: &Transaction<'_>, account: i64, item: &IngestItem) -> Result<MessageId> {
    let h = &item.header;
    let to = serde_json::to_string(&h.to).map_err(|e| Error::Invalid(e.to_string()))?;
    let cc = serde_json::to_string(&h.cc).map_err(|e| Error::Invalid(e.to_string()))?;
    tx.execute(
        "INSERT INTO message (account_id, key, msgid, date, internal_date, from_name, from_addr, to_json, cc_json,
             subject, has_attachments, size, raw_headers)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![
            account,
            h.key,
            h.msgid,
            h.date,
            item.internal_date,
            h.from_name,
            h.from_addr,
            to,
            cc,
            h.subject,
            item.has_attachments,
            item.size,
            h.raw_headers
        ],
    )?;
    let id = tx.last_insert_rowid();
    let thread = assign_thread(tx, account, id, h)?;
    tx.execute("UPDATE message SET thread_id = ?2 WHERE id = ?1", params![id, thread])?;
    Ok(id)
}

/// Joins the message to the threads of the messages it refers to and of
/// those that refer to it (a reply can arrive before its parent), merging
/// them if there are several.
fn assign_thread(tx: &Transaction<'_>, account: i64, id: MessageId, h: &Header) -> Result<i64> {
    let refs: BTreeSet<&str> =
        h.references.iter().map(String::as_str).filter(|r| Some(*r) != h.msgid.as_deref()).collect();
    for r in &refs {
        tx.execute("INSERT OR IGNORE INTO msgref (message_id, ref) VALUES (?1, ?2)", params![id, r])?;
    }
    let mut threads = BTreeSet::new();
    {
        let mut parent = tx.prepare_cached(
            "SELECT thread_id FROM message WHERE account_id = ?1 AND msgid = ?2 AND id != ?3 AND thread_id != 0",
        )?;
        for r in &refs {
            for t in parent.query_map(params![account, r, id], |row| row.get::<_, i64>(0))? {
                threads.insert(t?);
            }
        }
    }
    if let Some(msgid) = &h.msgid {
        let mut child = tx.prepare_cached(
            "SELECT m.thread_id FROM msgref r JOIN message m ON m.id = r.message_id
             WHERE r.ref = ?1 AND m.account_id = ?2 AND m.id != ?3 AND m.thread_id != 0",
        )?;
        for t in child.query_map(params![msgid, account, id], |row| row.get::<_, i64>(0))? {
            threads.insert(t?);
        }
    }
    let Some(&thread) = threads.first() else { return Ok(id) };
    for other in threads.iter().skip(1) {
        tx.execute("UPDATE message SET thread_id = ?1 WHERE thread_id = ?2", params![thread, other])?;
    }
    Ok(thread)
}

/// Records the first time the message is seen in an inbox.
pub(crate) fn seen_in_inbox(tx: &Transaction<'_>, message: MessageId) -> Result<()> {
    tx.execute("UPDATE message SET inbox_at = coalesce(inbox_at, ?2) WHERE id = ?1", params![message, now()])?;
    Ok(())
}

/// Marks the messages among `messages` that have no location left.
pub(crate) fn mark_orphans(tx: &Transaction<'_>, messages: &[MessageId], at: i64) -> Result<()> {
    let mut stmt = tx.prepare_cached(
        "UPDATE message SET orphan_since = coalesce(orphan_since, ?2)
         WHERE id = ?1 AND NOT EXISTS (SELECT 1 FROM location WHERE message_id = ?1)",
    )?;
    for m in messages {
        stmt.execute(params![m, at])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mailbox::{Role, SelectState};
    use crate::testutil::{Fixture, fixture, item};

    fn inbox(f: &mut Fixture, uidvalidity: u32) -> MailboxId {
        let listed = crate::ListedMailbox {
            path_wire: "INBOX".into(),
            name: "INBOX".into(),
            delimiter: Some("/".into()),
            role: Some(Role::Inbox),
            attrs: vec![],
            selectable: true,
        };
        let id = f.store.sync_mailbox_list(f.account, &[listed]).unwrap()[0].id;
        f.store.record_select(id, &SelectState { uidvalidity, uidnext: None, highestmodseq: None, exists: 0 }).unwrap();
        id
    }

    fn sf(uid: u32, flags: Flags) -> ServerFlags {
        ServerFlags { uid, flags, keywords: vec![] }
    }

    #[test]
    fn ingest_is_idempotent_and_moves_cursors_atomically() {
        let mut f = fixture();
        let mb = inbox(&mut f, 1);
        let cursor = CursorUpdate { lowest_uid: Some(10), highest_uid: Some(12), backfill_done: false };
        let first = f.store.ingest(mb, 1, &[item(10, Flags::NONE), item(12, Flags::SEEN)], cursor).unwrap();
        assert!(first.iter().all(|i| i.new_message && i.new_location));
        let again = f.store.ingest(mb, 1, &[item(12, Flags::NONE)], CursorUpdate::default()).unwrap();
        assert_eq!((again[0].new_message, again[0].new_location), (false, false));
        assert_eq!(again[0].location_id, first[1].location_id);
        let m = f.store.mailbox(mb).unwrap();
        assert_eq!((m.lowest_uid, m.highest_uid), (Some(10), Some(12)));
        // The cursor never moves backwards.
        f.store
            .advance_cursor(mb, CursorUpdate { lowest_uid: Some(11), highest_uid: Some(11), ..Default::default() })
            .unwrap();
        let m = f.store.mailbox(mb).unwrap();
        assert_eq!((m.lowest_uid, m.highest_uid), (Some(10), Some(12)));
    }

    #[test]
    fn reconcile_updates_flags_and_drops_expunged_uids() {
        let mut f = fixture();
        let mb = inbox(&mut f, 1);
        f.store
            .ingest(mb, 1, &[item(1, Flags::NONE), item(2, Flags::NONE), item(3, Flags::NONE)], CursorUpdate::default())
            .unwrap();
        let r = f.store.reconcile(mb, 1, &[sf(1, Flags::SEEN), sf(3, Flags::NONE)], 1, 3, now()).unwrap();
        assert_eq!(r.flag_changes.len(), 1);
        assert_eq!((r.flag_changes[0].old, r.flag_changes[0].new), (Flags::NONE, Flags::SEEN));
        assert_eq!(r.removed.len(), 1);
        let uids: Vec<u32> = f.store.known_uids(mb, 1, 0).unwrap().iter().map(|k| k.uid).collect();
        assert_eq!(uids, [1, 3]);
        // UIDs outside the range are left alone.
        let r = f.store.reconcile(mb, 1, &[], 4, 9, now()).unwrap();
        assert!(r.removed.is_empty());
    }

    #[test]
    fn early_reply_joins_parent_thread() {
        let mut f = fixture();
        let mb = inbox(&mut f, 1);
        let mut reply = item(2, Flags::NONE);
        reply.header.references = vec!["m1@example.com".into()];
        let mut unrelated = item(3, Flags::NONE);
        unrelated.header.references = vec!["elsewhere@example.com".into()];
        f.store.ingest(mb, 1, &[reply, unrelated], CursorUpdate::default()).unwrap();
        f.store.ingest(mb, 1, &[item(1, Flags::NONE)], CursorUpdate::default()).unwrap();
        let rows = f.store.list(mb, 0, 10).unwrap();
        let thread =
            |uid: u32| rows.iter().find(|r| r.subject.as_deref() == Some(&format!("subject {uid}"))).unwrap().thread_id;
        assert_eq!(thread(1), thread(2));
        assert_ne!(thread(1), thread(3));
    }

    #[test]
    fn prefetch_round_stays_small() {
        let mut f = fixture();
        let mb = inbox(&mut f, 1);
        let items: Vec<_> = (1..=5).map(|u| item(u, Flags::NONE)).collect();
        f.store.ingest(mb, 1, &items, CursorUpdate::default()).unwrap();
        let uids = |bytes| -> Vec<u32> {
            f.store.bodies_to_prefetch(mb, 0, u32::MAX, 10, bytes).unwrap().iter().map(|t| t.1).collect()
        };
        assert_eq!(uids(2500), [5, 4], "1000 bytes each");
        assert_eq!(uids(10), [5], "one, however big");
        assert_eq!(uids(u64::MAX).len(), 5);
    }

    #[test]
    fn collects_orphans_with_raw_files() {
        let mut f = fixture();
        let mb = inbox(&mut f, 1);
        let got = f.store.ingest(mb, 1, &[item(1, Flags::NONE)], CursorUpdate::default()).unwrap();
        let message = got[0].message_id;
        f.store.save_raw(message, b"Subject: x\r\n\r\nbody", Some("body"), false).unwrap();
        assert_eq!(f.store.raw(message).unwrap().as_deref(), Some(&b"Subject: x\r\n\r\nbody"[..]));
        f.store.reconcile(mb, 1, &[], 1, 1, now()).unwrap();
        // Still within the grace period.
        assert_eq!(f.store.collect_orphans(3600).unwrap(), 0);
        assert_eq!(f.store.collect_orphans(-1).unwrap(), 1);
        assert!(matches!(f.store.raw(message), Err(Error::NotFound(_))));
    }

    #[test]
    fn two_mailboxes_share_one_message() {
        let mut f = fixture();
        let listed = |p: &str, role| crate::ListedMailbox {
            path_wire: p.into(),
            name: p.into(),
            delimiter: None,
            role,
            attrs: vec![],
            selectable: true,
        };
        let boxes = f
            .store
            .sync_mailbox_list(f.account, &[listed("INBOX", Some(Role::Inbox)), listed("Sent", Some(Role::Sent))])
            .unwrap();
        let a = f.store.ingest(boxes[0].id, 1, &[item(5, Flags::NONE)], CursorUpdate::default()).unwrap();
        let b = f.store.ingest(boxes[1].id, 1, &[item(5, Flags::SEEN)], CursorUpdate::default()).unwrap();
        assert_eq!(a[0].message_id, b[0].message_id);
        assert!(!b[0].new_message && b[0].new_location);
        // Losing one location does not orphan it.
        f.store.reconcile(boxes[0].id, 1, &[], 1, 10, now()).unwrap();
        assert_eq!(f.store.collect_orphans(-1).unwrap(), 0);
    }
}
