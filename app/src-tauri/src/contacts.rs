//! Address book commands: the user's contacts and groups, and vCard import
//! and export.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

use tauri::{Manager, State};
use yoji_store::{Addr, Contact, Imported, Person, PersonId};

use yoji_dav::vcard;

use crate::lang::pick;
use crate::state::App;

type R<T> = Result<T, String>;

#[tauri::command]
pub async fn address_book(app: State<'_, App>) -> R<Vec<Person>> {
    app.store(|s| s.people())
}

/// Returns the address book contact with this address.
#[tauri::command]
pub async fn contact_for(app: State<'_, App>, addr: String) -> R<Option<Person>> {
    app.store(|s| s.person_by_email(&addr))
}

/// Adds a contact (`id` 0) or updates one. Returns the saved contact.
#[tauri::command]
pub async fn save_contact(app: State<'_, App>, mut person: Person) -> R<Person> {
    if person.id == 0 && person.uid.trim().is_empty() {
        person.uid = vcard::new_uid();
    }
    let saved = app.store(|s| s.save_person(&person))?;
    crate::dav::changed();
    Ok(saved)
}

#[tauri::command]
pub async fn delete_contacts(app: State<'_, App>, ids: Vec<PersonId>) -> R<usize> {
    let n = app.store(|s| s.delete_people(&ids))?;
    crate::dav::changed();
    Ok(n)
}

/// Renames a group, or removes everyone from it when `new` is `None`.
#[tauri::command]
pub async fn change_group(app: State<'_, App>, name: String, new: Option<String>) -> R<usize> {
    match new {
        Some(new) => app.store(|s| s.rename_group(&name, &new)),
        None => app.store(|s| s.delete_group(&name)),
    }
}

/// Imports contacts from .vcf files the user picks. Returns `None` when no
/// file was picked.
#[tauri::command]
pub async fn import_contacts(handle: tauri::AppHandle) -> R<Option<Imported>> {
    use tauri_plugin_dialog::DialogExt;
    let picker =
        handle.dialog().file().set_title(pick("导入通讯录", "Import contacts")).add_filter("vCard", &["vcf", "vcard"]);
    let picked = tauri::async_runtime::spawn_blocking(move || picker.blocking_pick_files())
        .await
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    let paths: Vec<PathBuf> = picked.into_iter().filter_map(|p| p.into_path().ok()).collect();
    if paths.is_empty() {
        return Ok(None);
    }
    let mut people = Vec::new();
    for path in &paths {
        let bytes = std::fs::read(path).map_err(|e| format!("{}：{e}", path.display()))?;
        people.extend(vcard::parse(&bytes));
    }
    for p in people.iter_mut().filter(|p| p.uid.trim().is_empty()) {
        p.uid = vcard::new_uid();
    }
    handle.state::<App>().store(|s| s.import_people(&people)).map(Some)
}

/// Exports the address book (or the contacts `ids`) to a .vcf file the user
/// picks. Returns how many were written and the path.
#[tauri::command]
pub async fn export_contacts(handle: tauri::AppHandle, ids: Option<Vec<PersonId>>) -> R<Option<(usize, String)>> {
    use tauri_plugin_dialog::DialogExt;
    let mut people = handle.state::<App>().store(|s| s.people())?;
    if let Some(ids) = ids {
        people.retain(|p| ids.contains(&p.id));
    }
    if people.is_empty() {
        return Err("通讯录里还没有人".into());
    }
    let mut dialog = handle
        .dialog()
        .file()
        .set_title(pick("导出通讯录", "Export contacts"))
        .set_file_name(pick("通讯录.vcf", "contacts.vcf"));
    if let Ok(dir) = handle.path().document_dir() {
        dialog = dialog.set_directory(dir);
    }
    let picked =
        tauri::async_runtime::spawn_blocking(move || dialog.blocking_save_file()).await.map_err(|e| e.to_string())?;
    let Some(picked) = picked else { return Ok(None) };
    let path = picked.into_path().map_err(|e| e.to_string())?;
    std::fs::write(&path, vcard::write(&people)).map_err(|e| format!("存不了：{e}"))?;
    Ok(Some((people.len(), path.display().to_string())))
}

/// A recipient suggested by the composer: a person or a group.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Suggestion {
    pub name: Option<String>,
    /// Empty for a group.
    pub addr: String,
    /// For a group, its members' addresses.
    pub members: Option<Vec<Addr>>,
    /// Whether the recipient is in the address book.
    pub saved: bool,
}

