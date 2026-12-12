//! The operation queue.
//!
//! Every user action is written here before anything goes to the server.
//! A location's `flags` and `hidden` columns are its server state with the
//! still-open operations applied, recomputed whenever either side changes,
//! so the UI shows the user's intent at once and a sync cannot undo it.

use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, Transaction, params};

use crate::{AccountId, ActionId, Error, Flags, LocationId, MailboxId, MessageId, OpId, Result, Store, now};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum OpKind {
    Flags {
        add: Flags,
        remove: Flags,
    },
    Move {
        dest: MailboxId,
    },
    /// A second copy in `dest`. The original stays. Nothing shows there
    /// until the destination's next sync finds it.
    Copy {
        dest: MailboxId,
    },
    /// Permanent delete: `\Deleted`, then UID EXPUNGE of just these UIDs.
    Expunge,
    /// Puts a message yoji wrote (a draft, a sent copy) into the operation's
    /// mailbox. Its single target is the placeholder that shows it there.
    Append {
        flags: Flags,
    },
}

impl OpKind {
    fn name(self) -> &'static str {
        match self {
            OpKind::Flags { .. } => "flags",
            OpKind::Move { .. } => "move",
            OpKind::Copy { .. } => "copy",
            OpKind::Expunge => "expunge",
            OpKind::Append { .. } => "append",
        }
    }
}

/// An operation ready to run against the server.
#[derive(Debug, Clone, PartialEq)]
pub struct Op {
    pub id: OpId,
    pub action_id: Option<ActionId>,
    pub account_id: AccountId,
    pub mailbox_id: MailboxId,
    pub uidvalidity: u32,
    pub kind: OpKind,
    pub progress: Option<serde_json::Value>,
    pub attempts: u32,
    /// The UIDs to act on, ascending.
    pub uids: Vec<u32>,
    /// Some targets are placeholders of a move that has not learned their
    /// UID yet. The operation has to wait for the destination's sync.
    pub waiting_for_uids: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpOutcome {
    Flags,
    /// `uid_map` pairs source and destination UIDs, as reported by the
    /// server (COPYUID) or found by header. Missing ones are matched by the
    /// destination's next sync.
    Moved {
        dest_uidvalidity: Option<u32>,
        uid_map: Vec<(u32, u32)>,
    },
    Copied,
    Expunged,
    /// The new UID, if the server reported it (APPENDUID). Otherwise the
    /// mailbox's next sync finds the message by its headers.
    Appended {
        uidvalidity: Option<u32>,
        uid: Option<u32>,
    },
}

/// Result of undoing an action.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize)]
pub struct Undone {
    pub label: String,
    /// Operations that had not started and were simply dropped.
    pub cancelled: usize,
    /// Operations reversed by queueing the opposite one.
    pub reversed: usize,
    /// Operations that cannot be reversed (a permanent delete).
    pub irreversible: usize,
}

const OPEN: &str = "('pending', 'running')";

impl Store {
    /// Queues `kind` on `locations` as one user action, one operation per
    /// mailbox. Locations already out of view are skipped. Returns `None` if
    /// nothing was left to do.
    pub fn enqueue(&mut self, label: &str, kind: OpKind, locations: &[LocationId]) -> Result<Option<ActionId>> {
        self.enqueue_many(label, &[(kind, locations.to_vec())])
    }

    /// Like [`Store::enqueue`], for an action that does different things to
    /// different locations. For example, deleting mail of two accounts moves
    /// each message to its own account's trash. Undo reverts it all at once.
    pub fn enqueue_many(&mut self, label: &str, parts: &[(OpKind, Vec<LocationId>)]) -> Result<Option<ActionId>> {
        self.enqueue_parts(label, parts, true)
    }

    /// Like [`Store::enqueue_many`], for actions yoji takes on its own, such
    /// as marking an opened message as read. Undo skips them and reverts the
    /// user's own actions instead. The label is kept in case it fails.
    pub fn enqueue_quiet(&mut self, label: &str, parts: &[(OpKind, Vec<LocationId>)]) -> Result<Option<ActionId>> {
        self.enqueue_parts(label, parts, false)
    }

