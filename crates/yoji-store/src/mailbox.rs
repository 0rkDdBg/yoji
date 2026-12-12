//! Mailboxes: the folder list, the watermarks SELECT reports, and the sync
//! cursors.

use rusqlite::{OptionalExtension, Row, Transaction, params};

use crate::{AccountId, MailboxId, Result, Store, now, ops};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Inbox,
    Sent,
    Drafts,
    Trash,
    Junk,
    Archive,
    All,
    Flagged,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Inbox => "inbox",
            Role::Sent => "sent",
            Role::Drafts => "drafts",
            Role::Trash => "trash",
            Role::Junk => "junk",
            Role::Archive => "archive",
            Role::All => "all",
            Role::Flagged => "flagged",
        }
    }

    pub fn parse(s: &str) -> Option<Role> {
        Some(match s {
            "inbox" => Role::Inbox,
            "sent" => Role::Sent,
            "drafts" => Role::Drafts,
            "trash" => Role::Trash,
            "junk" => Role::Junk,
            "archive" => Role::Archive,
            "all" => Role::All,
            "flagged" => Role::Flagged,
            _ => return None,
        })
    }
}

/// One mailbox from a LIST response, already interpreted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedMailbox {
    pub path_wire: String,
    pub name: String,
    pub delimiter: Option<String>,
    pub role: Option<Role>,
    pub attrs: Vec<String>,
    pub selectable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Mailbox {
    pub id: MailboxId,
    pub account_id: AccountId,
    pub path_wire: String,
    pub name: String,
    pub delimiter: Option<String>,
    pub role: Option<Role>,
    pub selectable: bool,
    pub uidvalidity: Option<u32>,
    pub uidnext: Option<u32>,
    pub highestmodseq: Option<u64>,
    pub exists_count: Option<u32>,
    pub server_unseen: Option<u32>,
    pub lowest_uid: Option<u32>,
    pub highest_uid: Option<u32>,
    pub backfill_done: bool,
    pub last_new_check: Option<i64>,
    pub last_flag_sweep: Option<i64>,
    pub last_full_sweep: Option<i64>,
}

/// Folders that 163 sorts mail into on its own, besides its junk folder.
const AUTO_SORTED: &[&str] = &["广告邮件", "订阅邮件"];

impl Mailbox {
    /// Returns whether this is the junk folder or a folder the server files
    /// mail into on its own, where mail meant for the inbox can end up.
    pub fn junk_like(&self) -> bool {
        self.role == Some(Role::Junk) || AUTO_SORTED.contains(&self.name.as_str())
    }
}

/// State reported by SELECT or EXAMINE.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectState {
    pub uidvalidity: u32,
    pub uidnext: Option<u32>,
    pub highestmodseq: Option<u64>,
    pub exists: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Validity {
    /// The first SELECT of this mailbox.
    First,
    Unchanged,
    /// The server rebuilt the mailbox, so every known UID is now meaningless.
    /// Locations and cursors were dropped. Messages stay and get their
    /// locations back by key when the rescan finds them.
    Changed {
        old: u32,
    },
}

/// Sync cursor moves, applied in the same transaction as the data that
/// justifies them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CursorUpdate {
    pub lowest_uid: Option<u32>,
    pub highest_uid: Option<u32>,
    pub backfill_done: bool,
}

const COLUMNS: &str = "id, account_id, path_wire, name, delimiter, role, selectable, uidvalidity, uidnext,
    highestmodseq, exists_count, server_unseen, lowest_uid, highest_uid, backfill_done,
    last_new_check, last_flag_sweep, last_full_sweep";

