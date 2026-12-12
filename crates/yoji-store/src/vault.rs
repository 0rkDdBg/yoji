//! Encryption of what the store keeps on disk: the database with SQLCipher
//! where the build has it (macOS), and the raw message files with
//! AES-256-GCM. Both use one key, which the app keeps in the system's
//! credential store.
//!
//! Turning encryption on or off rewrites the database in one go. The raw
//! files follow in the background ([`RawFiles::convert`]). Until then some
//! are in one form and some in the other, and reading accepts either.

use std::borrow::Cow;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::hkdf;
use ring::rand::{SecureRandom, SystemRandom};
use rusqlite::Connection;

use crate::{Error, Result, Store};

/// Magic bytes at the start of an encrypted raw file.
const MAGIC: &[u8; 8] = b"YOJIENC1";

/// Header at the start of an unencrypted database.
const SQLITE: &[u8; 16] = b"SQLite format 3\0";

/// The encryption key: 32 random bytes.
#[derive(Clone, PartialEq, Eq)]
pub struct Key([u8; 32]);

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Key(…)")
    }
}

impl Key {
    pub fn generate() -> Result<Key> {
        let mut k = [0u8; 32];
        SystemRandom::new().fill(&mut k).map_err(|_| Error::Invalid("no random numbers to make a key with".into()))?;
        Ok(Key(k))
    }

    pub fn to_hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }

    pub fn from_hex(text: &str) -> Option<Key> {
        let text = text.trim();
        if text.len() != 64 || !text.is_ascii() {
            return None;
        }
        let mut k = [0u8; 32];
        for (i, b) in k.iter_mut().enumerate() {
            *b = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok()?;
        }
        Some(Key(k))
    }

    /// Returns the key as the SQL string `x'…'`, which SQLCipher takes as a
    /// raw key rather than as a passphrase to derive one from.
    fn sql(&self) -> String {
        format!("'x''{}'''", self.to_hex())
    }
}

/// The raw files' own key, derived from the main key.
pub(crate) struct Seal(LessSafeKey);

impl Seal {
    pub(crate) fn new(key: &Key) -> Seal {
        let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, b"yoji").extract(&key.0);
        let okm = prk.expand(&[b"raw message files"], &AES_256_GCM).expect("an AES-256 key is not too long for HKDF");
        Seal(LessSafeKey::new(UnboundKey::from(okm)))
    }

    fn seal(&self, plain: &[u8]) -> Result<Vec<u8>> {
        let mut nonce = [0u8; NONCE_LEN];
        SystemRandom::new().fill(&mut nonce).map_err(|_| Error::Invalid("no random numbers".into()))?;
        let mut body = plain.to_vec();
        self.0
            .seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(MAGIC), &mut body)
            .map_err(|_| Error::Invalid("could not encrypt a message file".into()))?;
        let mut out = Vec::with_capacity(MAGIC.len() + NONCE_LEN + body.len());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&body);
        Ok(out)
    }

    fn open(&self, sealed: &[u8]) -> Result<Vec<u8>> {
        let bad = || Error::Invalid("a message file is encrypted under another key, or damaged".into());
        let rest = sealed.get(MAGIC.len()..).filter(|r| r.len() >= NONCE_LEN).ok_or_else(bad)?;
        let (nonce, body) = rest.split_at(NONCE_LEN);
        let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| bad())?;
        let mut body = body.to_vec();
        let n = self.0.open_in_place(nonce, Aad::from(MAGIC), &mut body).map_err(|_| bad())?.len();
        body.truncate(n);
        Ok(body)
    }
}

/// Returns whether the database in `dir` is encrypted: it exists and does
/// not start with the header of an unencrypted database.
pub fn encrypted(dir: &Path) -> bool {
    let mut head = [0u8; 16];
    match std::fs::File::open(dir.join("yoji.db")).and_then(|mut f| f.read_exact(&mut head)) {
        Ok(()) => &head != SQLITE,
        Err(_) => false,
    }
}

