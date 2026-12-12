//! The user's answers to meeting invitations, keyed by account and event
//! UID, so the invitation card in the reader can show them.

use rusqlite::{OptionalExtension, params};

use crate::{AccountId, Result, Store, now};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct InviteAnswer {
    /// ACCEPTED, TENTATIVE or DECLINED.
    pub partstat: String,
    /// SEQUENCE of the invitation that was answered. A later one means the
    /// event has changed.
    pub sequence: i64,
    pub at: i64,
}

impl Store {
    pub fn record_invite_answer(&self, account: AccountId, uid: &str, partstat: &str, sequence: i64) -> Result<()> {
        self.conn.execute(
            "INSERT INTO invite_answer (account_id, uid, partstat, sequence, at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (account_id, uid) DO UPDATE SET partstat = ?3, sequence = ?4, at = ?5",
            params![account, uid, partstat, sequence, now()],
        )?;
        Ok(())
    }

    pub fn invite_answer(&self, account: AccountId, uid: &str) -> Result<Option<InviteAnswer>> {
        Ok(self
            .conn
            .query_row(
                "SELECT partstat, sequence, at FROM invite_answer WHERE account_id = ?1 AND uid = ?2",
                params![account, uid],
                |r| Ok(InviteAnswer { partstat: r.get(0)?, sequence: r.get(1)?, at: r.get(2)? }),
            )
            .optional()?)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn last_answer_wins() {
        let f = crate::testutil::fixture();
        let (s, a) = (&f.store, f.account);
        assert_eq!(s.invite_answer(a, "u1").unwrap(), None);
        s.record_invite_answer(a, "u1", "ACCEPTED", 0).unwrap();
        s.record_invite_answer(a, "u1", "DECLINED", 2).unwrap();
        let got = s.invite_answer(a, "u1").unwrap().unwrap();
        assert_eq!((got.partstat.as_str(), got.sequence), ("DECLINED", 2));
    }
}
