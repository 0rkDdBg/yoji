//! Keys for signed and encrypted mail: OpenPGP keys, including the secret
//! parts of the user's own, and the S/MIME certificates of people who sent
//! the user signed mail. The user's own S/MIME certificates stay in the
//! system keychain.

use rusqlite::{OptionalExtension, params};

use crate::{Result, Store, now};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CryptoKey {
    /// The key fingerprint for OpenPGP, or the certificate's SHA-256 for
    /// S/MIME, in uppercase hex.
    pub fingerprint: String,
    /// `pgp` or `smime`.
    pub kind: String,
    /// Lowercase addresses.
    pub addrs: Vec<String>,
    /// The first user ID, or the certificate's subject.
    pub label: String,
    /// The transferable public key, or the certificate (DER).
    pub public: Vec<u8>,
    /// The transferable secret key, locked with the passphrase kept in the
    /// system's credential store.
    pub secret: Option<Vec<u8>>,
    pub created: Option<i64>,
    pub expires: Option<i64>,
    /// Where the key came from: `import`, `generated`, `autocrypt` (from a
    /// mail header) or `signed` (the certificate a signed message came with).
    pub source: String,
    pub added: i64,
}

const COLUMNS: &str = "fingerprint, kind, addrs, label, public, secret, created, expires, source, added";

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<CryptoKey> {
    let addrs: String = r.get(2)?;
    Ok(CryptoKey {
        fingerprint: r.get(0)?,
        kind: r.get(1)?,
        addrs: addrs.split(' ').filter(|a| !a.is_empty()).map(str::to_owned).collect(),
        label: r.get(3)?,
        public: r.get(4)?,
        secret: r.get(5)?,
        created: r.get(6)?,
        expires: r.get(7)?,
        source: r.get(8)?,
        added: r.get(9)?,
    })
}

impl Store {
    /// Adds a key or updates the one with the same fingerprint. A secret part
    /// already stored is kept, and so is the source of a key the user
    /// imported or generated rather than picked up from mail.
    pub fn save_key(&self, k: &CryptoKey) -> Result<()> {
        let addrs: Vec<String> = k.addrs.iter().map(|a| a.trim().to_lowercase()).collect();
        self.conn.execute(
            &format!(
                "INSERT INTO crypto_key ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                 ON CONFLICT (fingerprint) DO UPDATE SET
                    addrs = excluded.addrs, label = excluded.label, public = excluded.public,
                    secret = coalesce(excluded.secret, crypto_key.secret),
                    created = excluded.created, expires = excluded.expires,
                    source = CASE WHEN crypto_key.source IN ('import', 'generated') THEN crypto_key.source
                                  ELSE excluded.source END"
            ),
            params![
                k.fingerprint,
                k.kind,
                addrs.join(" "),
                k.label,
                k.public,
                k.secret,
                k.created,
                k.expires,
                k.source,
                if k.added == 0 { now() } else { k.added }
            ],
        )?;
        Ok(())
    }

    /// Returns all keys, the user's own first, then by name.
    pub fn crypto_keys(&self) -> Result<Vec<CryptoKey>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {COLUMNS} FROM crypto_key ORDER BY secret IS NULL, kind, lower(label), fingerprint"
        ))?;
        let rows = stmt.query_map([], row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn crypto_key(&self, fingerprint: &str) -> Result<Option<CryptoKey>> {
        Ok(self
            .conn
            .query_row(&format!("SELECT {COLUMNS} FROM crypto_key WHERE fingerprint = ?1"), [fingerprint], row)
            .optional()?)
    }

    pub fn delete_key(&self, fingerprint: &str) -> Result<bool> {
        Ok(self.conn.execute("DELETE FROM crypto_key WHERE fingerprint = ?1", [fingerprint])? > 0)
    }

    pub fn has_secret_keys(&self) -> Result<bool> {
        Ok(self
            .conn
            .query_row("SELECT EXISTS (SELECT 1 FROM crypto_key WHERE secret IS NOT NULL)", [], |r| r.get(0))?)
    }

    /// Sets the passphrase that locks the secret keys, held while yoji runs.
    /// It is stored in the system's credential store.
    pub fn set_key_passphrase(&mut self, passphrase: Option<String>) {
        self.key_passphrase = passphrase;
    }

    pub fn key_passphrase(&self) -> Option<&str> {
        self.key_passphrase.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(fp: &str, source: &str, secret: Option<&[u8]>) -> CryptoKey {
        CryptoKey {
            fingerprint: fp.into(),
            kind: "pgp".into(),
            addrs: vec!["A@Example.com".into(), "b@example.com".into()],
            label: "A".into(),
            public: vec![1, 2, 3],
            secret: secret.map(<[u8]>::to_vec),
            created: Some(1),
            expires: None,
            source: source.into(),
            added: 0,
        }
    }

    #[test]
    fn saves_and_updates_keys() {
        let f = crate::testutil::fixture();
        let store = &f.store;
        store.save_key(&key("AA", "import", Some(b"s"))).unwrap();
        store.save_key(&key("BB", "autocrypt", None)).unwrap();
        // Saving the same key again from a header keeps the secret part and
        // the source.
        store.save_key(&CryptoKey { public: vec![9], ..key("AA", "autocrypt", None) }).unwrap();
        let keys = store.crypto_keys().unwrap();
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0].fingerprint, "AA", "the user's own first");
        assert_eq!(keys[0].secret.as_deref(), Some(&b"s"[..]));
        assert_eq!(keys[0].source, "import");
        assert_eq!(keys[0].public, vec![9]);
        assert_eq!(keys[0].addrs, vec!["a@example.com", "b@example.com"]);
        assert!(keys[0].added > 0);
        assert!(store.has_secret_keys().unwrap());
        assert!(store.delete_key("AA").unwrap());
        assert!(!store.has_secret_keys().unwrap());
        assert_eq!(store.crypto_key("BB").unwrap().unwrap().source, "autocrypt");
        assert!(store.crypto_key("AA").unwrap().is_none());
    }
}
