//! Sender authentication results from the Authentication-Results header
//! that the receiving server adds (RFC 8601).

use crate::headers::{Address, header_values, parse_headers};

/// Returns whether the receiving server found that the message really comes
/// from `from_domain`, meaning SPF, DKIM or DMARC passed for that domain, a
/// parent of it or a subdomain. Returns `None` when the message has no
/// Authentication-Results.
///
/// Only the top header counts. The receiving server adds its own on top.
/// Anything further down came with the message, and a sender can write
/// whatever it likes there.
pub fn sender_verified(raw_headers: &[u8], from_domain: &str) -> Option<bool> {
    let top = header_values(raw_headers, "Authentication-Results").into_iter().next()?;
    let domain = from_domain.trim().trim_end_matches('.').to_ascii_lowercase();
    if domain.is_empty() {
        return Some(false);
    }
    // 163 folds at a fixed width, even inside words
    // ("noreply@g\r\n\tithub.com"). Other servers fold between words.
    Some([true, false].into_iter().any(|drop_space| passes(&unfold(&top, drop_space), &domain)))
}

/// Returns whether the receiving server's header has any SPF, DKIM or
/// DMARC result. A header that only says `none` checked nothing, so the
/// absence of a pass says nothing about the sender.
pub fn sender_checked(raw_headers: &[u8]) -> bool {
    let Some(top) = header_values(raw_headers, "Authentication-Results").into_iter().next() else { return false };
    results(&unfold(&top, false)).iter().skip(1).any(|words| {
        words
            .first()
            .and_then(|w| w.split_once('='))
            .is_some_and(|(method, _)| ["spf", "dkim", "dmarc"].iter().any(|m| m.eq_ignore_ascii_case(method)))
    })
}

/// Returns an approximation of the organization a domain belongs to: its
/// last two labels, or three under a country's com, net, org…
/// (`shop.com.cn`, `x.co.uk`).
pub fn org_domain(domain: &str) -> String {
    const SECOND: [&str; 9] = ["ac", "co", "com", "edu", "gov", "ne", "net", "or", "org"];
    let d = domain.trim().trim_end_matches('.').to_ascii_lowercase();
    let labels: Vec<&str> = d.split('.').filter(|l| !l.is_empty()).collect();
    let n = labels.len();
    let keep = if n >= 3 && labels[n - 1].len() == 2 && SECOND.contains(&labels[n - 2]) { 3 } else { 2 };
    labels[n.saturating_sub(keep)..].join(".")
}

fn domain_of(addr: &str) -> Option<&str> {
    addr.rsplit_once('@').map(|(_, d)| d.trim()).filter(|d| !d.is_empty())
}

/// Returns the Reply-To addresses outside the organization of the From
/// address, so that the user can be warned that replies go elsewhere. A
/// mailing list that receives the replies itself (its List-Post address, or
/// the domain of its List-Id) does not count.
pub fn reply_elsewhere(raw_headers: &[u8]) -> Vec<Address> {
    let Some(h) = parse_headers(raw_headers, None) else { return vec![] };
    let Some(home) = h.from.as_ref().and_then(|f| domain_of(&f.addr)).map(org_domain) else { return vec![] };
    let text = |v: &Vec<u8>| unfold(v, false);
    let lists: Vec<String> = header_values(raw_headers, "List-Id")
        .iter()
        .filter_map(|v| {
            let v = text(v);
            let id = v.rsplit_once('<').map_or(v.as_str(), |(_, id)| id).trim().trim_end_matches('>').to_owned();
            (!id.is_empty()).then(|| org_domain(&id))
        })
        .collect();
    let posts: Vec<String> = header_values(raw_headers, "List-Post")
        .iter()
        .flat_map(|v| {
            let v = text(v).to_ascii_lowercase();
            v.split('<')
                .filter_map(|u| {
                    u.split('>')
                        .next()?
                        .trim()
                        .strip_prefix("mailto:")
                        .map(|a| a.split('?').next().unwrap_or(a).to_owned())
                })
                .collect::<Vec<_>>()
        })
        .collect();
    h.reply_to
        .into_iter()
        .filter(|a| {
            let Some(org) = domain_of(&a.addr).map(org_domain) else { return false };
            org != home && !lists.contains(&org) && !posts.contains(&a.addr.to_ascii_lowercase())
        })
        .collect()
}

