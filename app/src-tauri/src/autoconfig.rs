//! Server discovery for domains yoji does not know, done the way Thunderbird
//! does it. The sources are the domain's own autoconfig file, Mozilla's
//! database (ISPDB), and then the domain's MX record, which identifies
//! Google, Microsoft 365, or a Chinese company mail host that neither of the
//! other sources knows.

use std::future::Future;

use yoji_store::{Auth, Security};

use crate::providers::{self, Settings};

const ISPDB: &str = "https://autoconfig.thunderbird.net/v1.1/";
/// DNS-over-HTTPS resolvers with JSON answers, both reachable from China.
const DOH: &[&str] = &["https://dns.alidns.com/resolve", "https://doh.pub/resolve"];

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Found {
    /// Name of the mail provider, as shown in the form.
    pub name: String,
    pub source: Source,
    pub settings: Settings,
    /// Google or Microsoft when the domain's mail is hosted there. Such
    /// accounts sign in through the browser.
    pub hosted: Option<Auth>,
}

/// Where the settings came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// The domain's own autoconfig file.
    Domain,
    Ispdb,
    /// The domain's MX record.
    Mx,
}

/// Mail hosts recognized by their MX: the MX suffix, the provider name, and
/// the IMAP and SMTP servers (ports 993 and 465, SSL). None of them is in
/// ISPDB.
const HOSTS: &[(&str, &str, &str, &str)] = &[
    ("qiye.163.com", "网易企业邮箱", "imap.qiye.163.com", "smtp.qiye.163.com"),
    ("ym.163.com", "网易免费企业邮", "imap.ym.163.com", "smtp.ym.163.com"),
    ("mxbiz1.qq.com", "腾讯企业邮", "imap.exmail.qq.com", "smtp.exmail.qq.com"),
    ("mxbiz2.qq.com", "腾讯企业邮", "imap.exmail.qq.com", "smtp.exmail.qq.com"),
    ("exmail.qq.com", "腾讯企业邮", "imap.exmail.qq.com", "smtp.exmail.qq.com"),
    ("mxhichina.com", "阿里企业邮箱", "imap.qiye.aliyun.com", "smtp.qiye.aliyun.com"),
    ("qiye.aliyun.com", "阿里企业邮箱", "imap.qiye.aliyun.com", "smtp.qiye.aliyun.com"),
    ("feishu.cn", "飞书邮箱", "imap.feishu.cn", "smtp.feishu.cn"),
    ("larksuite.com", "Lark 邮箱", "imap.larksuite.com", "smtp.larksuite.com"),
];

/// Second-level suffixes under which a mail host's own domain can sit.
const SUFFIXES: &[&str] =
    &["com.cn", "net.cn", "org.cn", "edu.cn", "gov.cn", "com.hk", "com.tw", "co.uk", "co.jp", "com.au", "co.kr"];

/// Discovers the servers for `email`. `get` fetches the text at a URL, or
/// returns `None`. All sources are queried at once, and the first one that
/// answers, in the order given in the module docs, wins.
pub async fn discover<G, F>(email: &str, get: G) -> Option<Found>
where
    G: Fn(String) -> F,
    F: Future<Output = Option<String>>,
{
    let domain = domain_of(email)?;
    let (own, known, ispdb, mx) = tokio::join!(
        get(format!("https://autoconfig.{domain}/mail/config-v1.1.xml")),
        get(format!("https://{domain}/.well-known/autoconfig/mail/config-v1.1.xml")),
        get(format!("{ISPDB}{domain}")),
        mx(&domain, &get),
    );
    for (text, source) in [(own, Source::Domain), (known, Source::Domain), (ispdb, Source::Ispdb)] {
        if let Some(found) = text.and_then(|t| parse(&t, email, source)) {
            return Some(found);
        }
    }
    let host = mx?;
    if let Some(found) = by_mx(&host, email) {
        return Some(found);
    }
    // Look up the mail host's own domain in Mozilla's database, as
    // Thunderbird does.
    let base = base_domain(&host);
    if base == domain {
        return None;
    }
    get(format!("{ISPDB}{base}")).await.and_then(|t| parse(&t, email, Source::Mx))
}

