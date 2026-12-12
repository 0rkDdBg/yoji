//! Discovery of a user's address books or calendars (RFC 6764 §6, RFC 6352
//! §7.1, RFC 4791 §6.2). It starts from a provider's known server or the
//! mail domain's /.well-known URL, and follows the user's principal to its
//! home set and the collections in it.

use url::Url;

use crate::client::{Client, Error};
use crate::xml::{self, APPLE, CALDAV, CARDDAV, DAV, Response};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Address books (CardDAV).
    Card,
    /// Calendars (CalDAV).
    Cal,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Card => "card",
            Kind::Cal => "cal",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        match s {
            "card" => Some(Kind::Card),
            "cal" => Some(Kind::Cal),
            _ => None,
        }
    }

    /// Returns the user-facing noun, 通讯录 or 日历.
    pub fn noun(self) -> &'static str {
        match self {
            Kind::Card => "通讯录",
            Kind::Cal => "日历",
        }
    }

    fn well_known(self) -> &'static str {
        match self {
            Kind::Card => "/.well-known/carddav",
            Kind::Cal => "/.well-known/caldav",
        }
    }

    fn home_set(self) -> (&'static str, &'static str) {
        match self {
            Kind::Card => (CARDDAV, "addressbook-home-set"),
            Kind::Cal => (CALDAV, "calendar-home-set"),
        }
    }

    fn collection(self) -> (&'static str, &'static str) {
        match self {
            Kind::Card => (CARDDAV, "addressbook"),
            Kind::Cal => (CALDAV, "calendar"),
        }
    }
}

/// A discovered address book or calendar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// Absolute URL.
    pub url: String,
    pub name: String,
    /// Calendar color (`#rrggbb`).
    pub color: Option<String>,
}

/// Returns the provider's server for the mail address's domain, or `None`
/// for providers without one. For providers not listed here, the domain's
/// /.well-known URL is queried.
pub fn known(email: &str, kind: Kind) -> Option<String> {
    let email = email.trim().to_lowercase();
    let domain = email.rsplit_once('@')?.1;
    let url = match (domain, kind) {
        ("icloud.com" | "me.com" | "mac.com", Kind::Card) => "https://contacts.icloud.com/".into(),
        ("icloud.com" | "me.com" | "mac.com", Kind::Cal) => "https://caldav.icloud.com/".into(),
        ("fastmail.com" | "fastmail.fm", Kind::Card) => "https://carddav.fastmail.com/".into(),
        ("fastmail.com" | "fastmail.fm", Kind::Cal) => "https://caldav.fastmail.com/".into(),
        ("gmail.com" | "googlemail.com", Kind::Card) => {
            format!("https://www.googleapis.com/carddav/v1/principals/{email}/lists/default/")
        }
        ("gmail.com" | "googlemail.com", Kind::Cal) => {
            format!("https://apidata.googleusercontent.com/caldav/v2/{email}/events/")
        }
        ("qq.com" | "foxmail.com" | "vip.qq.com", _) => "https://dav.qq.com/".into(),
        ("163.com" | "126.com" | "yeah.net", Kind::Card) => "https://contacts.163.com/".into(),
        ("yahoo.com", Kind::Card) => "https://carddav.address.yahoo.com/".into(),
        ("yahoo.com", Kind::Cal) => "https://caldav.calendar.yahoo.com/".into(),
        ("outlook.com" | "hotmail.com" | "live.com" | "msn.com", _) => return None,
        (domain, _) => format!("https://{domain}/"),
    };
    Some(url)
}

/// Parses the URL the user entered. `dav.example.com` becomes
/// `https://dav.example.com/`.
pub fn start_url(written: &str) -> Result<Url, Error> {
    let s = written.trim();
    let full = if s.contains("://") { s.to_owned() } else { format!("https://{s}") };
    let url = Url::parse(&full).map_err(|_| Error::Bad(format!("看不懂这个地址：{s}")))?;
    match url.scheme() {
        "https" | "http" if url.host_str().is_some() => Ok(url),
        _ => Err(Error::Bad(format!("要 https:// 开头的地址：{s}"))),
    }
}

fn first_href(r: &Response, ns: &str, name: &str, base: &Url) -> Option<Url> {
    let href = r.prop(ns, name)?.hrefs().into_iter().next()?;
    base.join(&href).ok()
}

/// Returns whether a calendar accepts events. A calendar that does not list
/// its components accepts anything.
fn takes_events(r: &Response) -> bool {
    match r.prop(CALDAV, "supported-calendar-component-set") {
        Some(set) => set.children.iter().any(|c| c.attr("name").is_some_and(|n| n.eq_ignore_ascii_case("VEVENT"))),
        None => true,
    }
}