/// Returns the suggestions matching `query` by address, name, or the name's
/// pinyin or initials. Address book contacts come first, ranked by how much
/// mail was sent to them, then its groups, then the other people mail was
/// exchanged with.
pub fn suggest(book: &[Person], history: Vec<Contact>, query: &str, limit: usize) -> Vec<Suggestion> {
    let q = query.trim().to_lowercase();
    let pinyin =
        (!q.is_empty() && yoji_search::pinyin::could_be_pinyin(&q)).then(|| yoji_search::pinyin::Matcher::names(&q));
    let name_matches =
        |n: &str| !n.is_empty() && (n.to_lowercase().contains(&q) || pinyin.as_ref().is_some_and(|m| m.is_match(n)));
    let matches = |name: &str, addr: &str| q.is_empty() || addr.to_lowercase().contains(&q) || name_matches(name);
    let score: HashMap<String, i64> = history.iter().map(|c| (c.addr.to_lowercase(), c.score)).collect();
    let named = |n: &str| Some(n.trim().to_owned()).filter(|n| !n.is_empty());

    let mut seen: HashSet<String> = HashSet::new();
    let mut people: Vec<(i64, Suggestion)> = Vec::new();
    for p in book {
        for e in p.emails.iter().filter(|e| matches(&p.name, e)) {
            if seen.insert(e.to_lowercase()) {
                let s = Suggestion { name: named(&p.name), addr: e.clone(), members: None, saved: true };
                people.push((score.get(&e.to_lowercase()).copied().unwrap_or(0), s));
            }
        }
    }
    // Stable sort: equal scores keep the book's order, which is by name.
    people.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    let mut out: Vec<Suggestion> = people.into_iter().map(|(_, s)| s).collect();

    if !q.is_empty() {
        let mut groups: BTreeMap<String, (String, Vec<Addr>)> = BTreeMap::new();
        for p in book {
            for g in &p.groups {
                let entry = groups.entry(g.to_lowercase()).or_insert_with(|| (g.clone(), Vec::new()));
                if let Some(e) = p.emails.first() {
                    entry.1.push(Addr { name: named(&p.name), addr: e.clone() });
                }
            }
        }
        for (name, members) in groups.into_values() {
            if !members.is_empty() && name_matches(&name) {
                out.push(Suggestion { name: Some(name), addr: String::new(), members: Some(members), saved: true });
            }
        }
    }

    for c in history {
        if matches(c.name.as_deref().unwrap_or_default(), &c.addr) && seen.insert(c.addr.to_lowercase()) {
            out.push(Suggestion { name: c.name, addr: c.addr, members: None, saved: false });
        }
    }
    out.truncate(limit);
    out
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

    fn seen(name: Option<&str>, addr: &str, score: i64) -> Contact {
        Contact { name: name.map(Into::into), addr: addr.into(), score, last: 0 }
    }

    #[test]
    fn ranks_book_then_groups_then_history() {
        let book = [
            person("张伟", &["zw@x.com", "w2@work.example"], &["同事"]),
            person("Zhao Li", &["zl@x.com"], &["同事", "邻居"]),
            person("无邮箱", &[], &["同事"]),
        ];
        let history = vec![
            seen(Some("Zed"), "zed@y.com", 50),
            seen(Some("老张"), "W2@work.example", 30),
            seen(None, "zl@x.com", 3),
        ];
        let got = suggest(&book, history.clone(), "z", 10);
        let shown: Vec<(&str, bool)> = got.iter().map(|s| (s.addr.as_str(), s.saved)).collect();
        // w2@work.example has more mail than zl@x.com, which has more than zw@x.com.
        assert_eq!(shown, [("w2@work.example", true), ("zl@x.com", true), ("zw@x.com", true), ("zed@y.com", false)]);
        assert_eq!(got[0].name.as_deref(), Some("张伟"), "the book's name, not the one mail had");

        let got = suggest(&book, history.clone(), "同事", 10);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].name.as_deref(), Some("同事"));
        let members: Vec<&str> = got[0].members.as_ref().unwrap().iter().map(|a| a.addr.as_str()).collect();
        assert_eq!(members, ["zw@x.com", "zl@x.com"], "the first address of each who has one");

        // Pinyin initials find the group and the person.
        let got = suggest(&book, history.clone(), "lj", 10);
        assert_eq!(got.iter().map(|s| s.name.as_deref().unwrap()).collect::<Vec<_>>(), ["邻居"]);
        let got = suggest(&book, history.clone(), "zw", 10);
        assert_eq!(got[0].addr, "w2@work.example");

        assert_eq!(suggest(&book, history, "", 2).len(), 2);
    }
}
