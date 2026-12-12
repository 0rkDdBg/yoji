//! Tests against a minimal in-process CardDAV and CalDAV server. They cover
//! discovery from the root through /.well-known, a principal and its home
//! sets; two-way address book sync with and without sync tokens; and
//! storing an invitation in a calendar.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use yoji_store::{Person, Store};

use crate::carddav::sync_book;
use crate::{Client, Error, Kind, Login, caldav, discover, start_url};

/// Base64 of `me:secret`.
const AUTH: &str = "Basic bWU6c2VjcmV0";

#[derive(Default)]
struct Server {
    version: u64,
    /// href → (ETag, text).
    items: BTreeMap<String, (String, String)>,
    /// Change log as (version, href).
    log: Vec<(u64, String)>,
    /// Sync tokens older than this are rejected.
    oldest: u64,
    /// Disables the sync-collection report entirely.
    no_sync: bool,
    requests: Vec<String>,
}

impl Server {
    fn set(&mut self, href: &str, text: &str) -> String {
        self.version += 1;
        let etag = format!("\"v{}\"", self.version);
        self.items.insert(href.into(), (etag.clone(), text.into()));
        self.log.push((self.version, href.into()));
        etag
    }

    fn remove(&mut self, href: &str) {
        self.version += 1;
        self.items.remove(href);
        self.log.push((self.version, href.into()));
    }
}

type Shared = Arc<Mutex<Server>>;

