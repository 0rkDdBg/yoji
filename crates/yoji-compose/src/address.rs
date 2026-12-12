//! Parsing of addresses typed or pasted by the user, and of `mailto:` links.

#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct Address {
    pub name: Option<String>,
    pub addr: String,
}

/// Returns whether `addr` looks like an address a server would accept. It
/// has one `@` with text on both sides, a dot in the domain, no spaces, and
/// only ASCII.
fn valid(addr: &str) -> bool {
    let Some((local, domain)) = addr.rsplit_once('@') else { return false };
    !local.is_empty()
        && !domain.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !local.contains('@')
        && addr.bytes().all(|b| b.is_ascii_graphic() && !b"<>()[]\\,;:\"".contains(&b))
}

/// Parses one address: `addr`, `<addr>`, `Name <addr>` or `"Name" <addr>`.
pub fn parse_address(input: &str) -> Result<Address, String> {
    let s = input.trim();
    let bad = || format!("「{s}」不是有效的邮箱地址");
    let (name, addr) = match (s.rfind('<'), s.ends_with('>')) {
        (Some(open), true) => {
            let name = s[..open].trim();
            let name = name.strip_prefix('"').and_then(|n| n.strip_suffix('"')).unwrap_or(name);
            let name = name.replace("\\\"", "\"").replace("\\\\", "\\");
            (Some(name).filter(|n| !n.trim().is_empty()), s[open + 1..s.len() - 1].trim())
        }
        _ => (None, s),
    };
    let addr = addr.strip_prefix("mailto:").unwrap_or(addr);
    if !valid(addr) {
        return Err(bad());
    }
    Ok(Address { name, addr: addr.to_owned() })
}

/// Parses a list typed or pasted into a recipient field. Entries are split at
/// commas, semicolons and newlines, including the full-width forms and 、
/// that an IME produces, but not inside quotes or angle brackets.
pub fn parse_addresses(input: &str) -> Result<Vec<Address>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let (mut quoted, mut angle) = (false, false);
    let mut flush = |cur: &mut String| -> Result<(), String> {
        if !cur.trim().is_empty() {
            out.push(parse_address(cur)?);
        }
        cur.clear();
        Ok(())
    };
    for c in input.chars() {
        match c {
            '"' => quoted = !quoted,
            '<' if !quoted => angle = true,
            '>' if !quoted => angle = false,
            ',' | ';' | '，' | '；' | '、' | '\n' | '\r' if !quoted && !angle => {
                flush(&mut cur)?;
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    flush(&mut cur)?;
    Ok(out)
}

/// Fields requested by a `mailto:` link.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Mailto {
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub bcc: Vec<Address>,
    pub subject: Option<String>,
    pub body: Option<String>,
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    let hex = |i: usize| bytes.get(i).and_then(|&b| (b as char).to_digit(16)).map(|d| d as u8);
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let (Some(h), Some(l)) = (hex(i + 1), hex(i + 2))
        {
            out.push(h << 4 | l);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parses `mailto:a@b?cc=c@d&subject=…&body=…` (RFC 6068). Addresses that
/// fail to parse are skipped.
pub fn parse_mailto(url: &str) -> Option<Mailto> {
    let rest = url.trim();
    let rest = rest.get(..7).filter(|p| p.eq_ignore_ascii_case("mailto:")).map(|_| &rest[7..])?;
    let (to, query) = rest.split_once('?').unwrap_or((rest, ""));
    let list = |s: &str| parse_addresses(&percent_decode(s)).unwrap_or_default();
    let mut m = Mailto { to: list(to), ..Default::default() };
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        match k.to_ascii_lowercase().as_str() {
            "to" => m.to.extend(list(v)),
            "cc" => m.cc.extend(list(v)),
            "bcc" => m.bcc.extend(list(v)),
            "subject" => m.subject = Some(percent_decode(v)),
            "body" => m.body = Some(percent_decode(v)),
            _ => {}
        }
    }
    Some(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(name: Option<&str>, addr: &str) -> Address {
        Address { name: name.map(str::to_owned), addr: addr.into() }
    }

    #[test]
    fn single_addresses() {
        assert_eq!(parse_address(" a@b.com ").unwrap(), a(None, "a@b.com"));
        assert_eq!(parse_address("<a@b.com>").unwrap(), a(None, "a@b.com"));
        assert_eq!(parse_address("张伟 <z@163.com>").unwrap(), a(Some("张伟"), "z@163.com"));
        assert_eq!(parse_address("\"Lee, Ann\" <a@b.com>").unwrap(), a(Some("Lee, Ann"), "a@b.com"));
        for bad in ["", "a", "a@b", "a b@c.com", "@b.com", "a@.com", "张@163.com"] {
            assert!(parse_address(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn splits_lists_on_ime_separators() {
        let got = parse_addresses("a@b.com， 张伟 <z@163.com>；\"Lee, Ann\" <l@x.org>、c@d.cn\n").unwrap();
        assert_eq!(
            got,
            [a(None, "a@b.com"), a(Some("张伟"), "z@163.com"), a(Some("Lee, Ann"), "l@x.org"), a(None, "c@d.cn")]
        );
        assert!(parse_addresses("a@b.com, oops").unwrap_err().contains("oops"));
        assert_eq!(parse_addresses(" , ").unwrap(), []);
    }

    #[test]
    fn mailto_links() {
        let m = parse_mailto("mailto:a@b.com,c@d.com?cc=e@f.com&subject=%E4%BD%A0%E5%A5%BD&body=line%0Atwo").unwrap();
        assert_eq!(m.to, [a(None, "a@b.com"), a(None, "c@d.com")]);
        assert_eq!(m.cc, [a(None, "e@f.com")]);
        assert_eq!(m.subject.as_deref(), Some("你好"));
        assert_eq!(m.body.as_deref(), Some("line\ntwo"));
        assert_eq!(parse_mailto("MAILTO:x@y.com").unwrap().to, [a(None, "x@y.com")]);
        assert_eq!(parse_mailto("http://x"), None);
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%4"), "%4");
    }
}