/// Opens a connection to the database at `path`, with `key` if it is
/// encrypted. A connection that cannot read it is an error rather than an
/// empty database.
pub(crate) fn connect(path: &Path, key: Option<&Key>) -> Result<Connection> {
    let conn = Connection::open(path)?;
    if let Some(key) = key {
        conn.execute_batch(&format!("PRAGMA key = {};", key.sql()))?;
    }
    if let Err(e) = conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0)) {
        return Err(match e.sqlite_error_code() {
            Some(rusqlite::ErrorCode::NotADatabase) if key.is_some() => {
                Error::Invalid("the key does not open this database".into())
            }
            Some(rusqlite::ErrorCode::NotADatabase) => Error::Invalid("the database is encrypted".into()),
            _ => e.into(),
        });
    }
    Ok(conn)
}

impl Store {
    /// Returns whether this build's SQLite can encrypt (SQLCipher).
    pub fn can_encrypt(&self) -> bool {
        self.conn.query_row("PRAGMA cipher_version", [], |r| r.get::<_, String>(0)).is_ok()
    }

    /// Returns whether the database, and with it new raw files, is
    /// encrypted.
    pub fn is_encrypted(&self) -> bool {
        self.key.is_some()
    }

    /// Rewrites the database in place, encrypted under `to` or unencrypted.
    /// Raw files written from now on follow suit. Existing ones are left to
    /// [`RawFiles::convert`]. This takes a moment per hundred megabytes,
    /// during which nothing else can access the store.
    pub fn rekey(&mut self, to: Option<&Key>) -> Result<()> {
        if self.key.as_ref() == to {
            return Ok(());
        }
        if to.is_some() && !self.can_encrypt() {
            return Err(Error::Invalid("this build cannot encrypt the database".into()));
        }
        if to.is_some_and(|to| self.file_key.as_ref().is_some_and(|files| files != to)) {
            return Err(Error::Invalid("message files are encrypted under another key".into()));
        }
        let path = self.db_path.clone().ok_or_else(|| Error::Invalid("the database is in memory".into()))?;
        let next = path.with_extension("db.rekey");
        remove(&next)?;
        if let Err(e) = self.export(&next, to) {
            let _ = remove(&next);
            return Err(e);
        }
        // Switch to the new file. The old connection is closed first, and
        // the old file's journal is removed with it.
        let old = std::mem::replace(&mut self.conn, Connection::open_in_memory()?);
        if let Err((conn, e)) = old.close() {
            self.conn = conn;
            let _ = remove(&next);
            return Err(e.into());
        }
        let swapped = remove(&path.with_extension("db-wal"))
            .and_then(|_| remove(&path.with_extension("db-shm")))
            .and_then(|_| std::fs::rename(&next, &path).map_err(Error::from));
        let key = if swapped.is_ok() { to } else { self.key.as_ref() };
        self.conn = crate::prepare(connect(&path, key)?, true)?;
        swapped?;
        self.key = to.cloned();
        if let Some(k) = to {
            self.file_key = Some(k.clone());
            self.seal = Some(Arc::new(Seal::new(k)));
        }
        Ok(())
    }

    /// Copies the database to `next`, encrypted under `to` or not, and
    /// checks that the copy opens and is complete.
    fn export(&self, next: &Path, to: Option<&Key>) -> Result<()> {
        self.conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        let version: i64 = self.conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let messages: i64 = self.conn.query_row("SELECT count(*) FROM message", [], |r| r.get(0))?;
        let name = next.to_str().ok_or_else(|| Error::Invalid("the data directory's path is not UTF-8".into()))?;
        let key = to.map_or_else(|| "''".to_owned(), Key::sql);
        self.conn.execute_batch(&format!("ATTACH DATABASE '{}' AS rekeyed KEY {key};", name.replace('\'', "''")))?;
        let copied = self
            .conn
            .query_row("SELECT sqlcipher_export('rekeyed')", [], |_| Ok(()))
            .and_then(|_| self.conn.pragma_update(Some("rekeyed"), "user_version", version));
        self.conn.execute_batch("DETACH DATABASE rekeyed;")?;
        copied?;
        let check = connect(next, to)?;
        let got: i64 = check.query_row("SELECT count(*) FROM message", [], |r| r.get(0))?;
        let got_version: i64 = check.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if got != messages || got_version != version {
            return Err(Error::Invalid(format!(
                "the rewritten database came out different ({got} messages of {messages}, schema {got_version} of {version})"
            )));
        }
        Ok(())
    }