fn from_row(r: &Row<'_>) -> rusqlite::Result<Mailbox> {
    Ok(Mailbox {
        id: r.get(0)?,
        account_id: r.get(1)?,
        path_wire: r.get(2)?,
        name: r.get(3)?,
        delimiter: r.get(4)?,
        role: r.get::<_, Option<String>>(5)?.as_deref().and_then(Role::parse),
        selectable: r.get(6)?,
        uidvalidity: r.get(7)?,
        uidnext: r.get(8)?,
        highestmodseq: r.get::<_, Option<i64>>(9)?.map(|v| v as u64),
        exists_count: r.get(10)?,
        server_unseen: r.get(11)?,
        lowest_uid: r.get(12)?,
        highest_uid: r.get(13)?,
        backfill_done: r.get(14)?,
        last_new_check: r.get(15)?,
        last_flag_sweep: r.get(16)?,
        last_full_sweep: r.get(17)?,
    })
}

/// The sync pass whose timestamp is recorded on the mailbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pass {
    NewCheck,
    FlagSweep,
    FullSweep,
}

impl Store {
    /// Records the result of a complete LIST. Mailboxes that are no longer
    /// listed are marked gone and lose their locations.
    pub fn sync_mailbox_list(&mut self, account: AccountId, listed: &[ListedMailbox]) -> Result<Vec<Mailbox>> {
        let tx = self.conn.transaction()?;
        tx.execute("UPDATE mailbox SET gone = 1 WHERE account_id = ?1", [account])?;
        for m in listed {
            tx.execute(
                "INSERT INTO mailbox (account_id, path_wire, name, delimiter, role, attrs, selectable, gone)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0)
                 ON CONFLICT (account_id, path_wire) DO UPDATE SET
                     name = excluded.name, delimiter = excluded.delimiter, role = excluded.role,
                     attrs = excluded.attrs, selectable = excluded.selectable, gone = 0",
                params![
                    account,
                    m.path_wire,
                    m.name,
                    m.delimiter,
                    m.role.map(Role::as_str),
                    m.attrs.join(" "),
                    m.selectable
                ],
            )?;
        }
        let gone: Vec<MailboxId> = {
            let mut stmt = tx.prepare("SELECT id FROM mailbox WHERE account_id = ?1 AND gone = 1")?;
            stmt.query_map([account], |r| r.get(0))?.collect::<Result<_, _>>()?
        };
        for id in gone {
            ops::cancel_mailbox_ops(&tx, id, None)?;
            drop_locations(&tx, id, None)?;
            tx.execute(
                "UPDATE mailbox SET uidvalidity = NULL, uidnext = NULL, highestmodseq = NULL, lowest_uid = NULL,
                     highest_uid = NULL, backfill_done = 0 WHERE id = ?1",
                [id],
            )?;
        }
        tx.commit()?;
        self.mailboxes(account)
    }

