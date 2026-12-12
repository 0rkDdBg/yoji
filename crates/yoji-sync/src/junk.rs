//! Never-junk rules. A rule names a sender and optional header conditions,
//! as in `notifications@github.com -x-github-reason:ci_activity`.

use crate::convert::TLD;

/// One entry of the never-junk list.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(try_from = "String")]
pub struct SenderRule {
    text: String,
    /// A full address, or `@domain` for the domain and its subdomains, in
    /// lowercase.
    sender: String,
    conds: Vec<HeaderCond>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct HeaderCond {
    name: String,
    /// Lowercase. An empty value only checks that the header is present.
    value: String,
    negated: bool,
}

impl SenderRule {
    pub fn parse(text: &str) -> Result<SenderRule, String> {
        let mut words = text.split_whitespace();
        let sender = words.next().ok_or("捞回名单里有一条是空的")?.to_lowercase();
        let domain_ok = |d: &str| !d.is_empty() && !d.contains('@');
        let sender_ok = match sender.strip_prefix('@') {
            Some(domain) => domain_ok(domain),
            None => sender.split_once('@').is_some_and(|(local, domain)| !local.is_empty() && domain_ok(domain)),
        };
        if !sender_ok {
            return Err(format!("“{text}” 要以发件人开头：完整地址，或者 @域名"));
        }
        let conds = words
            .map(|word| {
                let (negated, cond) = word.strip_prefix('-').map_or((false, word), |rest| (true, rest));
                let (name, value) = cond
                    .split_once(':')
                    .filter(|(name, _)| !name.is_empty() && name.bytes().all(|b| b.is_ascii_graphic()))
                    .ok_or_else(|| format!("“{text}” 里的 {word} 看不懂：条件写成 邮件头:值，前面加 - 是「不含」"))?;
                Ok(HeaderCond { name: name.to_owned(), value: value.to_lowercase(), negated })
            })
            .collect::<Result<_, String>>()?;
        Ok(SenderRule { text: text.trim().to_owned(), sender, conds })
    }

    /// The entry as the user wrote it.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Returns whether mail from `from` with these headers matches the rule.
    pub fn matches(&self, from: &str, raw_headers: &[u8]) -> bool {
        self.sender_matches(from) && self.conds.iter().all(|c| c.holds(raw_headers))
    }

    fn sender_matches(&self, from: &str) -> bool {
        let from = from.trim().to_lowercase();
        let Some((_, domain)) = from.rsplit_once('@') else { return false };
        match self.sender.strip_prefix('@') {
            Some(d) => domain == d || domain.ends_with(&format!(".{d}")),
            None => self.sender == from,
        }
    }
}

impl TryFrom<String> for SenderRule {
    type Error = String;

    fn try_from(text: String) -> Result<SenderRule, String> {
        SenderRule::parse(&text)
    }
}

impl HeaderCond {
    fn holds(&self, raw_headers: &[u8]) -> bool {
        let found = yoji_mime::header_values(raw_headers, &self.name).iter().any(|v| {
            self.value.is_empty() || yoji_mime::rfc2047::decode(v, None, Some(TLD)).to_lowercase().contains(&self.value)
        });
        found != self.negated
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GITHUB: &[u8] = b"From: octocat <notifications@github.com>\r\nSubject: =?UTF-8?B?5Y+R56Wo?= [octo-org/octo-repo] PR\r\nList-ID: octo-org/octo-repo\r\n <octo-repo.octo-org.github.com>\r\nX-GitHub-Reason: ci_activity\r\n\r\n";

    fn rule(text: &str) -> SenderRule {
        SenderRule::parse(text).unwrap()
    }

    #[test]
    fn matches_address_or_domain() {
        let addr = rule("Notifications@GitHub.com");
        assert!(addr.matches("notifications@github.com", b""));
        assert!(!addr.matches("noreply@github.com", b""));
        let domain = rule("@example.org");
        assert!(domain.matches("a@example.org", b""));
        assert!(domain.matches("a@mail.example.org", b""));
        assert!(!domain.matches("a@badexample.org", b""));
        assert!(!domain.matches("not an address", b""));
    }

    #[test]
    fn matches_header_conditions() {
        let from = "notifications@github.com";
        assert!(rule("notifications@github.com x-github-reason:CI_activity").matches(from, GITHUB));
        assert!(!rule("notifications@github.com -x-github-reason:ci_activity").matches(from, GITHUB));
        assert!(rule("notifications@github.com -x-github-reason:mention").matches(from, GITHUB));
        // Folded values are unfolded, encoded ones decoded.
        assert!(rule("@github.com list-id:octo-repo.octo-org.github.com").matches(from, GITHUB));
        assert!(rule("@github.com subject:发票").matches(from, GITHUB));
        // An empty value checks whether the header is present at all.
        assert!(rule("@github.com -list-unsubscribe:").matches(from, GITHUB));
        assert!(!rule("@github.com list-unsubscribe:").matches(from, GITHUB));
        assert!(!rule("@github.com x-github-reason:ci_activity").matches("ci@gitlab.com", GITHUB));
    }

    #[test]
    fn rejects_invalid_rules() {
        assert!(SenderRule::parse("  ").is_err());
        assert!(SenderRule::parse("github").unwrap_err().contains("发件人"));
        assert!(SenderRule::parse("@").is_err());
        assert!(SenderRule::parse("@github.com reason").unwrap_err().contains("reason"));
        assert!(SenderRule::parse("@github.com :x").is_err());
        assert_eq!(rule(" @github.com  x:y ").as_str(), "@github.com  x:y");
    }
}
