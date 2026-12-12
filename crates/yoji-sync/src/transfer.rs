//! Mail import from files. Each message is stored and queued for appending
//! to a folder, where it shows immediately. The account's task uploads it
//! to the server.

use yoji_store::{AccountId, Flags, MailboxId};

use crate::Db;
use crate::convert;

/// Imports `messages` (raw, as in an .eml file) into `mailbox`, marked as
/// read. Returns the account to wake and the number of messages imported.
pub fn import(db: &Db, mailbox: MailboxId, messages: Vec<Vec<u8>>) -> Result<(AccountId, usize), String> {
    let mut store = db.lock().unwrap_or_else(|e| e.into_inner());
    let account = store.mailbox(mailbox).map_err(|e| e.to_string())?.account_id;
    let mut n = 0;
    for raw in messages {
        let raw = yoji_compose::crlf_bytes(&raw);
        if raw.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        store
            .queue_append(account, mailbox, &convert::outgoing(raw), Flags::SEEN, "导入邮件")
            .map_err(|e| e.to_string())?;
        n += 1;
    }
    Ok((account, n))
}
