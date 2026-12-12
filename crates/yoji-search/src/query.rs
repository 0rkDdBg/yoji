//! Search box syntax: words, `"quoted phrases"`, `-word` to exclude, and
//! `from: to: subject: body: in: is: has: before: after:`, each also under
//! its Chinese name. A full-width colon also works, since that is what an IME
//! types.

/// Part of a message in which a term is searched for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    /// Sender, recipients, subject and body.
    Any,
    From,
    /// To and Cc.
    To,
    Subject,
    Body,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Term {
    pub field: Field,
    pub text: String,
    pub negated: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query {
    pub terms: Vec<Term>,
    pub unread: Option<bool>,
    pub flagged: Option<bool>,
    pub attachment: Option<bool>,
    /// Folder names as typed after `in:`.
    pub folders: Vec<String>,
    /// Unix time, inclusive.
    pub after: Option<i64>,
    /// Unix time, exclusive.
    pub before: Option<i64>,
    /// Messages for the user about what could not be understood.
    pub problems: Vec<String>,
}

impl Query {
    /// Returns whether there is nothing to search for. In that case, show
    /// nothing rather than everything.
    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
            && self.unread.is_none()
            && self.flagged.is_none()
            && self.attachment.is_none()
            && self.folders.is_empty()
            && self.after.is_none()
            && self.before.is_none()
    }
}

/// A piece of an IMAP SEARCH for a query. It is either a key sent verbatim,
/// or text the user typed, which the IMAP client quotes or sends as a
/// literal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerPart {
    Key(String),
    Text(String),
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// Formats the UTC day that `unix` falls on in the date form SEARCH takes,
/// such as `18-Oct-2026`.
fn imap_date(unix: i64) -> String {
    let z = unix.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{d}-{}-{y}", MONTHS[(m - 1) as usize])
}

impl Query {
    /// Returns the query as an IMAP SEARCH, for mail whose body is not stored
    /// locally. The index knows every message's headers, but only the bodies
    /// that were fetched. Returns `None` when nothing in the query looks into
    /// bodies, so the server could add nothing. The dates are a day wider
    /// than requested, because servers compare in their own day. Folders,
    /// flags and exact times are left to whoever receives the results.
    pub fn server_search(&self) -> Option<Vec<ServerPart>> {
        let key = |k: &str| ServerPart::Key(k.to_owned());
        let mut parts = Vec::new();
        let mut body = false;
        for t in &self.terms {
            let text = t.text.trim();
            if text.is_empty() {
                continue;
            }
            let not = |parts: &mut Vec<ServerPart>| {
                if t.negated {
                    parts.push(key("NOT"));
                }
            };
            match t.field {
                // To and Cc: either one for a wanted term, neither for a
                // negated one.
                Field::To if t.negated => {
                    for k in ["TO", "CC"] {
                        parts.extend([key("NOT"), key(k), ServerPart::Text(text.to_owned())]);
                    }
                }
                Field::To => {
                    parts.extend([key("OR"), key("TO"), ServerPart::Text(text.to_owned())]);
                    parts.extend([key("CC"), ServerPart::Text(text.to_owned())]);
                }
                field => {
                    not(&mut parts);
                    parts.push(key(match field {
                        Field::Any => "TEXT",
                        Field::From => "FROM",
                        Field::Subject => "SUBJECT",
                        Field::Body | Field::To => "BODY",
                    }));
                    parts.push(ServerPart::Text(text.to_owned()));
                    body |= !t.negated && matches!(field, Field::Any | Field::Body);
                }
            }
        }
        if !body {
            return None;
        }
        if let Some(t) = self.after {
            parts.extend([key("SINCE"), key(&imap_date(t - 86_400))]);
        }
        if let Some(t) = self.before {
            parts.extend([key("BEFORE"), key(&imap_date(t + 2 * 86_400))]);
        }
        Some(parts)
    }
}

impl Term {
    /// Returns the FTS5 expression for this term, without the negation.
    pub fn fts(&self) -> Option<String> {
        let phrase = crate::text::phrase(&self.text)?;
        Some(match self.field {
            Field::Any => phrase,
            Field::From => format!("sender : {phrase}"),
            Field::To => format!("recipients : {phrase}"),
            Field::Subject => format!("subject : {phrase}"),
            Field::Body => format!("body : {phrase}"),
        })
    }
}

