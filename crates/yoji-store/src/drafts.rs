//! Drafts, outgoing mail, and the account settings that composing needs.
//!
//! A draft row is what the composer edits, saved as the user types. Its
//! copy on the server is an ordinary message in the drafts folder, put
//! there by an append operation and replaced by the next one. The message
//! finally sent goes to the sent folder the same way, unless the server
//! keeps its own copy.

use rusqlite::{OptionalExtension, Transaction, params};

use crate::message::{Addr, Header, IngestItem, mark_orphans};
use crate::ops::{OpKind, close_op};
use crate::{AccountId, Error, Flags, LocationId, MailboxId, MessageId, Result, Store, now};

pub type DraftId = i64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DraftKind {
    New,
    Reply,
    ReplyAll,
    Forward,
}

impl DraftKind {
    fn as_str(self) -> &'static str {
        match self {
            DraftKind::New => "new",
            DraftKind::Reply => "reply",
            DraftKind::ReplyAll => "reply_all",
            DraftKind::Forward => "forward",
        }
    }

    fn parse(s: &str) -> DraftKind {
        match s {
            "reply" => DraftKind::Reply,
            "reply_all" => DraftKind::ReplyAll,
            "forward" => DraftKind::Forward,
            _ => DraftKind::New,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DraftAttachment {
    pub id: i64,
    pub name: String,
    pub content_type: String,
    pub size: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Draft {
    pub id: DraftId,
    pub account_id: AccountId,
    pub msgid: String,
    pub kind: DraftKind,
    pub source_id: Option<MessageId>,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    pub to: Vec<Addr>,
    pub cc: Vec<Addr>,
    pub bcc: Vec<Addr>,
    pub subject: String,
    pub body: String,
    pub plain: bool,
    pub quote_html: Option<String>,
    pub quote_text: Option<String>,
    pub include_quote: bool,
    /// `editing`, `waiting` (sending can still be undone) or `scheduled`
    /// until `send_at`, `sending`, or `failed`.
    pub state: String,
    pub error: Option<String>,
    pub unsure: bool,
    pub rev: i64,
    pub server_rev: i64,
    pub server_copy: Option<MessageId>,
    pub created_at: i64,
    pub updated_at: i64,
    pub attachments: Vec<DraftAttachment>,
    pub send_at: Option<i64>,
    /// Asks for a read receipt (Disposition-Notification-To).
    pub receipt: bool,
    /// Marked important (X-Priority 1).
    pub priority: bool,
    /// Another address of the account to send from. `None` means the
    /// account's own.
    pub from_name: Option<String>,
    pub from_addr: Option<String>,
    /// Signed and/or encrypted with `pgp` or `smime`.
    pub crypto: Option<String>,
    pub sign: bool,
    pub encrypt: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewDraft {
    pub account_id: AccountId,
    pub msgid: String,
    pub kind: DraftKind,
    pub source_id: Option<MessageId>,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    pub to: Vec<Addr>,
    pub cc: Vec<Addr>,
    pub bcc: Vec<Addr>,
    pub subject: String,
    pub body: String,
    pub plain: bool,
    pub quote_html: Option<String>,
    pub quote_text: Option<String>,
    /// A copy already on the server that this draft continues.
    pub server_copy: Option<MessageId>,
}

/// The fields the composer saves.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize)]
pub struct DraftEdit {
    pub to: Vec<Addr>,
    pub cc: Vec<Addr>,
    pub bcc: Vec<Addr>,
    pub subject: String,
    pub body: String,
    pub plain: bool,
    pub include_quote: bool,
    #[serde(default)]
    pub receipt: bool,
    #[serde(default)]
    pub priority: bool,
    #[serde(default)]
    pub crypto: Option<String>,
    #[serde(default)]
    pub sign: bool,
    #[serde(default)]
    pub encrypt: bool,
}

/// A line of the outbox.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct OutboxRow {
    pub id: DraftId,
    pub account_id: AccountId,
    pub to: Vec<Addr>,
    pub subject: String,
    pub state: String,
    pub error: Option<String>,
    pub unsure: bool,
    pub updated_at: i64,
    pub send_at: Option<i64>,
}

/// A draft due to be sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DueSend {
    pub id: DraftId,
    pub account_id: AccountId,
    pub send_at: i64,
    /// Minutes east of UTC when it was scheduled.
    pub tz: i32,
}

/// A message yoji wrote, ready for the store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outgoing {
    pub header: Header,
    pub raw: Vec<u8>,
    pub snippet: Option<String>,
    pub has_attachments: bool,
}

/// An address mail was exchanged with, used for recipient completion.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Contact {
    pub name: Option<String>,
    pub addr: String,
    /// Mail sent to them counts more than mail from them.
    pub score: i64,
    pub last: i64,
}

/// Where a sent message's copy in the sent folder comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SentCopy {
    /// The server files a copy of what it sends (163 can, Gmail always does).
    Server,
    /// yoji appends it.
    Client,
}

/// Per-account settings for composing, stored as JSON in the account row.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AccountSettings {
    /// HTML signature placed under new messages.
    pub signature: String,
    /// Compose plain text unless switched for a message.
    pub plain: bool,
    /// Learned after the first send. `None` until then.
    pub sent_copy: Option<SentCopy>,
    /// Other addresses mail can be sent from: aliases the server accepts for
    /// this login (Gmail's "Send mail as").
    pub identities: Vec<Identity>,
}

/// An address the account can send from besides its own.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Identity {
    /// Empty means the account's sender name.
    pub name: String,
    pub addr: String,
}

fn json<T: serde::Serialize>(v: &T) -> Result<String> {
    serde_json::to_string(v).map_err(|e| Error::Invalid(e.to_string()))
}

fn from_json<T: serde::de::DeserializeOwned + Default>(s: &str) -> T {
    serde_json::from_str(s).unwrap_or_default()
}

const DRAFT_COLUMNS: &str =
    "id, account_id, msgid, kind, source_id, in_reply_to, refs_json, to_json, cc_json, bcc_json,
    subject, body, plain, quote_html, quote_text, include_quote, state, error, unsure, rev, server_rev, server_copy,
    created_at, updated_at, send_at, receipt, priority, from_name, from_addr, crypto, sign, encrypt";

/// States in which a draft belongs to the sender, not the composer.
const WAITING: &str = "('waiting', 'scheduled', 'retry')";

fn bump(tx: &Transaction<'_>, id: DraftId) -> Result<i64> {
    let changed = tx.execute("UPDATE draft SET rev = rev + 1, updated_at = ?2 WHERE id = ?1", params![id, now()])?;
    if changed == 0 {
        return Err(Error::NotFound("draft"));
    }
    Ok(tx.query_row("SELECT rev FROM draft WHERE id = ?1", [id], |r| r.get(0))?)
}

