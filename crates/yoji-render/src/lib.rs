//! Turns a raw message into an HTML fragment that is safe to display in the
//! sandboxed reading frame.
//!
//! The frame's CSP is the second line of defense, not the first. On WebView2
//! a nested iframe or a meta refresh opens a TCP connection before CSP stops
//! it, so everything that could reach the network is removed here.
//!
//! - `<style>` blocks are inlined first (no remote stylesheets), then the
//!   HTML goes through an ammonia allowlist.
//! - Links keep only http, https and mailto. The frame's helper script
//!   reports clicks and the app decides what to do.
//! - Images keep only `data:image/…`. `cid:` images are replaced by their
//!   part from this message. A remote image becomes `yoji-img:N`, which the
//!   frame cannot load (its CSP allows only `data:`) until the app fetches
//!   `remote[N]` and the helper inserts it. Known tracking pixels are
//!   dropped and counted.
//! - Style declarations that load resources or escape the frame layout
//!   (`url()`, `expression()`, `position: fixed`) are dropped.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use base64::Engine;
use mail_parser::{MessageParser, MimeHeaders, PartType};

mod text;
mod trackers;

pub use text::html_to_text;
pub use trackers::is_tracker;

/// Version of the sanitizing rules. Bump it when they change so cached
/// renderings are regenerated.
pub const RULES_VERSION: u32 = 2;

