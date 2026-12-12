//! Two-way sync of an address book with its server (RFC 6352, RFC 6578).
//!
//! Local changes are sent first. Deleted cards are deleted on the server
//! unless they changed there meanwhile (If-Match). Changed cards overwrite
//! the version they were based on (If-Match). New cards are created only
//! where no resource exists (If-None-Match). Server-side changes are then
//! fetched with a sync-collection report from the last sync token or, when
//! the server has no tokens, by comparing every card's ETag. A card changed
//! on both sides ends up as the server has it, and the sync result names it.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

use url::Url;
use yoji_store::{Applied, BookId, DavBook, DavGroup, Person, Store};

use crate::client::{Client, Error, Put};
use crate::vcard::{self, Card};
use crate::xml::{CARDDAV, DAV};

const VCARD: &str = "text/vcard; charset=utf-8";
/// Number of cards requested in one multiget.
const BATCH: usize = 50;

/// Result of an address book sync.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct Synced {
    /// Changes received from the server.
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
    /// Changes sent to the server.
    pub sent: usize,
    pub deleted: usize,
    /// Cards changed on both sides, where the server's change was kept.
    pub overwritten: Vec<String>,
}

pub(crate) fn lock(db: &Mutex<Store>) -> MutexGuard<'_, Store> {
    db.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn local(e: yoji_store::Error) -> Error {
    Error::Bad(format!("本地数据库出错：{e}"))
}

/// Parses `url` as a collection URL ending in `/`, so that names can be
/// joined to it.
pub(crate) fn collection(url: &str) -> Result<Url, Error> {
    let mut url = Url::parse(url).map_err(|_| Error::Bad(format!("看不懂这个地址：{url}")))?;
    if !url.path().ends_with('/') {
        let path = format!("{}/", url.path());
        url.set_path(&path);
    }
    Ok(url)
}

/// Normalizes an href to a server path. A full URL in a response is reduced
/// to its path.
pub(crate) fn path_of(href: &str) -> String {
    Url::parse(href).map(|u| u.path().to_owned()).unwrap_or_else(|_| href.to_owned())
}

/// Returns the href for a new resource. The UID is used as the name when it
/// is plain, and a new UID otherwise.
pub(crate) fn new_href(base: &Url, uid: &str, ext: &str) -> String {
    let plain =
        !uid.is_empty() && uid.len() <= 80 && uid.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    let name = if plain { uid.to_owned() } else { vcard::new_uid() };
    base.join(&format!("{name}.{ext}")).map(|u| u.path().to_owned()).unwrap_or(name)
}

fn at(base: &Url, href: &str) -> Result<Url, Error> {
    base.join(href).map_err(|_| Error::Bad(format!("看不懂服务器给的地址：{href}")))
}

/// Returns whether a failure is not worth retrying with another kind of
/// request.
fn fatal(e: &Error) -> bool {
    matches!(e, Error::Login(_) | Error::Network(_))
}

pub async fn sync_book(client: &Client, db: &Mutex<Store>, book: &DavBook) -> Result<Synced, Error> {
    let base = collection(&book.url)?;
    let mut out = Synced::default();
    push(client, db, book.id, &base, &mut out).await?;
    pull(client, db, book, &base, &mut out).await?;
    Ok(out)
}