fn not_sending(tx: &Transaction<'_>, id: DraftId) -> Result<()> {
    let state: Option<String> = tx.query_row("SELECT state FROM draft WHERE id = ?1", [id], |r| r.get(0)).optional()?;
    match state.as_deref() {
        None => Err(Error::NotFound("draft")),
        Some("sending") => Err(Error::Invalid("this message is being sent".into())),
        Some("waiting" | "scheduled" | "retry") => Err(Error::Invalid("this message is waiting to be sent".into())),
        Some(_) => Ok(()),
    }
}

/// Stores a message yoji wrote: the row (or the existing one with the same
/// key) and its raw file.
fn insert_outgoing(store: &mut Store, account: AccountId, out: &Outgoing) -> Result<MessageId> {
    let item = IngestItem {
        uid: 0,
        flags: Flags::NONE,
        keywords: vec![],
        internal_date: Some(now()),
        size: Some(out.raw.len() as u32),
        has_attachments: out.has_attachments,
        header: out.header.clone(),
    };
    let tx = store.conn.transaction()?;
    let existing: Option<MessageId> = tx
        .query_row("SELECT id FROM message WHERE account_id = ?1 AND key = ?2", params![account, out.header.key], |r| {
            r.get(0)
        })
        .optional()?;
    let id = match existing {
        Some(id) => id,
        None => crate::message::insert_message(&tx, account, &item)?,
    };
    tx.commit()?;
    store.save_raw(id, &out.raw, out.snippet.as_deref(), out.has_attachments)?;
    Ok(id)
}