/// Splits on whitespace outside double quotes. The quotes are dropped.
fn words(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut had_quote = false;
    for c in input.chars() {
        match c {
            '"' | '“' | '”' => {
                quoted = !quoted;
                had_quote = true;
            }
            c if c.is_whitespace() && !quoted => {
                if !cur.is_empty() || had_quote {
                    out.push(std::mem::take(&mut cur));
                }
                had_quote = false;
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

enum Key {
    Field(Field),
    In,
    Is,
    Has,
    Before,
    After,
}

fn key(name: &str) -> Option<Key> {
    Some(match name.to_lowercase().as_str() {
        "from" | "发件人" | "发件" | "发" => Key::Field(Field::From),
        "to" | "cc" | "收件人" | "收件" | "收" => Key::Field(Field::To),
        "subject" | "标题" | "主题" => Key::Field(Field::Subject),
        "body" | "正文" => Key::Field(Field::Body),
        "in" | "文件夹" | "在" => Key::In,
        "is" | "是" => Key::Is,
        "has" | "有" => Key::Has,
        "before" | "之前" | "早于" => Key::Before,
        "after" | "之后" | "晚于" => Key::After,
        _ => return None,
    })
}

/// Converts a civil date to days since 1970-01-01 (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Parses a time. It is either the start of a date in local time (`2026`,
/// `2026-10`, `2026-10-18`, also with `/` or `.`), or a span back from now
/// (`3d` `2w` `6m` `1y`, also 天 周 月 年).
fn when(value: &str, now: i64, tz_offset: i64) -> Option<i64> {
    let v = value.trim();
    let unit = v.chars().last()?;
    let count: String = v.chars().take_while(char::is_ascii_digit).collect();
    if !count.is_empty() && count.len() + unit.len_utf8() == v.len() && !unit.is_ascii_digit() {
        let n: i64 = count.parse().ok()?;
        let day = 86_400;
        let span = match unit {
            'd' | 'D' | '天' => n * day,
            'w' | 'W' | '周' => n * 7 * day,
            'm' | 'M' | '月' => n * 30 * day,
            'y' | 'Y' | '年' => n * 365 * day,
            _ => return None,
        };
        return Some(now - span);
    }
    let parts: Vec<&str> = v.split(['-', '/', '.']).collect();
    let num = |i: usize, default: i64| -> Option<i64> {
        match parts.get(i) {
            Some(p) => p.parse().ok(),
            None => Some(default),
        }
    };
    if parts.len() > 3 || parts[0].len() != 4 {
        return None;
    }
    let (y, m, d) = (num(0, 1)?, num(1, 1)?, num(2, 1)?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some(days_from_civil(y, m, d) * 86_400 - tz_offset)
}

/// Parses a search. `now` and `tz_offset` (seconds east of UTC) place dates
/// in the user's local day.
pub fn parse(input: &str, now: i64, tz_offset: i64) -> Query {
    let mut q = Query::default();
    for word in words(input) {
        let (negated, word) = match word.strip_prefix('-') {
            Some(rest) if !rest.is_empty() => (true, rest.to_owned()),
            _ => (false, word),
        };
        let split = word.find([':', '：']).map(|i| {
            let colon = word[i..].chars().next().map_or(1, char::len_utf8);
            (&word[..i], &word[i + colon..])
        });
        let Some((name, value)) = split.and_then(|(n, v)| key(n).map(|k| (k, v))) else {
            if !word.is_empty() {
                q.terms.push(Term { field: Field::Any, text: word, negated });
            }
            continue;
        };
        if value.is_empty() {
            continue;
        }
        let lower = value.to_lowercase();
        match name {
            Key::Field(field) => q.terms.push(Term { field, text: value.to_owned(), negated }),
            Key::In => q.folders.push(value.to_owned()),
            Key::Is => {
                let yes = !negated;
                match lower.as_str() {
                    "unread" | "未读" => q.unread = Some(yes),
                    "read" | "已读" => q.unread = Some(!yes),
                    "starred" | "flagged" | "星标" | "加星" => q.flagged = Some(yes),
                    _ => q.problems.push(format!("is:{value} 不认识，可以用 unread、read、starred")),
                }
            }
            Key::Has => match lower.as_str() {
                "attachment" | "attachments" | "附件" => q.attachment = Some(!negated),
                _ => q.problems.push(format!("has:{value} 不认识，可以用 has:attachment")),
            },
            Key::Before | Key::After => match when(value, now, tz_offset) {
                Some(t) if matches!(name, Key::Before) => q.before = Some(t),
                Some(t) => q.after = Some(t),
                None => q.problems.push(format!("{value} 不是日期，可以写 2026-10-18、2026-10 或 7d")),
            },
        }
    }
    q
}

#[cfg(test)]
mod tests {
    use super::*;

    const CST: i64 = 8 * 3600;

    fn term(field: Field, text: &str) -> Term {
        Term { field, text: text.into(), negated: false }
    }

    #[test]
    fn server_search_terms() {
        let show = |q: &str| {
            parse(q, 1_792_281_600, CST).server_search().map(|parts| {
                let words: Vec<String> = parts
                    .iter()
                    .map(|p| match p {
                        ServerPart::Key(k) => k.clone(),
                        ServerPart::Text(t) => format!("{t:?}"),
                    })
                    .collect();
                words.join(" ")
            })
        };
        assert_eq!(show("合同").as_deref(), Some("TEXT \"合同\""));
        assert_eq!(
            show("合同 from:张伟 -草稿 to:li body:\"idle timeout\"").as_deref(),
            Some("TEXT \"合同\" FROM \"张伟\" NOT TEXT \"草稿\" OR TO \"li\" CC \"li\" BODY \"idle timeout\"")
        );
        assert_eq!(show("x -to:li").as_deref(), Some("TEXT \"x\" NOT TO \"li\" NOT CC \"li\""));
        // All headers are already stored locally, so there is nothing to ask.
        assert_eq!(show("from:github subject:PR is:unread"), None);
        assert_eq!(show("-spam"), None);
        // One day wider on each side than 2026-10-18 … 2026-10-19 in UTC+8.
        assert_eq!(
            show("x after:2026-10-18 before:2026-10-20").as_deref(),
            Some("TEXT \"x\" SINCE 16-Oct-2026 BEFORE 21-Oct-2026")
        );
        assert_eq!(imap_date(0), "1-Jan-1970");
        assert_eq!(imap_date(951_782_400), "29-Feb-2000");
    }

    #[test]
    fn words_fields_and_phrases() {
        let q = parse(r#"octocat from:github 发件人：张伟 "idle timeout" -spam subject:"PR #1""#, 0, CST);
        assert_eq!(
            q.terms,
            [
                term(Field::Any, "octocat"),
                term(Field::From, "github"),
                term(Field::From, "张伟"),
                term(Field::Any, "idle timeout"),
                Term { field: Field::Any, text: "spam".into(), negated: true },
                term(Field::Subject, "PR #1"),
            ]
        );
        assert!(q.problems.is_empty());
        // A colon that is not a known field is part of the word.
        assert_eq!(parse("http://x", 0, 0).terms, [term(Field::Any, "http://x")]);
        assert_eq!(parse("-", 0, 0).terms, [term(Field::Any, "-")]);
    }

    #[test]
    fn filters() {
        let q = parse("is:unread -is:starred has:附件 in:收件箱 in:sjx", 0, CST);
        assert_eq!((q.unread, q.flagged, q.attachment), (Some(true), Some(false), Some(true)));
        assert_eq!(q.folders, ["收件箱", "sjx"]);
        assert!(q.terms.is_empty() && !q.is_empty());
        assert_eq!(parse("is:bogus", 0, 0).problems.len(), 1);
        assert!(parse("   ", 0, 0).is_empty());
    }

    #[test]
    fn dates_are_local_days() {
        // 2026-10-18 00:00 in China is 2026-10-17 16:00 UTC.
        let q = parse("after:2026-10-18 before:2026/11", 0, CST);
        assert_eq!(q.after, Some(1_792_281_600 - CST));
        assert_eq!(q.before, Some(1_793_491_200 - CST));
        assert_eq!(parse("after:2026", 0, 0).after, Some(1_767_225_600));
        let now = 1_792_281_600;
        assert_eq!(parse("after:3d", now, CST).after, Some(now - 3 * 86_400));
        assert_eq!(parse("之后：2周", now, CST).after, Some(now - 14 * 86_400));
        assert_eq!(parse("before:yesterday", 0, 0).problems.len(), 1);
        assert_eq!(parse("after:2026-13-01", 0, 0).problems.len(), 1);
    }

    #[test]
    fn fts_expressions() {
        assert_eq!(term(Field::From, "张伟").fts().unwrap(), "sender : \"张伟\"*");
        assert_eq!(term(Field::Any, "octocat").fts().unwrap(), "\"octocat\"*");
        assert_eq!(term(Field::Any, "#").fts(), None);
    }
}
