//! Mailing list unsubscription: List-Unsubscribe (RFC 2369) and its
//! one-click form, List-Unsubscribe-Post (RFC 8058).

use crate::headers::header_values;

/// Unsubscribe methods that a message offers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Unsubscribe {
    /// An https URL that accepts a POST of `List-Unsubscribe=One-Click` and
    /// completes the unsubscription, with no page to open and no mail to
    /// send.
    pub one_click: Option<String>,
    /// A page to open in the browser. It is the same URL as `one_click`
    /// when that is set.
    pub web: Option<String>,
    /// A `mailto:` URL. Sending the mail it describes unsubscribes.
    pub mailto: Option<String>,
}

/// Returns how to unsubscribe from the list a message came from, if the
/// message says.
pub fn unsubscribe(raw_headers: &[u8]) -> Option<Unsubscribe> {
    let mut found = Unsubscribe::default();
    for value in header_values(raw_headers, "List-Unsubscribe") {
        for uri in uris(&String::from_utf8_lossy(&value)) {
            let scheme = uri.split_once(':').map(|(s, _)| s.to_ascii_lowercase()).unwrap_or_default();
            match scheme.as_str() {
                "mailto" if found.mailto.is_none() && uri.len() > 7 => found.mailto = Some(uri),
                "https" | "http" if found.web.is_none() && uri.contains("://") => found.web = Some(uri),
                _ => {}
            }
        }
    }
    let one_click = header_values(raw_headers, "List-Unsubscribe-Post")
        .iter()
        .any(|v| unfold(&String::from_utf8_lossy(v)).eq_ignore_ascii_case("List-Unsubscribe=One-Click"));
    if one_click {
        found.one_click = found.web.clone().filter(|w| w.get(..8).is_some_and(|s| s.eq_ignore_ascii_case("https://")));
    }
    (found.web.is_some() || found.mailto.is_some()).then_some(found)
}

/// Extracts the URIs of a List-Unsubscribe value. Each is in angle
/// brackets, with whitespace left by folding removed. Comments in
/// parentheses are skipped. Some senders omit the brackets, in which case
/// the value is split at commas.
fn uris(value: &str) -> Vec<String> {
    let squeeze = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
    let mut out = Vec::new();
    let mut rest = value;
    while let Some(open) = rest.find('<') {
        let Some(len) = rest[open + 1..].find('>') else { break };
        out.push(squeeze(&rest[open + 1..open + 1 + len]));
        rest = &rest[open + 1 + len + 1..];
    }
    if out.is_empty() {
        out = value.split(',').map(|p| squeeze(strip_comments(p).trim())).filter(|u| u.contains(':')).collect();
    }
    out
}

fn strip_comments(s: &str) -> String {
    let mut depth = 0usize;
    s.chars()
        .filter(|&c| match c {
            '(' => {
                depth += 1;
                false
            }
            ')' => {
                depth = depth.saturating_sub(1);
                false
            }
            _ => depth == 0,
        })
        .collect()
}

fn unfold(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(headers: &str) -> Option<Unsubscribe> {
        unsubscribe(format!("From: a@b.com\r\n{headers}Subject: x\r\n\r\n").as_bytes())
    }

    #[test]
    fn one_click_needs_post_header_and_https() {
        let both = "List-Unsubscribe: <mailto:leave@list.example.com?subject=unsubscribe>,\r\n <https://list.example.com/u?id=1>\r\n";
        let u = of(&format!("{both}List-Unsubscribe-Post: List-Unsubscribe=One-Click\r\n")).unwrap();
        assert_eq!(u.one_click.as_deref(), Some("https://list.example.com/u?id=1"));
        assert_eq!(u.web, u.one_click);
        assert_eq!(u.mailto.as_deref(), Some("mailto:leave@list.example.com?subject=unsubscribe"));

        let u = of(both).unwrap();
        assert_eq!((u.one_click, u.web.as_deref()), (None, Some("https://list.example.com/u?id=1")));

        let plain =
            "List-Unsubscribe: <http://list.example.com/u>\r\nList-Unsubscribe-Post: List-Unsubscribe=One-Click\r\n";
        let u = of(plain).unwrap();
        assert_eq!((u.one_click, u.web.as_deref()), (None, Some("http://list.example.com/u")));
    }

    #[test]
    fn folded_commented_and_bare_values() {
        let folded = "List-Unsubscribe: (Use this to leave)\r\n <https://e.example.com/unsub?\r\n\tu=7&l=9>\r\n";
        assert_eq!(of(folded).unwrap().web.as_deref(), Some("https://e.example.com/unsub?u=7&l=9"));
        let bare = "List-Unsubscribe: https://e.example.com/u, mailto:off@e.example.com\r\n";
        let u = of(bare).unwrap();
        assert_eq!(u.web.as_deref(), Some("https://e.example.com/u"));
        assert_eq!(u.mailto.as_deref(), Some("mailto:off@e.example.com"));
    }

    #[test]
    fn no_usable_uri() {
        assert_eq!(of(""), None);
        assert_eq!(of("List-Unsubscribe: <javascript:alert(1)>, <ftp://x.example.com/>\r\n"), None);
        assert_eq!(of("List-Unsubscribe: <mailto:>\r\n"), None);
    }
}
