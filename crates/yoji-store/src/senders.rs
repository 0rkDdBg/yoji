//! Senders whose remote images load automatically. An entry is either an
//! address, or `@` followed by a domain, which covers that domain and its
//! subdomains.

use rusqlite::{OptionalExtension, params};

use crate::{Error, Result, Store, now};

/// Normalizes `pattern` to its stored form: lower case, and either an
/// address or `@domain`. The domain needs at least two labels (`@com` would
/// let in everyone).
fn normalize(pattern: &str) -> Option<String> {
    let p = pattern.trim().to_lowercase();
    let (local, domain) = p.rsplit_once('@')?;
    let domain_ok = domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.') && !domain.contains(' ');
    // An empty local part means `@domain`.
    let ok = domain_ok && !local.contains(' ') && !local.contains('@');
    ok.then_some(p)
}

impl Store {
    /// Lets remote images from `pattern` (an address or `@domain`) load
    /// automatically, or stops that when `allow` is false.
    pub fn allow_images(&self, pattern: &str, allow: bool) -> Result<()> {
        let p = normalize(pattern).ok_or_else(|| Error::Invalid(format!("not an address or @domain: {pattern}")))?;
        if allow {
            self.conn
                .execute("INSERT OR IGNORE INTO image_sender (pattern, added) VALUES (?1, ?2)", params![p, now()])?;
        } else {
            self.conn.execute("DELETE FROM image_sender WHERE pattern = ?1", [p])?;
        }
        Ok(())
    }

    /// Returns the entry that lets images from `addr` load: the address
    /// itself, else its domain or the nearest listed parent domain.
    pub fn images_allowed(&self, addr: &str) -> Result<Option<String>> {
        let addr = addr.trim().to_lowercase();
        let Some((_, mut domain)) = addr.rsplit_once('@') else { return Ok(None) };
        let mut candidates = vec![addr.clone()];
        loop {
            candidates.push(format!("@{domain}"));
            match domain.split_once('.') {
                Some((_, rest)) if rest.contains('.') => domain = rest,
                _ => break,
            }
        }
        for c in candidates {
            let found: Option<String> = self
                .conn
                .query_row("SELECT pattern FROM image_sender WHERE pattern = ?1", [&c], |r| r.get(0))
                .optional()?;
            if found.is_some() {
                return Ok(found);
            }
        }
        Ok(None)
    }

    /// Returns all entries, most recently added first.
    pub fn image_senders(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare("SELECT pattern FROM image_sender ORDER BY added DESC, pattern")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn allows_senders_and_domains() {
        let f = crate::testutil::fixture();
        let s = &f.store;
        assert_eq!(s.images_allowed("News@Shop.com").unwrap(), None);
        s.allow_images(" News@Shop.com ", true).unwrap();
        s.allow_images("news@shop.com", true).unwrap();
        assert_eq!(s.images_allowed("news@shop.com").unwrap().as_deref(), Some("news@shop.com"));
        assert_eq!(s.images_allowed("other@shop.com").unwrap(), None);
        s.allow_images("@shop.com", true).unwrap();
        assert_eq!(s.images_allowed("other@mail.shop.com").unwrap().as_deref(), Some("@shop.com"));
        assert_eq!(s.images_allowed("news@shop.com").unwrap().as_deref(), Some("news@shop.com"));
        assert_eq!(s.images_allowed("a@notshop.com").unwrap(), None);
        assert_eq!(s.image_senders().unwrap().len(), 2);
        // Neither a valid address nor a valid domain.
        for bad in ["@com", "shop.com", "a b@shop.com", "@.com", "", "x@@shop.com"] {
            assert!(s.allow_images(bad, true).is_err(), "{bad}");
        }
        s.allow_images("@shop.com", false).unwrap();
        assert_eq!(s.images_allowed("other@mail.shop.com").unwrap(), None);
        assert_eq!(s.image_senders().unwrap(), ["news@shop.com"]);
    }
}
