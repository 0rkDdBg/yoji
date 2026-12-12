//! Requested read receipts that the user sent or refused, keyed by the
//! message's Message-ID so the reader asks only once.

use rusqlite::{OptionalExtension, params};

use crate::ops::OpKind;
use crate::{Flags, LocationId, MessageId, Result, Store, now};

impl Store {
    /// Records that the receipt for `msgid` was sent (`true`) or refused.
    pub fn record_receipt(&self, msgid: &str, sent: bool) -> Result<()> {
        self.conn.execute(
            "INSERT INTO receipt (msgid, sent, at) VALUES (?1, ?2, ?3)
             ON CONFLICT (msgid) DO UPDATE SET sent = ?2, at = ?3",
            params![msgid, sent, now()],
        )?;
        Ok(())
    }

    /// Returns whether the receipt for `msgid` was sent, or `None` if it has
    /// not been answered.
    pub fn receipt(&self, msgid: &str) -> Result<Option<bool>> {
        Ok(self.conn.query_row("SELECT sent FROM receipt WHERE msgid = ?1", [msgid], |r| r.get(0)).optional()?)
    }

    /// Records that the receipt requested by `message` (Message-ID `msgid`)
    /// was sent or refused, and queues `$MDNSent` for its copies on the
    /// server so that other clients do not ask either (RFC 3503). The
    /// operation is yoji's own, so undo skips it. `label` names it if it
    /// fails.
    pub fn answer_receipt(&mut self, message: MessageId, msgid: &str, sent: bool, label: &str) -> Result<()> {
        self.record_receipt(msgid, sent)?;
        let copies: Vec<LocationId> = {
            let mut stmt = self.conn.prepare(
                "SELECT id FROM location WHERE message_id = ?1 AND flags & ?2 = 0 AND hidden = 0
                 AND tombstone_at IS NULL ORDER BY id",
            )?;
            stmt.query_map(params![message, Flags::MDN_SENT.0], |r| r.get(0))?.collect::<Result<_, _>>()?
        };
        let mark = OpKind::Flags { add: Flags::MDN_SENT, remove: Flags::NONE };
        self.enqueue_quiet(label, &[(mark, copies)])?;
        Ok(())
    }

    /// Returns whether a copy of the message has `$MDNSent`, meaning its
    /// receipt was answered here or by another client. Copies synced before
    /// yoji knew the keyword have it among the other keywords.
    pub fn mdn_sent(&self, message: MessageId) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM location WHERE message_id = ?1
                 AND (flags & ?2 != 0 OR ' ' || keywords || ' ' LIKE '% $mdnsent %'))",
            params![message, Flags::MDN_SENT.0],
            |r| r.get(0),
        )?)
    }
}

#[cfg(test)]
mod tests {
    use crate::mailbox::{CursorUpdate, ListedMailbox, Role, SelectState};
    use crate::ops::OpOutcome;
    use crate::testutil::{fixture, item};
    use crate::{Flags, now};

    #[test]
    fn asked_once() {
        let f = fixture();
        assert_eq!(f.store.receipt("m1@x").unwrap(), None);
        f.store.record_receipt("m1@x", false).unwrap();
        assert_eq!(f.store.receipt("m1@x").unwrap(), Some(false));
        f.store.record_receipt("m1@x", true).unwrap();
        assert_eq!(f.store.receipt("m1@x").unwrap(), Some(true));
    }

    #[test]
    fn answer_marks_server_copies() {
        let mut f = fixture();
        let listed = ListedMailbox {
            path_wire: "INBOX".into(),
            name: "INBOX".into(),
            delimiter: Some("/".into()),
            role: Some(Role::Inbox),
            attrs: vec![],
            selectable: true,
        };
        let inbox = f.store.sync_mailbox_list(f.account, &[listed]).unwrap()[0].id;
        let state = SelectState { uidvalidity: 1, uidnext: None, highestmodseq: None, exists: 0 };
        f.store.record_select(inbox, &state).unwrap();
        let mut old = item(2, Flags::SEEN);
        old.keywords = vec!["$MDNSent".into()];
        let got = f.store.ingest(inbox, 1, &[item(1, Flags::SEEN), old], CursorUpdate::default()).unwrap();
        let (asks, answered) = (got[0].message_id, got[1].message_id);
        // Another client answered it before yoji knew the keyword.
        assert!(f.store.mdn_sent(answered).unwrap());
        assert!(!f.store.mdn_sent(asks).unwrap());

        f.store.answer_receipt(asks, "m1@example.com", false, "receipt").unwrap();
        assert_eq!(f.store.receipt("m1@example.com").unwrap(), Some(false));
        assert!(f.store.mdn_sent(asks).unwrap());
        let op = f.store.next_op(f.account, now()).unwrap().unwrap();
        assert_eq!(op.uids, [1]);
        f.store.start_op(op.id).unwrap();
        f.store.finish_op(op.id, &OpOutcome::Flags).unwrap();
        assert!(f.store.mdn_sent(asks).unwrap());
        // Undo covers only the user's own actions.
        assert!(f.store.undo_last().unwrap().is_none());
    }
}