/// Returns the address's domain in the form a host name takes in a URL.
/// IP addresses are rejected.
fn domain_of(email: &str) -> Option<String> {
    let domain = email.trim().rsplit_once('@')?.1;
    let url = url::Url::parse(&format!("https://{domain}/")).ok()?;
    match url.host()? {
        url::Host::Domain(d) if d.contains('.') && url.path() == "/" && url.query().is_none() => Some(d.to_owned()),
        _ => None,
    }
}

/// Returns the domain a mail host belongs to: mx1.qiye.163.com → 163.com.
fn base_domain(host: &str) -> String {
    let labels: Vec<&str> = host.split('.').collect();
    let n = labels.len();
    let keep = if n >= 3 && SUFFIXES.contains(&labels[n - 2..].join(".").as_str()) { 3 } else { 2 };
    labels[n.saturating_sub(keep)..].join(".")
}

/// Returns the domain's most preferred mail host.
async fn mx<G, F>(domain: &str, get: &G) -> Option<String>
where
    G: Fn(String) -> F,
    F: Future<Output = Option<String>>,
{
    for doh in DOH {
        let Some(text) = get(format!("{doh}?name={domain}&type=MX")).await else { continue };
        if let Some(answer) = lowest_mx(&text) {
            return answer;
        }
    }
    None
}

/// Returns the lowest-preference host of a JSON DNS answer. Returns `None`
/// when the text is not a DNS answer, and `Some(None)` when the domain has
/// no MX.
fn lowest_mx(json: &str) -> Option<Option<String>> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    v.get("Status")?.as_u64()?;
    let answers = v.get("Answer").and_then(|a| a.as_array()).cloned().unwrap_or_default();
    Some(
        answers
            .iter()
            .filter(|a| a.get("type").and_then(|t| t.as_u64()) == Some(15))
            .filter_map(|a| {
                let (pref, host) = a.get("data")?.as_str()?.trim().split_once(' ')?;
                let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
                Some((pref.parse::<u32>().ok()?, host)).filter(|(_, h)| !h.is_empty())
            })
            .min()
            .map(|(_, host)| host),
    )
}

fn ends_with(host: &str, suffix: &str) -> bool {
    host == suffix || host.strip_suffix(suffix).is_some_and(|h| h.ends_with('.'))
}

fn by_mx(host: &str, email: &str) -> Option<Found> {
    let hosted = |auth, name: &str| {
        let settings = providers::hosted(email, auth)?;
        Some(Found { name: name.into(), source: Source::Mx, settings, hosted: Some(auth) })
    };
    if ends_with(host, "google.com") || ends_with(host, "googlemail.com") {
        return hosted(Auth::Google, "Google Workspace");
    }
    if ends_with(host, "protection.outlook.com") {
        return hosted(Auth::Microsoft, "Microsoft 365");
    }
    let &(_, name, imap, smtp) = HOSTS.iter().find(|(mx, ..)| ends_with(host, mx))?;
    Some(Found {
        name: name.into(),
        source: Source::Mx,
        settings: Settings {
            imap_host: imap.into(),
            imap_port: 993,
            imap_security: Security::Tls,
            smtp_host: smtp.into(),
            smtp_port: 465,
            smtp_security: Security::Tls,
            username: email.trim().into(),
        },
        hosted: None,
    })
}

/// Identifies Google's and Microsoft's IMAP servers, which sign in through
/// the browser.
fn hosted_by(imap_host: &str) -> Option<Auth> {
    match imap_host {
        "imap.gmail.com" => Some(Auth::Google),
        "outlook.office365.com" => Some(Auth::Microsoft),
        _ => None,
    }
}

struct Endpoint {
    host: String,
    port: u16,
    security: Security,
    username: String,
}

