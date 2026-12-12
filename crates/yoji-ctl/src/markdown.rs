//! Conversion of Markdown, as agents write it, to the HTML the composer
//! keeps.

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd, html};

/// Converts `text` to HTML. A line break stays a line break, as is usual in
/// mail. HTML in the text is escaped and shown as written.
pub fn to_html(text: &str) -> String {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH;
    let events = Parser::new_ext(text, options).map(|e| match e {
        Event::SoftBreak => Event::HardBreak,
        Event::Start(Tag::HtmlBlock) => Event::Start(Tag::Paragraph),
        Event::End(TagEnd::HtmlBlock) => Event::End(TagEnd::Paragraph),
        Event::Html(s) | Event::InlineHtml(s) => Event::Text(s),
        e => e,
    });
    let mut out = String::new();
    html::push_html(&mut out, events);
    out
}

#[cfg(test)]
mod tests {
    use super::to_html;

    #[test]
    fn converts_mail_markdown() {
        assert_eq!(to_html("你好，\n照片在附件里。\n\n谢谢"), "<p>你好，<br />\n照片在附件里。</p>\n<p>谢谢</p>\n");
        assert_eq!(to_html("- **一**\n- 二"), "<ul>\n<li><strong>一</strong></li>\n<li>二</li>\n</ul>\n");
        assert_eq!(to_html("<script>x</script>"), "<p>&lt;script&gt;x&lt;/script&gt;</p>\n");
        assert_eq!(to_html("见 <b>这里</b>"), "<p>见 &lt;b&gt;这里&lt;/b&gt;</p>\n");
    }
}
