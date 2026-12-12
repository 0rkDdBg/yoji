//! WebDAV multistatus responses (RFC 4918 §13): one response per resource,
//! each with the properties that were found.

pub const DAV: &str = "DAV:";
pub const CARDDAV: &str = "urn:ietf:params:xml:ns:carddav";
pub const CALDAV: &str = "urn:ietf:params:xml:ns:caldav";
pub const APPLE: &str = "http://apple.com/ns/ical/";

/// An XML element and its contents.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Elem {
    pub ns: String,
    pub name: String,
    /// Direct text content, including CDATA.
    pub text: String,
    /// Attributes by local name.
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Elem>,
}

impl Elem {
    fn of(node: roxmltree::Node) -> Elem {
        Elem {
            ns: node.tag_name().namespace().unwrap_or_default().to_owned(),
            name: node.tag_name().name().to_owned(),
            text: node.children().filter(|c| c.is_text()).filter_map(|c| c.text()).collect(),
            attrs: node.attributes().map(|a| (a.name().to_owned(), a.value().to_owned())).collect(),
            children: node.children().filter(|c| c.is_element()).map(Elem::of).collect(),
        }
    }

    pub fn is(&self, ns: &str, name: &str) -> bool {
        self.ns == ns && self.name == name
    }

    pub fn child(&self, ns: &str, name: &str) -> Option<&Elem> {
        self.children.iter().find(|c| c.is(ns, name))
    }

    pub fn has(&self, ns: &str, name: &str) -> bool {
        self.child(ns, name).is_some()
    }

    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    /// Returns the DAV:href children.
    pub fn hrefs(&self) -> Vec<String> {
        self.children.iter().filter(|c| c.is(DAV, "href")).map(|c| c.text.trim().to_owned()).collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Response {
    pub href: String,
    /// The response-level status, if any, such as 404 for a deleted card.
    pub status: Option<u16>,
    /// Properties found, from 2xx propstats.
    pub props: Vec<Elem>,
}

impl Response {
    pub fn prop(&self, ns: &str, name: &str) -> Option<&Elem> {
        self.props.iter().find(|p| p.is(ns, name))
    }

    pub fn text(&self, ns: &str, name: &str) -> Option<String> {
        self.prop(ns, name).map(|e| e.text.trim().to_owned()).filter(|t| !t.is_empty())
    }

    /// Returns the ETag including quotes, as it is sent back in If-Match.
    pub fn etag(&self) -> Option<String> {
        self.text(DAV, "getetag")
    }

    /// Returns whether the resourcetype includes `ns:name` (addressbook,
    /// calendar).
    pub fn is_a(&self, ns: &str, name: &str) -> bool {
        self.prop(DAV, "resourcetype").is_some_and(|t| t.has(ns, name))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Multistatus {
    pub responses: Vec<Response>,
    /// New sync token from a sync-collection report (RFC 6578).
    pub sync_token: Option<String>,
}

/// Parses a status line: `HTTP/1.1 404 Not Found` → 404.
fn status(text: &str) -> Option<u16> {
    text.split_whitespace().nth(1)?.parse().ok()
}

pub fn multistatus(xml: &str) -> Result<Multistatus, String> {
    let doc = roxmltree::Document::parse(xml).map_err(|e| format!("服务器回的 XML 读不懂：{e}"))?;
    let root = Elem::of(doc.root_element());
    if !root.is(DAV, "multistatus") {
        return Err(format!("服务器回的不是 multistatus，而是 {}", root.name));
    }
    let mut out = Multistatus {
        sync_token: root.child(DAV, "sync-token").map(|t| t.text.trim().to_owned()),
        ..Multistatus::default()
    };
    for r in root.children.iter().filter(|c| c.is(DAV, "response")) {
        let Some(href) = r.child(DAV, "href") else { continue };
        let mut response = Response {
            href: href.text.trim().to_owned(),
            status: r.child(DAV, "status").and_then(|s| status(&s.text)),
            props: Vec::new(),
        };
        for ps in r.children.iter().filter(|c| c.is(DAV, "propstat")) {
            let ok = ps.child(DAV, "status").and_then(|s| status(&s.text)).is_some_and(|s| (200..300).contains(&s));
            if let (true, Some(prop)) = (ok, ps.child(DAV, "prop")) {
                response.props.extend(prop.children.iter().cloned());
            }
        }
        out.responses.push(response);
    }
    Ok(out)
}

/// Escapes text for an XML body.
pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_multistatus() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<d:multistatus xmlns:d="DAV:" xmlns:card="urn:ietf:params:xml:ns:carddav">
  <d:response>
    <d:href>/ab/a.vcf</d:href>
    <d:propstat><d:prop><d:getetag>"e1"</d:getetag>
      <card:address-data><![CDATA[BEGIN:VCARD
END:VCARD]]></card:address-data></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>
    <d:propstat><d:prop><d:displayname/></d:prop><d:status>HTTP/1.1 404 Not Found</d:status></d:propstat>
  </d:response>
  <d:response><d:href>/ab/gone.vcf</d:href><d:status>HTTP/1.1 404 Not Found</d:status></d:response>
  <d:response><d:href>/ab/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/><card:addressbook/></d:resourcetype>
    </d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
  <d:sync-token>http://x/sync/7</d:sync-token>
</d:multistatus>"#;
        let ms = multistatus(xml).unwrap();
        assert_eq!(ms.sync_token.as_deref(), Some("http://x/sync/7"));
        assert_eq!(ms.responses.len(), 3);
        let a = &ms.responses[0];
        assert_eq!((a.href.as_str(), a.etag().as_deref()), ("/ab/a.vcf", Some("\"e1\"")));
        assert_eq!(a.text(CARDDAV, "address-data").as_deref(), Some("BEGIN:VCARD\nEND:VCARD"));
        assert!(a.prop(DAV, "displayname").is_none(), "what was not found is not there");
        assert_eq!(ms.responses[1].status, Some(404));
        assert!(ms.responses[2].is_a(CARDDAV, "addressbook"));
        assert!(multistatus("<html/>").is_err());
    }
}