/// Parses a clientConfig file. Picks the first IMAP and SMTP servers that
/// are encrypted and accept a password, or that belong to Google or
/// Microsoft.
fn parse(xml: &str, email: &str, source: Source) -> Option<Found> {
    let doc = roxmltree::Document::parse(xml).ok()?;
    let provider = doc.descendants().find(|n| n.has_tag_name("emailProvider"))?;
    let servers = |tag: &str, kind: &str| {
        provider
            .children()
            .filter(|n| n.has_tag_name(tag) && n.attribute("type") == Some(kind))
            .filter_map(|n| endpoint(n, email))
            .next()
    };
    let imap = servers("incomingServer", "imap")?;
    let smtp = servers("outgoingServer", "smtp");
    let name = text(provider, "displayName").unwrap_or_else(|| domain_of(email).unwrap_or_default());
    let hosted = hosted_by(&imap.host);
    if let Some(settings) = hosted.and_then(|auth| providers::hosted(email, auth)) {
        return Some(Found { name, source, settings, hosted });
    }
    let (smtp_host, smtp_port, smtp_security) =
        smtp.map_or((String::new(), 465, Security::Tls), |s| (s.host, s.port, s.security));
    Some(Found {
        name,
        source,
        settings: Settings {
            imap_host: imap.host,
            imap_port: imap.port,
            imap_security: imap.security,
            smtp_host,
            smtp_port,
            smtp_security,
            username: imap.username,
        },
        hosted: None,
    })
}

fn text(node: roxmltree::Node, tag: &str) -> Option<String> {
    let t = node.children().find(|n| n.has_tag_name(tag))?.text()?.trim();
    (!t.is_empty()).then(|| t.to_owned())
}

