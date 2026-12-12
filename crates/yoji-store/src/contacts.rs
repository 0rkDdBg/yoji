//! Address book: the user's contacts with their addresses, phone numbers and
//! groups. A group is a name stored on each member, like vCard's CATEGORIES.
//! A contact may belong to an address book on a CardDAV server. Local
//! changes to it are sent there at the next sync.

use rusqlite::{OptionalExtension, Row, Transaction, params};

use crate::{Error, Result, Store, now};

pub type PersonId = i64;

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Person {
    /// 0 for a contact that has not been saved yet.
    pub id: PersonId,
    /// vCard UID. Generated on save if empty.
    pub uid: String,
    pub name: String,
    /// The first address is the one mail is sent to.
    pub emails: Vec<String>,
    pub phones: Vec<String>,
    pub org: String,
    pub note: String,
    pub groups: Vec<String>,
    /// Server address book that holds the contact, or `None` if it is
    /// local only.
    pub book: Option<i64>,
}

/// Result of an import.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct Imported {
    pub added: usize,
    /// Contacts that already existed (same UID or a shared address) and were
    /// merged.
    pub updated: usize,
}

const COLUMNS: &str = "id, uid, name, emails, phones, org, note, categories, book";

fn from_row(r: &Row) -> rusqlite::Result<Person> {
    let list = |i: usize| -> rusqlite::Result<Vec<String>> {
        Ok(serde_json::from_str(&r.get::<_, String>(i)?).unwrap_or_default())
    };
    Ok(Person {
        id: r.get(0)?,
        uid: r.get(1)?,
        name: r.get(2)?,
        emails: list(3)?,
        phones: list(4)?,
        org: r.get(5)?,
        note: r.get(6)?,
        groups: list(7)?,
        book: r.get(8)?,
    })
}

/// Trims each item and drops empty items and case-insensitive duplicates.
fn tidy(list: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in list.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) {
        if !out.iter().any(|o| o.to_lowercase() == item.to_lowercase()) {
            out.push(item.to_owned());
        }
    }
    out
}

/// Returns the contact in its stored form: trimmed, with addresses validated.
fn normal(p: &Person) -> Result<Person> {
    let emails = tidy(&p.emails);
    if let Some(bad) = emails.iter().find(|e| {
        let (local, domain) = e.rsplit_once('@').unwrap_or_default();
        local.is_empty() || domain.is_empty() || e.contains(char::is_whitespace)
    }) {
        return Err(Error::Invalid(format!("「{bad}」不是邮箱地址")));
    }
    let name = p.name.trim().to_owned();
    if name.is_empty() && emails.is_empty() {
        return Err(Error::Invalid("名字和邮箱至少写一个".into()));
    }
    Ok(Person {
        id: p.id,
        uid: p.uid.trim().to_owned(),
        name,
        emails,
        phones: tidy(&p.phones),
        org: p.org.trim().to_owned(),
        note: p.note.trim().to_owned(),
        groups: tidy(&p.groups),
        book: p.book,
    })
}

fn json(list: &[String]) -> String {
    serde_json::to_string(list).unwrap_or_else(|_| "[]".into())
}

/// Records a locally deleted card so that it is deleted on its server too.
pub(crate) fn gone_tx(tx: &rusqlite::Connection, id: PersonId) -> Result<()> {
    tx.execute(
        "INSERT OR REPLACE INTO dav_gone (book, href, etag)
         SELECT book, href, etag FROM contact WHERE id = ?1 AND book IS NOT NULL AND href IS NOT NULL",
        [id],
    )?;
    Ok(())
}

fn save_tx(tx: &Transaction, p: &Person) -> Result<Person> {
    let mut p = normal(p)?;
    let at = now();
    if p.id == 0 {
        tx.execute(
            "INSERT INTO contact (uid, name, emails, phones, org, note, categories, updated_at, book, dirty)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9 IS NOT NULL)",
            params![
                if p.uid.is_empty() { format!("pending-{at}") } else { p.uid.clone() },
                p.name,
                json(&p.emails),
                json(&p.phones),
                p.org,
                p.note,
                json(&p.groups),
                at,
                p.book
            ],
        )?;
        p.id = tx.last_insert_rowid();
        if p.uid.is_empty() {
            p.uid = format!("yoji-{}-{at}", p.id);
            tx.execute("UPDATE contact SET uid = ?2 WHERE id = ?1", params![p.id, p.uid])?;
        }
    } else {
        let was: Option<Option<i64>> =
            tx.query_row("SELECT book FROM contact WHERE id = ?1", [p.id], |r| r.get(0)).optional()?;
        let Some(was) = was else { return Err(Error::NotFound("contact")) };
        if was != p.book {
            // Moved to another book or made local only. The card is deleted
            // from the old book and uploaded to the new one as a new card.
            gone_tx(tx, p.id)?;
            tx.execute("UPDATE contact SET book = ?2, href = NULL, etag = NULL WHERE id = ?1", params![p.id, p.book])?;
        }
        tx.execute(
            "UPDATE contact SET name = ?2, emails = ?3, phones = ?4, org = ?5, note = ?6, categories = ?7,
                 updated_at = ?8, uid = CASE WHEN ?9 = '' THEN uid ELSE ?9 END,
                 dirty = CASE WHEN book IS NULL THEN 0 ELSE dirty + 1 END
             WHERE id = ?1",
            params![p.id, p.name, json(&p.emails), json(&p.phones), p.org, p.note, json(&p.groups), at, p.uid],
        )?;
        p.uid = tx.query_row("SELECT uid FROM contact WHERE id = ?1", [p.id], |r| r.get(0))?;
    }
    Ok(p)
}