    /// Returns a message file's bytes as written, encrypted when the store
    /// is.
    pub(crate) fn sealed<'a>(&self, raw: &'a [u8]) -> Result<Cow<'a, [u8]>> {
        match (&self.key, &self.seal) {
            (Some(_), Some(seal)) => Ok(Cow::Owned(seal.seal(raw)?)),
            _ => Ok(Cow::Borrowed(raw)),
        }
    }

    /// Returns a message file's bytes as read, decrypted if they were
    /// encrypted.
    pub(crate) fn unsealed(&self, bytes: Vec<u8>) -> Result<Vec<u8>> {
        if !bytes.starts_with(MAGIC) {
            return Ok(bytes);
        }
        let seal = self
            .seal
            .as_ref()
            .ok_or_else(|| Error::Invalid("a message file is encrypted, and the key is not here".into()))?;
        seal.open(&bytes)
    }

    /// Returns the raw files, to be brought in line with the store's
    /// encryption.
    pub fn raw_files(&self) -> RawFiles {
        RawFiles { dir: self.raw_dir.clone(), seal: self.seal.clone(), encrypt: self.key.is_some() }
    }
}

fn remove(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// The raw message files, with the store's encryption state at the time
/// they were requested.
pub struct RawFiles {
    dir: PathBuf,
    seal: Option<Arc<Seal>>,
    encrypt: bool,
}

/// Result of [`RawFiles::convert`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct Converted {
    pub changed: usize,
    /// Files it could not read: encrypted under another key, or damaged.
    pub failed: usize,
    /// Whether it was told to stop before it got through them all.
    pub stopped: bool,
}

impl RawFiles {
    /// Encrypts the files that are not encrypted or, if the store no longer
    /// encrypts, decrypts those that are. Runs until done or until `stop`
    /// is set.
    pub fn convert(&self, stop: &AtomicBool) -> Result<Converted> {
        let mut done = Converted::default();
        let mut dirs = vec![self.dir.clone()];
        while let Some(dir) = dirs.pop() {
            let entries = match std::fs::read_dir(&dir) {
                Ok(e) => e,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            };
            for entry in entries {
                if stop.load(Ordering::Relaxed) {
                    done.stopped = true;
                    return Ok(done);
                }
                let entry = entry?;
                let path = entry.path();
                if entry.file_type()?.is_dir() {
                    dirs.push(path);
                } else if path.extension().is_some_and(|e| e == "eml") {
                    match self.convert_one(&path) {
                        Ok(true) => done.changed += 1,
                        Ok(false) => {}
                        Err(_) => done.failed += 1,
                    }
                }
            }
        }
        Ok(done)
    }

