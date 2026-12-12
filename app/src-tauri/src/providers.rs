//! Built-in server settings by mail domain.

use yoji_store::{Auth, Security};

use crate::lang::pick;

/// Connection settings for an account's servers.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Settings {
    pub imap_host: String,
    pub imap_port: u16,
    pub imap_security: Security,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_security: Security,
    pub username: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Provider {
    /// Name shown in the form: 网易邮箱、QQ 邮箱…
    pub name: &'static str,
    /// Label of the password field for this provider.
    pub secret_name: &'static str,
    /// How to obtain the password.
    pub help: &'static str,
    pub settings: Settings,
    /// Browser sign-in, if the provider supports it.
    pub oauth: Option<Auth>,
    /// Whether password login works at all.
    pub password: bool,
}

const NETEASE_HELP: &str = "在网页版 设置 → POP3/SMTP/IMAP 里开启 IMAP 服务，再新增一个授权码。不是登录密码。";
const QQ_HELP: &str =
    "在 QQ 邮箱网页版 设置 → 账号（账户）→ POP3/IMAP/SMTP 服务 里开启 IMAP，按提示生成授权码。不是 QQ 密码。";
const OUTLOOK_HELP: &str = "微软不让个人 Outlook 邮箱用密码登录 IMAP，要在浏览器里登录。";
const GMAIL_HELP: &str = "用应用专用密码的话：Google 账号要先开两步验证，再打开 myaccount.google.com/apppasswords，起个名字（如 yoji）点「创建」，把显示的 16 个字母填在这里（中间的空格去掉）。不是 Google 密码。Gmail 要经代理才连得上，第一次同步的流量也走代理。";
const PROTON_HELP: &str = "Proton 邮箱经 Proton Mail Bridge 收发（付费套餐才有）。先装好 Bridge 并登录，在 Bridge 里打开这个邮箱的 IMAP/SMTP 设置，这里填 Bridge 给的密码，不是 Proton 的登录密码。Bridge 的端口改过的话，在下面的服务器设置里改。";

const NETEASE_HELP_EN: &str = "In the web version, open Settings → POP3/SMTP/IMAP, turn on IMAP, then add an authorization code (an app password). Not your login password.";
const QQ_HELP_EN: &str = "In QQ Mail on the web, open Settings → Account → POP3/IMAP/SMTP service, turn on IMAP and generate an authorization code (an app password) as it says. Not your QQ password.";
const OUTLOOK_HELP_EN: &str =
    "Microsoft doesn't let personal Outlook accounts sign in to IMAP with a password: sign in in the browser.";
const GMAIL_HELP_EN: &str = "For an app password: turn on 2-Step Verification for the Google account, open myaccount.google.com/apppasswords, give it a name (like yoji), click “Create” and enter the 16 letters shown here (without the spaces). Not your Google password. Where Gmail is blocked, it needs a proxy, and so does the first sync.";
const PROTON_HELP_EN: &str = "Proton Mail works through Proton Mail Bridge (paid plans only). Install Bridge and sign in, open this address's IMAP/SMTP settings in Bridge, and enter the password Bridge gives here, not your Proton password. If you changed Bridge's ports, change them in the server settings below.";

type Endpoint = (String, u16, Security);

fn tls(host: &str, port: u16) -> Endpoint {
    (host.to_owned(), port, Security::Tls)
}

fn provider(
    name: &'static str,
    secret_name: &'static str,
    help: &'static str,
    email: &str,
    imap: Endpoint,
    smtp: Endpoint,
) -> Provider {
    Provider {
        name,
        secret_name,
        help,
        settings: Settings {
            imap_host: imap.0,
            imap_port: imap.1,
            imap_security: imap.2,
            smtp_host: smtp.0,
            smtp_port: smtp.1,
            smtp_security: smtp.2,
            username: email.trim().to_owned(),
        },
        oauth: None,
        password: true,
    }
}

fn gmail(email: &str) -> Provider {
    // Use 587 rather than 465. Proxies that allow 587 often block 465, and
    // Gmail accepts both.
    Provider {
        oauth: Some(Auth::Google),
        ..provider(
            "Gmail",
            pick("应用专用密码", "App password"),
            pick(GMAIL_HELP, GMAIL_HELP_EN),
            email,
            tls("imap.gmail.com", 993),
            ("smtp.gmail.com".into(), 587, Security::StartTls),
        )
    }
}