struct Req {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl Req {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

fn between<'a>(text: &'a str, open: &str, close: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find(open) {
        let after = &rest[i + open.len()..];
        let Some(j) = after.find(close) else { break };
        out.push(&after[..j]);
        rest = &after[j + close.len()..];
    }
    out
}

fn multistatus(inner: &str) -> (u16, Vec<(&'static str, String)>, String) {
    let body = format!(
        "<?xml version=\"1.0\"?><d:multistatus xmlns:d=\"DAV:\" xmlns:card=\"urn:ietf:params:xml:ns:carddav\" \
         xmlns:cal=\"urn:ietf:params:xml:ns:caldav\">{inner}</d:multistatus>"
    );
    (207, Vec::new(), body)
}

fn ok(href: &str, props: &str) -> String {
    format!(
        "<d:response><d:href>{href}</d:href><d:propstat><d:prop>{props}</d:prop>\
         <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"
    )
}

fn answer(s: &Shared, r: &Req) -> (u16, Vec<(&'static str, String)>, String) {
    let mut s = s.lock().unwrap();
    s.requests.push(format!("{} {}", r.method, r.path));
    if r.path == "/.well-known/carddav" || r.path == "/.well-known/caldav" {
        return (301, vec![("Location", "/dav/".into())], String::new());
    }
    if r.header("authorization") != Some(AUTH) {
        return (401, vec![("WWW-Authenticate", "Basic realm=\"x\"".into())], String::new());
    }
    let depth1 = r.header("depth") == Some("1");
    match (r.method.as_str(), r.path.as_str()) {
        ("PROPFIND", "/dav/") => {
            multistatus(&ok("/dav/", "<d:current-user-principal><d:href>/dav/me/</d:href></d:current-user-principal>"))
        }
        // The calendar home as a full URL, as iCloud returns it.
        ("PROPFIND", "/dav/me/") => multistatus(&ok(
            "/dav/me/",
            &format!(
                "<card:addressbook-home-set><d:href>/dav/ab/</d:href></card:addressbook-home-set>\
                 <cal:calendar-home-set><d:href>http://{}/dav/cal/</d:href></cal:calendar-home-set>",
                r.header("host").unwrap_or_default()
            ),
        )),
        ("PROPFIND", "/dav/cal/") if !depth1 => multistatus(&ok(
            "/dav/cal/",
            "<d:resourcetype><d:collection/></d:resourcetype>\
             <d:current-user-principal><d:href>/dav/me/</d:href></d:current-user-principal>",
        )),
        ("PROPFIND", "/dav/ab/") => multistatus(&format!(
            "{}{}",
            ok("/dav/ab/", "<d:resourcetype><d:collection/></d:resourcetype>"),
            ok(
                "/dav/ab/main/",
                "<d:resourcetype><d:collection/><card:addressbook/></d:resourcetype><d:displayname>通讯录</d:displayname>"
            )
        )),
        ("PROPFIND", "/dav/cal/") => multistatus(&format!(
            "{}{}",
            ok(
                "/dav/cal/home/",
                "<d:resourcetype><d:collection/><cal:calendar/></d:resourcetype><d:displayname>日历</d:displayname>\
                 <cal:supported-calendar-component-set><cal:comp name=\"VEVENT\"/></cal:supported-calendar-component-set>\
                 <x:calendar-color xmlns:x=\"http://apple.com/ns/ical/\">#FF2968FF</x:calendar-color>"
            ),
            ok(
                "/dav/cal/tasks/",
                "<d:resourcetype><d:collection/><cal:calendar/></d:resourcetype>\
                 <cal:supported-calendar-component-set><cal:comp name=\"VTODO\"/></cal:supported-calendar-component-set>"
            )
        )),
        ("PROPFIND", "/dav/ab/main/") if depth1 => {
            let mut inner = ok("/dav/ab/main/", "<d:resourcetype><d:collection/><card:addressbook/></d:resourcetype>");
            for (href, (etag, _)) in s.items.iter().filter(|(h, _)| h.starts_with("/dav/ab/main/")) {
                inner.push_str(&ok(href, &format!("<d:getetag>{etag}</d:getetag><d:resourcetype/>")));
            }
            multistatus(&inner)
        }
        ("REPORT", path) if r.body.contains("sync-collection") => {
            if s.no_sync {
                return (403, Vec::new(), "<d:error xmlns:d=\"DAV:\"><d:supported-report/></d:error>".into());
            }
            let token = between(&r.body, "<d:sync-token>", "</d:sync-token>").first().copied().unwrap_or_default();
            let since = match token.strip_prefix("tok-") {
                Some(v) => v.parse::<u64>().unwrap(),
                None if token.is_empty() => 0,
                None => panic!("token {token}"),
            };
            if since != 0 && since < s.oldest {
                return (403, Vec::new(), "<d:error xmlns:d=\"DAV:\"><d:valid-sync-token/></d:error>".into());
            }
            let mut changed: Vec<&String> = s.log.iter().filter(|(v, _)| *v > since).map(|(_, h)| h).collect();
            changed.sort();
            changed.dedup();
            let mut inner = String::new();
            for href in changed.into_iter().filter(|h| h.starts_with(path)) {
                match s.items.get(href) {
                    Some((etag, _)) => inner.push_str(&ok(href, &format!("<d:getetag>{etag}</d:getetag>"))),
                    None if since > 0 => inner.push_str(&format!(
                        "<d:response><d:href>{href}</d:href><d:status>HTTP/1.1 404 Not Found</d:status></d:response>"
                    )),
                    None => {}
                }
            }
            inner.push_str(&format!("<d:sync-token>tok-{}</d:sync-token>", s.version));
            multistatus(&inner)
        }
        ("REPORT", _) if r.body.contains("addressbook-multiget") => {
            let mut inner = String::new();
            for href in between(&r.body, "<d:href>", "</d:href>") {
                match s.items.get(href) {
                    Some((etag, text)) => inner.push_str(&ok(
                        href,
                        &format!(
                            "<d:getetag>{etag}</d:getetag><card:address-data><![CDATA[{text}]]></card:address-data>"
                        ),
                    )),
                    None => inner.push_str(&format!(
                        "<d:response><d:href>{href}</d:href><d:status>HTTP/1.1 404 Not Found</d:status></d:response>"
                    )),
                }
            }
            multistatus(&inner)
        }
        ("REPORT", path) if r.body.contains("calendar-query") => {
            let uid = between(&r.body, "i;octet\">", "</c:text-match>")[0];
            let inner: String = s
                .items
                .iter()
                .filter(|(h, (_, t))| h.starts_with(path) && t.contains(&format!("UID:{uid}\r\n")))
                .map(|(h, (e, _))| ok(h, &format!("<d:getetag>{e}</d:getetag>")))
                .collect();
            multistatus(&inner)
        }
        ("GET", path) => match s.items.get(path) {
            Some((etag, text)) => (200, vec![("ETag", etag.clone())], text.clone()),
            None => (404, Vec::new(), String::new()),
        },
        ("PUT", path) => {
            let have = s.items.get(path).map(|(e, _)| e.clone());
            if r.header("if-none-match") == Some("*") && have.is_some() {
                return (412, Vec::new(), String::new());
            }
            if let Some(want) = r.header("if-match")
                && have.as_deref() != Some(want)
            {
                return (412, Vec::new(), String::new());
            }
            if path.ends_with(".ics") {
                if r.body.contains("METHOD:") {
                    return (
                        403,
                        Vec::new(),
                        "<d:error xmlns:d=\"DAV:\"><cal:valid-calendar-object-resource/></d:error>".into(),
                    );
                }
                let uid = between(&r.body, "UID:", "\r\n")[0].to_owned();
                let dir = &path[..path.rfind('/').unwrap() + 1];
                if s.items
                    .iter()
                    .any(|(h, (_, t))| h != path && h.starts_with(dir) && t.contains(&format!("UID:{uid}\r\n")))
                {
                    return (403, Vec::new(), "<d:error xmlns:d=\"DAV:\"><cal:no-uid-conflict/></d:error>".into());
                }
            }
            let created = have.is_none();
            let etag = s.set(path, &r.body);
            (if created { 201 } else { 204 }, vec![("ETag", etag)], String::new())
        }
        ("DELETE", path) => {
            let Some((etag, _)) = s.items.get(path).cloned() else { return (404, Vec::new(), String::new()) };
            if r.header("if-match").is_some_and(|w| w != etag) {
                return (412, Vec::new(), String::new());
            }
            s.remove(path);
            (204, Vec::new(), String::new())
        }
        _ => (404, Vec::new(), String::new()),
    }
}

async fn serve(s: Shared, mut conn: tokio::net::TcpStream) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    let head_end = loop {
        let n = conn.read(&mut chunk).await.unwrap_or(0);
        if n == 0 {
            return;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or_default().split(' ');
    let (method, path) = (first.next().unwrap_or_default().to_owned(), first.next().unwrap_or_default().to_owned());
    let headers: Vec<(String, String)> =
        lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned())).collect();
    let length = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = buf[head_end + 4..].to_vec();
    while body.len() < length {
        let n = conn.read(&mut chunk).await.unwrap_or(0);
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    let req = Req { method, path, headers, body: String::from_utf8_lossy(&body).to_string() };
    let (status, headers, body) = answer(&s, &req);
    let mut out = format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
    for (k, v) in headers {
        out.push_str(&format!("{k}: {v}\r\n"));
    }
    out.push_str("\r\n");
    out.push_str(&body);
    let _ = conn.write_all(out.as_bytes()).await;
    let _ = conn.shutdown().await;
}

async fn server() -> (Shared, String) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://127.0.0.1:{}/", listener.local_addr().unwrap().port());
    let shared: Shared = Arc::default();
    let s = shared.clone();
    tokio::spawn(async move {
        while let Ok((conn, _)) = listener.accept().await {
            tokio::spawn(serve(s.clone(), conn));
        }
    });
    (shared, url)
}

fn client(password: &str) -> Client {
    Client::new(Login::Basic { user: "me".into(), password: password.into() }).unwrap()
}

const ALICE: &str = "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:alice\r\nFN:Alice\r\nN:;Alice;;;\r\nEMAIL;TYPE=WORK:alice@x.com\r\n\
                     TEL:111\r\nPHOTO;ENCODING=b;TYPE=JPEG:/9j/4AAQ\r\nEND:VCARD\r\n";
const BOB: &str = "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:bob\r\nFN:Bob\r\nEMAIL:bob@x.com\r\nEND:VCARD\r\n";
const GROUP: &str = "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:g1\r\nFN:邻居\r\nX-ADDRESSBOOKSERVER-KIND:group\r\n\
                     X-ADDRESSBOOKSERVER-MEMBER:urn:uuid:alice\r\nEND:VCARD\r\n";

#[tokio::test]
async fn discovers_from_root_via_principal() {
    let (_, url) = server().await;
    let books = discover(&client("secret"), &start_url(&url).unwrap(), Kind::Card).await.unwrap();
    assert_eq!(books.len(), 1);
    assert_eq!(books[0].name, "通讯录");
    assert_eq!(books[0].url, format!("{url}dav/ab/main/"));
    // Only calendars that accept events, found from the root and from the
    // calendar home.
    for start in [url.clone(), format!("{url}dav/cal/")] {
        let cals = discover(&client("secret"), &start_url(&start).unwrap(), Kind::Cal).await.unwrap();
        assert_eq!(cals.len(), 1);
        assert_eq!((cals[0].name.as_str(), cals[0].color.as_deref()), ("日历", Some("#FF2968")));
        assert_eq!(cals[0].url, format!("{url}dav/cal/home/"));
    }
    let e = discover(&client("wrong"), &start_url(&url).unwrap(), Kind::Card).await.unwrap_err();
    assert_eq!(e, Error::Login(401));
}

fn book(db: &Mutex<Store>, url: &str) -> yoji_store::DavBook {
    let mut s = db.lock().unwrap();
    let server = s.add_dav_server("card", None, true, url, "me").unwrap();
    s.set_dav_books(server, &[(format!("{url}dav/ab/main/"), "通讯录".into(), None)]).unwrap();
    s.dav_server(server).unwrap().books.remove(0)
}

fn fresh(db: &Mutex<Store>, id: i64) -> yoji_store::DavBook {
    db.lock().unwrap().dav_book(id).unwrap()
}

fn by_email(db: &Mutex<Store>, addr: &str) -> Option<Person> {
    db.lock().unwrap().person_by_email(addr).unwrap()
}

#[tokio::test]
async fn syncs_address_book_both_ways() {
    let (server, url) = server().await;
    {
        let mut s = server.lock().unwrap();
        s.set("/dav/ab/main/alice.vcf", ALICE);
        s.set("/dav/ab/main/bob.vcf", BOB);
        s.set("/dav/ab/main/g1.vcf", GROUP);
    }
    let dir = tempfile::tempdir().unwrap();
    let db = Mutex::new(Store::open(dir.path()).unwrap());
    let c = client("secret");
    let b = book(&db, &url);

    // First sync fetches everything.
    let got = sync_book(&c, &db, &b).await.unwrap();
    assert_eq!((got.added, got.removed, got.sent), (2, 0, 0));
    let alice = by_email(&db, "alice@x.com").unwrap();
    assert_eq!((alice.name.as_str(), alice.phones.as_slice()), ("Alice", &["111".to_owned()][..]));
    assert_eq!(alice.groups, ["邻居"], "from the group card");
    assert_eq!(alice.book, Some(b.id));
    assert!(fresh(&db, b.id).sync_token.is_some());

    // Local changes: a changed phone, a new contact, a deleted contact.
    {
        let mut s = db.lock().unwrap();
        s.save_person(&Person { phones: vec!["222".into()], ..alice.clone() }).unwrap();
        s.save_person(&Person {
            uid: "carol".into(),
            name: "Carol".into(),
            emails: vec!["c@x.com".into()],
            book: Some(b.id),
            ..Person::default()
        })
        .unwrap();
        let bob = s.person_by_email("bob@x.com").unwrap().unwrap();
        s.delete_people(&[bob.id]).unwrap();
    }
    let got = sync_book(&c, &db, &fresh(&db, b.id)).await.unwrap();
    assert_eq!((got.sent, got.deleted, got.added, got.updated), (2, 1, 0, 0), "{got:?}");
    {
        let s = server.lock().unwrap();
        let alice = &s.items["/dav/ab/main/alice.vcf"].1;
        assert!(alice.contains("TEL:222\r\n") && !alice.contains("TEL:111"));
        assert!(alice.contains("PHOTO;ENCODING=b;TYPE=JPEG:/9j/4AAQ"), "what yoji does not edit stays");
        assert!(alice.contains("EMAIL;TYPE=WORK:alice@x.com"), "nor what did not change");
        assert!(!alice.contains("CATEGORIES"), "the group card's group is not written into the card");
        assert!(s.items["/dav/ab/main/carol.vcf"].1.contains("FN:Carol"));
        assert!(!s.items.contains_key("/dav/ab/main/bob.vcf"));
    }

    // Changed on both sides: the server's version is kept and reported.
    server.lock().unwrap().set("/dav/ab/main/alice.vcf", &ALICE.replace("FN:Alice", "FN:Alice Wang"));
    {
        let mut s = db.lock().unwrap();
        let a = s.person_by_email("alice@x.com").unwrap().unwrap();
        s.save_person(&Person { note: "mine".into(), ..a }).unwrap();
    }
    let got = sync_book(&c, &db, &fresh(&db, b.id)).await.unwrap();
    assert_eq!(got.overwritten, ["Alice Wang"]);
    let alice = by_email(&db, "alice@x.com").unwrap();
    assert_eq!((alice.name.as_str(), alice.note.as_str()), ("Alice Wang", ""));
    assert_eq!(alice.groups, ["邻居"]);

    // Deleted on the server, and removed from a group there.
    {
        let mut s = server.lock().unwrap();
        s.remove("/dav/ab/main/carol.vcf");
        s.set("/dav/ab/main/g1.vcf", &GROUP.replace("X-ADDRESSBOOKSERVER-MEMBER:urn:uuid:alice\r\n", ""));
    }
    let got = sync_book(&c, &db, &fresh(&db, b.id)).await.unwrap();
    assert_eq!(got.removed, 1);
    assert!(by_email(&db, "c@x.com").is_none());
    assert!(by_email(&db, "alice@x.com").unwrap().groups.is_empty());

    // A token the server no longer knows: full resync, nothing lost.
    {
        let mut s = server.lock().unwrap();
        s.oldest = s.version + 1;
        s.set("/dav/ab/main/dave.vcf", &BOB.replace("bob", "dave").replace("Bob", "Dave"));
    }
    let got = sync_book(&c, &db, &fresh(&db, b.id)).await.unwrap();
    assert_eq!((got.added, got.removed), (1, 0));

    // A server without sync tokens: compare ETags.
    {
        let mut s = server.lock().unwrap();
        s.no_sync = true;
        s.remove("/dav/ab/main/dave.vcf");
        s.set("/dav/ab/main/erin.vcf", &BOB.replace("bob", "erin").replace("Bob", "Erin"));
        s.requests.clear();
    }
    let got = sync_book(&c, &db, &fresh(&db, b.id)).await.unwrap();
    assert_eq!((got.added, got.removed, got.updated), (1, 1, 0), "only what changed is fetched");
    assert!(by_email(&db, "erin@x.com").is_some() && by_email(&db, "dave@x.com").is_none());
    let people = db.lock().unwrap().people().unwrap();
    assert_eq!(people.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Alice Wang", "Erin"]);

    // Nothing changed: nothing is sent or fetched.
    server.lock().unwrap().requests.clear();
    let got = sync_book(&c, &db, &fresh(&db, b.id)).await.unwrap();
    assert_eq!(got, Default::default());
    assert!(server.lock().unwrap().requests.iter().all(|r| !r.starts_with("PUT") && !r.starts_with("GET")));
}

const INVITE: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:meet-1\r\n\
                      ORGANIZER:mailto:boss@x.com\r\nATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:me@x.com\r\n\
                      DTSTART:20261128T130000Z\r\nSUMMARY:周会\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

#[tokio::test]
async fn puts_and_deletes_invitation() {
    let (server, url) = server().await;
    let c = client("secret");
    let cal = format!("{url}dav/cal/home/");
    let ics = yoji_mime::ics::for_calendar(INVITE, Some("me@x.com"), Some("ACCEPTED"));
    let (href, etag) = caldav::put_event(&c, &cal, "meet-1", &ics, None).await.unwrap();
    assert_eq!(href, "/dav/cal/home/meet-1.ics");
    assert!(server.lock().unwrap().items[&href].1.contains("PARTSTAT=ACCEPTED"));
    // A second answer overwrites the same event.
    let ics = yoji_mime::ics::for_calendar(INVITE, Some("me@x.com"), Some("TENTATIVE"));
    let (again, _) = caldav::put_event(&c, &cal, "meet-1", &ics, Some((href.clone(), etag))).await.unwrap();
    assert_eq!(again, href);
    caldav::delete_event(&c, &cal, &href, None).await.unwrap();
    assert!(server.lock().unwrap().items.is_empty());

    // The server added the event itself under its own name. It is found by
    // its UID and updated.
    server.lock().unwrap().set("/dav/cal/home/server-made.ics", &INVITE.replace("METHOD:REQUEST\r\n", ""));
    let (href, _) = caldav::put_event(&c, &cal, "meet-1", &ics, None).await.unwrap();
    assert_eq!(href, "/dav/cal/home/server-made.ics");
    let s = server.lock().unwrap();
    assert_eq!(s.items.len(), 1);
    assert!(s.items[&href].1.contains("PARTSTAT=TENTATIVE"));
    // The server is told not to reply on the user's behalf.
    assert!(s.items[&href].1.contains("SCHEDULE-AGENT=CLIENT"));
}