fn found(r: &Response, base: &Url) -> Option<Found> {
    let url = base.join(&r.href).ok()?;
    let name = r.text(DAV, "displayname").unwrap_or_else(|| {
        url.path_segments().and_then(|mut s| s.rfind(|p| !p.is_empty())).unwrap_or("默认").to_owned()
    });
    // Apple writes #RRGGBBAA.
    let color = r.text(APPLE, "calendar-color").map(|c| c.chars().take(7).collect());
    Some(Found { url: url.to_string(), name, color })
}

fn propfind_body(kind: Kind) -> String {
    let (_, home) = kind.home_set();
    let ns = match kind {
        Kind::Card => "xmlns:x=\"urn:ietf:params:xml:ns:carddav\"",
        Kind::Cal => "xmlns:x=\"urn:ietf:params:xml:ns:caldav\"",
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<d:propfind xmlns:d=\"DAV:\" {ns} \
         xmlns:a=\"{APPLE}\"><d:prop><d:current-user-principal/><d:resourcetype/><d:displayname/>\
         <x:{home}/><x:supported-calendar-component-set/><a:calendar-color/></d:prop></d:propfind>"
    )
}

/// Returns the user's address books (or calendars), starting at `start`,
/// which may be a collection, a principal, a home set, or a server root.
pub async fn discover(client: &Client, start: &Url, kind: Kind) -> Result<Vec<Found>, Error> {
    let mut tries = Vec::new();
    if matches!(start.path(), "" | "/")
        && let Ok(w) = start.join(kind.well_known())
    {
        tries.push(w);
    }
    tries.push(start.clone());
    let mut last = Error::Bad(format!("{start} 上没找到{}", kind.noun()));
    for url in tries {
        match collections(client, &url, kind).await {
            Ok(found) => return Ok(found),
            Err(e @ Error::Login(_)) => return Err(e),
            Err(Error::Status(403, _)) => return Err(Error::Login(403)),
            Err(e) => last = e,
        }
    }
    Err(last)
}

async fn collections(client: &Client, url: &Url, kind: Kind) -> Result<Vec<Found>, Error> {
    let body = propfind_body(kind);
    let (ns, name) = kind.home_set();
    let (coll_ns, coll) = kind.collection();
    let (ms, base) = client.propfind(url, "0", &body).await?;
    let r = ms.responses.first().ok_or_else(|| Error::Bad(format!("{url} 什么也没回")))?;
    if r.is_a(coll_ns, coll) {
        // The address book (or calendar) itself.
        return Ok(found(r, &base).into_iter().collect());
    }
    let home = match first_href(r, ns, name, &base) {
        Some(home) => home,
        None => {
            let principal = first_href(r, DAV, "current-user-principal", &base)
                .ok_or_else(|| Error::Bad(format!("{url} 没说用户在哪（current-user-principal）")))?;
            let (ms, base) = client.propfind(&principal, "0", &body).await?;
            let r = ms.responses.first().ok_or_else(|| Error::Bad(format!("{principal} 什么也没回")))?;
            first_href(r, ns, name, &base)
                .ok_or_else(|| Error::Bad(format!("{principal} 没说{}在哪（{name}）", kind.noun())))?
        }
    };
    let (ms, base) = client.propfind(&home, "1", &body).await?;
    let found: Vec<Found> = ms
        .responses
        .iter()
        .filter(|r| r.is_a(coll_ns, coll) && (kind == Kind::Card || takes_events(r)))
        .filter_map(|r| found(r, &base))
        .collect();
    if found.is_empty() {
        return Err(Error::Bad(format!("{home} 下面没有{}", kind.noun())));
    }
    Ok(found)
}

/// Escapes `s` for an XML body.
pub(crate) fn esc(s: &str) -> String {
    xml::escape(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_known_and_entered_servers() {
        assert_eq!(known("Me@QQ.com", Kind::Card).as_deref(), Some("https://dav.qq.com/"));
        assert_eq!(known("me@163.com", Kind::Card).as_deref(), Some("https://contacts.163.com/"));
        assert_eq!(known("me@163.com", Kind::Cal).as_deref(), Some("https://163.com/"), "its /.well-known");
        assert!(known("a@gmail.com", Kind::Card).unwrap().contains("/principals/a@gmail.com/lists/default/"));
        assert_eq!(known("a@outlook.com", Kind::Card), None);
        assert_eq!(start_url("dav.example.com").unwrap().as_str(), "https://dav.example.com/");
        assert!(start_url("ftp://x").is_err());
    }
}