/// Removes a draft's server copy. The copy is dropped if its append has not
/// started, and deleted on the server otherwise.
fn withdraw_copy(tx: &Transaction<'_>, message: MessageId) -> Result<()> {
    let locations: Vec<(LocationId, bool)> = {
        let mut stmt = tx.prepare(
            "SELECT l.id, l.uid IS NULL FROM location l JOIN mailbox b ON b.id = l.mailbox_id
             WHERE l.message_id = ?1 AND b.role = 'drafts' AND l.hidden = 0 AND l.tombstone_at IS NULL",
        )?;
        stmt.query_map([message], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?
    };
    let mut expunge = Vec::new();
    for (location, placeholder) in locations {
        let pending: Option<i64> = if placeholder {
            tx.query_row(
                "SELECT o.id FROM op_target t JOIN pending_op o ON o.id = t.op_id
                 WHERE t.location_id = ?1 AND t.role = 'dest' AND o.state = 'pending'",
                [location],
                |r| r.get(0),
            )
            .optional()?
        } else {
            None
        };
        match pending {
            Some(op) => {
                tx.execute(
                    "UPDATE pending_op SET state = 'cancelled', finished_at = ?2 WHERE id = ?1",
                    params![op, now()],
                )?;
                close_op(tx, op)?;
            }
            None => expunge.push(location),
        }
    }
    if !expunge.is_empty() {
        crate::ops::enqueue_tx(tx, None, OpKind::Expunge, &expunge)?;
    }
    Ok(())
}

impl Store {
    pub fn create_draft(&mut self, d: &NewDraft) -> Result<DraftId> {
        let at = now();
        let rev = if d.server_copy.is_some() { 1 } else { 0 };
        self.conn.execute(
            "INSERT INTO draft (account_id, msgid, kind, source_id, in_reply_to, refs_json, to_json, cc_json, bcc_json,
                 subject, body, plain, quote_html, quote_text, server_copy, server_rev, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?17)",
            params![
                d.account_id,
                d.msgid,
                d.kind.as_str(),
                d.source_id,
                d.in_reply_to,
                json(&d.references)?,
                json(&d.to)?,
                json(&d.cc)?,
                json(&d.bcc)?,
                d.subject,
                d.body,
                d.plain,
                d.quote_html,
                d.quote_text,
                d.server_copy,
                rev,
                at
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn draft(&self, id: DraftId) -> Result<Draft> {
        let mut d = self
            .conn
            .query_row(&format!("SELECT {DRAFT_COLUMNS} FROM draft WHERE id = ?1"), [id], |r| {
                Ok(Draft {
                    id: r.get(0)?,
                    account_id: r.get(1)?,
                    msgid: r.get(2)?,
                    kind: DraftKind::parse(&r.get::<_, String>(3)?),
                    source_id: r.get(4)?,
                    in_reply_to: r.get(5)?,
                    references: from_json(&r.get::<_, String>(6)?),
                    to: from_json(&r.get::<_, String>(7)?),
                    cc: from_json(&r.get::<_, String>(8)?),
                    bcc: from_json(&r.get::<_, String>(9)?),
                    subject: r.get(10)?,
                    body: r.get(11)?,
                    plain: r.get(12)?,
                    quote_html: r.get(13)?,
                    quote_text: r.get(14)?,
                    include_quote: r.get(15)?,
                    state: r.get(16)?,
                    error: r.get(17)?,
                    unsure: r.get(18)?,
                    rev: r.get(19)?,
                    server_rev: r.get(20)?,
                    server_copy: r.get(21)?,
                    created_at: r.get(22)?,
                    updated_at: r.get(23)?,
                    attachments: vec![],
                    send_at: r.get(24)?,
                    receipt: r.get(25)?,
                    priority: r.get(26)?,
                    from_name: r.get(27)?,
                    from_addr: r.get(28)?,
                    crypto: r.get(29)?,
                    sign: r.get(30)?,
                    encrypt: r.get(31)?,
                })
            })
            .optional()?
            .ok_or(Error::NotFound("draft"))?;
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, name, content_type, size FROM draft_attachment WHERE draft_id = ?1 ORDER BY id",
        )?;
        d.attachments = stmt
            .query_map([id], |r| {
                Ok(DraftAttachment { id: r.get(0)?, name: r.get(1)?, content_type: r.get(2)?, size: r.get(3)? })
            })?
            .collect::<Result<_, _>>()?;
        Ok(d)
    }

    /// Saves the composer's content. A draft that failed to send goes back
    /// to being edited. Returns the new revision.
    pub fn edit_draft(&mut self, id: DraftId, e: &DraftEdit) -> Result<i64> {
        let tx = self.conn.transaction()?;
        not_sending(&tx, id)?;
        tx.execute(
            "UPDATE draft SET to_json = ?2, cc_json = ?3, bcc_json = ?4, subject = ?5, body = ?6, plain = ?7,
                 include_quote = ?8, receipt = ?9, priority = ?10, crypto = ?11, sign = ?12, encrypt = ?13,
                 state = 'editing', error = NULL, unsure = 0
             WHERE id = ?1",
            params![
                id,
                json(&e.to)?,
                json(&e.cc)?,
                json(&e.bcc)?,
                e.subject,
                e.body,
                e.plain,
                e.include_quote,
                e.receipt,
                e.priority,
                e.crypto.as_deref().filter(|c| matches!(*c, "pgp" | "smime")),
                e.sign,
                e.encrypt
            ],
        )?;
        let rev = bump(&tx, id)?;
        tx.commit()?;
        Ok(rev)
    }

    pub fn add_draft_attachment(&mut self, id: DraftId, name: &str, content_type: &str, data: &[u8]) -> Result<i64> {
        let tx = self.conn.transaction()?;
        not_sending(&tx, id)?;
        tx.execute(
            "INSERT INTO draft_attachment (draft_id, name, content_type, size, data) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, name, content_type, data.len() as i64, data],
        )?;
        let attachment = tx.last_insert_rowid();
        bump(&tx, id)?;
        tx.commit()?;
        Ok(attachment)
    }

    pub fn remove_draft_attachment(&mut self, id: DraftId, attachment: i64) -> Result<()> {
        let tx = self.conn.transaction()?;
        not_sending(&tx, id)?;
        tx.execute("DELETE FROM draft_attachment WHERE id = ?1 AND draft_id = ?2", params![attachment, id])?;
        bump(&tx, id)?;
        tx.commit()?;
        Ok(())
    }

    /// Returns the attachments with their contents, as (name, content type,
    /// data).
    pub fn draft_attachment_data(&self, id: DraftId) -> Result<Vec<(String, String, Vec<u8>)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT name, content_type, data FROM draft_attachment WHERE draft_id = ?1 ORDER BY id")?;
        Ok(stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?)
    }

    /// Returns the draft that continues a server copy with this Message-ID.
    pub fn draft_by_msgid(&self, account: AccountId, msgid: &str) -> Result<Option<DraftId>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM draft WHERE account_id = ?1 AND msgid = ?2 ORDER BY id DESC LIMIT 1",
                params![account, msgid],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Returns drafts that are waiting to be sent, being sent, or failed to
    /// send.
    pub fn outbox(&self) -> Result<Vec<OutboxRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, account_id, to_json, subject, state, error, unsure, updated_at, send_at FROM draft
             WHERE state IN ('waiting', 'scheduled', 'retry', 'sending', 'failed')
             ORDER BY state = 'failed' DESC, coalesce(send_at, updated_at)",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(OutboxRow {
                id: r.get(0)?,
                account_id: r.get(1)?,
                to: from_json(&r.get::<_, String>(2)?),
                subject: r.get(3)?,
                state: r.get(4)?,
                error: r.get(5)?,
                unsure: r.get(6)?,
                updated_at: r.get(7)?,
                send_at: r.get(8)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Marks the draft as being sent. Fails if it already is, so that two
    /// presses of send do not send twice.
    pub fn start_sending(&mut self, id: DraftId) -> Result<()> {
        let tx = self.conn.transaction()?;
        not_sending(&tx, id)?;
        tx.execute(
            "UPDATE draft SET state = 'sending', error = NULL, unsure = 0, retries = 0, updated_at = ?2 WHERE id = ?1",
            params![id, now()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Schedules the draft to be sent at `at`. With `scheduled`, `at` is a
    /// time the user picked. Otherwise it ends the moment in which sending
    /// can still be undone. `tz` is the user's offset in minutes east of UTC.
    pub fn schedule_send(&mut self, id: DraftId, at: i64, tz: i32, scheduled: bool) -> Result<()> {
        let tx = self.conn.transaction()?;
        not_sending(&tx, id)?;
        tx.execute(
            "UPDATE draft SET state = ?2, send_at = ?3, send_tz = ?4, error = NULL, unsure = 0, retries = 0,
             updated_at = ?5 WHERE id = ?1",
            params![id, if scheduled { "scheduled" } else { "waiting" }, at, tz, now()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Takes a waiting or scheduled draft back for editing. Returns false if
    /// it is already being sent (or failed). Once sent, the draft is gone.
    pub fn unschedule(&mut self, id: DraftId) -> Result<bool> {
        let changed = self.conn.execute(
            &format!("UPDATE draft SET state = 'editing', send_at = NULL WHERE id = ?1 AND state IN {WAITING}"),
            [id],
        )?;
        if changed == 0 {
            let exists: bool =
                self.conn.query_row("SELECT EXISTS (SELECT 1 FROM draft WHERE id = ?1)", [id], |r| r.get(0))?;
            if !exists {
                return Err(Error::NotFound("draft"));
            }
        }
        Ok(changed > 0)
    }

    /// Marks a waiting or scheduled draft whose time has come as being
    /// sent. Returns false if it was taken back or is not due.
    pub fn claim_due(&mut self, id: DraftId, at: i64) -> Result<bool> {
        Ok(self.conn.execute(
            &format!(
                "UPDATE draft SET state = 'sending', updated_at = ?2
                 WHERE id = ?1 AND state IN {WAITING} AND send_at <= ?2"
            ),
            params![id, at],
        )? > 0)
    }

    /// Returns waiting and scheduled drafts due by `at`, oldest first.
    pub fn due_sends(&self, at: i64) -> Result<Vec<DueSend>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT id, account_id, send_at, send_tz FROM draft
             WHERE state IN {WAITING} AND send_at <= ?1 ORDER BY send_at"
        ))?;
        Ok(stmt
            .query_map([at], |r| {
                Ok(DueSend { id: r.get(0)?, account_id: r.get(1)?, send_at: r.get(2)?, tz: r.get(3)? })
            })?
            .collect::<Result<_, _>>()?)
    }

    /// Returns when the next waiting or scheduled draft is due.
    pub fn next_send_at(&self) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row(&format!("SELECT min(send_at) FROM draft WHERE state IN {WAITING}"), [], |r| r.get(0))?)
    }

    /// Sets the draft to be sent from `addr` (another address of its
    /// account), or from the account's own address with `None`.
    pub fn set_draft_identity(&mut self, id: DraftId, name: Option<&str>, addr: Option<&str>) -> Result<i64> {
        let tx = self.conn.transaction()?;
        not_sending(&tx, id)?;
        tx.execute("UPDATE draft SET from_name = ?2, from_addr = ?3 WHERE id = ?1", params![id, name, addr])?;
        let rev = bump(&tx, id)?;
        tx.commit()?;
        Ok(rev)
    }

    /// Sets the draft to be signed and/or encrypted with `crypto` (`pgp`,
    /// `smime`), or neither. A reply to encrypted mail starts out this way.
    pub fn set_draft_crypto(&mut self, id: DraftId, crypto: Option<&str>, sign: bool, encrypt: bool) -> Result<i64> {
        let tx = self.conn.transaction()?;
        not_sending(&tx, id)?;
        tx.execute(
            "UPDATE draft SET crypto = ?2, sign = ?3, encrypt = ?4 WHERE id = ?1",
            params![id, crypto.filter(|c| matches!(*c, "pgp" | "smime")), sign, encrypt],
        )?;
        let rev = bump(&tx, id)?;
        tx.commit()?;
        Ok(rev)
    }

    /// Gives the draft another Message-ID, which the copies saved from now
    /// on and the sent message carry.
    pub fn set_draft_msgid(&mut self, id: DraftId, msgid: &str) -> Result<()> {
        let tx = self.conn.transaction()?;
        not_sending(&tx, id)?;
        tx.execute("UPDATE draft SET msgid = ?2 WHERE id = ?1", params![id, msgid])?;
        tx.commit()?;
        Ok(())
    }

    /// Schedules an automatic retry of a send that did not go out because the
    /// server said to try later or could not be reached. The draft is sent
    /// again `after[n]` seconds from `at` when it has been retried `n` times
    /// so far, with `tz` for its Date. Once those delays are used up, it
    /// fails as with [`Store::send_failed`]. Returns when it will be sent
    /// again, if it will.
    pub fn send_later(&self, id: DraftId, error: &str, tz: i32, at: i64, after: &[i64]) -> Result<Option<i64>> {
        let retries: i64 = self.conn.query_row("SELECT retries FROM draft WHERE id = ?1", [id], |r| r.get(0))?;
        let Some(wait) = usize::try_from(retries).ok().and_then(|n| after.get(n)) else {
            self.send_failed(id, error, false)?;
            return Ok(None);
        };
        let when = at + wait;
        self.conn.execute(
            "UPDATE draft SET state = 'retry', error = ?2, unsure = 0, send_at = ?3, send_tz = ?4,
             retries = retries + 1, updated_at = ?5 WHERE id = ?1",
            params![id, error, when, tz, now()],
        )?;
        Ok(Some(when))
    }

    /// Records a failed send. The draft waits in the outbox for the user.
    pub fn send_failed(&self, id: DraftId, error: &str, unsure: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE draft SET state = 'failed', error = ?2, unsure = ?3, updated_at = ?4, send_at = NULL WHERE id = ?1",
            params![id, error, unsure, now()],
        )?;
        Ok(())
    }

    /// Marks drafts that were being sent as failed after a crash. They may or
    /// may not have gone out.
    pub fn reset_sending(&self) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE draft SET state = 'failed', unsure = 1, error = 'yoji closed while sending' WHERE state = 'sending'",
            [],
        )?)
    }

    /// Returns whether mail is being sent or a change is being made on a
    /// server, which quitting now would cut off halfway.
    pub fn busy(&self) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM draft WHERE state = 'sending')
                 OR EXISTS (SELECT 1 FROM pending_op WHERE state = 'running')",
            [],
            |r| r.get(0),
        )?)
    }

    /// Deletes the draft and its copy on the server.
    pub fn delete_draft(&mut self, id: DraftId) -> Result<()> {
        let tx = self.conn.transaction()?;
        let copy: Option<Option<MessageId>> =
            tx.query_row("SELECT server_copy FROM draft WHERE id = ?1", [id], |r| r.get(0)).optional()?;
        if let Some(Some(m)) = copy {
            withdraw_copy(&tx, m)?;
        }
        tx.execute("DELETE FROM draft WHERE id = ?1", [id])?;
        tx.commit()?;
        Ok(())
    }

    /// Stores a message yoji wrote and queues it for appending to
    /// `mailbox`, where it shows at once. `label` is what the user is told
    /// if the server refuses it. Returns the message and its placeholder.
    pub fn queue_append(
        &mut self,
        account: AccountId,
        mailbox: MailboxId,
        out: &Outgoing,
        flags: Flags,
        label: &str,
    ) -> Result<(MessageId, LocationId)> {
        let message = insert_outgoing(self, account, out)?;
        let tx = self.conn.transaction()?;
        let placeholder = append_tx(&tx, account, mailbox, message, out.header.date, flags, label)?;
        tx.commit()?;
        Ok((message, placeholder))
    }

    /// Puts a new server copy of the draft, made from revision `rev`, in
    /// `mailbox`, and removes the previous one from the server.
    pub fn replace_draft_copy(
        &mut self,
        id: DraftId,
        rev: i64,
        mailbox: MailboxId,
        out: &Outgoing,
    ) -> Result<MessageId> {
        let account: AccountId =
            self.conn.query_row("SELECT account_id FROM draft WHERE id = ?1", [id], |r| r.get(0))?;
        let message = insert_outgoing(self, account, out)?;
        let tx = self.conn.transaction()?;
        let old: Option<MessageId> = tx.query_row("SELECT server_copy FROM draft WHERE id = ?1", [id], |r| r.get(0))?;
        if old == Some(message) {
            // Nothing that goes into the key changed, so the existing copy
            // will do.
            tx.execute("UPDATE draft SET server_rev = max(server_rev, ?2) WHERE id = ?1", params![id, rev])?;
            tx.commit()?;
            return Ok(message);
        }
        // Append the new copy first. If anything stops halfway, the server
        // has two copies rather than none.
        append_tx(
            &tx,
            account,
            mailbox,
            message,
            out.header.date,
            Flags::SEEN.union(Flags::DRAFT),
            "保存草稿到服务器",
        )?;
        if let Some(old) = old {
            withdraw_copy(&tx, old)?;
        }
        tx.execute(
            "UPDATE draft SET server_copy = ?2, server_rev = max(server_rev, ?3) WHERE id = ?1",
            params![id, message, rev],
        )?;
        tx.commit()?;
        Ok(message)
    }

    /// Moves the draft to another account to be sent from. Its copy in the
    /// old account's drafts folder is removed, and the next save puts one in
    /// the new account's. `body` replaces the text (another signature).
    pub fn move_draft(&mut self, id: DraftId, account: AccountId, body: Option<&str>) -> Result<i64> {
        let tx = self.conn.transaction()?;
        not_sending(&tx, id)?;
        let (old_account, copy): (AccountId, Option<MessageId>) =
            tx.query_row("SELECT account_id, server_copy FROM draft WHERE id = ?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
        if old_account != account {
            if let Some(m) = copy {
                withdraw_copy(&tx, m)?;
            }
            tx.execute(
                "UPDATE draft SET account_id = ?2, server_copy = NULL, server_rev = 0, body = coalesce(?3, body),
                     from_name = NULL, from_addr = NULL
                 WHERE id = ?1",
                params![id, account, body],
            )?;
        }
        let rev = bump(&tx, id)?;
        tx.commit()?;
        Ok(rev)
    }

    /// Deletes a sent draft along with its server copy.
    pub fn finish_draft(&mut self, id: DraftId) -> Result<()> {
        self.delete_draft(id)
    }

    /// Stores a message just sent when the server keeps its own copy, so
    /// that the copy, once synced, is this message with its body already
    /// local. It is collected if no copy turns up.
    pub fn store_sent(&mut self, account: AccountId, out: &Outgoing) -> Result<MessageId> {
        let message = insert_outgoing(self, account, out)?;
        let tx = self.conn.transaction()?;
        mark_orphans(&tx, &[message], now())?;
        tx.commit()?;
        Ok(message)
    }

    /// Returns whether `msgid` is in `mailbox` on the server (synced, with a
    /// UID).
    pub fn has_msgid(&self, mailbox: MailboxId, msgid: &str) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM location l JOIN message m ON m.id = l.message_id
                            WHERE l.mailbox_id = ?1 AND m.msgid = ?2 AND l.uid IS NOT NULL AND l.tombstone_at IS NULL)",
            params![mailbox, msgid],
            |r| r.get(0),
        )?)
    }

    /// Returns everyone mail was exchanged with, best first. Mail sent to
    /// them counts five times as much as mail from them, and automated
    /// senders count little. The user's own addresses are left out.
    pub fn contacts(&self, limit: usize) -> Result<Vec<Contact>> {
        use std::collections::HashMap;
        let mine = self.own_addresses()?;
        let mut by_addr: HashMap<String, Contact> = HashMap::new();
        let mut add = |name: Option<String>, addr: &str, weight: i64, date: i64| {
            let key = addr.trim().to_lowercase();
            if key.is_empty() || !key.contains('@') || mine.contains(&key) {
                return;
            }
            let c = by_addr.entry(key).or_insert_with(|| Contact {
                name: None,
                addr: addr.trim().to_owned(),
                score: 0,
                last: 0,
            });
            c.score += weight;
            let name = name.filter(|n| !n.trim().is_empty() && !n.eq_ignore_ascii_case(addr));
            if date >= c.last {
                c.last = date;
                if name.is_some() {
                    c.name = name;
                }
            } else if c.name.is_none() {
                c.name = name;
            }
        };
        {
            // SQLite takes the bare from_name from the row with the latest date.
            let mut stmt = self.conn.prepare(
                "SELECT from_name, from_addr, count(*), max(coalesce(date, 0)) FROM message
                 WHERE from_addr IS NOT NULL GROUP BY lower(from_addr)",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((r.get::<_, Option<String>>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?))
            })?;
            for row in rows {
                let (name, addr, n, last) = row?;
                add(name, &addr, n, last);
            }
        }
        {
            let mut stmt = self.conn.prepare(
                "SELECT m.to_json, m.cc_json, coalesce(m.date, 0) FROM message m
                 WHERE EXISTS (SELECT 1 FROM location l JOIN mailbox b ON b.id = l.mailbox_id
                               WHERE l.message_id = m.id AND b.role = 'sent')",
            )?;
            let rows =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?)))?;
            for row in rows {
                let (to, cc, date) = row?;
                for a in from_json::<Vec<Addr>>(&to).into_iter().chain(from_json::<Vec<Addr>>(&cc)) {
                    add(a.name, &a.addr, 5, date);
                }
            }
        }
        let mut out: Vec<Contact> = by_addr.into_values().collect();
        for c in &mut out {
            let local = c.addr.split('@').next().unwrap_or_default().to_lowercase();
            if ["noreply", "no-reply", "donotreply", "do-not-reply", "notification", "mailer-daemon", "postmaster"]
                .iter()
                .any(|p| local.contains(p))
            {
                c.score = c.score.min(1);
            }
        }
        out.sort_by(|a, b| b.score.cmp(&a.score).then(b.last.cmp(&a.last)).then_with(|| a.addr.cmp(&b.addr)));
        out.truncate(limit);
        Ok(out)
    }

    /// Returns the message an append operation puts on the server.
    pub fn append_message(&self, op: crate::OpId) -> Result<Option<MessageId>> {
        Ok(self
            .conn
            .query_row(
                "SELECT l.message_id FROM op_target t JOIN location l ON l.id = t.location_id
                 WHERE t.op_id = ?1 AND t.role = 'dest' LIMIT 1",
                [op],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Returns the copies yoji appended to `mailbox` of messages the server
    /// also filed there itself, meaning the server keeps sent mail after all.
    pub fn duplicate_appends(&self, mailbox: MailboxId) -> Result<Vec<LocationId>> {
        let mut stmt = self.conn.prepare(
            "SELECT l.id FROM location l
             JOIN op_target t ON t.location_id = l.id AND t.role = 'dest'
             JOIN pending_op o ON o.id = t.op_id AND o.kind = 'append' AND o.state = 'done'
             WHERE l.mailbox_id = ?1 AND l.uid IS NOT NULL AND l.hidden = 0 AND l.tombstone_at IS NULL
               AND EXISTS (SELECT 1 FROM location x WHERE x.message_id = l.message_id AND x.mailbox_id = l.mailbox_id
                           AND x.id != l.id AND x.uid IS NOT NULL AND x.hidden = 0 AND x.tombstone_at IS NULL
                           AND NOT EXISTS (SELECT 1 FROM op_target tx JOIN pending_op ox ON ox.id = tx.op_id
                                           WHERE tx.location_id = x.id AND tx.role = 'dest' AND ox.kind = 'append'))",
        )?;
        Ok(stmt.query_map([mailbox], |r| r.get(0))?.collect::<Result<_, _>>()?)
    }

    /// Returns all of the user's addresses in lowercase: the accounts' own
    /// and the other addresses they send from.
    pub fn own_addresses(&self) -> Result<Vec<String>> {
        let mut out = Vec::new();
        for a in self.accounts()? {
            out.push(a.email.to_lowercase());
            for i in self.account_settings(a.id)?.identities {
                out.push(i.addr.trim().to_lowercase());
            }
        }
        Ok(out)
    }

    pub fn account_settings(&self, account: AccountId) -> Result<AccountSettings> {
        let s: String =
            self.conn.query_row("SELECT settings_json FROM account WHERE id = ?1", [account], |r| r.get(0))?;
        Ok(from_json(&s))
    }

    pub fn set_account_settings(&self, account: AccountId, settings: &AccountSettings) -> Result<()> {
        self.conn.execute("UPDATE account SET settings_json = ?2 WHERE id = ?1", params![account, json(settings)?])?;
        Ok(())
    }

    /// Sets the name mail from this account is sent under.
    pub fn set_display_name(&self, account: AccountId, name: &str) -> Result<()> {
        self.conn.execute("UPDATE account SET display_name = ?2 WHERE id = ?1", params![account, name])?;
        Ok(())
    }
}

/// Creates the placeholder for `message` in `mailbox` and the append that
/// fills it.
fn append_tx(
    tx: &Transaction<'_>,
    account: AccountId,
    mailbox: MailboxId,
    message: MessageId,
    date: Option<i64>,
    flags: Flags,
    label: &str,
) -> Result<LocationId> {
    let validity: Option<u32> =
        tx.query_row("SELECT uidvalidity FROM mailbox WHERE id = ?1", [mailbox], |r| r.get(0))?;
    let validity = validity.unwrap_or(0);
    tx.execute(
        "INSERT INTO location (message_id, mailbox_id, uidvalidity, uid, server_flags, flags, date)
         VALUES (?1, ?2, ?3, NULL, ?4, ?4, ?5)",
        params![message, mailbox, validity, flags.0, date.unwrap_or_else(now)],
    )?;
    let placeholder = tx.last_insert_rowid();
    tx.execute("UPDATE message SET orphan_since = NULL WHERE id = ?1", [message])?;
    // Give it its own action, already marked undone, so that undo never
    // picks it and a refusal has a name to show.
    tx.execute("INSERT INTO action (label, created_at, undone) VALUES (?1, ?2, 1)", params![label, now()])?;
    let action = tx.last_insert_rowid();
    let kind = OpKind::Append { flags };
    tx.execute(
        "INSERT INTO pending_op (action_id, account_id, mailbox_id, uidvalidity, kind, payload, created_at)
         VALUES (?1, ?2, ?3, ?4, 'append', ?5, ?6)",
        params![action, account, mailbox, validity, json(&kind)?, now()],
    )?;
    let op = tx.last_insert_rowid();
    tx.execute(
        "INSERT INTO op_target (op_id, location_id, role, prev_flags) VALUES (?1, ?2, 'dest', ?3)",
        params![op, placeholder, flags.0],
    )?;
    Ok(placeholder)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mailbox::{ListedMailbox, Role, SelectState};
    use crate::testutil::{fixture, header};
    use crate::{CursorUpdate, OpOutcome};

    fn mailbox(f: &mut crate::testutil::Fixture, name: &str, role: Role) -> MailboxId {
        let listed = ListedMailbox {
            path_wire: name.into(),
            name: name.into(),
            delimiter: None,
            role: Some(role),
            attrs: vec![],
            selectable: true,
        };
        let id = f.store.sync_mailbox_list(f.account, &[listed]).unwrap()[0].id;
        f.store
            .record_select(id, &SelectState { uidvalidity: 7, uidnext: None, highestmodseq: None, exists: 0 })
            .unwrap();
        id
    }

    fn outgoing(n: u32) -> Outgoing {
        let raw = format!("Subject: subject {n}\r\nMessage-ID: <m{n}@example.com>\r\n\r\nbody {n}\r\n").into_bytes();
        Outgoing { header: header(n), raw, snippet: Some(format!("body {n}")), has_attachments: false }
    }

    fn new_draft(account: AccountId) -> NewDraft {
        NewDraft {
            account_id: account,
            msgid: "d1@163.com".into(),
            kind: DraftKind::Reply,
            source_id: None,
            in_reply_to: Some("p@x".into()),
            references: vec!["r@x".into(), "p@x".into()],
            to: vec![Addr { name: Some("张伟".into()), addr: "z@x.com".into() }],
            cc: vec![],
            bcc: vec![],
            subject: "Re: 会议".into(),
            body: "<p></p>".into(),
            plain: false,
            quote_html: Some("<blockquote>q</blockquote>".into()),
            quote_text: Some("> q".into()),
            server_copy: None,
        }
    }

    #[test]
    fn draft_changes_bump_revision() {
        let mut f = fixture();
        let id = f.store.create_draft(&new_draft(f.account)).unwrap();
        let d = f.store.draft(id).unwrap();
        assert_eq!((d.kind, d.rev, d.server_rev, d.state.as_str()), (DraftKind::Reply, 1, 0, "editing"));
        assert_eq!(d.references, ["r@x", "p@x"]);
        let edit = DraftEdit {
            subject: "Re: 会议（改）".into(),
            body: "<p>好</p>".into(),
            include_quote: false,
            ..Default::default()
        };
        assert_eq!(f.store.edit_draft(id, &edit).unwrap(), 2);
        let d = f.store.draft(id).unwrap();
        assert_eq!((d.crypto, d.sign, d.encrypt), (None, false, false));
        f.store.set_draft_crypto(id, Some("pgp"), false, true).unwrap();
        let d = f.store.draft(id).unwrap();
        assert_eq!((d.crypto.as_deref(), d.sign, d.encrypt), (Some("pgp"), false, true));
        let secret = DraftEdit { crypto: Some("smime".into()), sign: true, ..edit.clone() };
        f.store.edit_draft(id, &secret).unwrap();
        let d = f.store.draft(id).unwrap();
        assert_eq!((d.crypto.as_deref(), d.sign, d.encrypt), (Some("smime"), true, false));
        f.store.edit_draft(id, &edit).unwrap();
        let a = f.store.add_draft_attachment(id, "报告.pdf", "application/pdf", &[1, 2, 3]).unwrap();
        let d = f.store.draft(id).unwrap();
        assert_eq!((d.rev, d.subject.as_str(), d.include_quote), (6, "Re: 会议（改）", false));
        assert_eq!(
            d.attachments,
            [DraftAttachment { id: a, name: "报告.pdf".into(), content_type: "application/pdf".into(), size: 3 }]
        );
        assert_eq!(f.store.draft_attachment_data(id).unwrap()[0].2, [1, 2, 3]);
        f.store.remove_draft_attachment(id, a).unwrap();
        assert!(f.store.draft(id).unwrap().attachments.is_empty());
        assert_eq!(f.store.draft_by_msgid(f.account, "d1@163.com").unwrap(), Some(id));

        // A draft is sent only once, and a failure lands in the outbox.
        assert!(!f.store.busy().unwrap());
        f.store.start_sending(id).unwrap();
        assert!(f.store.busy().unwrap(), "not a moment to quit");
        assert!(f.store.start_sending(id).is_err());
        assert!(f.store.edit_draft(id, &edit).is_err());
        f.store.send_failed(id, "timed out", true).unwrap();
        assert!(!f.store.busy().unwrap());
        let out = f.store.outbox().unwrap();
        assert_eq!((out.len(), out[0].unsure, out[0].error.as_deref()), (1, true, Some("timed out")));
        f.store.edit_draft(id, &edit).unwrap();
        assert!(f.store.outbox().unwrap().is_empty(), "edited again, it is a draft");
    }

    #[test]
    fn scheduled_send_is_claimed_once() {
        let mut f = fixture();
        let id = f.store.create_draft(&new_draft(f.account)).unwrap();
        f.store.schedule_send(id, 1000, 480, false).unwrap();
        let d = f.store.draft(id).unwrap();
        assert_eq!((d.state.as_str(), d.send_at), ("waiting", Some(1000)));
        assert!(f.store.edit_draft(id, &DraftEdit::default()).is_err(), "the composer does not write over it");
        assert!(f.store.schedule_send(id, 2000, 480, true).is_err());
        assert_eq!(f.store.next_send_at().unwrap(), Some(1000));
        assert!(f.store.due_sends(999).unwrap().is_empty());
        assert!(!f.store.claim_due(id, 999).unwrap(), "not yet");
        assert!(f.store.unschedule(id).unwrap(), "undone in time");
        assert_eq!(f.store.draft(id).unwrap().state, "editing");
        assert!(!f.store.claim_due(id, 1001).unwrap(), "taken back, not sent");
        assert_eq!(f.store.next_send_at().unwrap(), None);

        f.store.schedule_send(id, 5000, -300, true).unwrap();
        let out = f.store.outbox().unwrap();
        assert_eq!((out[0].state.as_str(), out[0].send_at), ("scheduled", Some(5000)));
        assert_eq!(f.store.due_sends(5000).unwrap(), [DueSend { id, account_id: f.account, send_at: 5000, tz: -300 }]);
        assert!(f.store.claim_due(id, 5001).unwrap());
        assert!(!f.store.claim_due(id, 5002).unwrap(), "once");
        assert!(!f.store.unschedule(id).unwrap(), "too late: it is being sent");
        f.store.finish_draft(id).unwrap();
        assert!(f.store.unschedule(id).is_err(), "sent and gone");
    }

    #[test]
    fn deferred_send_retries_then_fails() {
        let mut f = fixture();
        let id = f.store.create_draft(&new_draft(f.account)).unwrap();
        let after = [60, 300];
        f.store.start_sending(id).unwrap();
        assert_eq!(f.store.send_later(id, "451 greylisted", 480, 1000, &after).unwrap(), Some(1060));
        let out = f.store.outbox().unwrap();
        assert_eq!(
            (out[0].state.as_str(), out[0].send_at, out[0].error.as_deref()),
            ("retry", Some(1060), Some("451 greylisted"))
        );
        assert!(f.store.edit_draft(id, &DraftEdit::default()).is_err(), "it waits to go");
        assert_eq!(f.store.due_sends(1060).unwrap(), [DueSend { id, account_id: f.account, send_at: 1060, tz: 480 }]);
        assert!(f.store.claim_due(id, 1060).unwrap());
        assert_eq!(f.store.send_later(id, "451 greylisted", 480, 1060, &after).unwrap(), Some(1360));
        assert!(f.store.claim_due(id, 1400).unwrap());
        assert_eq!(f.store.send_later(id, "451 greylisted", 480, 1400, &after).unwrap(), None);
        let out = f.store.outbox().unwrap();
        assert_eq!((out[0].state.as_str(), out[0].send_at, out[0].unsure), ("failed", None, false));

        // Sent again by the user, it gets its retries back. Taken back while
        // it waits, it is a draft again.
        f.store.edit_draft(id, &DraftEdit::default()).unwrap();
        f.store.start_sending(id).unwrap();
        assert_eq!(f.store.send_later(id, "421 busy", 480, 2000, &after).unwrap(), Some(2060));
        assert!(f.store.unschedule(id).unwrap());
        assert_eq!(f.store.draft(id).unwrap().state, "editing");
    }

    #[test]
    fn identities_are_own_addresses() {
        let mut f = fixture();
        let mut s = f.store.account_settings(f.account).unwrap();
        s.identities = vec![Identity { name: "李雷（工作）".into(), addr: "Work@Example.com".into() }];
        f.store.set_account_settings(f.account, &s).unwrap();
        assert!(f.store.own_addresses().unwrap().contains(&"work@example.com".to_owned()));
        let id = f.store.create_draft(&new_draft(f.account)).unwrap();
        f.store.set_draft_identity(id, Some("李雷（工作）"), Some("Work@Example.com")).unwrap();
        let d = f.store.draft(id).unwrap();
        assert_eq!((d.from_name.as_deref(), d.from_addr.as_deref()), (Some("李雷（工作）"), Some("Work@Example.com")));
    }

    #[test]
    fn moved_draft_leaves_old_drafts_folder() {
        let mut f = fixture();
        let drafts = mailbox(&mut f, "Drafts", Role::Drafts);
        let id = f.store.create_draft(&new_draft(f.account)).unwrap();
        f.store.replace_draft_copy(id, 1, drafts, &outgoing(1)).unwrap();
        let op = f.store.next_op(f.account, now()).unwrap().unwrap();
        f.store.finish_op(op.id, &OpOutcome::Appended { uidvalidity: Some(7), uid: Some(40) }).unwrap();
        let other = f
            .store
            .add_account(&crate::NewAccount {
                email: "me@gmail.com".into(),
                display_name: "Me".into(),
                imap_host: "imap.gmail.com".into(),
                imap_port: 993,
                imap_security: crate::Security::Tls,
                smtp_host: None,
                smtp_port: None,
                smtp_security: crate::Security::Tls,
                username: "me@gmail.com".into(),
                auth: crate::Auth::Password,
            })
            .unwrap();
        f.store.move_draft(id, other, Some("<p>new signature</p>")).unwrap();
        let d = f.store.draft(id).unwrap();
        assert_eq!((d.account_id, d.server_copy, d.server_rev), (other, None, 0));
        assert_eq!(d.body, "<p>new signature</p>");
        let expunge = f.store.next_op(f.account, now()).unwrap().unwrap();
        assert_eq!((expunge.kind, expunge.uids.as_slice()), (OpKind::Expunge, &[40][..]));
        assert!(f.store.list(drafts, 0, 10).unwrap().is_empty());
        // Moving it to the account it is already in changes only the
        // revision.
        f.store.move_draft(id, other, Some("ignored")).unwrap();
        assert_eq!(f.store.draft(id).unwrap().body, "<p>new signature</p>");
    }

    #[test]
    fn new_server_copy_replaces_old() {
        let mut f = fixture();
        let drafts = mailbox(&mut f, "Drafts", Role::Drafts);
        let id = f.store.create_draft(&new_draft(f.account)).unwrap();

        let first = f.store.replace_draft_copy(id, 1, drafts, &outgoing(1)).unwrap();
        let rows = f.store.list(drafts, 0, 10).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].pending);
        let op = f.store.next_op(f.account, now()).unwrap().unwrap();
        assert!(matches!(op.kind, OpKind::Append { flags } if flags == Flags::SEEN.union(Flags::DRAFT)));
        assert!(op.uids.is_empty() && !op.waiting_for_uids);
        f.store.start_op(op.id).unwrap();
        assert!(f.store.busy().unwrap(), "a change on its way to the server");
        f.store.finish_op(op.id, &OpOutcome::Appended { uidvalidity: Some(7), uid: Some(40) }).unwrap();
        let rows = f.store.list(drafts, 0, 10).unwrap();
        assert!(!rows[0].pending, "it has its UID");

        // The second copy goes up and the first is deleted on the server.
        let second = f.store.replace_draft_copy(id, 2, drafts, &outgoing(2)).unwrap();
        assert_ne!(first, second);
        let rows = f.store.list(drafts, 0, 10).unwrap();
        assert_eq!(rows.iter().map(|r| r.message_id).collect::<Vec<_>>(), [second]);
        let append = f.store.next_op(f.account, now()).unwrap().unwrap();
        assert!(matches!(append.kind, OpKind::Append { .. }));
        f.store.start_op(append.id).unwrap();
        // No APPENDUID: the sync finds it by its headers.
        f.store.finish_op(append.id, &OpOutcome::Appended { uidvalidity: None, uid: None }).unwrap();
        let expunge = f.store.next_op(f.account, now()).unwrap().unwrap();
        assert_eq!((expunge.kind, expunge.uids.as_slice()), (OpKind::Expunge, &[40][..]));
        let mut item = crate::testutil::item(41, Flags::SEEN.union(Flags::DRAFT));
        item.header = header(2);
        let got = f.store.ingest(drafts, 7, &[item], CursorUpdate::default()).unwrap();
        assert!(!got[0].new_location, "the placeholder took the UID");
        assert_eq!(f.store.draft(id).unwrap().server_copy, Some(second));

        // A third save before the second copy went up just drops the second.
        let third = f.store.replace_draft_copy(id, 3, drafts, &outgoing(3)).unwrap();
        let fourth = f.store.replace_draft_copy(id, 4, drafts, &outgoing(4)).unwrap();
        let rows = f.store.list(drafts, 0, 10).unwrap();
        assert_eq!(rows.iter().map(|r| r.message_id).collect::<Vec<_>>(), [fourth]);
        assert_ne!(third, fourth);

        // Discarding the draft removes the copy too.
        f.store.delete_draft(id).unwrap();
        assert!(f.store.list(drafts, 0, 10).unwrap().is_empty());
        assert!(f.store.draft(id).is_err());
    }

    #[test]
    fn sent_copies_and_settings() {
        let mut f = fixture();
        let sent = mailbox(&mut f, "Sent", Role::Sent);
        let (message, _) = f.store.queue_append(f.account, sent, &outgoing(5), Flags::SEEN, "存到已发送").unwrap();
        assert_eq!(f.store.raw(message).unwrap().unwrap(), outgoing(5).raw);
        assert!(!f.store.has_msgid(sent, "m5@example.com").unwrap(), "not on the server yet");
        let op = f.store.next_op(f.account, now()).unwrap().unwrap();
        f.store.start_op(op.id).unwrap();
        f.store.fail_op(op.id, "no", None).unwrap();
        assert!(f.store.list(sent, 0, 10).unwrap().is_empty(), "a refused append leaves nothing behind");
        assert_eq!(f.store.op_label(op.id).unwrap(), "存到已发送");
        assert!(f.store.undo_last().unwrap().is_none(), "nothing to undo");

        let kept = f.store.store_sent(f.account, &outgoing(6)).unwrap();
        let mut item = crate::testutil::item(9, Flags::SEEN);
        item.header = header(6);
        let got = f.store.ingest(sent, 7, &[item], CursorUpdate::default()).unwrap();
        assert_eq!(got[0].message_id, kept, "the server's copy is the stored message");
        assert!(f.store.has_msgid(sent, "m6@example.com").unwrap());
        assert_eq!(f.store.collect_orphans(0).unwrap(), 1, "only the refused one is collected");

        // Appended by yoji, then filed by the server as well.
        let (m7, placeholder) = f.store.queue_append(f.account, sent, &outgoing(7), Flags::SEEN, "存到已发送").unwrap();
        let op = f.store.next_op(f.account, now()).unwrap().unwrap();
        assert_eq!(f.store.append_message(op.id).unwrap(), Some(m7));
        f.store.start_op(op.id).unwrap();
        f.store.finish_op(op.id, &OpOutcome::Appended { uidvalidity: Some(7), uid: Some(20) }).unwrap();
        assert!(f.store.duplicate_appends(sent).unwrap().is_empty());
        let mut item = crate::testutil::item(21, Flags::SEEN);
        item.header = header(7);
        f.store.ingest(sent, 7, &[item], CursorUpdate::default()).unwrap();
        assert_eq!(f.store.duplicate_appends(sent).unwrap(), [placeholder]);

        assert_eq!(f.store.account_settings(f.account).unwrap(), AccountSettings::default());
        let s = AccountSettings {
            signature: "<p>李雷</p>".into(),
            plain: true,
            sent_copy: Some(SentCopy::Server),
            ..Default::default()
        };
        f.store.set_account_settings(f.account, &s).unwrap();
        assert_eq!(f.store.account_settings(f.account).unwrap(), s);
    }

    #[test]
    fn contacts_rank_recipients_above_senders() {
        let mut f = fixture();
        let inbox = mailbox(&mut f, "INBOX", Role::Inbox);
        let sent = mailbox(&mut f, "Sent", Role::Sent);
        let mut items = Vec::new();
        for (uid, name, addr) in [
            (1, Some("通知"), "noreply@github.com"),
            (2, None, "noreply@github.com"),
            (3, Some("张伟"), "z@x.com"),
            (4, Some("我"), "me@163.com"),
        ] {
            let mut item = crate::testutil::item(uid, Flags::NONE);
            item.header.from_name = name.map(str::to_owned);
            item.header.from_addr = Some(addr.to_owned());
            items.push(item);
        }
        f.store.ingest(inbox, 7, &items, CursorUpdate::default()).unwrap();
        let mut out = crate::testutil::item(10, Flags::SEEN);
        out.header.from_addr = Some("me@163.com".into());
        out.header.to = vec![
            Addr { name: Some("韩梅梅".into()), addr: "HMM@x.com".into() },
            Addr { name: None, addr: "Z@x.com".into() },
        ];
        f.store.ingest(sent, 7, &[out], CursorUpdate::default()).unwrap();
        let c = f.store.contacts(10).unwrap();
        let got: Vec<(&str, Option<&str>, i64)> =
            c.iter().map(|c| (c.addr.as_str(), c.name.as_deref(), c.score)).collect();
        assert_eq!(got[0], ("z@x.com", Some("张伟"), 6));
        assert_eq!(got[1], ("HMM@x.com", Some("韩梅梅"), 5));
        assert_eq!(got[2].0, "noreply@github.com");
        assert_eq!(got[2].2, 1);
        assert!(got.iter().all(|(a, ..)| *a != "me@163.com"), "the account's own address is left out");
    }
}