fn endpoint(node: roxmltree::Node, email: &str) -> Option<Endpoint> {
    let email = email.trim();
    let (local, domain) = email.rsplit_once('@')?;
    let fill = |s: String| {
        s.replace("%EMAILADDRESS%", email).replace("%EMAILLOCALPART%", local).replace("%EMAILDOMAIN%", domain)
    };
    let host = fill(text(node, "hostname")?).to_ascii_lowercase();
    let security = match text(node, "socketType")?.to_ascii_uppercase().as_str() {
        "SSL" => Security::Tls,
        "STARTTLS" => Security::StartTls,
        _ => return None,
    };
    // No authentication element means password authentication.
    let mut ways = node.children().filter(|n| n.has_tag_name("authentication")).map(|n| n.text().unwrap_or("").trim());
    let password = ways.clone().next().is_none() || ways.any(|a| a.starts_with("password-"));
    if !password && hosted_by(&host).is_none() {
        return None;
    }
    Some(Endpoint {
        port: text(node, "port")?.parse().ok()?,
        username: text(node, "username").map(fill).unwrap_or_else(|| email.to_owned()),
        host,
        security,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    const QQ: &str = r#"<clientConfig version="1.1">
  <emailProvider id="qq.com">
    <domain>qq.com</domain>
    <displayName>qq.com</displayName>
    <incomingServer type="imap">
      <hostname>imap.qq.com</hostname>
      <port>993</port>
      <socketType>SSL</socketType>
      <username>%EMAILADDRESS%</username>
      <authentication>password-cleartext</authentication>
    </incomingServer>
    <outgoingServer type="smtp">
      <hostname>smtp.qq.com</hostname>
      <port>465</port>
      <socketType>SSL</socketType>
      <username>%EMAILADDRESS%</username>
      <authentication>password-cleartext</authentication>
    </outgoingServer>
  </emailProvider>
</clientConfig>"#;

    /// An unencrypted server first, a POP3 server, an OAuth-only server, and
    /// placeholders.
    const OWN: &str = r#"<?xml version="1.0"?>
<clientConfig version="1.1"><emailProvider id="example.org">
  <displayName>Example Mail</displayName>
  <incomingServer type="pop3"><hostname>pop.example.org</hostname><port>995</port>
    <socketType>SSL</socketType><authentication>password-cleartext</authentication></incomingServer>
  <incomingServer type="imap"><hostname>imap.example.org</hostname><port>143</port>
    <socketType>plain</socketType><authentication>password-cleartext</authentication></incomingServer>
  <incomingServer type="imap"><hostname>imap.example.org</hostname><port>993</port>
    <socketType>SSL</socketType><authentication>OAuth2</authentication></incomingServer>
  <incomingServer type="imap"><hostname>mail.%EMAILDOMAIN%</hostname><port>143</port>
    <socketType>STARTTLS</socketType><username>%EMAILLOCALPART%</username>
    <authentication>OAuth2</authentication><authentication>password-encrypted</authentication></incomingServer>
</emailProvider></clientConfig>"#;

    const GMAIL: &str = r#"<clientConfig><emailProvider id="googlemail.com"><displayName>Google Mail</displayName>
  <incomingServer type="imap"><hostname>imap.gmail.com</hostname><port>993</port><socketType>SSL</socketType>
    <authentication>OAuth2</authentication></incomingServer></emailProvider></clientConfig>"#;

    fn mx_answer(domain: &str, hosts: &[(u32, &str)]) -> String {
        let answers: Vec<String> = hosts
            .iter()
            .map(|(p, h)| format!(r#"{{"name":"{domain}.","TTL":600,"type":15,"data":"{p} {h}."}}"#))
            .collect();
        format!(r#"{{"Status":0,"Question":{{"name":"{domain}.","type":15}},"Answer":[{}]}}"#, answers.join(","))
    }

    async fn run(email: &str, pages: &[(&str, &str)]) -> (Option<Found>, Vec<String>) {
        let pages: HashMap<String, String> = pages.iter().map(|(u, t)| (u.to_string(), t.to_string())).collect();
        let asked = std::sync::Mutex::new(Vec::new());
        let found = discover(email, |url: String| {
            asked.lock().unwrap().push(url.clone());
            let text = pages.get(&url).cloned();
            async move { text }
        })
        .await;
        (found, asked.into_inner().unwrap())
    }

    #[test]
    fn parses_first_encrypted_imap_server() {
        let qq = parse(QQ, "me@qq.com", Source::Ispdb).unwrap();
        assert_eq!((qq.settings.imap_host.as_str(), qq.settings.imap_port), ("imap.qq.com", 993));
        assert_eq!((qq.settings.smtp_host.as_str(), qq.settings.smtp_security), ("smtp.qq.com", Security::Tls));
        assert_eq!((qq.settings.username.as_str(), qq.hosted), ("me@qq.com", None));

        let own = parse(OWN, "Me@Example.org", Source::Domain).unwrap();
        assert_eq!(own.name, "Example Mail");
        let s = &own.settings;
        assert_eq!((s.imap_host.as_str(), s.imap_port, s.imap_security), ("mail.example.org", 143, Security::StartTls));
        assert_eq!((s.username.as_str(), s.smtp_host.as_str()), ("Me", ""), "no SMTP server in the file");

        let gmail = parse(GMAIL, "me@corp.com", Source::Ispdb).unwrap();
        assert_eq!((gmail.hosted, gmail.settings.smtp_host.as_str()), (Some(Auth::Google), "smtp.gmail.com"));
        assert!(parse("<html>not found</html>", "me@qq.com", Source::Ispdb).is_none());
    }

    #[test]
    fn picks_most_preferred_mx() {
        let json = mx_answer("example.cn", &[(10, "mx3.example.net"), (1, "MX1.example.net"), (5, "mx2.example.net")]);
        assert_eq!(lowest_mx(&json), Some(Some("mx1.example.net".into())));
        assert_eq!(lowest_mx(r#"{"Status":3,"Question":{}}"#), Some(None));
        assert_eq!(lowest_mx("<html>"), None);
        assert_eq!(base_domain("alt1.aspmx.l.google.com"), "google.com");
        assert_eq!(base_domain("mx.zoho.com.cn"), "zoho.com.cn");
        assert!(ends_with("mxbiz1.qq.com", "mxbiz1.qq.com") && !ends_with("evilexample.net", "example.net"));
    }

    #[test]
    fn urls_contain_only_domain() {
        assert_eq!(domain_of(" me@Example.ORG "), Some("example.org".into()));
        assert_eq!(domain_of("me@例子.中国"), Some("xn--fsqu00a.xn--fiqs8s".into()));
        assert_eq!(domain_of("me@a.com/x?y"), None);
        assert_eq!(domain_of("me@127.0.0.1"), None);
        assert_eq!(domain_of("me@localhost"), None);
        assert_eq!(domain_of("no address"), None);
    }

    #[tokio::test]
    async fn domain_config_precedes_ispdb() {
        let (found, asked) = run(
            "me@example.org",
            &[
                ("https://example.org/.well-known/autoconfig/mail/config-v1.1.xml", OWN),
                ("https://autoconfig.thunderbird.net/v1.1/example.org", QQ),
            ],
        )
        .await;
        let found = found.unwrap();
        assert_eq!((found.source, found.settings.imap_host.as_str()), (Source::Domain, "mail.example.org"));
        assert!(asked.contains(&"https://autoconfig.example.org/mail/config-v1.1.xml".to_string()), "{asked:?}");
        assert!(asked.iter().all(|u| !u.contains("me@") && !u.contains("me%40")), "the address stays here: {asked:?}");
    }

    #[tokio::test]
    async fn mx_identifies_host() {
        let doh = |d: &str| format!("https://dns.alidns.com/resolve?name={d}&type=MX");
        let google = mx_answer("corp.com", &[(10, "alt1.aspmx.l.google.com"), (1, "aspmx.l.google.com")]);
        let (found, _) = run("me@corp.com", &[(doh("corp.com").as_str(), google.as_str())]).await;
        let found = found.unwrap();
        assert_eq!((found.hosted, found.name.as_str()), (Some(Auth::Google), "Google Workspace"));
        assert_eq!(found.settings.imap_host, "imap.gmail.com");

        let ms = mx_answer("contoso.com", &[(0, "contoso-com.mail.protection.outlook.com")]);
        let (found, _) = run("me@contoso.com", &[(doh("contoso.com").as_str(), ms.as_str())]).await;
        assert_eq!(found.unwrap().settings.smtp_host, "smtp.office365.com");

        // The first resolver does not answer and the second one does.
        let exmail = mx_answer("acme.cn", &[(5, "mxbiz1.qq.com")]);
        let pages = [("https://doh.pub/resolve?name=acme.cn&type=MX", exmail.as_str())];
        let found = run("me@acme.cn", &pages).await.0.unwrap();
        assert_eq!((found.name.as_str(), found.settings.imap_host.as_str()), ("腾讯企业邮", "imap.exmail.qq.com"));
        assert_eq!((found.source, found.hosted), (Source::Mx, None));

        // Unknown host: look up its domain in Mozilla's database.
        let zoho = mx_answer("shop.io", &[(10, "mx.zoho.com")]);
        let zoho_db = QQ.replace("imap.qq.com", "imap.zoho.com");
        let pages = [(doh("shop.io"), zoho), ("https://autoconfig.thunderbird.net/v1.1/zoho.com".into(), zoho_db)];
        let pages: Vec<(&str, &str)> = pages.iter().map(|(u, t)| (u.as_str(), t.as_str())).collect();
        let found = run("me@shop.io", &pages).await.0.unwrap();
        assert_eq!((found.source, found.settings.imap_host.as_str()), (Source::Mx, "imap.zoho.com"));

        // A self-hosted domain, and a domain found nowhere.
        let own = mx_answer("self.net", &[(10, "mail.self.net")]);
        assert_eq!(run("me@self.net", &[(doh("self.net").as_str(), own.as_str())]).await.0, None);
        assert_eq!(run("me@nothing.net", &[]).await.0, None);
    }
}
