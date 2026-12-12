//! Detection of open-tracking pixels by URL. These are never fetched, not
//! even through the proxy. Pixels recognized by their shape (1×1, hidden) are
//! left to the frame's helper, which sees the layout.

/// Hosts that serve nothing but tracking (and their subdomains).
const HOSTS: &[&str] =
    &["mailtrack.io", "r.superhuman.com", "mailfoogae.appspot.com", "t.yesware.com", "track.hubspot.com"];

/// Hosts (and their subdomains) with the prefixes of their tracking paths.
const PATHS: &[(&str, &str)] = &[
    ("list-manage.com", "/track/open"),
    ("mandrillapp.com", "/track/open"),
    ("awstrack.me", "/I0/"),
    ("exct.net", "/open.aspx"),
    ("mjt.lu", "/oo/"),
];

/// Tracking paths that mail services use on their customers' own domains.
const ANY_HOST: &[&str] = &["/wf/open", "/track/open", "/e/o/", "/tr/op/"];

fn under(host: &str, domain: &str) -> bool {
    host == domain || host.strip_suffix(domain).is_some_and(|rest| rest.ends_with('.'))
}

/// Returns whether an image URL is a known open-tracking pixel.
pub fn is_tracker(url: &str) -> bool {
    let rest = url.trim();
    let Some(rest) = rest.split_once("://").map(|(_, r)| r).or_else(|| rest.strip_prefix("//")) else {
        return false;
    };
    let (host, path) = rest.find(['/', '?', '#']).map_or((rest, "/"), |i| rest.split_at(i));
    let host = host.rsplit('@').next().unwrap_or(host);
    let host = host.split(':').next().unwrap_or(host).trim_end_matches('.').to_ascii_lowercase();
    if host.contains("sidekickopen") || HOSTS.iter().any(|d| under(&host, d)) {
        return true;
    }
    if PATHS.iter().any(|(d, p)| under(&host, d) && path.starts_with(p)) {
        return true;
    }
    if ANY_HOST.iter().any(|p| path.starts_with(p)) || path.ends_with("/open.aspx") || path.ends_with("/open.php") {
        return true;
    }
    // Mailgun uses /o/ followed by a long token, with no file name.
    path.strip_prefix("/o/").is_some_and(|t| {
        let token = t.split(['?', '#']).next().unwrap_or(t);
        token.len() >= 20 && !token.contains('.')
    })
}

#[cfg(test)]
mod tests {
    use super::is_tracker;

    #[test]
    fn tells_trackers_from_images() {
        for t in [
            "https://mailtrack.io/trace/mail/abc.png",
            "https://us5.list-manage.com/track/open.php?u=1&id=2",
            "https://u123.ct.sendgrid.net/wf/open?upn=xyz",
            "https://url9.example.com/wf/open?upn=xyz",
            "https://r.superhuman.com/abcdef.gif",
            "https://1abc.r.us-east-1.awstrack.me/I0/0100/abc",
            "https://email.mg.example.com/o/eJwlzEEKwyAQheGrBNcmlFUo",
            "//t.sidekickopen06.com/e1t/o/5/x",
            "https://cl.exct.net/open.aspx?ffcb10-1",
        ] {
            assert!(is_tracker(t), "{t}");
        }
        for ok in [
            "https://mcusercontent.com/abc/images/logo.png",
            "https://images.example.com/o/banner.png",
            "https://firebasestorage.googleapis.com/v0/b/x/o/img%2Fa.png?alt=media",
            "https://cdn.example.com/open-day.jpg",
            "https://notlist-manage.com/images/a.png",
            "cid:x",
        ] {
            assert!(!is_tracker(ok), "{ok}");
        }
    }
}
