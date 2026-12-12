//! yoji's local store: SQLite in WAL mode, with raw messages stored as files
//! next to it.
//!
//! A message and its locations are kept apart: one message can sit in
//! several mailboxes, each location with its own UID and flags. User actions go
//! into a persistent operation queue first, and what the UI shows is the
//! server state with the queued operations applied on top, so that a sync
//! never overwrites something the user just did.
//!
//! The API is synchronous. One [`Store`] should do all the writing. Readers
//! can open their own on the same directory.

mod contacts;
mod dav;
mod drafts;
mod invites;
mod keys;
mod mailbox;
mod message;
mod ops;
mod query;
mod receipts;
mod schema;
mod search;
mod senders;
mod vault;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};

pub use contacts::{Imported, Person, PersonId};
pub use dav::{Applied, BookId, DavBook, DavGroup, DavServer, DavServerId, Dirty};
pub use drafts::{
    AccountSettings, Contact, Draft, DraftAttachment, DraftEdit, DraftId, DraftKind, DueSend, Identity, NewDraft,
    OutboxRow, Outgoing, SentCopy,
};
pub use invites::InviteAnswer;
pub use keys::CryptoKey;
pub use mailbox::{CursorUpdate, ListedMailbox, Mailbox, Pass, Role, SelectState, Validity};
pub use message::{Addr, FlagChange, Header, IngestItem, Ingested, KnownUid, Reconciled, ServerFlags};
pub use ops::{Op, OpKind, OpOutcome, Undone};
pub use query::{
    Counts, Decoded, ListRow, MessageDetail, Sort, SortBy, ThreadRow, UNIFIED_INBOX, UNIFIED_SENT, UNREAD_INBOX,
};
pub use search::IndexJob;
pub use vault::{Converted, Key, RawFiles, encrypted};

pub type AccountId = i64;
pub type MailboxId = i64;
pub type MessageId = i64;
pub type LocationId = i64;
pub type OpId = i64;
pub type ActionId = i64;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("database: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("raw message file: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0} not found")]
    NotFound(&'static str),
    #[error("{0}")]
    Invalid(String),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// IMAP system flags and the keywords yoji sets, as a bit set. Other
/// keywords are stored as text alongside it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct Flags(pub u32);

impl Flags {
    pub const NONE: Flags = Flags(0);
    pub const SEEN: Flags = Flags(1);
    pub const ANSWERED: Flags = Flags(1 << 1);
    pub const FLAGGED: Flags = Flags(1 << 2);
    pub const DELETED: Flags = Flags(1 << 3);
    pub const DRAFT: Flags = Flags(1 << 4);
    /// `$MDNSent` (RFC 3503): the requested read receipt was sent or refused
    /// by some client. It is a keyword, so a folder that stores no keywords
    /// cannot have it.
    pub const MDN_SENT: Flags = Flags(1 << 5);
    /// The flags above that are keywords.
    pub const KEYWORDS: Flags = Flags::MDN_SENT;

    pub fn contains(self, other: Flags) -> bool {
        self.0 & other.0 == other.0
    }

    pub fn union(self, other: Flags) -> Flags {
        Flags(self.0 | other.0)
    }

    pub fn difference(self, other: Flags) -> Flags {
        Flags(self.0 & !other.0)
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Returns the flag for a name such as `\Seen`, ignoring case.
    pub fn from_imap(name: &str) -> Option<Flags> {
        Some(match name.to_ascii_lowercase().as_str() {
            "\\seen" => Flags::SEEN,
            "\\answered" => Flags::ANSWERED,
            "\\flagged" => Flags::FLAGGED,
            "\\deleted" => Flags::DELETED,
            "\\draft" => Flags::DRAFT,
            "$mdnsent" => Flags::MDN_SENT,
            _ => return None,
        })
    }

    pub fn imap_names(self) -> Vec<&'static str> {
        [
            (Flags::SEEN, "\\Seen"),
            (Flags::ANSWERED, "\\Answered"),
            (Flags::FLAGGED, "\\Flagged"),
            (Flags::DELETED, "\\Deleted"),
            (Flags::DRAFT, "\\Draft"),
            (Flags::MDN_SENT, "$MDNSent"),
        ]
        .into_iter()
        .filter(|(f, _)| self.contains(*f))
        .map(|(_, n)| n)
        .collect()
    }
}

/// How a connection to a server is secured.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Security {
    /// TLS from the start (IMAP 993, SMTP 465).
    #[default]
    Tls,
    /// Plain text first, then STARTTLS (Proton Bridge, SMTP 587).
    StartTls,
}