    fn enqueue_parts(
        &mut self,
        label: &str,
        parts: &[(OpKind, Vec<LocationId>)],
        undoable: bool,
    ) -> Result<Option<ActionId>> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO action (label, created_at, undone) VALUES (?1, ?2, ?3)",
            params![label, now(), !undoable],
        )?;
        let action = tx.last_insert_rowid();
        let mut queued = 0;
        for (kind, locations) in parts {
            queued += enqueue_tx(&tx, Some(action), *kind, &with_copies(&tx, locations)?)?.len();
        }
        if queued == 0 {
            return Ok(None);
        }
        tx.commit()?;
        Ok(Some(action))
    }

    /// Returns the other locations, by UID, of the messages an operation
    /// acted on. On a server whose folders share one message (Gmail labels),
    /// a change in one folder shows in the others, so the sync checks them
    /// next.
    pub fn op_siblings(&self, op: OpId) -> Result<Vec<(MailboxId, u32, u32)>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT DISTINCT x.mailbox_id, x.uidvalidity, x.uid FROM op_target t
             JOIN location l ON l.id = t.location_id
             JOIN location x ON x.message_id = l.message_id AND x.mailbox_id != l.mailbox_id
             WHERE t.op_id = ?1 AND t.role = 'src' AND x.uid IS NOT NULL AND x.tombstone_at IS NULL
             ORDER BY x.mailbox_id, x.uid",
        )?;
        Ok(stmt.query_map([op], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?)
    }

    /// Queues an operation yoji decided on by itself, such as moving mail
    /// back out of junk. It has no action, so undo never reverts it.
    pub fn enqueue_auto(&mut self, kind: OpKind, locations: &[LocationId]) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let ops = enqueue_tx(&tx, None, kind, locations)?;
        tx.commit()?;
        Ok(ops.len())
    }

    /// Returns the account's next operation to run, if it is due. Operations
    /// run strictly in the order they were queued, so a later one never
    /// overtakes an earlier one on the same message.
    pub fn next_op(&self, account: AccountId, at: i64) -> Result<Option<Op>> {
        let row = self
            .conn
            .query_row(
                &format!(
                    "SELECT id, action_id, mailbox_id, uidvalidity, payload, progress, attempts, next_at FROM pending_op
                     WHERE account_id = ?1 AND state IN {OPEN} ORDER BY id LIMIT 1"
                ),
                [account],
                |r| {
                    let op = Op {
                        id: r.get(0)?,
                        action_id: r.get(1)?,
                        account_id: account,
                        mailbox_id: r.get(2)?,
                        uidvalidity: r.get(3)?,
                        kind: OpKind::Expunge,
                        progress: r.get::<_, Option<String>>(5)?.and_then(|p| serde_json::from_str(&p).ok()),
                        attempts: r.get(6)?,
                        uids: vec![],
                        waiting_for_uids: false,
                    };
                    Ok((op, r.get::<_, String>(4)?, r.get::<_, i64>(7)?))
                },
            )
            .optional()?;
        let Some((mut op, payload, next_at)) = row else { return Ok(None) };
        if next_at > at {
            return Ok(None);
        }
        op.kind = serde_json::from_str(&payload).map_err(|e| Error::Invalid(format!("op {}: {e}", op.id)))?;
        let mut stmt = self.conn.prepare(
            "SELECT l.uid FROM op_target t JOIN location l ON l.id = t.location_id
             WHERE t.op_id = ?1 AND t.role = 'src' ORDER BY l.uid",
        )?;
        let uids: Vec<Option<u32>> = stmt.query_map([op.id], |r| r.get(0))?.collect::<Result<_, _>>()?;
        op.waiting_for_uids = uids.iter().any(Option::is_none);
        op.uids = uids.into_iter().flatten().collect();
        Ok(Some(op))
    }

    /// Returns when the account's next operation becomes due, if any.
    pub fn next_op_at(&self, account: AccountId) -> Result<Option<i64>> {
        Ok(self.conn.query_row(
            &format!("SELECT min(next_at) FROM pending_op WHERE account_id = ?1 AND state IN {OPEN}"),
            [account],
            |r| r.get(0),
        )?)
    }

    pub fn start_op(&self, op: OpId) -> Result<()> {
        self.conn.execute("UPDATE pending_op SET state = 'running', attempts = attempts + 1 WHERE id = ?1", [op])?;
        Ok(())
    }

    /// Records how far a multi-step operation got.
    pub fn op_progress(&self, op: OpId, progress: &serde_json::Value) -> Result<()> {
        self.conn.execute("UPDATE pending_op SET progress = ?2 WHERE id = ?1", params![op, progress.to_string()])?;
        Ok(())
    }

    /// Resets running operations to pending so that they are retried after a
    /// restart.
    pub fn reset_running(&self) -> Result<usize> {
        Ok(self.conn.execute("UPDATE pending_op SET state = 'pending' WHERE state = 'running'", [])?)
    }

    /// Marks an operation as done by the server and folds its result into
    /// the server state.
    pub fn finish_op(&mut self, op: OpId, outcome: &OpOutcome) -> Result<()> {
        let tx = self.conn.transaction()?;
        let payload: String = tx.query_row("SELECT payload FROM pending_op WHERE id = ?1", [op], |r| r.get(0))?;
        let kind: OpKind = serde_json::from_str(&payload).map_err(|e| Error::Invalid(e.to_string()))?;
        tx.execute(
            "UPDATE pending_op SET state = 'done', finished_at = ?2, last_error = NULL WHERE id = ?1",
            params![op, now()],
        )?;
        let sources = targets(&tx, op, "src")?;
        match (kind, outcome) {
            (OpKind::Flags { add, remove }, OpOutcome::Flags) => {
                for (location, _) in &sources {
                    let server: u32 =
                        tx.query_row("SELECT server_flags FROM location WHERE id = ?1", [location], |r| r.get(0))?;
                    let server = Flags(server).union(add).difference(remove);
                    tx.execute("UPDATE location SET server_flags = ?2 WHERE id = ?1", params![location, server.0])?;
                }
            }
            (OpKind::Move { dest }, OpOutcome::Moved { dest_uidvalidity, uid_map }) => {
                tombstone(&tx, &sources)?;
                let current: Option<u32> =
                    tx.query_row("SELECT uidvalidity FROM mailbox WHERE id = ?1", [dest], |r| r.get(0))?;
                let usable = match (dest_uidvalidity, current) {
                    (Some(d), Some(c)) => *d == c,
                    (Some(_), None) => true,
                    (None, _) => false,
                };
                if usable {
                    let validity = dest_uidvalidity.unwrap_or_default();
                    let map: BTreeMap<u32, u32> = uid_map.iter().copied().collect();
                    for (src, dest_loc) in placeholders(&tx, op)? {
                        let Some(&new_uid) = src.and_then(|u| map.get(&u)) else { continue };
                        settle_placeholder(&tx, op, dest_loc, dest, validity, new_uid)?;
                    }
                }
            }
            (OpKind::Copy { .. }, OpOutcome::Copied) => {}
            (OpKind::Expunge, OpOutcome::Expunged) => tombstone(&tx, &sources)?,
            (OpKind::Append { .. }, OpOutcome::Appended { uidvalidity, uid }) => {
                let mailbox: MailboxId =
                    tx.query_row("SELECT mailbox_id FROM pending_op WHERE id = ?1", [op], |r| r.get(0))?;
                let current: Option<u32> =
                    tx.query_row("SELECT uidvalidity FROM mailbox WHERE id = ?1", [mailbox], |r| r.get(0))?;
                if let (Some(validity), Some(uid)) = (uidvalidity, uid)
                    && current.is_none_or(|c| c == *validity)
                {
                    for (placeholder, _) in targets(&tx, op, "dest")? {
                        settle_placeholder(&tx, op, placeholder, mailbox, *validity, *uid)?;
                    }
                }
            }
            (kind, outcome) => return Err(Error::Invalid(format!("op {op}: {outcome:?} does not finish {kind:?}"))),
        }
        for (location, _) in &sources {
            recompute(&tx, *location)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Records a failed operation. With `retry_at`, it is retried at that
    /// time. Without it, the operation is given up and the UI reverts to the
    /// server state.
    pub fn fail_op(&mut self, op: OpId, error: &str, retry_at: Option<i64>) -> Result<()> {
        let tx = self.conn.transaction()?;
        match retry_at {
            Some(at) => {
                tx.execute(
                    "UPDATE pending_op SET state = 'pending', next_at = ?2, last_error = ?3 WHERE id = ?1",
                    params![op, at, error],
                )?;
            }
            None => {
                tx.execute(
                    "UPDATE pending_op SET state = 'failed', finished_at = ?2, last_error = ?3 WHERE id = ?1",
                    params![op, now(), error],
                )?;
                close_op(&tx, op)?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Returns the label of the action an operation belongs to, for
    /// user-facing messages.
    pub fn op_label(&self, op: OpId) -> Result<String> {
        Ok(self.conn.query_row(
            "SELECT coalesce(a.label, o.kind) FROM pending_op o LEFT JOIN action a ON a.id = o.action_id WHERE o.id = ?1",
            [op],
            |r| r.get(0),
        )?)
    }

    /// Returns the operations given up since `since`, to report to the user.
    pub fn failed_ops_since(&self, since: i64) -> Result<Vec<(OpId, String, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT o.id, coalesce(a.label, o.kind), coalesce(o.last_error, '') FROM pending_op o
             LEFT JOIN action a ON a.id = o.action_id WHERE o.state = 'failed' AND o.finished_at >= ?1 ORDER BY o.id",
        )?;
        Ok(stmt.query_map([since], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?)
    }

    /// Undoes the latest action not yet undone. Operations that have not
    /// started are dropped. The others get their opposite queued.
    pub fn undo_last(&mut self) -> Result<Option<Undone>> {
        let tx = self.conn.transaction()?;
        let Some((action, label)) = tx
            .query_row("SELECT id, label FROM action WHERE undone = 0 ORDER BY id DESC LIMIT 1", [], |r| {
                Ok((r.get::<_, ActionId>(0)?, r.get::<_, String>(1)?))
            })
            .optional()?
        else {
            return Ok(None);
        };
        tx.execute("UPDATE action SET undone = 1 WHERE id = ?1", [action])?;
        let ops: Vec<(OpId, String, String)> = {
            let mut stmt = tx.prepare("SELECT id, payload, state FROM pending_op WHERE action_id = ?1 ORDER BY id")?;
            stmt.query_map([action], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?
        };
        let mut undone = Undone { label, ..Default::default() };
        for (op, payload, state) in ops {
            let kind: OpKind = serde_json::from_str(&payload).map_err(|e| Error::Invalid(e.to_string()))?;
            match state.as_str() {
                "pending" => {
                    tx.execute(
                        "UPDATE pending_op SET state = 'cancelled', finished_at = ?2 WHERE id = ?1",
                        params![op, now()],
                    )?;
                    close_op(&tx, op)?;
                    undone.cancelled += 1;
                }
                "running" | "done" => match kind {
                    OpKind::Flags { add, remove } => {
                        let mask = add.union(remove);
                        let mut groups: BTreeMap<(u32, u32), Vec<LocationId>> = BTreeMap::new();
                        for (location, prev) in targets(&tx, op, "src")? {
                            let Some((shown, gone)) = shown_flags(&tx, location)? else { continue };
                            if gone {
                                continue;
                            }
                            let back_on = Flags(prev.0 & mask.0).difference(shown);
                            let back_off = Flags(shown.0 & mask.0).difference(prev);
                            if !(back_on.is_empty() && back_off.is_empty()) {
                                groups.entry((back_on.0, back_off.0)).or_default().push(location);
                            }
                        }
                        for ((on, off), locations) in groups {
                            enqueue_tx(&tx, None, OpKind::Flags { add: Flags(on), remove: Flags(off) }, &locations)?;
                        }
                        undone.reversed += 1;
                    }
                    OpKind::Move { .. } => {
                        let origin: MailboxId =
                            tx.query_row("SELECT mailbox_id FROM pending_op WHERE id = ?1", [op], |r| r.get(0))?;
                        let moved: Vec<LocationId> = placeholders(&tx, op)?.into_iter().map(|(_, l)| l).collect();
                        enqueue_tx(&tx, None, OpKind::Move { dest: origin }, &moved)?;
                        undone.reversed += 1;
                    }
                    OpKind::Copy { .. } | OpKind::Expunge | OpKind::Append { .. } => undone.irreversible += 1,
                },
                _ => {}
            }
        }
        tx.commit()?;
        Ok(Some(undone))
    }

    /// Drops destination placeholders of moves that finished before
    /// `before` and were never matched to a UID.
    pub fn drop_stale_placeholders(&mut self, mailbox: MailboxId, before: i64) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let stale: Vec<(LocationId, i64)> = {
            let mut stmt = tx.prepare(
                "SELECT l.id, l.message_id FROM location l
                 JOIN op_target t ON t.location_id = l.id AND t.role = 'dest'
                 JOIN pending_op o ON o.id = t.op_id
                 WHERE l.mailbox_id = ?1 AND l.uid IS NULL AND o.state = 'done' AND o.finished_at < ?2",
            )?;
            stmt.query_map(params![mailbox, before], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?
        };
        for (location, _) in &stale {
            tx.execute("DELETE FROM location WHERE id = ?1", [location])?;
        }
        let messages: Vec<i64> = stale.iter().map(|(_, m)| *m).collect();
        crate::message::mark_orphans(&tx, &messages, now())?;
        tx.commit()?;
        Ok(stale.len())
    }

    /// Returns extra copies in `mailbox` of messages that our own moves put
    /// there since `since`. On a server without MOVE, two clients moving the
    /// same message at once both copy it before either removes the original.
    /// Every client keeps the same copy, the lowest UID not marked deleted,
    /// so none of them removes the last one.
    pub fn duplicate_moves(&self, mailbox: MailboxId, since: i64) -> Result<Vec<(MessageId, LocationId)>> {
        let mut stmt = self.conn.prepare(
            "SELECT message_id, id FROM (
                 SELECT l.message_id, l.id,
                     row_number() OVER (PARTITION BY l.message_id ORDER BY (l.server_flags & ?3) != 0, l.uid) AS n
                 FROM location l
                 WHERE l.mailbox_id = ?1 AND l.uid IS NOT NULL AND l.hidden = 0 AND l.tombstone_at IS NULL
                   AND l.message_id IN (
                       SELECT d.message_id FROM location d
                       JOIN op_target t ON t.location_id = d.id AND t.role = 'dest'
                       JOIN pending_op o ON o.id = t.op_id AND o.kind = 'move' AND o.state = 'done'
                       WHERE d.mailbox_id = ?1 AND o.finished_at >= ?2))
             WHERE n > 1 ORDER BY id",
        )?;
        let rows = stmt.query_map(params![mailbox, since, Flags::DELETED.0], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Deletes finished operations and actions older than `secs`.
    pub fn prune_ops(&self, secs: i64) -> Result<usize> {
        let cutoff = now() - secs;
        let n = self.conn.execute(
            "DELETE FROM pending_op WHERE state IN ('done', 'failed', 'cancelled') AND finished_at < ?1
             AND NOT EXISTS (SELECT 1 FROM op_target t JOIN location l ON l.id = t.location_id
                             WHERE t.op_id = pending_op.id AND t.role = 'dest' AND l.uid IS NULL)",
            [cutoff],
        )?;
        self.conn.execute(
            "DELETE FROM action WHERE created_at < ?1 AND NOT EXISTS (SELECT 1 FROM pending_op WHERE action_id = action.id)",
            [cutoff],
        )?;
        Ok(n)
    }
}

/// Returns `locations` plus the other copies of their messages in the same
/// mailboxes. The list shows a message once per mailbox (163 files some
/// junk two to four times), so a user action on it applies to all copies.
fn with_copies(tx: &Transaction<'_>, locations: &[LocationId]) -> Result<Vec<LocationId>> {
    let mut stmt = tx.prepare_cached(
        "SELECT c.id FROM location l JOIN location c ON c.message_id = l.message_id AND c.mailbox_id = l.mailbox_id
         WHERE l.id = ?1 AND c.hidden = 0 AND c.tombstone_at IS NULL ORDER BY c.id != l.id, c.id",
    )?;
    let mut out: Vec<LocationId> = Vec::with_capacity(locations.len());
    for &location in locations {
        for c in stmt.query_map([location], |r| r.get(0))? {
            let c = c?;
            if !out.contains(&c) {
                out.push(c);
            }
        }
    }
    Ok(out)
}

/// Queues `kind` on `locations`, one operation per (mailbox, UIDVALIDITY).
pub(crate) fn enqueue_tx(
    tx: &Transaction<'_>,
    action: Option<ActionId>,
    kind: OpKind,
    locations: &[LocationId],
) -> Result<Vec<OpId>> {
    struct Target {
        location: LocationId,
        message: i64,
        flags: u32,
        date: Option<i64>,
    }
    let mut groups: BTreeMap<(AccountId, MailboxId, u32), Vec<Target>> = BTreeMap::new();
    {
        let mut stmt = tx.prepare_cached(
            "SELECT b.account_id, l.mailbox_id, l.uidvalidity, l.message_id, l.flags, l.date FROM location l
             JOIN mailbox b ON b.id = l.mailbox_id WHERE l.id = ?1 AND l.hidden = 0 AND l.tombstone_at IS NULL",
        )?;
        for &location in locations {
            let row = stmt
                .query_row([location], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, u32>(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
                })
                .optional()?;
            let Some((account, mailbox, validity, message, flags, date)) = row else { continue };
            if matches!(kind, OpKind::Move { dest } | OpKind::Copy { dest } if dest == mailbox) {
                continue;
            }
            groups.entry((account, mailbox, validity)).or_default().push(Target { location, message, flags, date });
        }
    }
    let (dest_validity, to_inbox): (Option<u32>, bool) = match kind {
        OpKind::Move { dest } => {
            tx.query_row("SELECT uidvalidity, role IS 'inbox' FROM mailbox WHERE id = ?1", [dest], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?
        }
        _ => (None, false),
    };
    let payload = serde_json::to_string(&kind).map_err(|e| Error::Invalid(e.to_string()))?;
    let mut ops = Vec::new();
    for ((account, mailbox, validity), group) in groups {
        tx.execute(
            "INSERT INTO pending_op (action_id, account_id, mailbox_id, uidvalidity, kind, payload, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![action, account, mailbox, validity, kind.name(), payload, now()],
        )?;
        let op = tx.last_insert_rowid();
        for t in &group {
            tx.execute(
                "INSERT INTO op_target (op_id, location_id, role, prev_flags) VALUES (?1, ?2, 'src', ?3)",
                params![op, t.location, t.flags],
            )?;
            if let OpKind::Move { dest } = kind {
                // The message is already there (Gmail's All Mail has every
                // message). That copy stands in for the moved one, and undo
                // moves it back.
                let there: Option<LocationId> = tx
                    .query_row(
                        "SELECT id FROM location WHERE message_id = ?1 AND mailbox_id = ?2 AND uid IS NOT NULL
                         AND hidden = 0 AND tombstone_at IS NULL LIMIT 1",
                        params![t.message, dest],
                        |r| r.get(0),
                    )
                    .optional()?;
                let placeholder = match there {
                    Some(location) => location,
                    None => {
                        tx.execute(
                            "INSERT INTO location (message_id, mailbox_id, uidvalidity, uid, server_flags, flags, date)
                             VALUES (?1, ?2, ?3, NULL, ?4, ?4, ?5)",
                            params![t.message, dest, dest_validity.unwrap_or(0), t.flags, t.date],
                        )?;
                        tx.last_insert_rowid()
                    }
                };
                tx.execute(
                    "INSERT INTO op_target (op_id, location_id, role, prev_flags) VALUES (?1, ?2, 'dest', ?3)",
                    params![op, placeholder, t.flags],
                )?;
                if to_inbox {
                    crate::message::seen_in_inbox(tx, t.message)?;
                }
            }
            recompute(tx, t.location)?;
        }
        ops.push(op);
    }
    Ok(ops)
}

/// Assigns a placeholder the UID it learned. If the mailbox's sync got there
/// first, the operation points at that location instead (for undo) and the
/// placeholder is deleted.
fn settle_placeholder(
    tx: &Transaction<'_>,
    op: OpId,
    placeholder: LocationId,
    mailbox: MailboxId,
    validity: u32,
    uid: u32,
) -> Result<()> {
    let known: Option<u32> = tx.query_row("SELECT uid FROM location WHERE id = ?1", [placeholder], |r| r.get(0))?;
    if known.is_some() {
        // A location that was there before the move, not a placeholder.
        return Ok(());
    }
    let taken: Option<LocationId> = tx
        .query_row(
            "SELECT id FROM location WHERE mailbox_id = ?1 AND uidvalidity = ?2 AND uid = ?3",
            params![mailbox, validity, uid],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(existing) = taken {
        tx.execute(
            "UPDATE op_target SET location_id = ?3 WHERE op_id = ?1 AND location_id = ?2",
            params![op, placeholder, existing],
        )?;
        tx.execute("DELETE FROM location WHERE id = ?1", [placeholder])?;
    } else {
        tx.execute(
            "UPDATE location SET uidvalidity = ?2, uid = ?3 WHERE id = ?1",
            params![placeholder, validity, uid],
        )?;
    }
    Ok(())
}

/// Closes an operation that will not happen. Drops its placeholders and
/// lets its sources show the server state again.
pub(crate) fn close_op(tx: &Transaction<'_>, op: OpId) -> Result<()> {
    let mut messages = Vec::new();
    for (_, placeholder) in placeholders(tx, op)? {
        let message: Option<i64> = tx
            .query_row("SELECT message_id FROM location WHERE id = ?1 AND uid IS NULL", [placeholder], |r| r.get(0))
            .optional()?;
        if let Some(m) = message {
            tx.execute("DELETE FROM location WHERE id = ?1", [placeholder])?;
            messages.push(m);
        }
    }
    // A message yoji wrote whose append will not happen has no location left.
    crate::message::mark_orphans(tx, &messages, now())?;
    for (location, _) in targets(tx, op, "src")? {
        recompute(tx, location)?;
    }
    Ok(())
}

pub(crate) fn cancel_mailbox_ops(tx: &Transaction<'_>, mailbox: MailboxId, uidvalidity: Option<u32>) -> Result<()> {
    let ops: Vec<OpId> = {
        let mut stmt = tx.prepare(&format!(
            "SELECT id FROM pending_op WHERE mailbox_id = ?1 AND (?2 IS NULL OR uidvalidity = ?2) AND state IN {OPEN}"
        ))?;
        stmt.query_map(params![mailbox, uidvalidity], |r| r.get(0))?.collect::<Result<_, _>>()?
    };
    for op in ops {
        tx.execute(
            "UPDATE pending_op SET state = 'cancelled', finished_at = ?2, last_error = 'the mailbox changed on the server'
             WHERE id = ?1",
            params![op, now()],
        )?;
        close_op(tx, op)?;
    }
    Ok(())
}

fn targets(tx: &Transaction<'_>, op: OpId, role: &str) -> Result<Vec<(LocationId, Flags)>> {
    let mut stmt = tx.prepare_cached("SELECT location_id, prev_flags FROM op_target WHERE op_id = ?1 AND role = ?2")?;
    let rows = stmt.query_map(params![op, role], |r| Ok((r.get(0)?, Flags(r.get(1)?))))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Returns a move's placeholders, each with the UID of the source it stands
/// for.
fn placeholders(tx: &Transaction<'_>, op: OpId) -> Result<Vec<(Option<u32>, LocationId)>> {
    let mut stmt = tx.prepare_cached(
        "SELECT s.uid, d.id FROM op_target td JOIN location d ON d.id = td.location_id
         LEFT JOIN (SELECT l.uid, l.message_id FROM op_target ts JOIN location l ON l.id = ts.location_id
                    WHERE ts.op_id = ?1 AND ts.role = 'src') s ON s.message_id = d.message_id
         WHERE td.op_id = ?1 AND td.role = 'dest' ORDER BY d.id",
    )?;
    let rows = stmt.query_map([op], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let mut out: Vec<(Option<u32>, LocationId)> = rows.collect::<Result<_, _>>()?;
    out.dedup_by_key(|(_, l)| *l);
    Ok(out)
}

fn tombstone(tx: &Transaction<'_>, sources: &[(LocationId, Flags)]) -> Result<()> {
    let at = now();
    for (location, _) in sources {
        tx.execute("UPDATE location SET tombstone_at = ?2 WHERE id = ?1", params![location, at])?;
    }
    Ok(())
}

/// Returns the flags the UI shows for a location, and whether it is out of
/// view.
fn shown_flags(tx: &Transaction<'_>, location: LocationId) -> Result<Option<(Flags, bool)>> {
    Ok(tx
        .query_row("SELECT flags, hidden OR tombstone_at IS NOT NULL FROM location WHERE id = ?1", [location], |r| {
            Ok((Flags(r.get(0)?), r.get(1)?))
        })
        .optional()?)
}

/// Recomputes what the UI shows for a location: its server flags with the
/// open operations on it applied in order. Returns the shown flags.
pub(crate) fn recompute(tx: &Transaction<'_>, location: LocationId) -> Result<Flags> {
    let Some(server) = tx
        .query_row("SELECT server_flags FROM location WHERE id = ?1", [location], |r| r.get::<_, u32>(0))
        .optional()?
    else {
        return Ok(Flags::NONE);
    };
    let mut flags = Flags(server);
    let mut hidden = false;
    let mut stmt = tx.prepare_cached(&format!(
        "SELECT o.payload, t.role FROM op_target t JOIN pending_op o ON o.id = t.op_id
         WHERE t.location_id = ?1 AND o.state IN {OPEN} ORDER BY o.id"
    ))?;
    let rows = stmt.query_map([location], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    for row in rows {
        let (payload, role) = row?;
        if role != "src" {
            continue;
        }
        match serde_json::from_str::<OpKind>(&payload).map_err(|e| Error::Invalid(e.to_string()))? {
            OpKind::Flags { add, remove } => flags = flags.union(add).difference(remove),
            OpKind::Move { .. } | OpKind::Expunge => hidden = true,
            OpKind::Copy { .. } | OpKind::Append { .. } => {}
        }
    }
    tx.execute("UPDATE location SET flags = ?2, hidden = ?3 WHERE id = ?1", params![location, flags.0, hidden])?;
    Ok(flags)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mailbox::{CursorUpdate, ListedMailbox, Role, SelectState};
    use crate::message::{IngestItem, ServerFlags};
    use crate::testutil::{Fixture, fixture, item};

    struct Boxes {
        inbox: MailboxId,
        trash: MailboxId,
    }

    fn setup(f: &mut Fixture, uids: &[u32]) -> (Boxes, Vec<LocationId>) {
        let listed = |p: &str, role| ListedMailbox {
            path_wire: p.into(),
            name: p.into(),
            delimiter: Some("/".into()),
            role: Some(role),
            attrs: vec![],
            selectable: true,
        };
        let boxes = f
            .store
            .sync_mailbox_list(f.account, &[listed("INBOX", Role::Inbox), listed("Trash", Role::Trash)])
            .unwrap();
        let (inbox, trash) = (boxes[0].id, boxes[1].id);
        for (mb, v) in [(inbox, 1), (trash, 2)] {
            f.store
                .record_select(mb, &SelectState { uidvalidity: v, uidnext: None, highestmodseq: None, exists: 0 })
                .unwrap();
        }
        let items: Vec<_> = uids.iter().map(|&u| item(u, Flags::NONE)).collect();
        let got = f.store.ingest(inbox, 1, &items, CursorUpdate::default()).unwrap();
        (Boxes { inbox, trash }, got.iter().map(|g| g.location_id).collect())
    }

    fn shown(f: &Fixture, mailbox: MailboxId) -> Vec<(String, Flags)> {
        f.store.list(mailbox, 0, 100).unwrap().into_iter().map(|r| (r.subject.unwrap_or_default(), r.flags)).collect()
    }

    const READ: OpKind = OpKind::Flags { add: Flags::SEEN, remove: Flags::NONE };

    #[test]
    fn queued_flag_change_survives_stale_sync() {
        let mut f = fixture();
        let (b, locs) = setup(&mut f, &[1, 2]);
        f.store.enqueue("mark read", READ, &locs).unwrap();
        assert!(shown(&f, b.inbox).iter().all(|(_, fl)| fl.contains(Flags::SEEN)));
        // The server has not seen the STORE yet and still says unread.
        let stale = [
            ServerFlags { uid: 1, flags: Flags::NONE, keywords: vec![] },
            ServerFlags { uid: 2, flags: Flags::NONE, keywords: vec![] },
        ];
        f.store.reconcile(b.inbox, 1, &stale, 1, 2, now()).unwrap();
        assert!(shown(&f, b.inbox).iter().all(|(_, fl)| fl.contains(Flags::SEEN)));

        let op = f.store.next_op(f.account, now()).unwrap().unwrap();
        assert_eq!((op.uids.as_slice(), op.kind), (&[1, 2][..], READ));
        f.store.start_op(op.id).unwrap();
        f.store.finish_op(op.id, &OpOutcome::Flags).unwrap();
        assert!(f.store.next_op(f.account, now()).unwrap().is_none());
        assert!(shown(&f, b.inbox).iter().all(|(_, fl)| fl.contains(Flags::SEEN)));
    }

    #[test]
    fn move_shows_placeholder_until_uid_known() {
        let mut f = fixture();
        let (b, locs) = setup(&mut f, &[1, 2]);
        f.store.enqueue("delete", OpKind::Move { dest: b.trash }, &locs[..1]).unwrap();
        assert_eq!(shown(&f, b.inbox).len(), 1);
        assert_eq!(shown(&f, b.trash).len(), 1);

        let op = f.store.next_op(f.account, now()).unwrap().unwrap();
        f.store.start_op(op.id).unwrap();
        f.store.finish_op(op.id, &OpOutcome::Moved { dest_uidvalidity: Some(2), uid_map: vec![(1, 70)] }).unwrap();
        assert_eq!(shown(&f, b.inbox).len(), 1);
        let in_trash = f.store.known_uids(b.trash, 2, 0).unwrap();
        assert_eq!(in_trash.iter().map(|k| k.uid).collect::<Vec<_>>(), [70]);
        // A sync that listed the inbox before the move must not bring it back.
        let before = now() - 10;
        let still_there = [
            ServerFlags { uid: 1, flags: Flags::NONE, keywords: vec![] },
            ServerFlags { uid: 2, flags: Flags::NONE, keywords: vec![] },
        ];
        f.store.reconcile(b.inbox, 1, &still_there, 1, 2, before).unwrap();
        assert_eq!(shown(&f, b.inbox).len(), 1);
        // The destination's own sync finds the same UID, not a second copy.
        f.store.ingest(b.trash, 2, &[item(70, Flags::NONE)], CursorUpdate::default()).unwrap();
        assert_eq!(shown(&f, b.trash).len(), 1);
    }

    #[test]
    fn move_reuses_existing_copy() {
        // In Gmail, archiving moves from the inbox to All Mail, which already
        // has the message under its own UID.
        let mut f = fixture();
        let (b, locs) = setup(&mut f, &[1, 2]);
        let all = f.store.ingest(b.trash, 2, &[item(1, Flags::NONE)], CursorUpdate::default()).unwrap()[0].location_id;
        f.store.enqueue("archive", OpKind::Move { dest: b.trash }, &locs[..1]).unwrap();
        assert_eq!(shown(&f, b.inbox).len(), 1);
        assert_eq!(shown(&f, b.trash).len(), 1, "no placeholder next to the copy that is there");
        let op = f.store.next_op(f.account, now()).unwrap().unwrap();
        assert_eq!(f.store.op_siblings(op.id).unwrap(), [(b.trash, 2, 1)]);
        f.store.finish_op(op.id, &OpOutcome::Moved { dest_uidvalidity: Some(2), uid_map: vec![(1, 1)] }).unwrap();
        assert_eq!(f.store.known_uids(b.trash, 2, 0).unwrap()[0].location_id, all);

        let undone = f.store.undo_last().unwrap().unwrap();
        assert_eq!(undone.reversed, 1);
        let back = f.store.next_op(f.account, now()).unwrap().unwrap();
        assert_eq!((back.mailbox_id, back.uids.as_slice()), (b.trash, &[1][..]));
        assert_eq!(shown(&f, b.inbox).len(), 2, "the way back shows at once");
    }

    #[test]
    fn mixed_action_undoes_as_one() {
        let mut f = fixture();
        let (b, locs) = setup(&mut f, &[1, 2]);
        let parts = [(READ, vec![locs[0]]), (OpKind::Move { dest: b.trash }, vec![locs[1]])];
        assert!(f.store.enqueue_many("both", &parts).unwrap().is_some());
        assert_eq!(shown(&f, b.inbox), [("subject 1".to_owned(), Flags::SEEN)]);
        let undone = f.store.undo_last().unwrap().unwrap();
        assert_eq!((undone.label.as_str(), undone.cancelled), ("both", 2));
        assert_eq!(shown(&f, b.inbox).len(), 2);
        assert!(f.store.undo_last().unwrap().is_none());
        assert!(f.store.enqueue_many("nothing", &[(READ, vec![])]).unwrap().is_none());
    }

    #[test]
    fn partial_uid_check_leaves_others() {
        let mut f = fixture();
        let (b, _) = setup(&mut f, &[1, 2, 3]);
        let server = [ServerFlags { uid: 3, flags: Flags::SEEN, keywords: vec![] }];
        let r = f.store.reconcile_uids(b.inbox, 1, &server, &[1, 3], now()).unwrap();
        assert_eq!((r.removed.len(), r.flag_changes.len()), (1, 1));
        let left: Vec<u32> = f.store.known_uids(b.inbox, 1, 0).unwrap().iter().map(|k| k.uid).collect();
        assert_eq!(left, [2, 3]);
    }

    #[test]
    fn undo_skips_automatic_actions() {
        // Delete one message, then open the next, which marks it read. Undo
        // brings back the deleted one, and the other stays read.
        let mut f = fixture();
        let (b, locs) = setup(&mut f, &[1, 2]);
        f.store.enqueue("delete", OpKind::Move { dest: b.trash }, &locs[..1]).unwrap();
        assert!(f.store.enqueue_quiet("read", &[(READ, vec![locs[1]])]).unwrap().is_some());
        let undone = f.store.undo_last().unwrap().unwrap();
        assert_eq!((undone.label.as_str(), undone.cancelled), ("delete", 1));
        let mut inbox = shown(&f, b.inbox);
        inbox.sort_by_key(|(subject, _)| subject.clone());
        assert_eq!(inbox, [("subject 1".to_owned(), Flags::NONE), ("subject 2".to_owned(), Flags::SEEN)]);
        assert!(f.store.undo_last().unwrap().is_none());
        let op = f.store.next_op(f.account, now()).unwrap().unwrap();
        assert_eq!(f.store.op_label(op.id).unwrap(), "read");
    }

    #[test]
    fn racing_move_copies_reduce_to_one() {
        // Another client moved message 1 to the trash at the same moment.
        let mut f = fixture();
        let (b, locs) = setup(&mut f, &[1, 2]);
        f.store.enqueue_auto(OpKind::Move { dest: b.trash }, &locs[..1]).unwrap();
        let op = f.store.next_op(f.account, now()).unwrap().unwrap();
        f.store.start_op(op.id).unwrap();
        f.store.finish_op(op.id, &OpOutcome::Moved { dest_uidvalidity: Some(2), uid_map: vec![(1, 71)] }).unwrap();
        assert!(f.store.duplicate_moves(b.trash, 0).unwrap().is_empty());
        let copy = |uid, flags| IngestItem { uid, ..item(1, flags) };
        // The other client's copy landed first. A third, made after the
        // original was marked deleted, carries the mark.
        let got = f
            .store
            .ingest(b.trash, 2, &[copy(70, Flags::NONE), copy(72, Flags::DELETED)], CursorUpdate::default())
            .unwrap();
        let ours = f.store.known_uids(b.trash, 2, 71).unwrap()[0].location_id;
        let mut dups: Vec<LocationId> = f.store.duplicate_moves(b.trash, 0).unwrap().into_iter().map(|d| d.1).collect();
        dups.sort_unstable();
        assert_eq!(dups, [ours, got[1].location_id], "the lowest UID stays");
        assert!(f.store.duplicate_moves(b.trash, now() + 1).unwrap().is_empty(), "only recent moves count");
        // Copies of a message that none of our moves touched are left alone.
        let other = |uid| IngestItem { uid, ..item(2, Flags::NONE) };
        let theirs = f.store.ingest(b.trash, 2, &[other(80), other(81)], CursorUpdate::default()).unwrap();
        assert_eq!(f.store.duplicate_moves(b.trash, 0).unwrap().len(), 2);
        // Removing them hides them, and asking again finds nothing new.
        f.store.enqueue_auto(OpKind::Expunge, &dups).unwrap();
        assert!(f.store.duplicate_moves(b.trash, 0).unwrap().is_empty());
        let copies = f.store.message(theirs[0].message_id).unwrap().locations;
        assert_eq!(copies.iter().filter(|l| l.1 == b.trash).count(), 2, "both of message 2 stay");
        assert_eq!(shown(&f, b.trash).len(), 2, "each message once");
    }

    #[test]
    fn deleted_copy_is_not_kept() {
        let mut f = fixture();
        let (b, locs) = setup(&mut f, &[1]);
        f.store.enqueue_auto(OpKind::Move { dest: b.trash }, &locs).unwrap();
        let op = f.store.next_op(f.account, now()).unwrap().unwrap();
        f.store.finish_op(op.id, &OpOutcome::Moved { dest_uidvalidity: Some(2), uid_map: vec![(1, 71)] }).unwrap();
        let got =
            f.store.ingest(b.trash, 2, &[IngestItem { uid: 70, ..item(1, Flags::DELETED) }], CursorUpdate::default());
        let marked = got.unwrap()[0].location_id;
        assert_eq!(f.store.duplicate_moves(b.trash, 0).unwrap().into_iter().map(|d| d.1).collect::<Vec<_>>(), [marked]);
    }

    #[test]
    fn move_without_copyuid_matched_by_sync() {
        let mut f = fixture();
        let (b, locs) = setup(&mut f, &[1]);
        f.store.enqueue("delete", OpKind::Move { dest: b.trash }, &locs).unwrap();
        let op = f.store.next_op(f.account, now()).unwrap().unwrap();
        f.store.finish_op(op.id, &OpOutcome::Moved { dest_uidvalidity: None, uid_map: vec![] }).unwrap();
        let mut moved = item(1, Flags::NONE);
        moved.uid = 900;
        f.store.ingest(b.trash, 2, &[moved], CursorUpdate::default()).unwrap();
        assert_eq!(shown(&f, b.trash).len(), 1);
        assert_eq!(f.store.known_uids(b.trash, 2, 0).unwrap()[0].uid, 900);
    }

    #[test]
    fn undo_before_sync_cancels_and_after_sync_reverses() {
        let mut f = fixture();
        let (b, locs) = setup(&mut f, &[1, 2]);
        f.store.enqueue("move", OpKind::Move { dest: b.trash }, &locs).unwrap();
        let undone = f.store.undo_last().unwrap().unwrap();
        assert_eq!((undone.cancelled, undone.reversed), (1, 0));
        assert_eq!(shown(&f, b.inbox).len(), 2);
        assert!(shown(&f, b.trash).is_empty());
        assert!(f.store.next_op(f.account, now()).unwrap().is_none());

        // Mark one read and let it reach the server. Undo queues the
        // opposite only for what the action changed.
        f.store.enqueue("flag", OpKind::Flags { add: Flags::FLAGGED, remove: Flags::NONE }, &locs[1..]).unwrap();
        let flag_op = f.store.next_op(f.account, now()).unwrap().unwrap();
        f.store.finish_op(flag_op.id, &OpOutcome::Flags).unwrap();
        f.store.enqueue("read", READ, &locs).unwrap();
        let op = f.store.next_op(f.account, now()).unwrap().unwrap();
        f.store.finish_op(op.id, &OpOutcome::Flags).unwrap();
        let undone = f.store.undo_last().unwrap().unwrap();
        assert_eq!((undone.label.as_str(), undone.reversed), ("read", 1));
        let inverse = f.store.next_op(f.account, now()).unwrap().unwrap();
        assert_eq!(inverse.kind, OpKind::Flags { add: Flags::NONE, remove: Flags::SEEN });
        assert!(shown(&f, b.inbox).iter().all(|(_, fl)| !fl.contains(Flags::SEEN)));
        assert!(shown(&f, b.inbox).iter().any(|(_, fl)| fl.contains(Flags::FLAGGED)), "unrelated flags stay");
    }

    #[test]
    fn undo_moves_finished_move_back() {
        let mut f = fixture();
        let (b, locs) = setup(&mut f, &[1]);
        f.store.enqueue("delete", OpKind::Move { dest: b.trash }, &locs).unwrap();
        let op = f.store.next_op(f.account, now()).unwrap().unwrap();
        f.store.finish_op(op.id, &OpOutcome::Moved { dest_uidvalidity: Some(2), uid_map: vec![(1, 70)] }).unwrap();
        f.store.undo_last().unwrap().unwrap();
        let back = f.store.next_op(f.account, now()).unwrap().unwrap();
        assert_eq!(
            (back.mailbox_id, back.kind, back.uids.as_slice()),
            (b.trash, OpKind::Move { dest: b.inbox }, &[70][..])
        );
        assert_eq!(shown(&f, b.inbox).len(), 1, "the placeholder of the way back shows at once");
        assert!(shown(&f, b.trash).is_empty());
    }

    #[test]
    fn failure_rolls_back_or_waits() {
        let mut f = fixture();
        let (b, locs) = setup(&mut f, &[1]);
        f.store.enqueue("delete", OpKind::Move { dest: b.trash }, &locs).unwrap();
        let op = f.store.next_op(f.account, now()).unwrap().unwrap();
        f.store.fail_op(op.id, "connection reset", Some(now() + 60)).unwrap();
        assert!(f.store.next_op(f.account, now()).unwrap().is_none(), "not due yet");
        assert_eq!(f.store.next_op_at(f.account).unwrap(), Some(now() + 60));
        assert!(shown(&f, b.inbox).is_empty());
        f.store.fail_op(op.id, "NO no such mailbox", None).unwrap();
        assert_eq!(shown(&f, b.inbox).len(), 1);
        assert!(shown(&f, b.trash).is_empty());
        assert_eq!(f.store.failed_ops_since(0).unwrap().len(), 1);
    }

    #[test]
    fn uidvalidity_change_cancels_mailbox_ops() {
        let mut f = fixture();
        let (b, locs) = setup(&mut f, &[1]);
        f.store.enqueue("read", READ, &locs).unwrap();
        f.store
            .record_select(b.inbox, &SelectState { uidvalidity: 9, uidnext: None, highestmodseq: None, exists: 0 })
            .unwrap();
        assert!(f.store.next_op(f.account, now()).unwrap().is_none());
    }
}
