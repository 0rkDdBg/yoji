//! HTML-to-text conversion, used for the text part of HTML messages yoji
//! sends and for quoting an HTML-only message in a plain-text reply.
//!
//! The HTML goes through ammonia first, so the input walked here is well
//! formed: known tags only, quoted attributes, escaped entities.

use std::collections::{HashMap, HashSet};

/// Tags that start and end their own block.
const BLOCKS: &[&str] = &[
    "address",
    "article",
    "center",
    "dd",
    "details",
    "div",
    "dl",
    "dt",
    "figcaption",
    "figure",
    "footer",
    "header",
    "section",
    "summary",
    "table",
    "caption",
];

/// Blocks surrounded by blank lines.
const PARAGRAPHS: &[&str] = &["p", "h1", "h2", "h3", "h4", "h5", "h6", "ul", "ol", "pre", "blockquote"];

fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.find(';').filter(|&e| e <= 10);
        let decoded = end.and_then(|e| {
            let name = &rest[1..e];
            let c = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                "nbsp" => ' ',
                _ => {
                    let n = name.strip_prefix("#x").or_else(|| name.strip_prefix("#X"));
                    let code = match n {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => name.strip_prefix('#')?.parse().ok()?,
                    };
                    char::from_u32(code)?
                }
            };
            Some((c, e))
        });
        match decoded {
            Some((c, e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Returns an attribute's value from the inside of a tag (`a href="…"`).
fn attribute(tag: &str, name: &str) -> Option<String> {
    let pattern = format!(" {name}=\"");
    let start = tag.find(&pattern)? + pattern.len();
    let end = tag[start..].find('"')? + start;
    Some(decode_entities(&tag[start..end]))
}

struct Writer {
    lines: Vec<(usize, String)>,
    cur: String,
    cur_depth: usize,
    depth: usize,
    /// Whether the current line holds only a list marker so far.
    marker_only: bool,
}

impl Writer {
    fn text(&mut self, s: &str) {
        if self.cur.is_empty() {
            self.cur_depth = self.depth;
        }
        self.cur.push_str(s);
        if !s.trim().is_empty() {
            self.marker_only = false;
        }
    }

    fn end_line(&mut self) {
        let line = std::mem::take(&mut self.cur);
        self.lines.push((self.cur_depth, line.trim_end().to_owned()));
        self.cur_depth = self.depth;
        self.marker_only = false;
    }

    /// Ends the line if it has content. With `blank`, also leaves an empty
    /// line after the text above.
    fn block(&mut self, blank: bool) {
        if self.marker_only {
            return;
        }
        if !self.cur.trim().is_empty() {
            self.end_line();
        } else {
            self.cur.clear();
        }
        if blank {
            match self.lines.last_mut() {
                Some((_, l)) if !l.is_empty() => self.lines.push((self.depth, String::new())),
                // The blank line after the end of a quote belongs outside it.
                Some((d, _)) => *d = (*d).min(self.depth),
                None => {}
            }
        }
    }

    fn finish(mut self) -> String {
        if !self.cur.trim().is_empty() {
            self.end_line();
        }
        while self.lines.last().is_some_and(|(_, l)| l.is_empty()) {
            self.lines.pop();
        }
        let start = self.lines.iter().position(|(_, l)| !l.is_empty()).unwrap_or(self.lines.len());
        let mut out = String::new();
        let mut blanks = 0;
        for (depth, line) in &self.lines[start..] {
            if line.is_empty() {
                blanks += 1;
                if blanks > 1 {
                    continue;
                }
            } else {
                blanks = 0;
            }
            let prefix = ">".repeat(*depth);
            out.push_str(&prefix);
            if !line.is_empty() {
                if *depth > 0 {
                    out.push(' ');
                }
                out.push_str(line);
            }
            out.push('\n');
        }
        out.truncate(out.trim_end().len());
        out
    }
}

pub fn html_to_text(html: &str) -> String {
    let cleaned = ammonia::Builder::default()
        .tags(crate::TAGS.iter().copied().collect())
        .clean_content_tags(crate::CLEAN_CONTENT.iter().copied().collect())
        .generic_attributes(HashSet::new())
        .tag_attributes(HashMap::from([("a", HashSet::from(["href"])), ("img", HashSet::from(["alt"]))]))
        .url_schemes(HashSet::from(["http", "https", "mailto"]))
        .link_rel(None)
        .strip_comments(true)
        .clean(html)
        .to_string();

    let mut w = Writer { lines: Vec::new(), cur: String::new(), cur_depth: 0, depth: 0, marker_only: false };
    // Open lists, with the next number for ordered ones.
    let mut lists: Vec<Option<u32>> = Vec::new();
    let mut pre = 0usize;
    let mut links: Vec<(Option<String>, String)> = Vec::new();
    let mut cell = false;
    let mut rest = cleaned.as_str();
    while !rest.is_empty() {
        let Some(open) = rest.find('<') else {
            text(&mut w, rest, pre > 0, &mut links);
            break;
        };
        text(&mut w, &rest[..open], pre > 0, &mut links);
        let close = rest[open..].find('>').map_or(rest.len(), |c| open + c);
        let inside = &rest[open + 1..close];
        rest = rest.get(close + 1..).unwrap_or("");
        let (end, inside) = match inside.strip_prefix('/') {
            Some(i) => (true, i),
            None => (false, inside.trim_end_matches('/')),
        };
        let name = inside.split([' ', '\n', '\t']).next().unwrap_or("").to_ascii_lowercase();
        let n = name.as_str();
        match (n, end) {
            ("br", _) => {
                if w.cur.is_empty() {
                    w.cur_depth = w.depth;
                }
                w.end_line();
            }
            ("hr", _) => {
                w.block(false);
                w.text("----------");
                w.end_line();
            }
            ("blockquote", false) => {
                w.block(true);
                w.depth += 1;
            }
            ("blockquote", true) => {
                w.block(false);
                w.depth = w.depth.saturating_sub(1);
                w.block(true);
            }
            ("ul" | "ol", false) => {
                w.block(lists.is_empty());
                lists.push((n == "ol").then(|| attribute(inside, "start").and_then(|s| s.parse().ok()).unwrap_or(1)));
            }
            ("ul" | "ol", true) => {
                w.block(false);
                lists.pop();
                if lists.is_empty() {
                    w.block(true);
                }
            }
            ("li", false) => {
                w.block(false);
                let indent = "  ".repeat(lists.len().saturating_sub(1));
                let marker = match lists.last_mut() {
                    Some(Some(n)) => {
                        *n += 1;
                        format!("{indent}{}. ", *n - 1)
                    }
                    _ => format!("{indent}- "),
                };
                w.text(&marker);
                w.marker_only = true;
            }
            ("li", true) => w.block(false),
            ("tr", _) => {
                w.block(false);
                cell = false;
            }
            ("td" | "th", false) => {
                if cell && !w.cur.is_empty() {
                    w.text("  ");
                }
                cell = true;
            }
            ("pre", false) => {
                w.block(true);
                pre += 1;
            }
            ("pre", true) => {
                pre = pre.saturating_sub(1);
                w.block(true);
            }
            ("a", false) => links.push((attribute(inside, "href"), String::new())),
            ("a", true) => {
                if let Some((Some(href), label)) = links.pop() {
                    let label = label.trim();
                    let bare = href.trim_start_matches("https://").trim_start_matches("http://").trim_end_matches('/');
                    let shown = label.trim_end_matches('/');
                    if !href.starts_with("mailto:") && !label.is_empty() && shown != href && shown != bare {
                        w.text(&format!(" <{href}>"));
                    }
                }
            }
            ("img", _) => {
                if let Some(alt) = attribute(inside, "alt").filter(|a| !a.trim().is_empty()) {
                    text(&mut w, &format!("[{}]", alt.trim()), false, &mut links);
                }
            }
            (n, _) if PARAGRAPHS.contains(&n) => w.block(lists.is_empty()),
            (n, _) if BLOCKS.contains(&n) => w.block(false),
            _ => {}
        }
    }
    w.finish()
}

/// Writes the text between tags, collapsing whitespace outside `<pre>`.
fn text(w: &mut Writer, raw: &str, pre: bool, links: &mut [(Option<String>, String)]) {
    if raw.is_empty() {
        return;
    }
    let decoded = decode_entities(raw);
    if let Some((_, label)) = links.last_mut() {
        label.push_str(&decoded);
    }
    if pre {
        for (i, line) in decoded.split('\n').enumerate() {
            if i > 0 {
                w.end_line();
            }
            w.text(line);
        }
        return;
    }
    let mut collapsed = String::with_capacity(decoded.len());
    let mut space = w.cur.ends_with(' ') || w.cur.trim().is_empty() || w.marker_only;
    for c in decoded.chars() {
        if c.is_whitespace() {
            if !space {
                collapsed.push(' ');
                space = true;
            }
        } else {
            collapsed.push(c);
            space = false;
        }
    }
    if !collapsed.is_empty() {
        w.text(&collapsed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paragraphs_lists_and_quotes() {
        let html = "<p>你好，</p><p>见下面：</p><ul><li><p>第一</p></li><li><p>第二</p><ol><li>a</li><li>b</li></ol></li></ul>\
                    <p>谢谢<br>李雷</p><blockquote><p>原来的话</p><p>第二段</p><blockquote><p>更早的</p></blockquote></blockquote><p>后记</p>";
        assert_eq!(
            html_to_text(html),
            "你好，\n\n见下面：\n\n- 第一\n- 第二\n  1. a\n  2. b\n\n谢谢\n李雷\n\n> 原来的话\n>\n> 第二段\n>\n>> 更早的\n\n后记"
        );
    }

    #[test]
    fn links_tables_entities_and_junk() {
        let html = r#"<html><head><style>p{color:red}</style><title>T</title></head><body>
            <p>看 <a href="https://example.com/x">这里</a> 和 <a href="https://example.com/">example.com</a>
            &amp; <a href="mailto:a@b.com">a@b.com</a>&nbsp;!</p>
            <table><tr><th>名字</th><th>数量</th></tr><tr><td>苹果</td><td>3</td></tr></table>
            <pre>  缩进
  保留</pre><script>alert(1)</script><img src="x.png" alt="图"><hr><div>完</div></body></html>"#;
        assert_eq!(
            html_to_text(html),
            "看 这里 <https://example.com/x> 和 example.com & a@b.com !\n\n名字  数量\n苹果  3\n\n  缩进\n  保留\n\n[图]\n----------\n完"
        );
        assert_eq!(decode_entities("&lt;&#20013;&#x6587;&bogus;&"), "<中文&bogus;&");
    }
}