/// Largest inline image embedded in the page.
const MAX_INLINE_IMAGE: usize = 5 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Attachment {
    pub index: usize,
    pub name: Option<String>,
    pub content_type: String,
    pub size: usize,
    /// Whether the HTML displays it by its Content-ID.
    pub inline: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct Rendered {
    /// A body fragment of safe HTML, without `<html>` or `<head>`.
    pub html: String,
    /// Whether the message had no HTML part. In that case `html` is its text,
    /// escaped.
    pub from_text: bool,
    /// Remote image URLs, indexed by the N of their `yoji-img:N` placeholder.
    pub remote: Vec<String>,
    /// Number of known tracking pixels dropped.
    pub trackers: usize,
    pub attachments: Vec<Attachment>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Options<'a> {
    /// Whether to show the text part even when there is an HTML part.
    pub prefer_text: bool,
    /// The charset the user chose for this message.
    pub charset: Option<&'a str>,
}

pub fn render(raw: &[u8], options: Options<'_>) -> Rendered {
    let parsed = yoji_mime::parse(raw, yoji_mime::Hints::cn(options.charset)).ok();
    let attachments = parsed
        .as_ref()
        .map(|p| {
            p.attachments
                .iter()
                .enumerate()
                .map(|(index, a)| Attachment {
                    index,
                    name: a.name.clone(),
                    content_type: a.content_type.clone(),
                    size: a.size,
                    inline: a.inline,
                })
                .collect()
        })
        .unwrap_or_default();
    let html = parsed.as_ref().and_then(|p| p.html.clone()).filter(|_| !options.prefer_text);
    match html {
        Some(html) => {
            let images = inline_images(raw);
            let Sanitized { html, remote, trackers } = clean(&html, &images, Remote::Hold);
            Rendered { html, from_text: false, remote, trackers, attachments }
        }
        None => {
            let text = parsed.and_then(|p| p.text).unwrap_or_default();
            Rendered { html: text_to_html(&text), from_text: true, remote: Vec::new(), trackers: 0, attachments }
        }
    }
}

/// Returns the message's `image/*` parts by Content-ID, as data: URLs.
fn inline_images(raw: &[u8]) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Some(message) = std::panic::catch_unwind(|| MessageParser::default().parse(raw)).ok().flatten() else {
        return out;
    };
    for part in &message.parts {
        let Some(id) = part.content_id() else { continue };
        let Some(ct) = part.content_type() else { continue };
        if !ct.ctype().eq_ignore_ascii_case("image") {
            continue;
        }
        let bytes: &[u8] = match &part.body {
            PartType::Binary(b) | PartType::InlineBinary(b) => b,
            _ => continue,
        };
        if bytes.len() > MAX_INLINE_IMAGE {
            continue;
        }
        let subtype = ct.subtype().unwrap_or("png").to_ascii_lowercase();
        // SVG can carry scripts and links, so skip it.
        if !matches!(subtype.as_str(), "png" | "jpeg" | "jpg" | "gif" | "webp" | "bmp") {
            continue;
        }
        let url = format!("data:image/{subtype};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes));
        out.insert(id.trim().trim_start_matches('<').trim_end_matches('>').to_owned(), url);
    }
    out
}

const TAGS: &[&str] = &[
    "a",
    "abbr",
    "address",
    "article",
    "b",
    "bdi",
    "bdo",
    "big",
    "blockquote",
    "br",
    "caption",
    "center",
    "cite",
    "code",
    "col",
    "colgroup",
    "dd",
    "del",
    "details",
    "dfn",
    "div",
    "dl",
    "dt",
    "em",
    "figcaption",
    "figure",
    "font",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "i",
    "img",
    "ins",
    "kbd",
    "li",
    "mark",
    "ol",
    "p",
    "pre",
    "q",
    "s",
    "samp",
    "section",
    "small",
    "span",
    "strike",
    "strong",
    "sub",
    "summary",
    "sup",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "tt",
    "u",
    "ul",
    "wbr",
];

/// Tags removed together with their content.
const CLEAN_CONTENT: &[&str] =
    &["script", "style", "title", "head", "noscript", "template", "object", "iframe", "svg", "math"];

const GENERIC_ATTRIBUTES: &[&str] =
    &["style", "align", "valign", "width", "height", "dir", "lang", "title", "bgcolor", "color", "border"];

const STYLE_BANNED: &[&str] = &["url(", "expression(", "javascript:", "@import", "behavior:", "-moz-binding"];

/// Drops the declarations of a style attribute that could load resources or
/// escape the frame's layout.
fn filter_style(style: &str) -> String {
    style
        .split(';')
        .map(str::trim)
        .filter(|decl| !decl.is_empty())
        .filter(|decl| {
            let lower: String = decl.to_ascii_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
            // CSS escapes could spell url( any number of ways.
            !lower.contains('\\')
                && !STYLE_BANNED.iter().any(|b| lower.contains(b))
                && !lower.starts_with("position:fixed")
                && !lower.starts_with("position:sticky")
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// A message in the form a reply quotes it or a forward passes it on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Quoted {
    /// Safe HTML with the message's own images inlined. Remote images are
    /// kept because this goes to the recipients. Locally it is displayed only
    /// after passing through [`sanitize`] again.
    pub html: Option<String>,
    /// The text part, or the HTML as text.
    pub text: String,
}

/// Returns the message as a reply or forward quotes it. `charset` is the one
/// the user chose for this message.
pub fn quoted(raw: &[u8], charset: Option<&str>) -> Quoted {
    let Ok(parsed) = yoji_mime::parse(raw, yoji_mime::Hints::cn(charset)) else { return Quoted::default() };
    let html = parsed.html.map(|h| clean(&h, &inline_images(raw), Remote::Keep).html);
    // Without a text/plain part, mail-parser derives text from the HTML. Our
    // own conversion keeps quotes and lists.
    let text = match (parsed.text, &html) {
        (Some(t), _) if has_plain_part(raw) && !t.trim().is_empty() => t.replace("\r\n", "\n"),
        (_, Some(h)) => html_to_text(h),
        (t, None) => t.unwrap_or_default().replace("\r\n", "\n"),
    };
    Quoted { html, text }
}

fn has_plain_part(raw: &[u8]) -> bool {
    let Some(message) = std::panic::catch_unwind(|| MessageParser::default().parse(raw)).ok().flatten() else {
        return false;
    };
    message.parts.iter().any(|p| {
        matches!(p.body, PartType::Text(_))
            && p.content_type().is_none_or(|ct| ct.subtype().is_none_or(|s| s.eq_ignore_ascii_case("plain")))
    })
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sanitized {
    pub html: String,
    /// See [`Rendered::remote`].
    pub remote: Vec<String>,
    pub trackers: usize,
}

/// Sanitizes HTML for the app's own pages (the editor). Remote images are
/// removed.
pub fn sanitize(html: &str, images: &HashMap<String, String>) -> String {
    clean(html, images, Remote::Drop).html
}

/// How remote images are handled.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Remote {
    /// Kept for the recipients of a reply or forward.
    Keep,
    Drop,
    /// Replaced with placeholders, for the reading frame.
    Hold,
}

/// Returns the placeholder for remote image `n`. A message cannot contain one
/// itself, because ammonia drops unknown schemes before the filter runs.
fn placeholder(n: usize) -> String {
    format!("yoji-img:{n}")
}

#[derive(Default)]
struct Held {
    urls: Vec<String>,
    trackers: usize,
}

fn clean(html: &str, images: &HashMap<String, String>, mode: Remote) -> Sanitized {
    // Inline <style> rules into style attributes. Nothing is fetched.
    let inliner = css_inline::CSSInliner::new(css_inline::InlineOptions {
        load_remote_stylesheets: false,
        keep_style_tags: false,
        keep_link_tags: false,
        keep_at_rules: false,
        ..Default::default()
    });
    let inlined =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| inliner.inline(html))).ok().and_then(Result::ok);
    let html = inlined.as_deref().unwrap_or(html);

    let held = Arc::new(Mutex::new(Held::default()));
    let seen = held.clone();
    let images = images.clone();
    let mut b = ammonia::Builder::default();
    b.tags(TAGS.iter().copied().collect())
        .clean_content_tags(CLEAN_CONTENT.iter().copied().collect())
        .generic_attributes(GENERIC_ATTRIBUTES.iter().copied().collect())
        .tag_attributes(HashMap::from([
            ("a", HashSet::from(["href"])),
            ("img", HashSet::from(["src", "alt", "width", "height"])),
            ("td", HashSet::from(["colspan", "rowspan", "nowrap"])),
            ("th", HashSet::from(["colspan", "rowspan", "nowrap", "scope"])),
            ("table", HashSet::from(["cellpadding", "cellspacing", "summary"])),
            ("font", HashSet::from(["face", "size"])),
            ("col", HashSet::from(["span"])),
            ("colgroup", HashSet::from(["span"])),
            ("ol", HashSet::from(["start", "type"])),
            ("ul", HashSet::from(["type"])),
            ("li", HashSet::from(["value"])),
        ]))
        // Classes that mark a reply's quote, so the reader can fold it.
        .allowed_classes(HashMap::from([
            ("div", HashSet::from(["gmail_quote", "gmail_attr"])),
            ("blockquote", HashSet::from(["gmail_quote"])),
        ]))
        .url_schemes(HashSet::from(["http", "https", "mailto", "data", "cid"]))
        .url_relative(ammonia::UrlRelative::Deny)
        .link_rel(Some("noopener noreferrer"))
        .strip_comments(true)
        .attribute_filter(move |element, attribute, value| match (element, attribute) {
            // A cid: image becomes this message's own image. A remote image
            // becomes its placeholder, the same one for the same URL.
            ("img", "src") => {
                let v = value.trim();
                if v.len() > 4 && v[..4].eq_ignore_ascii_case("cid:") {
                    return images.get(v[4..].trim()).map(|url| Cow::Owned(url.clone()));
                }
                let lower = v.to_ascii_lowercase();
                if lower.starts_with("data:image/") && !lower.starts_with("data:image/svg") {
                    return Some(Cow::Borrowed(value));
                }
                if !(lower.starts_with("http://") || lower.starts_with("https://")) {
                    return None;
                }
                let url = v.to_owned();
                match mode {
                    Remote::Keep => return Some(Cow::Owned(url)),
                    Remote::Drop => return None,
                    Remote::Hold => {}
                }
                let mut r = seen.lock().unwrap_or_else(|e| e.into_inner());
                if is_tracker(&url) {
                    r.trackers += 1;
                    return None;
                }
                let n = r.urls.iter().position(|u| *u == url).unwrap_or_else(|| {
                    r.urls.push(url);
                    r.urls.len() - 1
                });
                Some(Cow::Owned(placeholder(n)))
            }
            (_, "href") => {
                let trimmed = value.trim();
                let lower = trimmed.to_ascii_lowercase();
                (lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:")).then(
                    || if trimmed.len() == value.len() { Cow::Borrowed(value) } else { Cow::Owned(trimmed.to_owned()) },
                )
            }
            (_, "style") => {
                let filtered = filter_style(value);
                (!filtered.is_empty()).then_some(Cow::Owned(filtered))
            }
            _ => Some(Cow::Borrowed(value)),
        });
    let html = b.clean(html).to_string();
    let r = std::mem::take(&mut *held.lock().unwrap_or_else(|e| e.into_inner()));
    Sanitized { html, remote: r.urls, trackers: r.trackers }
}

fn escape(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
}

/// Converts plain text to HTML. The text is escaped, http(s) URLs become
/// links, and quoted lines are marked for the frame's stylesheet.
pub fn text_to_html(text: &str) -> String {
    let mut out = String::from("<div class=\"yoji-text\">");
    for line in text.lines() {
        let quoted = line.trim_start().starts_with('>');
        if quoted {
            out.push_str("<span class=\"yoji-quote\">");
        }
        let mut rest = line;
        while let Some(start) = find_url(rest) {
            escape(&rest[..start], &mut out);
            let end = rest[start..]
                .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '）' | '，' | '。' | '、'))
                .map_or(rest.len(), |e| start + e);
            let mut url = &rest[start..end];
            // Closing punctuation of a sentence is not part of the URL.
            while url.ends_with(['.', ',', ')', ';', ':', '!', '?']) {
                url = &url[..url.len() - 1];
            }
            let end = start + url.len();
            out.push_str("<a href=\"");
            escape(url, &mut out);
            out.push_str("\">");
            escape(url, &mut out);
            out.push_str("</a>");
            rest = &rest[end..];
        }
        escape(rest, &mut out);
        if quoted {
            out.push_str("</span>");
        }
        out.push('\n');
    }
    out.push_str("</div>");
    out
}