    /// Applies a server-side rename of a mailbox. The mailbox and its
    /// subfolders keep their rows, and with them their mail, under the new
    /// path. `renamed` returns a path's new wire form and decoded name.
    pub fn rename_mailbox(
        &mut self,
        mailbox: MailboxId,
        renamed: impl Fn(&str, &str) -> Option<(String, String)>,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        let account: AccountId =
            tx.query_row("SELECT account_id FROM mailbox WHERE id = ?1", [mailbox], |r| r.get(0))?;
        let all: Vec<(MailboxId, String, String)> = {
            let mut stmt = tx.prepare("SELECT id, path_wire, name FROM mailbox WHERE account_id = ?1")?;
            stmt.query_map([account], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?
        };
        for (id, wire, name) in &all {
            let Some((new_wire, new_name)) = renamed(wire, name) else { continue };
            // Delete a row left over from a folder that once had the new name.
            tx.execute(
                "DELETE FROM mailbox WHERE account_id = ?1 AND path_wire = ?2 AND id != ?3 AND gone = 1",
                params![account, new_wire, id],
            )?;
            tx.execute("UPDATE mailbox SET path_wire = ?2, name = ?3 WHERE id = ?1", params![id, new_wire, new_name])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Returns the account's current mailboxes, in the server's path order.
    pub fn mailboxes(&self, account: AccountId) -> Result<Vec<Mailbox>> {
        let mut stmt = self
            .conn
            .prepare(&format!("SELECT {COLUMNS} FROM mailbox WHERE account_id = ?1 AND gone = 0 ORDER BY id"))?;
        Ok(stmt.query_map([account], from_row)?.collect::<Result<_, _>>()?)
    }

    pub fn mailbox(&self, id: MailboxId) -> Result<Mailbox> {
        self.conn
            .query_row(&format!("SELECT {COLUMNS} FROM mailbox WHERE id = ?1"), [id], from_row)
            .optional()?
            .ok_or(crate::Error::NotFound("mailbox"))
    }

    /// Returns the mailbox with `role`, or the first one listed if several
    /// claim it.
    pub fn mailbox_by_role(&self, account: AccountId, role: Role) -> Result<Option<Mailbox>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {COLUMNS} FROM mailbox WHERE account_id = ?1 AND role = ?2 AND gone = 0 ORDER BY id LIMIT 1"
                ),
                params![account, role.as_str()],
                from_row,
            )
            .optional()?)
    }

    /// Records a SELECT/EXAMINE. This is the only writer of UIDVALIDITY,
    /// UIDNEXT and HIGHESTMODSEQ.
    pub fn record_select(&mut self, mailbox: MailboxId, s: &SelectState) -> Result<Validity> {
        let tx = self.conn.transaction()?;
        let old: Option<u32> =
            tx.query_row("SELECT uidvalidity FROM mailbox WHERE id = ?1", [mailbox], |r| r.get(0))?;
        let validity = match old {
            None => Validity::First,
            Some(v) if v == s.uidvalidity => Validity::Unchanged,
            Some(v) => Validity::Changed { old: v },
        };
        if let Validity::Changed { old } = validity {
            ops::cancel_mailbox_ops(&tx, mailbox, Some(old))?;
            drop_locations(&tx, mailbox, Some(s.uidvalidity))?;
            tx.execute(
                "UPDATE mailbox SET lowest_uid = NULL, highest_uid = NULL, backfill_done = 0,
                     last_flag_sweep = NULL, last_full_sweep = NULL WHERE id = ?1",
                [mailbox],
            )?;
        }
        tx.execute(
            "UPDATE mailbox SET uidvalidity = ?2, uidnext = ?3, highestmodseq = ?4, exists_count = ?5 WHERE id = ?1",
            params![mailbox, s.uidvalidity, s.uidnext, s.highestmodseq.map(|v| v as i64), s.exists],
        )?;
        tx.commit()?;
        Ok(validity)
    }

    /// Records a STATUS. It never touches the SELECT watermarks.
    pub fn record_status(&self, mailbox: MailboxId, unseen: Option<u32>) -> Result<()> {
        self.conn.execute("UPDATE mailbox SET server_unseen = ?2 WHERE id = ?1", params![mailbox, unseen])?;
        Ok(())
    }

    pub fn stamp_pass(&self, mailbox: MailboxId, pass: Pass, at: i64) -> Result<()> {
        let column = match pass {
            Pass::NewCheck => "last_new_check",
            Pass::FlagSweep => "last_flag_sweep",
            Pass::FullSweep => "last_full_sweep",
        };
        self.conn.execute(&format!("UPDATE mailbox SET {column} = ?2 WHERE id = ?1"), params![mailbox, at])?;
        Ok(())
    }
}

pub(crate) fn apply_cursor(tx: &Transaction<'_>, mailbox: MailboxId, c: &CursorUpdate) -> Result<()> {
    if let Some(low) = c.lowest_uid {
        tx.execute(
            "UPDATE mailbox SET lowest_uid = min(coalesce(lowest_uid, ?2), ?2) WHERE id = ?1",
            params![mailbox, low],
        )?;
    }
    if let Some(high) = c.highest_uid {
        tx.execute(
            "UPDATE mailbox SET highest_uid = max(coalesce(highest_uid, ?2), ?2) WHERE id = ?1",
            params![mailbox, high],
        )?;
    }
    if c.backfill_done {
        tx.execute("UPDATE mailbox SET backfill_done = 1 WHERE id = ?1", [mailbox])?;
    }
    Ok(())
}

