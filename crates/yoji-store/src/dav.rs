//! Address books and calendars on CardDAV and CalDAV servers: where they
//! are, and what a sync needs to know about the cards stored locally.

use rusqlite::{OptionalExtension, params};

use crate::contacts::{Person, PersonId};
use crate::{AccountId, Error, Result, Store, now};

pub type DavServerId = i64;
pub type BookId = i64;

/// A server that hosts address books (`card`) or calendars (`cal`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DavServer {
    pub id: DavServerId,
    /// `card` or `cal`.
    pub kind: String,
    /// The mail account it belongs to.
    pub account: Option<AccountId>,
    /// Whether it logs in with its own password instead of the account's.
    pub own_secret: bool,
    /// The address it was discovered at: the one the user entered, or the
    /// one the account's provider uses.
    pub url: String,
    pub username: String,
    pub synced_at: Option<i64>,
    /// Why the last sync failed.
    pub error: Option<String>,
    pub books: Vec<DavBook>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DavBook {
    pub id: BookId,
    pub server: DavServerId,
    pub url: String,
    pub name: String,
    pub color: Option<String>,
    #[serde(skip)]
    pub sync_token: Option<String>,
    /// Whether new contacts (or added events) go to this book.
    pub main: bool,
    /// Number of contacts in the book (address books only).
    pub count: i64,
}

/// A locally changed card to be sent to its book.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dirty {
    pub person: Person,
    /// Location on the server, or `None` if the card is not there yet.
    pub href: Option<String>,
    pub etag: Option<String>,
    /// The card as the server last had it, used to preserve the properties
    /// yoji does not edit.
    pub vcard: Option<String>,
    /// Number of changes being sent. A change made in the meantime is sent
    /// next time.
    pub dirty: i64,
}

/// Effect of applying a card from the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applied {
    Added,
    Updated,
    /// The card had local changes too, and the server's version won.
    Overwrote,
}

/// A group card, as iCloud uses them: its name and its members' UIDs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DavGroup {
    pub href: String,
    pub name: String,
    pub members: Vec<String>,
}

const BOOK: &str = "b.id, b.server, b.url, b.name, b.color, b.sync_token, b.main,
    (SELECT count(*) FROM contact c WHERE c.book = b.id)";

fn book_row(r: &rusqlite::Row) -> rusqlite::Result<DavBook> {
    Ok(DavBook {
        id: r.get(0)?,
        server: r.get(1)?,
        url: r.get(2)?,
        name: r.get(3)?,
        color: r.get(4)?,
        sync_token: r.get(5)?,
        main: r.get(6)?,
        count: r.get(7)?,
    })
}

fn json(list: &[String]) -> String {
    serde_json::to_string(list).unwrap_or_else(|_| "[]".into())
}

