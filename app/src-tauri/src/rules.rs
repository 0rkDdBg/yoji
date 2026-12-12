//! Rules: which mail never belongs in junk, what the filters do to new mail,
//! and how new mail is announced. The built-in defaults are overridden key by
//! key by the user's `rules.toml` in the config directory, which is reloaded
//! when it changes.

use std::path::{Path, PathBuf};

use yoji_store::MessageDetail;

pub const DEFAULT: &str = include_str!("../default-rules.toml");

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    pub never_junk: Vec<yoji_sync::SenderRule>,
    pub filter: Vec<crate::filters::Filter>,
    pub notify: Notify,
}

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Notify {
    pub enabled: bool,
    pub max_cards: usize,
}

/// Conditions that must all hold, as in `from:@github.com subject:ci`.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(try_from = "String")]
pub struct Rule(Vec<Cond>);

#[derive(Debug, Clone, PartialEq)]
enum Cond {
    From(String),
    To(String),
    Subject(String),
    /// A bare word, matched against the sender or the subject.
    Any(String),
}

impl TryFrom<String> for Rule {
    type Error = String;

    fn try_from(text: String) -> Result<Rule, String> {
        let mut conds = Vec::new();
        for word in text.split_whitespace() {
            let lower = word.to_lowercase();
            let cond = match lower.split_once(':') {
                Some(("from", v)) => Cond::From(v.into()),
                Some(("to", v)) => Cond::To(v.into()),
                Some(("subject", v)) => Cond::Subject(v.into()),
                Some((other, _)) if other.chars().all(|c| c.is_ascii_alphabetic()) => {
                    return Err(format!("“{text}” 里的 {other}: 不认识，只能用 from: to: subject:"));
                }
                _ => Cond::Any(lower),
            };
            conds.push(cond);
        }
        if conds
            .iter()
            .any(|c| matches!(c, Cond::From(v) | Cond::To(v) | Cond::Subject(v) | Cond::Any(v) if v.is_empty()))
        {
            return Err(format!("“{text}” 里有空的条件"));
        }
        if conds.is_empty() {
            return Err("有一条规则是空的".into());
        }
        Ok(Rule(conds))
    }
}

impl std::fmt::Display for Rule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let words: Vec<String> = self
            .0
            .iter()
            .map(|c| match c {
                Cond::From(v) => format!("from:{v}"),
                Cond::To(v) => format!("to:{v}"),
                Cond::Subject(v) => format!("subject:{v}"),
                Cond::Any(v) => v.clone(),
            })
            .collect();
        f.write_str(&words.join(" "))
    }
}

impl Rule {
    pub fn matches(&self, m: &MessageDetail) -> bool {
        let has = |field: Option<&str>, v: &str| field.is_some_and(|f| f.to_lowercase().contains(v));
        let from = |v: &str| has(m.from_addr.as_deref(), v) || has(m.from_name.as_deref(), v);
        let to = |v: &str| m.to.iter().chain(&m.cc).any(|a| has(Some(&a.addr), v) || has(a.name.as_deref(), v));
        let subject = |v: &str| has(m.subject.as_deref(), v);
        self.0.iter().all(|c| match c {
            Cond::From(v) => from(v),
            Cond::To(v) => to(v),
            Cond::Subject(v) => subject(v),
            Cond::Any(v) => from(v) || subject(v),
        })
    }
}

pub fn path(config_dir: &Path) -> PathBuf {
    config_dir.join("rules.toml")
}

#[cfg(test)]
pub(crate) fn parse(text: &str) -> Result<Rules, String> {
    crate::config::parse(DEFAULT, text)
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Loaded {
    pub path: String,
    /// Reason the user's file was not used.
    pub error: Option<String>,
    /// Filters in force, for the settings window.
    pub filters: Vec<crate::filters::Shown>,
    pub never_junk: usize,
    pub notify: NotifyShown,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct NotifyShown {
    pub enabled: bool,
    pub max_cards: usize,
}

/// Returns the rules in force, and why the user's file was not used if it
/// was not.
pub fn load(config_dir: &Path) -> (Rules, Loaded) {
    let path = path(config_dir);
    let (rules, error) = crate::config::load::<Rules>(&path, DEFAULT);
    let notify = NotifyShown { enabled: rules.notify.enabled, max_cards: rules.notify.max_cards };
    let filters = rules.filter.iter().map(|f| f.shown()).collect();
    let never_junk = rules.never_junk.len();
    (rules, Loaded { path: path.display().to_string(), error, filters, never_junk, notify })
}

#[cfg(test)]
mod tests {
    use super::*;
    use yoji_store::Addr;

    fn message(from: &str, subject: &str) -> MessageDetail {
        MessageDetail {
            message_id: 1,
            account_id: 1,
            thread_id: 1,
            msgid: None,
            date: None,
            from_name: Some("GitHub".into()),
            from_addr: Some(from.into()),
            to: vec![Addr { name: Some("老板".into()), addr: "boss@example.com".into() }],
            cc: vec![],
            subject: Some(subject.into()),
            has_attachments: false,
            body_state: 0,
            charset_override: None,
            locations: vec![],
        }
    }

    #[test]
    fn defaults_and_overrides() {
        let r = parse("").unwrap();
        let senders = |r: &Rules| r.never_junk.iter().map(|j| j.as_str().to_owned()).collect::<Vec<_>>();
        assert_eq!(senders(&r), ["notifications@github.com"]);
        assert!(r.notify.enabled);
        let r = parse("[notify]\nmax_cards = 5\n").unwrap();
        assert_eq!(r.notify.max_cards, 5);
        assert!(r.notify.enabled, "keys not written keep their defaults");
        assert_eq!(senders(&r), ["notifications@github.com"]);
        assert!(parse("[notify]\nseconds = 30\n").is_err());
        assert!(parse("colour = 1\n").is_err());
        let r = parse("never_junk = [\"@github.com -x-github-reason:ci_activity\"]\n").unwrap();
        assert_eq!(senders(&r), ["@github.com -x-github-reason:ci_activity"]);
        assert!(parse("never_junk = [\"github\"]\n").unwrap_err().contains("发件人"));
    }

    #[test]
    fn conditions() {
        let rule = |s: &str| Rule::try_from(s.to_owned()).unwrap();
        let m = message("notifications@github.com", "会议通知：周五");
        assert!(rule("会议").matches(&m));
        assert!(rule("github").matches(&m));
        assert!(rule("to:老板").matches(&m));
        assert!(!rule("to:github").matches(&m));
        assert!(rule("Subject:周五 from:GITHUB").matches(&m));
        // A colon in a bare word is not a field.
        assert!(!rule("会议通知：周六").matches(&m));
    }
}
