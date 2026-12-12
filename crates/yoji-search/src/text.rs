//! Text preparation for the full-text index.
//!
//! SQLite's unicode61 tokenizer would treat a run of Chinese characters as
//! one token, so "邮件地址" could only be found whole. Instead, runs are
//! written as overlapping pairs ("邮件 件地 地址") plus the last character
//! alone. A search for one character becomes a prefix query and finds it in
//! any position. Lucene's CJK analyzer and Thunderbird's search use the same
//! approach.

/// Returns whether `c` is Han, kana or hangul, scripts written without spaces
/// between words.
pub fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x3040..=0x30FF   // hiragana, katakana
        | 0x3400..=0x4DBF // CJK extension A
        | 0x4E00..=0x9FFF // CJK unified ideographs
        | 0xAC00..=0xD7AF // hangul syllables
        | 0xF900..=0xFAFF // compatibility ideographs
        | 0x20000..=0x3134F // extensions B–G
    )
}

fn flush(run: &mut Vec<char>, out: &mut String, last_alone: bool) {
    match run.len() {
        0 => {}
        1 => {
            out.push(' ');
            out.push(run[0]);
            out.push(' ');
        }
        n => {
            for pair in run.windows(2) {
                out.push(' ');
                out.extend(pair);
            }
            if last_alone {
                out.push(' ');
                out.push(run[n - 1]);
            }
            out.push(' ');
        }
    }
    run.clear();
}

fn pairs(s: &str, last_alone: bool) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    let mut run = Vec::new();
    for c in s.chars() {
        if is_cjk(c) {
            run.push(c);
        } else {
            flush(&mut run, &mut out, last_alone);
            out.push(c);
        }
    }
    flush(&mut run, &mut out, last_alone);
    out
}

/// Returns the text indexed for `s`.
pub fn index_text(s: &str) -> String {
    pairs(s, true)
}

/// Converts a search term into an FTS5 phrase that matches it anywhere, with
/// its last token as a prefix: `"邮件 件地 地址"*`, `"octo"*`. Returns `None`
/// when the term has nothing the tokenizer would keep.
pub fn phrase(term: &str) -> Option<String> {
    if !term.chars().any(char::is_alphanumeric) {
        return None;
    }
    let text = pairs(term, false);
    Some(format!("\"{}\"*", text.trim().replace('"', "\"\"")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn squash(s: &str) -> String {
        s.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn chinese_becomes_pairs() {
        assert_eq!(squash(&index_text("邮件地址")), "邮件 件地 地址 址");
        assert_eq!(squash(&index_text("张")), "张");
        assert_eq!(squash(&index_text("Re: 会议通知（周五）")), "Re: 会议 议通 通知 知 （ 周五 五 ）");
        assert_eq!(squash(&index_text("Rust邮件")), "Rust 邮件 件");
        assert_eq!(squash(&index_text("plain text")), "plain text");
    }

    #[test]
    fn terms_become_phrases() {
        assert_eq!(phrase("邮件地址").unwrap(), "\"邮件 件地 地址\"*");
        assert_eq!(phrase("邮").unwrap(), "\"邮\"*");
        assert_eq!(phrase("octocat").unwrap(), "\"octocat\"*");
        assert_eq!(phrase("a\"b").unwrap(), "\"a\"\"b\"*");
        assert_eq!(phrase("Rust邮件").unwrap(), "\"Rust 邮件\"*");
        assert_eq!(phrase("@@"), None);
    }
}