/// Joins folded lines. With `drop_space`, the space or tab that starts the
/// next line is removed as well.
fn unfold(raw: &[u8], drop_space: bool) -> String {
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        i += match raw[i] {
            b'\r' if raw.get(i + 1) == Some(&b'\n') => 2,
            b'\n' => 1,
            b => {
                out.push(b);
                i += 1;
                continue;
            }
        };
        if drop_space && matches!(raw.get(i), Some(b' ' | b'\t')) {
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn passes(value: &str, domain: &str) -> bool {
    // The first part is the server's own name.
    results(value).iter().skip(1).any(|words| {
        let Some((method, verdict)) = words.first().and_then(|w| w.split_once('=')) else { return false };
        if !verdict.eq_ignore_ascii_case("pass") {
            return false;
        }
        let props: &[&str] = match method.to_ascii_lowercase().as_str() {
            "dkim" => &["header.d", "header.i"],
            // 163 writes smtp.mail.
            "spf" => &["smtp.mailfrom", "smtp.mail"],
            "dmarc" => &["header.from"],
            _ => return false,
        };
        words[1..].iter().filter_map(|w| w.split_once('=')).any(|(name, v)| {
            props.iter().any(|p| p.eq_ignore_ascii_case(name)) && value_domain(v).is_some_and(|d| aligned(&d, domain))
        })
    })
}

/// Splits the header into results, each as a list of words ("dkim=pass",
/// "header.i=@x.com"), with comments dropped. Semicolons and spaces inside
/// quotes or comments do not split anything, because the sender controls
/// some of that text (such as its envelope address).
fn results(value: &str) -> Vec<Vec<String>> {
    let mut results = Vec::new();
    let mut words = Vec::new();
    let mut word = String::new();
    let mut depth = 0usize;
    let mut quoted = false;
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if quoted {
            word.push(c);
            match c {
                '\\' => word.extend(chars.next()),
                '"' => quoted = false,
                _ => {}
            }
            continue;
        }
        if depth > 0 {
            match c {
                '\\' => {
                    chars.next();
                }
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => {
                quoted = true;
                word.push(c);
            }
            '(' | ';' => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
                if c == '(' {
                    depth = 1;
                } else {
                    results.push(std::mem::take(&mut words));
                }
            }
            c if c.is_whitespace() => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            c => word.push(c),
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    if !words.is_empty() {
        results.push(words);
    }
    results
}

/// Returns the domain in a property's value: the whole value, or what
/// follows the last `@` of an address. Returns `None` unless it looks like a
/// domain.
fn value_domain(v: &str) -> Option<String> {
    let d = v.rsplit_once('@').map_or(v, |(_, d)| d).trim_end_matches('.').to_ascii_lowercase();
    let ok =
        !d.is_empty() && !d.starts_with('.') && d.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    ok.then_some(d)
}

/// Returns whether the domains are equal or one is inside the other. A
/// parent needs at least two labels, so that a pass for `com` cannot vouch
/// for everything.
fn aligned(checked: &str, from: &str) -> bool {
    checked == from
        || checked.ends_with(&format!(".{from}"))
        || (checked.contains('.') && from.ends_with(&format!(".{checked}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(results: &[&str]) -> Vec<u8> {
        let mut out = String::new();
        for r in results {
            out.push_str(&format!("Authentication-Results: {r}\r\n"));
        }
        out.push_str("From: x@example.com\r\nSubject: hi\r\n\r\n");
        out.into_bytes()
    }

    #[test]
    fn netease_folds_inside_words() {
        let h =
            block(&["mx1.example.net; spf=pass smtp.mail=noreply@g\r\n\tithub.com; dkim=pass header.i=@github.com"]);
        assert_eq!(sender_verified(&h, "github.com"), Some(true));
        let h = block(&[
            "mx2.example.net; spf=pass smtp.mail=bounces+3\r\n\t17@em.news.example.net; dkim=pass heade\r\n\tr.i=@news.example.net",
        ]);
        assert_eq!(sender_verified(&h, "news.example.net"), Some(true));
    }

    #[test]
    fn gmail_with_comments() {
        let h = block(&[
            "mx.google.com;\r\n       dkim=pass header.i=@github.com header.s=pf2023 header.b=Kq7w;\r\n       spf=pass (google.com: domain of noreply@github.com designates 192.30.252.201 as permitted sender) smtp.mailfrom=noreply@github.com;\r\n       dmarc=pass (p=REJECT sp=REJECT dis=NONE) header.from=github.com",
        ]);
        assert_eq!(sender_verified(&h, "github.com"), Some(true));
        assert_eq!(sender_verified(&h, "gitlab.com"), Some(false));
    }

    #[test]
    fn pass_for_other_domain_is_not_enough() {
        let h = block(&["mx; spf=pass smtp.mail=bounce@ses.example.net; dkim=pass header.i=@amazonses.com"]);
        assert_eq!(sender_verified(&h, "shop.com"), Some(false));
        let h = block(&["mx; spf=softfail smtp.mail=a@github.com; dkim=fail header.d=github.com; dmarc=none"]);
        assert_eq!(sender_verified(&h, "github.com"), Some(false));
        assert_eq!(sender_verified(&block(&["mx; none"]), "github.com"), Some(false));
        assert_eq!(sender_verified(b"From: a@github.com\r\n\r\n", "github.com"), None);
    }

    #[test]
    fn header_that_checked_nothing() {
        assert!(!sender_checked(&block(&["mx; none"])));
        assert!(!sender_checked(b"From: a@b.com\r\n\r\n"));
        assert!(sender_checked(&block(&["mx; spf=softfail smtp.mail=a@b.com"])));
        assert!(sender_checked(&block(&["mx;\r\n dkim=pass header.d=b.com"])));
    }

    #[test]
    fn organizations() {
        assert_eq!(org_domain("mail.shop.com"), "shop.com");
        assert_eq!(org_domain("Shop.COM."), "shop.com");
        assert_eq!(org_domain("mx.mail.shop.com.cn"), "shop.com.cn");
        assert_eq!(org_domain("news.bbc.co.uk"), "bbc.co.uk");
        assert_eq!(org_domain("a.b.cn"), "b.cn");
        assert_eq!(org_domain("localhost"), "localhost");
    }

    fn reply_to(head: &str) -> Vec<String> {
        reply_elsewhere(format!("{head}\r\nSubject: x\r\n\r\n").as_bytes()).into_iter().map(|a| a.addr).collect()
    }

    #[test]
    fn detects_replies_going_elsewhere() {
        assert_eq!(
            reply_to("From: 银行 <service@bank.com>\r\nReply-To: 客服 <bank-help@mail.example.net>"),
            ["bank-help@mail.example.net"]
        );
        assert_eq!(reply_to("From: a@shop.com.cn\r\nReply-To: b@other.com.cn, c@mail.shop.com.cn"), ["b@other.com.cn"]);
        // Same organization, a missing header, or a list that takes replies.
        assert!(reply_to("From: notifications@github.com\r\nReply-To: reply+AB12@reply.github.com").is_empty());
        assert!(reply_to("From: a@shop.com").is_empty());
        assert!(reply_to("Reply-To: b@gmail.com").is_empty());
        assert!(
            reply_to(
                "From: a@gmail.com\r\nReply-To: dev@lists.example.org\r\nList-Post: <mailto:Dev@lists.example.org>"
            )
            .is_empty()
        );
        assert!(
            reply_to("From: a@gmail.com\r\nReply-To: dev@example.org\r\nList-Id: Dev list <dev.example.org>")
                .is_empty()
        );
        assert_eq!(
            reply_to("From: a@gmail.com\r\nReply-To: x@evil.example\r\nList-Id: <dev.example.org>"),
            ["x@evil.example"]
        );
    }

    #[test]
    fn only_top_header_counts() {
        let h = block(&["mx; spf=none smtp.mail=a@evil.example", "mx; dkim=pass header.d=github.com"]);
        assert_eq!(sender_verified(&h, "github.com"), Some(false));
    }

    #[test]
    fn sender_text_cannot_add_result() {
        // The envelope address appears in a comment or as a quoted local part.
        let h = block(&["mx; spf=pass (domain of x;dkim=pass header.d=github.com) smtp.mailfrom=x@evil.example"]);
        assert_eq!(sender_verified(&h, "github.com"), Some(false));
        let h = block(&["mx; spf=pass smtp.mailfrom=\"x;dkim=pass header.d=github.com\"@evil.example"]);
        assert_eq!(sender_verified(&h, "github.com"), Some(false));
        let h = block(&["mx; spf=pass smtp.mailfrom=\"a@github.com\"@evil.example"]);
        assert_eq!(sender_verified(&h, "github.com"), Some(false));
    }

    #[test]
    fn parents_and_subdomains() {
        let h = block(&["mx; dkim=pass header.d=example.com"]);
        assert_eq!(sender_verified(&h, "mail.example.com"), Some(true));
        let h = block(&["mx; spf=pass smtp.mailfrom=bounce@em.example.com"]);
        assert_eq!(sender_verified(&h, "example.com"), Some(true));
        assert_eq!(sender_verified(&h, "badexample.com"), Some(false));
        let h = block(&["mx; dkim=pass header.d=com"]);
        assert_eq!(sender_verified(&h, "github.com"), Some(false));
    }
}