/// Microsoft 365 servers. Personal accounts send through their own SMTP
/// server.
fn microsoft(email: &str, personal: bool) -> Provider {
    let smtp = if personal { "smtp-mail.outlook.com" } else { "smtp.office365.com" };
    Provider {
        oauth: Some(Auth::Microsoft),
        password: false,
        ..provider(
            "Outlook",
            pick("密码", "Password"),
            pick(OUTLOOK_HELP, OUTLOOK_HELP_EN),
            email,
            tls("outlook.office365.com", 993),
            (smtp.into(), 587, Security::StartTls),
        )
    }
}

pub fn lookup(email: &str) -> Option<Provider> {
    let domain = email.rsplit_once('@')?.1.trim().to_ascii_lowercase();
    let d = domain.as_str();
    Some(match d {
        "163.com" | "126.com" | "yeah.net" | "188.com" => provider(
            pick("网易邮箱", "NetEase Mail"),
            pick("授权码", "Authorization code"),
            pick(NETEASE_HELP, NETEASE_HELP_EN),
            email,
            tls(&format!("imap.{d}"), 993),
            tls(&format!("smtp.{d}"), 465),
        ),
        "qq.com" | "foxmail.com" => {
            let (name, secret) = (pick("QQ 邮箱", "QQ Mail"), pick("授权码", "Authorization code"));
            provider(name, secret, pick(QQ_HELP, QQ_HELP_EN), email, tls("imap.qq.com", 993), tls("smtp.qq.com", 465))
        }
        "gmail.com" | "googlemail.com" => gmail(email),
        "outlook.com" | "hotmail.com" | "live.com" | "msn.com" => microsoft(email, true),
        // Bridge's defaults. Both start in plain text and upgrade to TLS.
        "proton.me" | "protonmail.com" | "protonmail.ch" | "pm.me" => provider(
            pick("Proton（经 Bridge）", "Proton (through Bridge)"),
            pick("Bridge 密码", "Bridge password"),
            pick(PROTON_HELP, PROTON_HELP_EN),
            email,
            ("127.0.0.1".into(), 1143, Security::StartTls),
            ("127.0.0.1".into(), 1025, Security::StartTls),
        ),
        _ => return None,
    })
}

/// Returns the servers for an address on a custom domain whose mail is
/// hosted by Google (Workspace) or Microsoft 365, with browser sign-in.
pub fn hosted(email: &str, auth: Auth) -> Option<Settings> {
    match auth {
        Auth::Google => Some(gmail(email).settings),
        Auth::Microsoft => Some(microsoft(email, false).settings),
        Auth::Password => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_domains() {
        let p = lookup("Me@126.com ").unwrap();
        assert_eq!((p.settings.imap_host.as_str(), p.settings.smtp_port), ("imap.126.com", 465));
        assert_eq!(p.settings.username, "Me@126.com");
        let proton = lookup("x@pm.me").unwrap().settings;
        assert_eq!((proton.imap_port, proton.imap_security), (1143, Security::StartTls));
        let gmail = lookup("x@gmail.com").unwrap().settings;
        assert_eq!((gmail.smtp_port, gmail.smtp_security), (587, Security::StartTls));
        assert!(lookup("x@example.org").is_none());
        let outlook = lookup("x@hotmail.com").unwrap();
        assert_eq!((outlook.oauth, outlook.password), (Some(Auth::Microsoft), false));
        assert_eq!(outlook.settings.smtp_host, "smtp-mail.outlook.com");
        assert_eq!(lookup("x@gmail.com").unwrap().oauth, Some(Auth::Google));
        assert_eq!(hosted("me@example.org", Auth::Google).unwrap().imap_host, "imap.gmail.com");
        assert_eq!(hosted("me@corp.com", Auth::Microsoft).unwrap().smtp_host, "smtp.office365.com");
        assert!(hosted("me@corp.com", Auth::Password).is_none());
    }
}