/// Drops a mailbox's locations, all of them or those not in `keep_validity`,
/// and marks messages left without any location as orphans.
fn drop_locations(tx: &Transaction<'_>, mailbox: MailboxId, keep_validity: Option<u32>) -> Result<()> {
    let messages: Vec<i64> = {
        let mut stmt = tx.prepare(
            "SELECT DISTINCT message_id FROM location WHERE mailbox_id = ?1 AND (?2 IS NULL OR uidvalidity != ?2)",
        )?;
        stmt.query_map(params![mailbox, keep_validity], |r| r.get(0))?.collect::<Result<_, _>>()?
    };
    tx.execute(
        "DELETE FROM location WHERE mailbox_id = ?1 AND (?2 IS NULL OR uidvalidity != ?2)",
        params![mailbox, keep_validity],
    )?;
    crate::message::mark_orphans(tx, &messages, now())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{fixture, item};
    use crate::{Flags, Store};

    pub(crate) fn listed(path: &str, role: Option<Role>) -> ListedMailbox {
        ListedMailbox {
            path_wire: path.into(),
            name: path.into(),
            delimiter: Some("/".into()),
            role,
            attrs: vec![],
            selectable: true,
        }
    }

    fn select(store: &mut Store, mailbox: MailboxId, uidvalidity: u32) -> Validity {
        store
            .record_select(mailbox, &SelectState { uidvalidity, uidnext: None, highestmodseq: None, exists: 0 })
            .unwrap()
    }

    #[test]
    fn list_upserts_and_marks_missing_mailboxes_gone() {
        let mut f = fixture();
        let first =
            f.store.sync_mailbox_list(f.account, &[listed("INBOX", Some(Role::Inbox)), listed("Old", None)]).unwrap();
        let inbox = first[0].id;
        let second = f.store.sync_mailbox_list(f.account, &[listed("INBOX", Some(Role::Inbox))]).unwrap();
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].id, inbox, "a mailbox keeps its id across LISTs");
        let back =
            f.store.sync_mailbox_list(f.account, &[listed("INBOX", Some(Role::Inbox)), listed("Old", None)]).unwrap();
        assert_eq!(back[1].id, first[1].id, "a mailbox that comes back keeps its id");
        assert_eq!(f.store.mailbox_by_role(f.account, Role::Inbox).unwrap().unwrap().id, inbox);
    }

    #[test]
    fn uidvalidity_change_drops_locations_but_keeps_messages() {
        let mut f = fixture();
        let inbox = f.store.sync_mailbox_list(f.account, &[listed("INBOX", Some(Role::Inbox))]).unwrap()[0].id;
        assert_eq!(select(&mut f.store, inbox, 7), Validity::First);
        f.store
            .ingest(inbox, 7, &[item(1, Flags::SEEN)], CursorUpdate { highest_uid: Some(1), ..Default::default() })
            .unwrap();
        assert_eq!(select(&mut f.store, inbox, 7), Validity::Unchanged);
        assert_eq!(select(&mut f.store, inbox, 8), Validity::Changed { old: 7 });

        let mb = f.store.mailbox(inbox).unwrap();
        assert_eq!((mb.uidvalidity, mb.highest_uid, mb.lowest_uid), (Some(8), None, None));
        assert!(f.store.list(inbox, 0, 10).unwrap().is_empty());
        // The same message under its new UID gets its old row back.
        let again = f.store.ingest(inbox, 8, &[item(1, Flags::SEEN)], CursorUpdate::default()).unwrap();
        assert!(!again[0].new_message);
    }

    #[test]
    fn status_does_not_touch_uidvalidity() {
        let mut f = fixture();
        let inbox = f.store.sync_mailbox_list(f.account, &[listed("INBOX", Some(Role::Inbox))]).unwrap()[0].id;
        select(&mut f.store, inbox, 3);
        f.store.record_status(inbox, Some(5)).unwrap();
        let mb = f.store.mailbox(inbox).unwrap();
        assert_eq!((mb.uidvalidity, mb.server_unseen), (Some(3), Some(5)));
    }
}