fn all_tx(conn: &rusqlite::Connection) -> Result<Vec<Person>> {
    let mut stmt =
        conn.prepare_cached(&format!("SELECT {COLUMNS} FROM contact ORDER BY name = '', name COLLATE NOCASE, id"))?;
    Ok(stmt.query_map([], from_row)?.collect::<Result<_, _>>()?)
}

/// Merges `new` into `old`. Lists are joined. Other fields take `new`'s
/// value where it is not empty.
fn merge(old: &Person, new: &Person) -> Person {
    let join = |a: &[String], b: &[String]| tidy(&[a, b].concat());
    let or = |n: &str, o: &str| if n.trim().is_empty() { o.to_owned() } else { n.to_owned() };
    Person {
        id: old.id,
        uid: old.uid.clone(),
        name: or(&new.name, &old.name),
        emails: join(&old.emails, &new.emails),
        phones: join(&old.phones, &new.phones),
        org: or(&new.org, &old.org),
        note: or(&new.note, &old.note),
        groups: join(&old.groups, &new.groups),
        book: old.book,
    }
}

impl Store {
    /// Returns all contacts sorted by name, unnamed ones last.
    pub fn people(&self) -> Result<Vec<Person>> {
        all_tx(&self.conn)
    }

    pub fn person(&self, id: PersonId) -> Result<Person> {
        self.conn
            .query_row(&format!("SELECT {COLUMNS} FROM contact WHERE id = ?1"), [id], from_row)
            .optional()?
            .ok_or(Error::NotFound("contact"))
    }

    /// Returns the contact with this address, if any.
    pub fn person_by_email(&self, addr: &str) -> Result<Option<Person>> {
        let addr = addr.trim().to_lowercase();
        Ok(self.people()?.into_iter().find(|p| p.emails.iter().any(|e| e.to_lowercase() == addr)))
    }

    /// Adds (`id` 0) or updates a contact and returns it as stored.
    pub fn save_person(&mut self, p: &Person) -> Result<Person> {
        let tx = self.conn.transaction()?;
        let saved = save_tx(&tx, p)?;
        tx.commit()?;
        Ok(saved)
    }

