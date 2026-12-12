//! Building BODYSTRUCTURE from a raw message.

use mail_parser::{Header, HeaderName, HeaderValue, Message, MessageParser, MimeHeaders, PartType};

pub fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        if c == '"' || c == '\\' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

fn nstring(s: Option<&str>) -> String {
    s.map_or_else(|| "NIL".into(), quote)
}

pub fn bodystructure(raw: &[u8]) -> String {
    match MessageParser::default().parse(raw) {
        Some(message) => part(&message, 0),
        None => r#"("text" "plain" ("charset" "us-ascii") NIL NIL "7bit" 0 0)"#.into(),
    }
}

fn raw_header<'a>(headers: &'a [Header<'_>], name: HeaderName<'_>) -> Option<&'a HeaderValue<'a>> {
    headers.iter().find(|h| h.name == name).map(|h| &h.value)
}

fn params(attrs: Option<&[mail_parser::Attribute<'_>]>) -> String {
    match attrs {
        Some(a) if !a.is_empty() => {
            let inner: Vec<String> = a.iter().map(|x| format!("{} {}", quote(&x.name), quote(&x.value))).collect();
            format!("({})", inner.join(" "))
        }
        _ => "NIL".into(),
    }
}

fn part(message: &Message<'_>, index: usize) -> String {
    let p = &message.parts[index];
    let ct = p.content_type();
    let (ctype, subtype) = match ct {
        Some(ct) => (ct.ctype().to_ascii_lowercase(), ct.subtype().unwrap_or("plain").to_ascii_lowercase()),
        None => ("text".into(), "plain".into()),
    };
    let attrs = ct.and_then(|c| c.attributes());
    match &p.body {
        PartType::Multipart(children) => {
            let inner: String = children.iter().map(|&c| part(message, c as usize)).collect();
            format!("({inner} {} {} NIL NIL)", quote(&subtype), params(attrs))
        }
        body => {
            let raw = message.raw_message();
            let content = raw.get(p.offset_body as usize..p.offset_end as usize).unwrap_or_default();
            let encoding = match raw_header(&p.headers, HeaderName::ContentTransferEncoding) {
                Some(HeaderValue::Text(t)) => t.trim().to_ascii_lowercase(),
                _ => "7bit".into(),
            };
            let default_params = if ctype == "text" { r#"("charset" "us-ascii")"#.into() } else { "NIL".into() };
            let ps = if attrs.is_some_and(|a| !a.is_empty()) { params(attrs) } else { default_params };
            let lines = content.iter().filter(|&&b| b == b'\n').count();
            let disposition = match p.content_disposition() {
                Some(d) => format!("({} {})", quote(&d.ctype().to_ascii_lowercase()), params(d.attributes())),
                None => "NIL".into(),
            };
            let id = p.content_id();
            let basic = format!(
                "{} {} {ps} {} NIL {} {}",
                quote(&ctype),
                quote(&subtype),
                nstring(id.map(|i| format!("<{i}>")).as_deref()),
                quote(&encoding),
                content.len()
            );
            match body {
                PartType::Message(inner) => {
                    format!(
                        "({basic} (NIL NIL NIL NIL NIL NIL NIL NIL NIL NIL) {} {lines} NIL {disposition} NIL NIL)",
                        part(inner, 0)
                    )
                }
                _ if ctype == "text" => format!("({basic} {lines} NIL {disposition} NIL NIL)"),
                _ => format!("({basic} NIL {disposition} NIL NIL)"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multipart_with_attachment() {
        let raw = b"Content-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nhi\r\n--b\r\n\
Content-Type: application/pdf; name=a.pdf\r\nContent-Disposition: attachment; filename=a.pdf\r\nContent-Transfer-Encoding: base64\r\n\r\naGk=\r\n--b--\r\n";
        let s = bodystructure(raw);
        assert!(s.starts_with(r#"(("text" "plain" ("charset" "utf-8") NIL NIL "7bit" "#), "{s}");
        assert!(s.contains(r#"("application" "pdf" ("name" "a.pdf") NIL NIL "base64" "#), "{s}");
        assert!(s.contains(r#"("attachment" ("filename" "a.pdf"))"#), "{s}");
        assert!(s.ends_with(r#" "mixed" ("boundary" "b") NIL NIL)"#), "{s}");
    }
}