impl Store {
    pub fn add_dav_server(
        &self,
        kind: &str,
        account: Option<AccountId>,
        own_secret: bool,
        url: &str,
        username: &str,
    ) -> Result<DavServerId> {
        if !matches!(kind, "card" | "cal") {
            return Err(Error::Invalid(format!("不认识的 DAV 种类：{kind}")));
        }
        self.conn.execute(
            "INSERT INTO dav_server (kind, account, own_secret, url, username) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![kind, account, own_secret, url.trim(), username.trim()],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Returns all servers with their books, address book servers first.
    pub fn dav_servers(&self) -> Result<Vec<DavServer>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, kind, account, own_secret, url, username, synced_at, error FROM dav_server
             ORDER BY kind = 'cal', id",
        )?;
        let mut servers = stmt
            .query_map([], |r| {
                Ok(DavServer {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    account: r.get(2)?,
                    own_secret: r.get(3)?,
                    url: r.get(4)?,
                    username: r.get(5)?,
                    synced_at: r.get(6)?,
                    error: r.get(7)?,
                    books: Vec::new(),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut stmt =
            self.conn.prepare_cached(&format!("SELECT {BOOK} FROM dav_book b ORDER BY b.server, b.name, b.id"))?;
        for book in stmt.query_map([], book_row)? {
            let book = book?;
            if let Some(s) = servers.iter_mut().find(|s| s.id == book.server) {
                s.books.push(book);
            }
        }
        Ok(servers)
    }

    pub fn dav_server(&self, id: DavServerId) -> Result<DavServer> {
        self.dav_servers()?.into_iter().find(|s| s.id == id).ok_or(Error::NotFound("dav server"))
    }

    pub fn dav_book(&self, id: BookId) -> Result<DavBook> {
        self.conn
            .query_row(&format!("SELECT {BOOK} FROM dav_book b WHERE b.id = ?1"), [id], book_row)
            .optional()?
            .ok_or(Error::NotFound("dav book"))
    }

    /// Removes a server along with its books and the contacts they brought.
    /// The contacts stay on the server.
    pub fn delete_dav_server(&self, id: DavServerId) -> Result<bool> {
        Ok(self.conn.execute("DELETE FROM dav_server WHERE id = ?1", [id])? > 0)
    }

    /// Updates the server's books to those it has now (url, name, color).
    /// New books are added. Books that are gone are removed with their
    /// contacts. The first book of a kind is where new items go.
    pub fn set_dav_books(&mut self, server: DavServerId, found: &[(String, String, Option<String>)]) -> Result<()> {
        let tx = self.conn.transaction()?;
        let kind: String = tx.query_row("SELECT kind FROM dav_server WHERE id = ?1", [server], |r| r.get(0))?;
        let urls: Vec<&str> = found.iter().map(|(u, _, _)| u.as_str()).collect();
        let have: Vec<(BookId, String)> = {
            let mut stmt = tx.prepare("SELECT id, url FROM dav_book WHERE server = ?1")?;
            stmt.query_map([server], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?
        };
        for (id, url) in have {
            if !urls.contains(&url.as_str()) {
                tx.execute("DELETE FROM dav_book WHERE id = ?1", [id])?;
            }
        }
        for (url, name, color) in found {
            tx.execute(
                "INSERT INTO dav_book (server, url, name, color) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (server, url) DO UPDATE SET name = excluded.name, color = excluded.color",
                params![server, url, name, color],
            )?;
        }
        let main: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM dav_book b JOIN dav_server s ON s.id = b.server
                            WHERE s.kind = ?1 AND b.main)",
            [&kind],
            |r| r.get(0),
        )?;
        if !main {
            tx.execute(
                "UPDATE dav_book SET main = 1 WHERE id = (SELECT min(id) FROM dav_book WHERE server = ?1)",
                [server],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Makes `book` the one that new contacts (or events) go to.
    pub fn set_main_book(&mut self, book: BookId) -> Result<()> {
        let tx = self.conn.transaction()?;
        let kind: String = tx
            .query_row(
                "SELECT s.kind FROM dav_book b JOIN dav_server s ON s.id = b.server WHERE b.id = ?1",
                [book],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(Error::NotFound("dav book"))?;
        tx.execute(
            "UPDATE dav_book SET main = (id = ?1)
             WHERE server IN (SELECT id FROM dav_server WHERE kind = ?2)",
            params![book, kind],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Returns the book that new contacts go to, if any.
    pub fn main_address_book(&self) -> Result<Option<BookId>> {
        Ok(self
            .conn
            .query_row(
                "SELECT b.id FROM dav_book b JOIN dav_server s ON s.id = b.server WHERE s.kind = 'card' AND b.main",
                [],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn set_dav_status(&self, server: DavServerId, error: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE dav_server SET synced_at = CASE WHEN ?2 IS NULL THEN ?3 ELSE synced_at END, error = ?2
             WHERE id = ?1",
            params![server, error, now()],
        )?;
        Ok(())
    }

    pub fn set_sync_token(&self, book: BookId, token: Option<&str>) -> Result<()> {
        self.conn.execute("UPDATE dav_book SET sync_token = ?2 WHERE id = ?1", params![book, token])?;
        Ok(())
    }

    /// Returns the href and ETag of each card stored locally for the book,
    /// both contact and group cards.
    pub fn book_cards(&self, book: BookId) -> Result<Vec<(String, Option<String>)>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT href, etag FROM contact WHERE book = ?1 AND href IS NOT NULL
             UNION ALL SELECT href, etag FROM dav_group WHERE book = ?1",
        )?;
        Ok(stmt.query_map([book], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?)
    }

    /// Returns the book's contacts changed locally since the last sync.
    pub fn dirty_cards(&self, book: BookId) -> Result<Vec<Dirty>> {
        let mut out: Vec<Dirty> = {
            let mut stmt = self.conn.prepare_cached(
                "SELECT id, href, etag, vcard, dirty FROM contact WHERE book = ?1 AND (dirty > 0 OR href IS NULL)",
            )?;
            stmt.query_map([book], |r| {
                Ok(Dirty {
                    person: Person { id: r.get(0)?, ..Person::default() },
                    href: r.get(1)?,
                    etag: r.get(2)?,
                    vcard: r.get(3)?,
                    dirty: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?
        };
        for d in &mut out {
            d.person = self.person(d.person.id)?;
        }
        Ok(out)
    }

    /// Records that the card was uploaded as `vcard` to `href`. Local
    /// changes made in the meantime are still pending.
    pub fn card_sent(&self, id: PersonId, href: &str, etag: Option<&str>, vcard: &str, dirty: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE contact SET href = ?2, etag = ?3, vcard = ?4, dirty = max(dirty - ?5, 0) WHERE id = ?1",
            params![id, href, etag, vcard, dirty],
        )?;
        Ok(())
    }

    /// Returns the href and ETag of locally deleted cards that are still to
    /// be deleted on the server.
    pub fn gone_cards(&self, book: BookId) -> Result<Vec<(String, Option<String>)>> {
        let mut stmt = self.conn.prepare_cached("SELECT href, etag FROM dav_gone WHERE book = ?1")?;
        Ok(stmt.query_map([book], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?)
    }

    pub fn forget_gone(&self, book: BookId, href: &str) -> Result<()> {
        self.conn.execute("DELETE FROM dav_gone WHERE book = ?1 AND href = ?2", params![book, href])?;
        Ok(())
    }

    /// Stores a card as the server has it, adding it or overwriting the local
    /// copy.
    pub fn put_card(&self, book: BookId, href: &str, etag: Option<&str>, vcard: &str, p: &Person) -> Result<Applied> {
        let was: Option<(PersonId, i64)> = self
            .conn
            .query_row("SELECT id, dirty FROM contact WHERE book = ?1 AND href = ?2", params![book, href], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;
        let at = now();
        let uid = if p.uid.trim().is_empty() { href.to_owned() } else { p.uid.trim().to_owned() };
        let lists = (json(&p.emails), json(&p.phones), json(&p.groups));
        match was {
            Some((id, dirty)) => {
                self.conn.execute(
                    "UPDATE contact SET uid = ?2, name = ?3, emails = ?4, phones = ?5, org = ?6, note = ?7,
                         categories = ?8, etag = ?9, vcard = ?10, dirty = 0, updated_at = ?11
                     WHERE id = ?1",
                    params![id, uid, p.name, lists.0, lists.1, p.org, p.note, lists.2, etag, vcard, at],
                )?;
                Ok(if dirty > 0 { Applied::Overwrote } else { Applied::Updated })
            }
            None => {
                self.conn.execute(
                    "INSERT INTO contact (uid, name, emails, phones, org, note, categories, book, href, etag, vcard,
                                          updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                    params![uid, p.name, lists.0, lists.1, p.org, p.note, lists.2, book, href, etag, vcard, at],
                )?;
                Ok(Applied::Added)
            }
        }
    }

    /// Removes a card the server no longer has. Returns whether it existed
    /// locally.
    pub fn drop_card(&self, book: BookId, href: &str) -> Result<bool> {
        let n = self.conn.execute("DELETE FROM contact WHERE book = ?1 AND href = ?2", params![book, href])?
            + self.conn.execute("DELETE FROM dav_group WHERE book = ?1 AND href = ?2", params![book, href])?;
        Ok(n > 0)
    }

    pub fn put_dav_group(&self, book: BookId, etag: Option<&str>, g: &DavGroup) -> Result<()> {
        self.conn.execute(
            "INSERT INTO dav_group (book, href, etag, name, members) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (book, href) DO UPDATE SET etag = excluded.etag, name = excluded.name,
                 members = excluded.members",
            params![book, g.href, etag, g.name, json(&g.members)],
        )?;
        Ok(())
    }

    pub fn dav_groups(&self, book: BookId) -> Result<Vec<DavGroup>> {
        let mut stmt = self.conn.prepare_cached("SELECT href, name, members FROM dav_group WHERE book = ?1")?;
        Ok(stmt
            .query_map([book], |r| {
                Ok(DavGroup {
                    href: r.get(0)?,
                    name: r.get(1)?,
                    members: serde_json::from_str(&r.get::<_, String>(2)?).unwrap_or_default(),
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Returns the book's contacts without local changes, with their cards,
    /// so that their groups can be recomputed.
    pub fn clean_cards(&self, book: BookId) -> Result<Vec<(PersonId, String)>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT id, vcard FROM contact WHERE book = ?1 AND dirty = 0 AND vcard IS NOT NULL")?;
        Ok(stmt.query_map([book], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?)
    }

    /// Sets a contact's groups from the server's cards without marking it as
    /// a change to send.
    pub fn set_card_groups(&self, id: PersonId, groups: &[String]) -> Result<()> {
        self.conn.execute("UPDATE contact SET categories = ?2 WHERE id = ?1", params![id, json(groups)])?;
        Ok(())
    }

    /// Returns the href and ETag of the event `uid` that yoji put in the
    /// calendar `book`.
    pub fn dav_event(&self, book: BookId, uid: &str) -> Result<Option<(String, Option<String>)>> {
        Ok(self
            .conn
            .query_row("SELECT href, etag FROM dav_event WHERE book = ?1 AND uid = ?2", params![book, uid], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?)
    }

    pub fn save_dav_event(&self, book: BookId, uid: &str, href: &str, etag: Option<&str>) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO dav_event (book, uid, href, etag) VALUES (?1, ?2, ?3, ?4)",
            params![book, uid, href, etag],
        )?;
        Ok(())
    }

    pub fn drop_dav_event(&self, book: BookId, uid: &str) -> Result<()> {
        self.conn.execute("DELETE FROM dav_event WHERE book = ?1 AND uid = ?2", params![book, uid])?;
        Ok(())
    }

    /// Returns the calendars yoji put the event `uid` in.
    pub fn event_books(&self, uid: &str) -> Result<Vec<BookId>> {
        let mut stmt = self.conn.prepare_cached("SELECT book FROM dav_event WHERE uid = ?1")?;
        Ok(stmt.query_map([uid], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(name: &str, email: &str, book: Option<BookId>) -> Person {
        Person { name: name.into(), emails: vec![email.into()], book, ..Person::default() }
    }

    #[test]
    fn tracks_local_card_changes() {
        let mut f = crate::testutil::fixture();
        let s = &mut f.store;
        let server = s.add_dav_server("card", Some(f.account), false, "https://dav.example.com", "me").unwrap();
        s.set_dav_books(server, &[("/ab/1/".into(), "通讯录".into(), None), ("/ab/2/".into(), "工作".into(), None)])
            .unwrap();
        let books = s.dav_server(server).unwrap().books;
        assert_eq!(books.len(), 2);
        let id = |url: &str| books.iter().find(|b| b.url == url).unwrap().id;
        let (one, two) = (id("/ab/1/"), id("/ab/2/"));
        assert_eq!(s.main_address_book().unwrap(), Some(one), "the first is where new ones go");
        s.set_main_book(two).unwrap();
        assert_eq!(s.main_address_book().unwrap(), Some(two));

        // A card from the server is stored as it came, with nothing to send.
        let card = "BEGIN:VCARD\r\nEND:VCARD\r\n";
        assert_eq!(
            s.put_card(one, "/ab/1/a.vcf", Some("e1"), card, &person("A", "a@x.com", None)).unwrap(),
            Applied::Added
        );
        assert!(s.dirty_cards(one).unwrap().is_empty());
        let a = s.person_by_email("a@x.com").unwrap().unwrap();
        assert_eq!(a.book, Some(one));

        // A local change is to be sent, along with the server's version.
        s.save_person(&Person { name: "A2".into(), ..a.clone() }).unwrap();
        let dirty = s.dirty_cards(one).unwrap();
        assert_eq!(dirty.len(), 1);
        assert_eq!((dirty[0].href.as_deref(), dirty[0].etag.as_deref()), (Some("/ab/1/a.vcf"), Some("e1")));
        assert_eq!(dirty[0].vcard.as_deref(), Some(card));
        // Changed again while being sent, so it is still pending afterwards.
        s.save_person(&Person { name: "A3".into(), ..a.clone() }).unwrap();
        s.card_sent(a.id, "/ab/1/a.vcf", Some("e2"), card, dirty[0].dirty).unwrap();
        assert_eq!(s.dirty_cards(one).unwrap().len(), 1);
        let again = s.dirty_cards(one).unwrap();
        s.card_sent(a.id, "/ab/1/a.vcf", Some("e3"), card, again[0].dirty).unwrap();
        assert!(s.dirty_cards(one).unwrap().is_empty());

        // Changed on the server and locally at once. The server wins.
        s.save_person(&Person { name: "mine".into(), ..s.person(a.id).unwrap() }).unwrap();
        assert_eq!(
            s.put_card(one, "/ab/1/a.vcf", Some("e4"), card, &person("theirs", "a@x.com", None)).unwrap(),
            Applied::Overwrote
        );
        assert_eq!(s.person(a.id).unwrap().name, "theirs");
        assert!(s.dirty_cards(one).unwrap().is_empty());

        // New locally in a book. It is to be sent and has no href yet.
        let b = s.save_person(&person("B", "b@x.com", Some(one))).unwrap();
        assert_eq!(s.dirty_cards(one).unwrap()[0].href, None);
        s.card_sent(b.id, "/ab/1/b.vcf", None, card, 1).unwrap();
        // Moving to the other book deletes it here and adds it there as new.
        s.save_person(&Person { book: Some(two), ..s.person(b.id).unwrap() }).unwrap();
        assert_eq!(s.gone_cards(one).unwrap(), [("/ab/1/b.vcf".to_owned(), None)]);
        assert_eq!(s.dirty_cards(two).unwrap()[0].person.id, b.id);
        s.forget_gone(one, "/ab/1/b.vcf").unwrap();
        // Deleted locally, so it is deleted on the server next.
        s.delete_people(&[a.id]).unwrap();
        assert_eq!(s.gone_cards(one).unwrap(), [("/ab/1/a.vcf".to_owned(), Some("e4".to_owned()))]);

        // Changing a local-only contact sends nothing.
        let c = s.save_person(&person("C", "c@x.com", None)).unwrap();
        s.save_person(&Person { name: "C2".into(), ..c }).unwrap();
        assert!(s.dirty_cards(one).unwrap().is_empty() && s.dirty_cards(two).unwrap().len() == 1);

        // Group cards belong to the book too.
        let g = DavGroup { href: "/ab/1/g.vcf".into(), name: "邻居".into(), members: vec!["u1".into()] };
        s.put_dav_group(one, Some("g1"), &g).unwrap();
        assert_eq!(s.dav_groups(one).unwrap(), [g]);
        assert!(s.book_cards(one).unwrap().contains(&("/ab/1/g.vcf".to_owned(), Some("g1".to_owned()))));
        assert!(s.drop_card(one, "/ab/1/g.vcf").unwrap());

        // A book the server no longer has is removed with its contacts.
        s.set_dav_books(server, &[("/ab/1/".into(), "通讯录".into(), None)]).unwrap();
        assert!(s.person(b.id).is_err());
        assert_eq!(s.main_address_book().unwrap(), Some(one), "a main one again");
        assert!(s.delete_dav_server(server).unwrap());
        assert_eq!(s.people().unwrap().len(), 1, "only the local one is left");
    }

    #[test]
    fn migrates_address_book() {
        let dir = tempfile::tempdir().unwrap();
        {
            let conn = rusqlite::Connection::open(dir.path().join("yoji.db")).unwrap();
            for m in &crate::schema::MIGRATIONS[..12] {
                conn.execute_batch(m).unwrap();
            }
            conn.pragma_update(None, "user_version", 12).unwrap();
            for (uid, name) in [("u-1", "张伟"), ("u-2", "Bob")] {
                conn.execute(
                    "INSERT INTO contact (uid, name, emails, updated_at) VALUES (?1, ?2, '[\"a@x.com\"]', 5)",
                    [uid, name],
                )
                .unwrap();
            }
        }
        let mut s = Store::open(dir.path()).unwrap();
        let people = s.people().unwrap();
        assert_eq!(people.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Bob", "张伟"]);
        assert!(people.iter().all(|p| p.book.is_none() && p.emails == ["a@x.com"]));
        // A duplicate UID is allowed after the migration.
        s.save_person(&Person { id: 0, uid: "u-1".into(), name: "又一个".into(), ..Person::default() }).unwrap();
    }

    #[test]
    fn remembers_calendar_events() {
        let mut f = crate::testutil::fixture();
        let s = &mut f.store;
        let server = s.add_dav_server("cal", Some(f.account), false, "https://cal.example.com", "me").unwrap();
        s.set_dav_books(server, &[("/cal/home/".into(), "日历".into(), Some("#ff0000".into()))]).unwrap();
        let book = s.dav_server(server).unwrap().books[0].id;
        s.save_dav_event(book, "ev-1", "/cal/home/ev-1.ics", Some("x")).unwrap();
        assert_eq!(s.dav_event(book, "ev-1").unwrap(), Some(("/cal/home/ev-1.ics".into(), Some("x".into()))));
        assert_eq!(s.event_books("ev-1").unwrap(), [book]);
        s.drop_dav_event(book, "ev-1").unwrap();
        assert_eq!(s.dav_event(book, "ev-1").unwrap(), None);
        assert!(s.add_dav_server("other", None, true, "x", "y").is_err());
    }
}