    /// Deletes contacts. Those in a server address book are also deleted
    /// there at the next sync.
    pub fn delete_people(&mut self, ids: &[PersonId]) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let mut n = 0;
        for &id in ids {
            gone_tx(&tx, id)?;
            n += tx.execute("DELETE FROM contact WHERE id = ?1", [id])?;
        }
        tx.commit()?;
        Ok(n)
    }

    /// Imports contacts from elsewhere, such as a vCard file. A contact that
    /// matches an existing one by UID or address is merged instead of added
    /// twice. Contacts with neither a name nor an address are skipped.
    pub fn import_people(&mut self, people: &[Person]) -> Result<Imported> {
        let tx = self.conn.transaction()?;
        let mut have = all_tx(&tx)?;
        let mut out = Imported::default();
        for p in people {
            let Ok(p) = normal(p) else { continue };
            let lower: Vec<String> = p.emails.iter().map(|e| e.to_lowercase()).collect();
            let same = have
                .iter()
                .position(|h| !p.uid.is_empty() && h.uid == p.uid)
                .or_else(|| have.iter().position(|h| h.emails.iter().any(|e| lower.contains(&e.to_lowercase()))));
            match same {
                Some(i) => {
                    have[i] = save_tx(&tx, &merge(&have[i], &p))?;
                    out.updated += 1;
                }
                None => {
                    have.push(save_tx(&tx, &Person { id: 0, ..p })?);
                    out.added += 1;
                }
            }
        }
        tx.commit()?;
        Ok(out)
    }

    /// Renames group `old` to `new`, merging the two if `new` already exists.
    /// Returns the number of contacts changed.
    pub fn rename_group(&mut self, old: &str, new: &str) -> Result<usize> {
        let new = new.trim();
        if new.is_empty() {
            return Err(Error::Invalid("分组的名字是空的".into()));
        }
        self.regroup(old, Some(new))
    }

    /// Removes everyone from a group. The contacts themselves are kept.
    pub fn delete_group(&mut self, name: &str) -> Result<usize> {
        self.regroup(name, None)
    }

    fn regroup(&mut self, old: &str, new: Option<&str>) -> Result<usize> {
        let key = old.trim().to_lowercase();
        let tx = self.conn.transaction()?;
        let mut n = 0;
        for mut p in all_tx(&tx)? {
            let Some(i) = p.groups.iter().position(|g| g.to_lowercase() == key) else { continue };
            match new {
                Some(new) => p.groups[i] = new.to_owned(),
                None => {
                    p.groups.remove(i);
                }
            }
            save_tx(&tx, &p)?;
            n += 1;
        }
        tx.commit()?;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(name: &str, emails: &[&str], groups: &[&str]) -> Person {
        Person {
            name: name.into(),
            emails: emails.iter().map(|&e| e.into()).collect(),
            groups: groups.iter().map(|&g| g.into()).collect(),
            ..Person::default()
        }
    }

    #[test]
    fn normalizes_saved_contacts() {
        let mut f = crate::testutil::fixture();
        let s = &mut f.store;
        let saved = s
            .save_person(&Person {
                phones: vec![" 138 0000 0000 ".into(), "".into()],
                ..person(" 张伟 ", &["zw@example.com", " ZW@example.com", "w2@work.example"], &["同事", "同事 "])
            })
            .unwrap();
        assert!(saved.id > 0);
        assert!(!saved.uid.is_empty(), "a UID is generated");
        assert_eq!(saved.name, "张伟");
        assert_eq!(saved.emails, ["zw@example.com", "w2@work.example"]);
        assert_eq!(saved.phones, ["138 0000 0000"]);
        assert_eq!(saved.groups, ["同事"]);
        assert_eq!(s.person(saved.id).unwrap(), saved);
        assert_eq!(s.person_by_email("W2@work.example").unwrap().map(|p| p.id), Some(saved.id));
        assert_eq!(s.person_by_email("nobody@x.com").unwrap(), None);

        let e = s.save_person(&person("x", &["not an address"], &[])).unwrap_err();
        assert!(e.to_string().contains("不是邮箱地址"), "{e}");
        assert!(s.save_person(&person(" ", &[], &[])).is_err());
        assert!(s.save_person(&Person { id: 999, ..person("x", &[], &[]) }).is_err());

        let changed =
            s.save_person(&Person { name: "张伟（市场）".into(), uid: String::new(), ..saved.clone() }).unwrap();
        assert_eq!(changed.uid, saved.uid, "a change keeps the UID");
        s.save_person(&person("", &["anon@x.com"], &[])).unwrap();
        s.save_person(&person("Alice", &[], &[])).unwrap();
        let names: Vec<String> = s.people().unwrap().into_iter().map(|p| p.name).collect();
        assert_eq!(names, ["Alice", "张伟（市场）", ""], "the nameless last");
        assert_eq!(s.delete_people(&[changed.id]).unwrap(), 1);
        assert_eq!(s.people().unwrap().len(), 2);
    }

    #[test]
    fn import_merges_existing_contacts() {
        let mut f = crate::testutil::fixture();
        let s = &mut f.store;
        let kept = s.save_person(&person("Bob", &["bob@x.com"], &["朋友"])).unwrap();
        let got = s
            .import_people(&[
                Person { phones: vec!["123".into()], ..person("Robert", &["BOB@x.com", "rob@y.com"], &["邻居"]) },
                Person { uid: "u-2".into(), ..person("Carol", &["carol@x.com"], &[]) },
                Person { uid: "u-2".into(), ..person("", &["c@y.com"], &[]) },
                person("", &[], &[]),
            ])
            .unwrap();
        assert_eq!(got, Imported { added: 1, updated: 2 });
        let bob = s.person(kept.id).unwrap();
        assert_eq!(bob.name, "Robert");
        assert_eq!(bob.emails, ["bob@x.com", "rob@y.com"]);
        assert_eq!(bob.phones, ["123"]);
        assert_eq!(bob.groups, ["朋友", "邻居"]);
        let carol = s.person_by_email("c@y.com").unwrap().unwrap();
        assert_eq!((carol.name.as_str(), carol.uid.as_str()), ("Carol", "u-2"));
        assert_eq!(s.people().unwrap().len(), 2);
    }

    #[test]
    fn renames_and_deletes_groups() {
        let mut f = crate::testutil::fixture();
        let s = &mut f.store;
        let a = s.save_person(&person("A", &["a@x.com"], &["同事", "朋友"])).unwrap();
        let b = s.save_person(&person("B", &["b@x.com"], &["同事"])).unwrap();
        assert_eq!(s.rename_group("同事", "老同事").unwrap(), 2);
        assert_eq!(s.person(a.id).unwrap().groups, ["老同事", "朋友"]);
        // Renaming into a group the contact is already in keeps it once.
        assert_eq!(s.rename_group("朋友", "老同事").unwrap(), 1);
        assert_eq!(s.person(a.id).unwrap().groups, ["老同事"]);
        assert!(s.rename_group("老同事", " ").is_err());
        assert_eq!(s.delete_group("老同事").unwrap(), 2);
        assert!(s.person(b.id).unwrap().groups.is_empty());
        assert_eq!(s.people().unwrap().len(), 2, "the people stay");
    }
}