    /// Converts one file. Returns whether it needed changing (and was
    /// changed).
    fn convert_one(&self, path: &Path) -> Result<bool> {
        let mut head = [0u8; 8];
        let n = std::fs::File::open(path)?.read(&mut head)?;
        let sealed = &head[..n] == MAGIC;
        if sealed == self.encrypt {
            return Ok(false);
        }
        let seal = self.seal.as_ref().ok_or_else(|| Error::Invalid("no key".into()))?;
        let bytes = std::fs::read(path)?;
        let out = if self.encrypt { seal.seal(&bytes)? } else { seal.open(&bytes)? };
        let tmp = path.with_extension("eml.convert");
        std::fs::write(&tmp, out)?;
        // A message deleted in the meantime stays deleted.
        if !path.exists() {
            return remove(&tmp).map(|_| false);
        }
        std::fs::rename(&tmp, path)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::item;
    use crate::{Flags, Role};

    #[test]
    fn keys_as_text() {
        let k = Key::generate().unwrap();
        assert_eq!(Key::from_hex(&k.to_hex()), Some(k.clone()));
        assert_eq!(Key::from_hex(&k.to_hex().to_uppercase()), Some(k));
        assert_eq!(Key::from_hex("abc"), None);
        assert_eq!(Key::from_hex(&"zz".repeat(32)), None);
    }

    #[test]
    fn sealed_file_needs_its_key() {
        let a = Seal::new(&Key::generate().unwrap());
        let b = Seal::new(&Key::generate().unwrap());
        let sealed = a.seal(b"Subject: hi\r\n\r\nbody").unwrap();
        assert!(sealed.starts_with(MAGIC));
        assert_ne!(a.seal(b"Subject: hi\r\n\r\nbody").unwrap(), sealed, "a fresh nonce every time");
        assert_eq!(a.open(&sealed).unwrap(), b"Subject: hi\r\n\r\nbody");
        assert!(b.open(&sealed).is_err());
        assert!(a.open(&sealed[..20]).is_err());
    }

    /// Creates a store in `dir` with one message and its raw file.
    fn one_message(dir: &Path) -> (Store, crate::MessageId) {
        let mut store = Store::open(dir).unwrap();
        let account = store
            .add_account(&crate::NewAccount {
                email: "me@163.com".into(),
                display_name: "Me".into(),
                imap_host: "imap.163.com".into(),
                imap_port: 993,
                imap_security: crate::Security::Tls,
                smtp_host: None,
                smtp_port: None,
                smtp_security: crate::Security::Tls,
                username: "me@163.com".into(),
                auth: crate::Auth::Password,
            })
            .unwrap();
        let listed = crate::ListedMailbox {
            path_wire: "INBOX".into(),
            name: "INBOX".into(),
            delimiter: Some("/".into()),
            role: Some(Role::Inbox),
            attrs: vec![],
            selectable: true,
        };
        let inbox = store.sync_mailbox_list(account, &[listed]).unwrap()[0].id;
        let select = crate::SelectState { uidvalidity: 1, uidnext: None, highestmodseq: None, exists: 0 };
        store.record_select(inbox, &select).unwrap();
        let got = store.ingest(inbox, 1, &[item(1, Flags::NONE)], crate::CursorUpdate::default()).unwrap();
        let message = got[0].message_id;
        store.save_raw(message, b"Subject: subject 1\r\n\r\nthe secret body", None, false).unwrap();
        (store, message)
    }

    #[test]
    fn encrypted_and_back() {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, message) = one_message(dir.path());
        if !store.can_encrypt() {
            eprintln!("no SQLCipher in this build: skipped");
            return;
        }
        assert!(!encrypted(dir.path()));
        let key = Key::generate().unwrap();
        store.rekey(Some(&key)).unwrap();
        assert!(store.is_encrypted() && encrypted(dir.path()));
        // Reading still works, including the old unencrypted raw file. New
        // files are sealed.
        assert_eq!(store.message(message).unwrap().subject.as_deref(), Some("subject 1"));
        assert_eq!(store.raw(message).unwrap().unwrap(), b"Subject: subject 1\r\n\r\nthe secret body");
        let files = store.raw_files();
        assert_eq!(files.convert(&AtomicBool::new(false)).unwrap().changed, 1);
        assert_eq!(files.convert(&AtomicBool::new(false)).unwrap().changed, 0);
        assert_eq!(store.raw(message).unwrap().unwrap(), b"Subject: subject 1\r\n\r\nthe secret body");
        let on_disk = std::fs::read(dir.path().join("yoji.db")).unwrap();
        assert!(!on_disk.windows(9).any(|w| w == b"subject 1"));
        drop(store);

        // Only the right key opens it.
        assert!(Store::open(dir.path()).is_err());
        assert!(Store::open_keyed(dir.path(), Some(&Key::generate().unwrap()), true).is_err());
        let mut store = Store::open_keyed(dir.path(), Some(&key), true).unwrap();
        assert_eq!(store.message(message).unwrap().subject.as_deref(), Some("subject 1"));

        // Decrypt it again.
        store.rekey(None).unwrap();
        assert!(!encrypted(dir.path()) && !store.is_encrypted());
        assert_eq!(store.raw(message).unwrap().unwrap(), b"Subject: subject 1\r\n\r\nthe secret body");
        assert_eq!(store.raw_files().convert(&AtomicBool::new(false)).unwrap().changed, 1);
        drop(store);
        let store = Store::open(dir.path()).unwrap();
        assert_eq!(store.raw(message).unwrap().unwrap(), b"Subject: subject 1\r\n\r\nthe secret body");
        // The full-text index and the schema survived.
        let hits: i64 =
            store.conn.query_row("SELECT count(*) FROM search WHERE search MATCH 'secret'", [], |r| r.get(0)).unwrap();
        assert_eq!(hits, 0);
        let version: i64 = store.conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(version as usize, crate::schema::MIGRATIONS.len());
    }
}