fn find_url(s: &str) -> Option<usize> {
    let lower = s.to_ascii_lowercase();
    [lower.find("https://"), lower.find("http://")].into_iter().flatten().min()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean(html: &str) -> (String, Vec<String>) {
        let s = super::clean(
            html,
            &HashMap::from([("logo@x".to_owned(), "data:image/png;base64,AAAA".to_owned())]),
            Remote::Hold,
        );
        (s.html, s.remote)
    }

    #[test]
    fn strips_network_access_and_scripts() {
        let hostile = r#"<html><head><base href="https://evil/"><meta http-equiv="refresh" content="0;url=https://evil/r">
<link rel="stylesheet" href="https://evil/s.css"><style>@import url(https://evil/i.css); p { color: red }
@font-face { src: url(https://evil/f.woff) }</style><script>alert(1)</script></head>
<body onload="x()"><p>hello</p><img src="https://evil/pixel.gif" onerror="x()"><img src="cid:logo@x">
<svg onload="x()"><image href="https://evil/s"/></svg><iframe src="https://evil/f"></iframe><object data="https://evil/o"></object>
<form action="https://evil/post"><input name=a></form><video poster="https://evil/p"></video>
<div style="background: url(https://evil/bg); color: blue; position: fixed">x</div><table background="https://evil/t"><tr><td>t</td></tr></table>
<a href="javascript:alert(1)">js</a><a href="search-ms:query=x">ms</a><a href="https://ok.example/" target="_blank">ok</a><a href="/rel">rel</a></body></html>"#;
        let (out, remote) = clean(hostile);
        for bad in [
            "evil",
            "script",
            "onload",
            "onerror",
            "iframe",
            "object",
            "form",
            "input",
            "svg",
            "<style",
            "<meta",
            "<link",
            "<base",
            "javascript",
            "search-ms",
            "target",
            "position",
            "/rel",
        ] {
            assert!(!out.contains(bad), "{bad} survived in {out}");
        }
        assert_eq!(remote, ["https://evil/pixel.gif"]);
        assert!(out.contains(r#"<img src="yoji-img:0">"#), "{out}");
        assert!(out.contains(r#"<p style="color: red">hello</p>"#), "{out}");
        assert!(out.contains(r#"src="data:image/png;base64,AAAA""#), "{out}");
        assert!(out.contains(r#"<a href="https://ok.example/" rel="noopener noreferrer">ok</a>"#), "{out}");
        assert!(out.contains("color: blue"), "{out}");
    }

    #[test]
    fn holds_remote_images_drops_trackers() {
        let html = r#"<img src="https://cdn.example/a.png" alt="a"><img src="https://cdn.example/b.png"><img src=" https://cdn.example/a.png ">
<img src="https://us5.list-manage.com/track/open.php?u=1"><img src="yoji-img:7"><img src="http://cdn.example/c.png" width="1" height="1">"#;
        let s = super::clean(html, &HashMap::new(), Remote::Hold);
        assert_eq!(s.remote, ["https://cdn.example/a.png", "https://cdn.example/b.png", "http://cdn.example/c.png"]);
        assert_eq!(s.trackers, 1);
        assert_eq!(s.html.matches(r#"src="yoji-img:0""#).count(), 2, "{}", s.html);
        assert!(s.html.contains(r#"src="yoji-img:1""#) && s.html.contains(r#"src="yoji-img:2""#), "{}", s.html);
        // A placeholder written in the message itself is not treated as one.
        assert!(!s.html.contains("yoji-img:7") && !s.html.contains("list-manage"), "{}", s.html);
        // The app's own pages get no remote images at all.
        assert!(!sanitize(html, &HashMap::new()).contains("img:") && !sanitize(html, &HashMap::new()).contains("cdn"));
    }

    #[test]
    fn refuses_css_escapes_and_svg_data() {
        let (out, _) = clean(
            r#"<div style="background: u\72l(https://evil/x)">a</div><img src="data:image/svg+xml;base64,PHN2Zz4=">"#,
        );
        assert!(!out.contains("evil") && !out.contains("svg"), "{out}");
    }

    #[test]
    fn keeps_only_quote_classes() {
        let (out, _) = clean(
            r#"<div class="gmail_quote gmail_quote_container evil"><div class="gmail_attr">x 写道：</div><blockquote class="gmail_quote other" id="isReplyContent">old</blockquote></div><p class="gmail_quote">no</p>"#,
        );
        assert!(out.contains(r#"<div class="gmail_quote"><div class="gmail_attr">"#), "{out}");
        assert!(out.contains(r#"<blockquote class="gmail_quote">old"#), "{out}");
        assert!(!out.contains("evil") && !out.contains("other") && !out.contains("isReply"), "{out}");
        assert!(out.contains("<p>no</p>"), "{out}");
    }

    #[test]
    fn text_to_escaped_html_with_links() {
        let html = text_to_html("见 https://example.com/a?b=1&c=2。\n> <quoted>\nhttp://x.cn).");
        assert!(html.contains(r#"<a href="https://example.com/a?b=1&amp;c=2">"#), "{html}");
        assert!(html.contains(r#"<span class="yoji-quote">&gt; &lt;quoted&gt;</span>"#), "{html}");
        assert!(html.contains(r#"<a href="http://x.cn">http://x.cn</a>)."#), "{html}");
    }

    #[test]
    fn quote_keeps_remote_images() {
        let raw = b"Content-Type: multipart/related; boundary=b\r\n\r\n--b\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>hi <img src=\"cid:img1\"><img src=\"https://x.example/a.png\"></p><script>x()</script>\r\n--b\r\nContent-Type: image/png\r\nContent-ID: <img1>\r\nContent-Transfer-Encoding: base64\r\n\r\niVBORw0KGgo=\r\n--b--\r\n";
        let q = quoted(raw, None);
        let html = q.html.unwrap();
        assert!(
            html.contains("data:image/png;base64,iVBORw0KGgo=") && html.contains("https://x.example/a.png"),
            "{html}"
        );
        assert!(!html.contains("script"));
        assert_eq!(q.text, "hi");
        let r = render(raw, Options::default());
        assert!(r.attachments.iter().all(|a| a.inline), "{:?}", r.attachments);
        let plain = quoted(b"Content-Type: text/plain; charset=utf-8\r\n\r\nline one\r\nline two\r\n", None);
        assert_eq!((plain.html, plain.text.trim_end()), (None, "line one\nline two"));
    }

    #[test]
    fn renders_message_with_cid_image() {
        let raw = b"Content-Type: multipart/related; boundary=b\r\n\r\n--b\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>hi <img src=\"cid:img1\"></p>\r\n--b\r\nContent-Type: image/png\r\nContent-ID: <img1>\r\nContent-Transfer-Encoding: base64\r\n\r\niVBORw0KGgo=\r\n--b--\r\n";
        let r = render(raw, Options::default());
        assert!(!r.from_text);
        assert!(r.html.contains("data:image/png;base64,iVBORw0KGgo="), "{}", r.html);
        let text = render(b"Content-Type: text/plain; charset=utf-8\r\n\r\n<b>not bold</b>\r\n", Options::default());
        assert!(text.from_text && text.html.contains("&lt;b&gt;not bold&lt;/b&gt;"));
    }
}