impl Security {
    pub fn as_str(self) -> &'static str {
        match self {
            Security::Tls => "tls",
            Security::StartTls => "starttls",
        }
    }

    fn parse(s: &str) -> Security {
        if s == "starttls" { Security::StartTls } else { Security::Tls }
    }
}

/// How an account logs in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Auth {
    /// A password or app password, kept in the credential store.
    #[default]
    Password,
    /// OAuth 2 with Google. The refresh token is kept in the credential store.
    Google,
    /// OAuth 2 with Microsoft.
    Microsoft,
}

impl Auth {
    pub fn as_str(self) -> &'static str {
        match self {
            Auth::Password => "password",
            Auth::Google => "google",
            Auth::Microsoft => "microsoft",
        }
    }

    fn parse(s: &str) -> Auth {
        match s {
            "google" => Auth::Google,
            "microsoft" => Auth::Microsoft,
            _ => Auth::Password,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAccount {
    pub email: String,
    pub display_name: String,
    pub imap_host: String,
    pub imap_port: u16,
    pub imap_security: Security,
    pub smtp_host: Option<String>,
    pub smtp_port: Option<u16>,
    pub smtp_security: Security,
    pub username: String,
    pub auth: Auth,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Account {
    pub id: AccountId,
    pub email: String,
    pub display_name: String,
    pub imap_host: String,
    pub imap_port: u16,
    pub imap_security: Security,
    pub smtp_host: Option<String>,
    pub smtp_port: Option<u16>,
    pub smtp_security: Security,
    pub username: String,
    pub auth: Auth,
}

pub struct Store {
    conn: Connection,
    raw_dir: PathBuf,
    /// The database file, or `None` for an in-memory store.
    db_path: Option<PathBuf>,
    /// The key that encrypts the database and new raw files.
    key: Option<vault::Key>,
    /// The key that existing raw files may still be encrypted under: the
    /// current key, or the previous one after the store was decrypted.
    file_key: Option<vault::Key>,
    seal: Option<Arc<vault::Seal>>,
    /// See [`Store::set_key_passphrase`].
    key_passphrase: Option<String>,
}

/// Seconds since the Unix epoch.
pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

impl Store {
    /// Opens (creating if needed) the store in `dir`: `yoji.db` and a `raw/`
    /// directory for message files.
    pub fn open(dir: &Path) -> Result<Store> {
        Store::open_keyed(dir, None, false)
    }

    /// Opens the store in `dir`, encrypted under `key` when `encrypted` is
    /// true. Pass the key even when it is false: raw files may still be
    /// encrypted under it from before the store was decrypted.
    pub fn open_keyed(dir: &Path, key: Option<&Key>, encrypted: bool) -> Result<Store> {
        if encrypted && key.is_none() {
            return Err(Error::Invalid("the database is encrypted, and its key is not here".into()));
        }
        std::fs::create_dir_all(dir)?;
        let path = dir.join("yoji.db");
        let mut conn = prepare(vault::connect(&path, key.filter(|_| encrypted))?, true)?;
        migrate(&mut conn)?;
        Ok(Store {
            conn,
            raw_dir: dir.join("raw"),
            db_path: Some(path),
            key: key.filter(|_| encrypted).cloned(),
            file_key: key.cloned(),
            seal: key.map(|k| Arc::new(vault::Seal::new(k))),
            key_passphrase: None,
        })
    }

    /// Opens the store the app created in `dir` as it is: nothing is created
    /// or migrated. A second program (yoji-cli) must not change the schema
    /// under an app built from other sources. `key` and `encrypted` are as
    /// for [`Store::open_keyed`].
    pub fn open_existing(dir: &Path, key: Option<&Key>, encrypted: bool) -> Result<Store> {
        if encrypted && key.is_none() {
            return Err(Error::Invalid("the database is encrypted, and its key is not here".into()));
        }
        let path = dir.join("yoji.db");
        if !path.is_file() {
            return Err(Error::NotFound("yoji.db"));
        }
        let conn = prepare(vault::connect(&path, key.filter(|_| encrypted))?, true)?;
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if usize::try_from(version).ok() != Some(schema::MIGRATIONS.len()) {
            return Err(Error::Invalid(format!(
                "the database is at schema {version} and this build knows {}. Use the yoji-cli built with the app",
                schema::MIGRATIONS.len()
            )));
        }
        Ok(Store {
            conn,
            raw_dir: dir.join("raw"),
            db_path: Some(path),
            key: key.filter(|_| encrypted).cloned(),
            file_key: key.cloned(),
            seal: key.map(|k| Arc::new(vault::Seal::new(k))),
            key_passphrase: None,
        })
    }

    pub fn add_account(&self, a: &NewAccount) -> Result<AccountId> {
        self.conn.execute(
            "INSERT INTO account (email, display_name, imap_host, imap_port, imap_security, smtp_host, smtp_port,
                 smtp_security, username, auth, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                a.email,
                a.display_name,
                a.imap_host,
                a.imap_port,
                a.imap_security.as_str(),
                a.smtp_host,
                a.smtp_port,
                a.smtp_security.as_str(),
                a.username,
                a.auth.as_str(),
                now()
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn accounts(&self) -> Result<Vec<Account>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, email, display_name, imap_host, imap_port, imap_security, smtp_host, smtp_port, smtp_security,
                 username, auth FROM account ORDER BY id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Account {
                id: r.get(0)?,
                email: r.get(1)?,
                display_name: r.get(2)?,
                imap_host: r.get(3)?,
                imap_port: r.get(4)?,
                imap_security: Security::parse(&r.get::<_, String>(5)?),
                smtp_host: r.get(6)?,
                smtp_port: r.get(7)?,
                smtp_security: Security::parse(&r.get::<_, String>(8)?),
                username: r.get(9)?,
                auth: Auth::parse(&r.get::<_, String>(10)?),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Removes an account and everything yoji stores for it: its mail, raw
    /// files, drafts and queued operations. The server is not touched.
    pub fn remove_account(&mut self, id: AccountId) -> Result<()> {
        let tx = self.conn.transaction()?;
        // The index is contentless, so its rows are deleted explicitly.
        tx.execute("DELETE FROM search WHERE rowid IN (SELECT id FROM message WHERE account_id = ?1)", [id])?;
        if tx.execute("DELETE FROM account WHERE id = ?1", [id])? == 0 {
            return Err(Error::NotFound("account"));
        }
        // Drop actions whose operations all went with the account. Undo would
        // find nothing in them.
        tx.execute("DELETE FROM action WHERE NOT EXISTS (SELECT 1 FROM pending_op WHERE action_id = action.id)", [])?;
        tx.commit()?;
        match std::fs::remove_dir_all(self.raw_dir.join(id.to_string())) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    pub fn account_by_email(&self, email: &str) -> Result<Option<AccountId>> {
        Ok(self.conn.query_row("SELECT id FROM account WHERE email = ?1", [email], |r| r.get(0)).optional()?)
    }

    /// Returns the path of a message's raw file, whether or not it exists.
    fn raw_path(&self, account: AccountId, key: &[u8]) -> PathBuf {
        let hex: String = key.iter().map(|b| format!("{b:02x}")).collect();
        let shard = hex.get(..2).unwrap_or("00");
        self.raw_dir.join(account.to_string()).join(shard).join(format!("{hex}.eml"))
    }
}

/// Prepares a connection for the store: WAL (for a file), foreign keys, and
/// the functions its queries use.
fn prepare(conn: Connection, file: bool) -> Result<Connection> {
    if file {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
    }
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    // Sort key for subjects in lists: "Re: 回复：x" sorts with "x".
    conn.create_scalar_function(
        "sort_subject",
        1,
        rusqlite::functions::FunctionFlags::SQLITE_UTF8 | rusqlite::functions::FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| Ok(ctx.get::<Option<String>>(0)?.map(|s| yoji_compose::reply::strip_prefixes(&s).to_owned())),
    )?;
    Ok(conn)
}

fn migrate(conn: &mut Connection) -> Result<()> {
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    let version = usize::try_from(version).unwrap_or(usize::MAX);
    if version > schema::MIGRATIONS.len() {
        return Err(Error::Invalid(format!(
            "the database is from a newer yoji (schema {version}, this build knows {})",
            schema::MIGRATIONS.len()
        )));
    }
    for (i, sql) in schema::MIGRATIONS.iter().enumerate().skip(version) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", (i + 1) as i64)?;
        tx.commit()?;
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod testutil {
    use super::*;

    pub struct Fixture {
        pub store: Store,
        pub account: AccountId,
        _dir: tempfile::TempDir,
    }

    pub fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let account = store
            .add_account(&NewAccount {
                email: "me@163.com".into(),
                display_name: "Me".into(),
                imap_host: "imap.163.com".into(),
                imap_port: 993,
                imap_security: Security::Tls,
                smtp_host: Some("smtp.163.com".into()),
                smtp_port: Some(465),
                smtp_security: Security::Tls,
                username: "me@163.com".into(),
                auth: Auth::Password,
            })
            .unwrap();
        Fixture { store, account, _dir: dir }
    }

    pub fn header(n: u32) -> Header {
        Header {
            key: format!("key-{n}").into_bytes(),
            msgid: Some(format!("m{n}@example.com")),
            references: vec![],
            date: Some(1_700_000_000 + i64::from(n)),
            from_name: Some(format!("Sender {n}")),
            from_addr: Some(format!("s{n}@example.com")),
            to: vec![],
            cc: vec![],
            subject: Some(format!("subject {n}")),
            raw_headers: format!("Subject: subject {n}\r\n").into_bytes(),
        }
    }

    pub fn item(uid: u32, flags: Flags) -> IngestItem {
        IngestItem {
            uid,
            flags,
            keywords: vec![],
            internal_date: None,
            size: Some(1000),
            has_attachments: false,
            header: header(uid),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrations_apply_once_and_reopen() {
        let dir = tempfile::tempdir().unwrap();
        Store::open(dir.path()).unwrap();
        let store = Store::open(dir.path()).unwrap();
        let version: i64 = store.conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(version as usize, schema::MIGRATIONS.len());
    }

    #[test]
    fn open_existing_neither_creates_nor_migrates() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(Store::open_existing(dir.path(), None, false), Err(Error::NotFound(_))));
        assert!(!dir.path().join("yoji.db").exists(), "nothing created");
        let known = schema::MIGRATIONS.len() as i64;
        let store = Store::open(dir.path()).unwrap();
        store.conn.pragma_update(None, "user_version", known - 1).unwrap();
        drop(store);
        assert!(matches!(Store::open_existing(dir.path(), None, false), Err(Error::Invalid(_))));
        let conn = Connection::open(dir.path().join("yoji.db")).unwrap();
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(version, known - 1, "left at its schema");
        conn.pragma_update(None, "user_version", known).unwrap();
        drop(conn);
        Store::open_existing(dir.path(), None, false).unwrap().accounts().unwrap();
    }

    #[test]
    fn stores_account_auth() {
        let f = testutil::fixture();
        let gmail = NewAccount {
            email: "me@gmail.com".into(),
            display_name: "me".into(),
            imap_host: "imap.gmail.com".into(),
            imap_port: 993,
            imap_security: Security::Tls,
            smtp_host: Some("smtp.gmail.com".into()),
            smtp_port: Some(587),
            smtp_security: Security::StartTls,
            username: "me@gmail.com".into(),
            auth: Auth::Google,
        };
        f.store.add_account(&gmail).unwrap();
        let auth: Vec<Auth> = f.store.accounts().unwrap().iter().map(|a| a.auth).collect();
        assert_eq!(auth, [Auth::Password, Auth::Google]);
        assert_eq!(serde_json::to_value(Auth::Microsoft).unwrap(), "microsoft");
    }

    #[test]
    fn flags_round_trip_imap_names() {
        let f = Flags::SEEN.union(Flags::FLAGGED);
        assert_eq!(f.imap_names(), ["\\Seen", "\\Flagged"]);
        assert_eq!(Flags::from_imap("\\SEEN"), Some(Flags::SEEN));
        assert_eq!(Flags::from_imap("$Junk"), None);
        assert_eq!(Flags::from_imap("$mdnsent"), Some(Flags::MDN_SENT));
        assert_eq!(Flags::MDN_SENT.imap_names(), ["$MDNSent"]);
        assert_eq!(f.difference(Flags::SEEN), Flags::FLAGGED);
    }
}