async fn push(client: &Client, db: &Mutex<Store>, id: BookId, base: &Url, out: &mut Synced) -> Result<(), Error> {
    let gone = lock(db).gone_cards(id).map_err(local)?;
    for (href, etag) in gone {
        match client.delete(&at(base, &href)?, etag.as_deref()).await {
            Ok(()) => out.deleted += 1,
            // Changed on the server since: keep it there and pull it back.
            Err(Error::Changed) => {}
            Err(e) => return Err(e),
        }
        lock(db).forget_gone(id, &href).map_err(local)?;
    }
    let dirty = lock(db).dirty_cards(id).map_err(local)?;
    if dirty.is_empty() {
        return Ok(());
    }
    let groups = lock(db).dav_groups(id).map_err(local)?;
    for d in dirty {
        let bare = vcard::bare_uid(&d.person.uid);
        let implied: Vec<String> =
            groups.iter().filter(|g| g.members.contains(&bare)).map(|g| g.name.clone()).collect();
        let text = match &d.vcard {
            Some(card) => vcard::patch(card, &d.person, &implied),
            None => vcard::write(std::slice::from_ref(&d.person)),
        };
        let (mut href, how) = match &d.href {
            Some(h) => (h.clone(), Put::Over(d.etag.clone())),
            None => (new_href(base, &d.person.uid, "vcf"), Put::New),
        };
        let mut sent = client.put(&at(base, &href)?, &text, VCARD, how).await;
        if d.href.is_none() && sent == Err(Error::Changed) {
            // A card with that name already exists: pick another name.
            href = new_href(base, "", "vcf");
            sent = client.put(&at(base, &href)?, &text, VCARD, Put::New).await;
        }
        match sent {
            Ok(etag) => {
                lock(db).card_sent(d.person.id, &href, etag.as_deref(), &text, d.dirty).map_err(local)?;
                out.sent += 1;
            }
            // Changed or deleted on the server meanwhile. The pull that
            // follows fetches the server's version, which is kept.
            Err(Error::Changed | Error::NotFound) if d.href.is_some() => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Cards the server reports, either all of them or only the changed ones.
struct Listing {
    /// Whether this lists every card, not only the changed ones.
    full: bool,
    cards: Vec<(String, Option<String>)>,
    gone: Vec<String>,
    token: Option<String>,
}

/// Returns whether an href in a response is a card in the book rather than
/// the book itself.
fn a_card(href: &str, base: &Url) -> bool {
    !href.ends_with('/') && href.trim_end_matches('/') != base.path().trim_end_matches('/')
}

async fn changes(client: &Client, base: &Url, token: Option<&str>) -> Result<Listing, Error> {
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<d:sync-collection xmlns:d=\"DAV:\">\
         <d:sync-token>{}</d:sync-token><d:sync-level>1</d:sync-level><d:prop><d:getetag/></d:prop>\
         </d:sync-collection>",
        crate::discover::esc(token.unwrap_or_default())
    );
    let (ms, _) = client.report(base, "0", &body).await?;
    let mut listing = Listing { full: token.is_none(), cards: Vec::new(), gone: Vec::new(), token: ms.sync_token };
    for r in ms.responses {
        let href = path_of(&r.href);
        if !a_card(&href, base) {
            continue;
        }
        if matches!(r.status, Some(404 | 410)) {
            listing.gone.push(href);
        } else {
            listing.cards.push((href, r.etag()));
        }
    }
    Ok(listing)
}

/// Lists every card with its ETag, for servers without sync tokens.
async fn etags(client: &Client, base: &Url) -> Result<Listing, Error> {
    let body = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<d:propfind xmlns:d=\"DAV:\">\
                <d:prop><d:getetag/><d:resourcetype/></d:prop></d:propfind>";
    let (ms, _) = client.propfind(base, "1", body).await?;
    let cards = ms
        .responses
        .iter()
        .filter(|r| r.prop(DAV, "resourcetype").is_none_or(|t| !t.has(DAV, "collection")))
        .map(|r| (path_of(&r.href), r.etag()))
        .filter(|(h, _)| a_card(h, base))
        .collect();
    Ok(Listing { full: true, cards, gone: Vec::new(), token: None })
}

/// Fetches the cards at `hrefs` as (href, ETag, text). Cards deleted
/// meanwhile are left out and added to `gone`.
async fn fetch(
    client: &Client,
    base: &Url,
    hrefs: &[String],
    gone: &mut Vec<String>,
) -> Result<Vec<(String, Option<String>, String)>, Error> {
    let mut out = Vec::with_capacity(hrefs.len());
    for chunk in hrefs.chunks(BATCH) {
        let list: String = chunk.iter().map(|h| format!("<d:href>{}</d:href>", crate::discover::esc(h))).collect();
        let body = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<c:addressbook-multiget xmlns:d=\"DAV:\" \
             xmlns:c=\"{CARDDAV}\"><d:prop><d:getetag/><c:address-data/></d:prop>{list}</c:addressbook-multiget>"
        );
        match client.report(base, "0", &body).await {
            Ok((ms, _)) => {
                for r in ms.responses {
                    let href = path_of(&r.href);
                    match (r.status, r.text(CARDDAV, "address-data")) {
                        (Some(404 | 410), _) => gone.push(href),
                        (_, Some(text)) => out.push((href, r.etag(), text)),
                        _ => {}
                    }
                }
            }
            Err(e) if fatal(&e) => return Err(e),
            // No multiget support: fetch one by one.
            Err(_) => {
                for href in chunk {
                    match client.get(&at(base, href)?).await {
                        Ok((text, etag)) => out.push((href.clone(), etag, text)),
                        Err(Error::NotFound) => gone.push(href.clone()),
                        Err(e) => return Err(e),
                    }
                }
            }
        }
    }
    Ok(out)
}

async fn pull(client: &Client, db: &Mutex<Store>, book: &DavBook, base: &Url, out: &mut Synced) -> Result<(), Error> {
    let id = book.id;
    let have: HashMap<String, Option<String>> = lock(db).book_cards(id).map_err(local)?.into_iter().collect();
    let mut listing = None;
    if let Some(token) = book.sync_token.as_deref().filter(|t| !t.is_empty()) {
        match changes(client, base, Some(token)).await {
            Ok(l) => listing = Some(l),
            Err(e) if fatal(&e) => return Err(e),
            // The token is too old or not accepted: start over.
            Err(_) => {}
        }
    }
    if listing.is_none() {
        match changes(client, base, None).await {
            Ok(l) => listing = Some(l),
            Err(e) if fatal(&e) => return Err(e),
            Err(_) => {}
        }
    }
    let listing = match listing {
        Some(l) => l,
        None => etags(client, base).await?,
    };
    let mut gone = listing.gone;
    if listing.full {
        gone.extend(have.keys().filter(|h| !listing.cards.iter().any(|(c, _)| c == *h)).cloned());
    }
    let wanted: Vec<String> = listing
        .cards
        .iter()
        .filter(|(h, etag)| etag.is_none() || have.get(h).cloned().flatten() != *etag)
        .map(|(h, _)| h.clone())
        .collect();
    let fetched = fetch(client, base, &wanted, &mut gone).await?;

    let s = lock(db);
    let mut regroup = false;
    for (href, etag, text) in &fetched {
        match vcard::read(text) {
            Some(Card::Group { name, members }) => {
                let g = DavGroup { href: href.clone(), name, members };
                s.put_dav_group(id, etag.as_deref(), &g).map_err(local)?;
                regroup = true;
            }
            Some(Card::Person(p)) => match s.put_card(id, href, etag.as_deref(), text, &p).map_err(local)? {
                Applied::Added => out.added += 1,
                Applied::Updated => out.updated += 1,
                Applied::Overwrote => {
                    out.updated += 1;
                    out.overwritten.push(shown(&p));
                }
            },
            None => {}
        }
    }
    for href in &gone {
        if s.drop_card(id, href).map_err(local)? {
            out.removed += 1;
            regroup = true;
        }
    }
    let groups = s.dav_groups(id).map_err(local)?;
    if regroup || (!fetched.is_empty() && !groups.is_empty()) {
        // Recompute group membership from the group cards, since a
        // person's card does not record it.
        for (pid, card) in s.clean_cards(id).map_err(local)? {
            let Some(Card::Person(p)) = vcard::read(&card) else { continue };
            let bare = vcard::bare_uid(&p.uid);
            let mut all = p.groups.clone();
            for g in groups.iter().filter(|g| g.members.contains(&bare)) {
                if !all.contains(&g.name) {
                    all.push(g.name.clone());
                }
            }
            s.set_card_groups(pid, &all).map_err(local)?;
        }
    }
    s.set_sync_token(id, listing.token.as_deref()).map_err(local)?;
    Ok(())
}

fn shown(p: &Person) -> String {
    if p.name.trim().is_empty() { p.emails.first().cloned().unwrap_or_default() } else { p.name.clone() }
}
