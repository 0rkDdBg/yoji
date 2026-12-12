//! Signing in to Gmail and Outlook with OAuth 2.
//!
//! The system browser asks the user for consent, and a one-off server on
//! 127.0.0.1 receives the response (RFC 8252, with PKCE). The refresh token is
//! kept in the credential store. Each login uses an access token, and a new
//! one is requested when the current one has less than five minutes left.
//!
//! yoji ships no OAuth client of its own. The user registers one with Google
//! or Microsoft and enters its id in the setup form, or in `oauth.toml` in the
//! config directory.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};
use tauri::Manager;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use yoji_fetch::Fetcher;
use yoji_store::Auth;
use yoji_sync::{TokenError, TokenSource};

use crate::images::Images;
use crate::lang::pick;
use crate::secrets;

type R<T> = Result<T, String>;

/// Time the user has to sign in in the browser.
const SIGN_IN_TIME: Duration = Duration::from_secs(300);

/// Remaining lifetime below which an access token is renewed before use.
const MARGIN: Duration = Duration::from_secs(300);

pub struct Provider {
    pub name: &'static str,
    authorize: &'static str,
    token: &'static str,
    scope: &'static str,
    /// Extra parameters for the authorization request.
    extra: &'static [(&'static str, &'static str)],
    /// Host of the redirect URI. Google accepts the loopback address for
    /// desktop clients. Microsoft requires `http://localhost` to be
    /// registered, with any port.
    host: &'static str,
    /// Whether to send the scope again when renewing a token, as Microsoft
    /// requires.
    scope_on_refresh: bool,
}

const GOOGLE: Provider = Provider {
    name: "Google",
    authorize: "https://accounts.google.com/o/oauth2/v2/auth",
    token: "https://oauth2.googleapis.com/token",
    scope: "https://mail.google.com/",
    // A refresh token is issued only when consent is requested.
    extra: &[("access_type", "offline"), ("prompt", "consent")],
    host: "127.0.0.1",
    scope_on_refresh: false,
};

const MICROSOFT: Provider = Provider {
    name: "Microsoft",
    authorize: "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
    token: "https://login.microsoftonline.com/common/oauth2/v2.0/token",
    scope: "https://outlook.office.com/IMAP.AccessAsUser.All https://outlook.office.com/SMTP.Send offline_access",
    extra: &[("prompt", "select_account")],
    host: "localhost",
    scope_on_refresh: true,
};

pub fn provider(auth: Auth) -> Option<&'static Provider> {
    match auth {
        Auth::Google => Some(&GOOGLE),
        Auth::Microsoft => Some(&MICROSOFT),
        Auth::Password => None,
    }
}

/// An OAuth client the user registered: its id and, for Google, the secret
/// issued with a desktop client, which is not confidential (RFC 8252 §8.5).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Client {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub secret: String,
}

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct Clients {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    google: Option<Client>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    microsoft: Option<Client>,
}

fn clients_path(config_dir: &Path) -> PathBuf {
    config_dir.join("oauth.toml")
}

fn clients(config_dir: &Path) -> R<Clients> {
    match std::fs::read_to_string(clients_path(config_dir)) {
        Ok(text) => toml::from_str(&text).map_err(|e| format!("oauth.toml：{e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Clients::default()),
        Err(e) => Err(format!("oauth.toml：{e}")),
    }
}

/// Returns the client registered for `auth`, if any.
pub fn client(config_dir: &Path, auth: Auth) -> R<Option<Client>> {
    let c = clients(config_dir)?;
    let client = match auth {
        Auth::Google => c.google,
        Auth::Microsoft => c.microsoft,
        Auth::Password => None,
    };
    Ok(client.filter(|c| !c.id.trim().is_empty()))
}

/// Saves the client for `auth` to `oauth.toml`, rewriting the whole file.
pub fn set_client(config_dir: &Path, auth: Auth, client: &Client) -> R<()> {
    let mut c = clients(config_dir)?;
    let client = Client { id: client.id.trim().into(), secret: client.secret.trim().into() };
    if client.id.is_empty() {
        return Err("请填写 client ID".into());
    }
    match auth {
        Auth::Google => c.google = Some(client),
        Auth::Microsoft => c.microsoft = Some(client),
        Auth::Password => return Err("密码登录不用 client".into()),
    }
    let text = toml::to_string(&c).map_err(|e| e.to_string())?;
    let path = clients_path(config_dir);
    let part = path.with_extension("toml.part");
    std::fs::write(&part, text)
        .and_then(|_| std::fs::rename(&part, &path))
        .map_err(|e| format!("存 oauth.toml 失败：{e}"))
}

fn random(bytes: usize) -> R<String> {
    let mut b = vec![0u8; bytes];
    getrandom::fill(&mut b).map_err(|e| format!("取不到随机数：{e}"))?;
    Ok(URL_SAFE_NO_PAD.encode(b))
}

/// Returns the PKCE S256 challenge for `verifier` (RFC 7636 §4.2).
fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

fn authorize_url(p: &Provider, client: &Client, redirect: &str, email: &str, state: &str, challenge: &str) -> String {
    let mut url = url::Url::parse(p.authorize).expect("a valid URL");
    url.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", &client.id)
        .append_pair("redirect_uri", redirect)
        .append_pair("scope", p.scope)
        .append_pair("state", state)
        .append_pair("code_challenge", challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("login_hint", email)
        .extend_pairs(p.extra);
    url.into()
}

/// Parses the redirect's request line into the authorization code, or the
/// reason there is none. Returns `None` for any other request, such as the
/// favicon or one without this sign-in's state.
fn answer(request_line: &str, state: &str) -> Option<R<String>> {
    let target = request_line.strip_prefix("GET ")?.split(' ').next()?;
    let url = url::Url::parse(&format!("http://localhost{target}")).ok()?;
    if url.path() != "/" {
        return None;
    }
    let get = |key: &str| url.query_pairs().find(|(k, _)| k == key).map(|(_, v)| v.into_owned());
    if get("state").as_deref() != Some(state) {
        return None;
    }
    if let Some(code) = get("code") {
        return Some(Ok(code));
    }
    let error = get("error")?;
    Some(Err(match error.as_str() {
        "access_denied" => "在浏览器里没有同意".into(),
        _ => match get("error_description") {
            Some(d) => format!("{error}：{}", first_line(&d)),
            None => error,
        },
    }))
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or("").trim()
}

/// Returns the response the browser shows after the redirect.
fn page(ok: bool) -> String {
    let text = if ok {
        pick("已登录。可以关掉这个页面，回到 yoji 了。", "Signed in. You can close this page and go back to yoji.")
    } else {
        pick("没有登录成功，回到 yoji 看看原因。", "Not signed in: go back to yoji to see why.")
    };
    let html = format!(
        "<!doctype html><meta charset=utf-8><title>yoji</title>\
         <body style=\"font:16px system-ui,sans-serif;margin:4em auto;max-width:30em\">{text}</body>"
    );
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
        html.len()
    )
}

/// Waits on `listener` for the redirect with `state`.
async fn receive(listener: &TcpListener, state: &str) -> R<String> {
    loop {
        let (mut s, _) = listener.accept().await.map_err(|e| e.to_string())?;
        let mut buf = vec![0u8; 8192];
        let mut n = 0;
        // Only the request line is needed.
        while n < buf.len() && !buf[..n].contains(&b'\n') {
            match tokio::time::timeout(Duration::from_secs(5), s.read(&mut buf[n..])).await {
                Ok(Ok(0) | Err(_)) | Err(_) => break,
                Ok(Ok(k)) => n += k,
            }
        }
        let text = String::from_utf8_lossy(&buf[..n]);
        let Some(answer) = answer(text.lines().next().unwrap_or(""), state) else {
            let _ = s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
            continue;
        };
        let _ = s.write_all(page(answer.is_ok()).as_bytes()).await;
        let _ = s.shutdown().await;
        return answer;
    }
}

#[derive(Debug, Clone)]
pub struct Tokens {
    pub access: String,
    pub until: Instant,
    pub refresh: Option<String>,
}

/// Parses the token endpoint's response. A 400 or 401 is a refusal by the
/// provider: `invalid_grant` means the sign-in was revoked or expired, and
/// `invalid_client` means the client is wrong. Any other failure may be
/// temporary.
fn tokens(status: u16, body: &str) -> Result<Tokens, TokenError> {
    let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    let text = |key: &str| v.get(key).and_then(|x| x.as_str()).map(str::to_owned);
    if (200..300).contains(&status)
        && let Some(access) = text("access_token")
    {
        let secs = v.get("expires_in").and_then(serde_json::Value::as_u64).unwrap_or(3600);
        return Ok(Tokens {
            access,
            until: Instant::now() + Duration::from_secs(secs),
            refresh: text("refresh_token"),
        });
    }
    let error = text("error").unwrap_or_else(|| format!("HTTP {status}"));
    let said = match text("error_description") {
        Some(d) => format!("{error}：{}", first_line(&d)),
        None => error,
    };
    if matches!(status, 400 | 401) { Err(TokenError::Refused(said)) } else { Err(TokenError::Offline(said)) }
}

async fn request(
    fetcher: &Fetcher,
    p: &Provider,
    client: &Client,
    form: &[(&str, &str)],
) -> Result<Tokens, TokenError> {
    let mut form = form.to_vec();
    form.push(("client_id", &client.id));
    if !client.secret.is_empty() {
        form.push(("client_secret", &client.secret));
    }
    let (status, body) = fetcher.post_form(p.token, &form).await.map_err(|e| TokenError::Offline(e.to_string()))?;
    tokens(status, &body)
}

/// Exchanges a refresh token for a new access token.
async fn renew(fetcher: &Fetcher, p: &Provider, client: &Client, refresh: &str) -> Result<Tokens, TokenError> {
    let mut form = vec![("grant_type", "refresh_token"), ("refresh_token", refresh)];
    if p.scope_on_refresh {
        form.push(("scope", p.scope));
    }
    request(fetcher, p, client, &form).await
}

/// Asks the user in the browser to give yoji access to `email`'s mail.
/// `open` shows the page. Gives up after five minutes, or when `cancel` is
/// notified.
pub async fn sign_in(
    fetcher: &Fetcher,
    p: &Provider,
    client: &Client,
    email: &str,
    open: impl AsyncFnOnce(&str) -> R<()>,
    cancel: &tokio::sync::Notify,
) -> R<Tokens> {
    let listener = TcpListener::bind("127.0.0.1:0").await.map_err(|e| format!("开不了本机端口：{e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let redirect = format!("http://{}:{port}", p.host);
    let verifier = random(32)?;
    let state = random(16)?;
    open(&authorize_url(p, client, &redirect, email, &state, &challenge(&verifier))).await?;
    let code = tokio::select! {
        got = tokio::time::timeout(SIGN_IN_TIME, receive(&listener, &state)) => {
            got.map_err(|_| "五分钟内没在浏览器里登录完，请再试一次".to_string())??
        }
        _ = cancel.notified() => return Err("已取消登录".into()),
    };
    let form = [
        ("grant_type", "authorization_code"),
        ("code", code.as_str()),
        ("redirect_uri", redirect.as_str()),
        ("code_verifier", verifier.as_str()),
    ];
    let tokens = request(fetcher, p, client, &form).await.map_err(|e| match e {
        TokenError::Refused(e) => format!("{} 不给登录凭据：{e}", p.name),
        TokenError::Offline(e) => format!("连不上 {}：{e}", p.name),
    })?;
    if tokens.refresh.is_none() {
        return Err(format!("{} 没给长期的登录凭据（refresh token），请再试一次", p.name));
    }
    Ok(tokens)
}

/// Returns a source of access tokens for `email`'s account. Tokens are
/// renewed with the refresh token from the credential store, through the
/// image proxy if there is one, because Google cannot be reached from China
/// without a proxy. `first` is a token already obtained.
pub fn source(
    handle: tauri::AppHandle,
    config_dir: PathBuf,
    email: String,
    auth: Auth,
    first: Option<(String, Instant)>,
) -> TokenSource {
    let held = Arc::new(tokio::sync::Mutex::new(first));
    TokenSource::new(move || {
        let (handle, config_dir, email, held) = (handle.clone(), config_dir.clone(), email.clone(), held.clone());
        async move {
            // Hold the lock across the renewal so that the sessions of one
            // account wait for a single renewal instead of each making one.
            let mut held = held.lock().await;
            if let Some((token, until)) = held.as_ref()
                && *until > Instant::now() + MARGIN
            {
                return Ok(token.clone());
            }
            let p = provider(auth).ok_or_else(|| TokenError::Refused("这个账号不用 OAuth".into()))?;
            let client = client(&config_dir, auth)
                .map_err(TokenError::Refused)?
                .ok_or_else(|| TokenError::Refused(format!("oauth.toml 里没有 {} 的 client ID", p.name)))?;
            let refresh =
                secrets::load_token(&email).ok_or_else(|| TokenError::Refused("没有保存的登录凭据".into()))?;
            let fetcher = handle
                .try_state::<Images>()
                .and_then(|i| i.fetcher())
                .ok_or_else(|| TokenError::Offline("网络还没准备好".into()))?;
            let tokens = renew(&fetcher, p, &client, &refresh).await?;
            // Microsoft issues a new refresh token with each renewal.
            if let Some(new) = tokens.refresh.as_ref().filter(|t| **t != refresh)
                && let Err(e) = secrets::save_token(&email, new)
            {
                eprintln!("{email}: {e}");
            }
            *held = Some((tokens.access.clone(), tokens.until));
            Ok(tokens.access)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn challenge_matches_rfc_7636() {
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        let (a, b) = (random(32).unwrap(), random(32).unwrap());
        assert_eq!(a.len(), 43, "43 characters, as RFC 7636 asks at least");
        assert_ne!(a, b);
    }

    #[test]
    fn builds_authorization_url() {
        let client = Client { id: "id-1".into(), secret: "s".into() };
        let url = authorize_url(&GOOGLE, &client, "http://127.0.0.1:5000", "me@gmail.com", "st", "ch");
        let url = url::Url::parse(&url).unwrap();
        let q: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(url.host_str(), Some("accounts.google.com"));
        assert_eq!(q["client_id"], "id-1");
        assert_eq!(q["redirect_uri"], "http://127.0.0.1:5000");
        assert_eq!(q["scope"], "https://mail.google.com/");
        assert_eq!((q["code_challenge"].as_str(), q["code_challenge_method"].as_str()), ("ch", "S256"));
        assert_eq!((q["access_type"].as_str(), q["login_hint"].as_str()), ("offline", "me@gmail.com"));
        assert!(!q.contains_key("client_secret"), "the secret goes only to the token endpoint");
        let url = authorize_url(&MICROSOFT, &client, "http://localhost:5000", "me@outlook.com", "st", "ch");
        assert!(url.contains("offline_access") && url.contains("IMAP.AccessAsUser.All"), "{url}");
    }

    #[test]
    fn parses_redirect_code_or_error() {
        let ok = answer("GET /?state=st&code=4%2F0Ab&scope=x HTTP/1.1", "st");
        assert_eq!(ok, Some(Ok("4/0Ab".into())));
        assert_eq!(answer("GET /?state=other&code=c HTTP/1.1", "st"), None, "another sign-in's");
        assert_eq!(answer("GET /favicon.ico HTTP/1.1", "st"), None);
        assert_eq!(answer("POST /?state=st&code=c HTTP/1.1", "st"), None);
        assert_eq!(answer("GET /?state=st&error=access_denied HTTP/1.1", "st"), Some(Err("在浏览器里没有同意".into())));
        let e = answer("GET /?state=st&error=invalid_request&error_description=AADSTS1%0D%0ATrace HTTP/1.1", "st");
        assert_eq!(e, Some(Err("invalid_request：AADSTS1".into())));
    }

    #[test]
    fn parses_token_responses() {
        let t = tokens(200, r#"{"access_token":"ya29","expires_in":3599,"refresh_token":"1//r","scope":"x"}"#).unwrap();
        assert_eq!((t.access.as_str(), t.refresh.as_deref()), ("ya29", Some("1//r")));
        assert!(t.until > Instant::now() + Duration::from_secs(3500));
        let renewed = tokens(200, r#"{"access_token":"ya30","expires_in":3599}"#).unwrap();
        assert_eq!(renewed.refresh, None);
        let gone = tokens(400, r#"{"error":"invalid_grant","error_description":"Token has been expired or revoked."}"#);
        assert_eq!(gone.unwrap_err(), TokenError::Refused("invalid_grant：Token has been expired or revoked.".into()));
        assert!(matches!(tokens(503, "<html>"), Err(TokenError::Offline(e)) if e == "HTTP 503"));
        assert!(matches!(tokens(429, "{}"), Err(TokenError::Offline(_))));
    }

    #[test]
    fn stores_clients_in_oauth_toml() {
        let dir = std::env::temp_dir().join(format!("yoji-oauth-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(client(&dir, Auth::Google).unwrap(), None);
        let google = Client { id: " g.apps.googleusercontent.com ".into(), secret: "GOCSPX-x".into() };
        set_client(&dir, Auth::Google, &google).unwrap();
        set_client(&dir, Auth::Microsoft, &Client { id: "m-id".into(), secret: String::new() }).unwrap();
        let g = client(&dir, Auth::Google).unwrap().unwrap();
        assert_eq!((g.id.as_str(), g.secret.as_str()), ("g.apps.googleusercontent.com", "GOCSPX-x"));
        let text = std::fs::read_to_string(clients_path(&dir)).unwrap();
        assert!(text.contains("[microsoft]") && !text.contains("secret = \"\""), "{text}");
        assert!(set_client(&dir, Auth::Google, &Client::default()).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn redirect_server_answers_browser() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let browser = tokio::spawn(async move {
            let mut pages = Vec::new();
            for target in ["/favicon.ico", "/?state=st&code=abc"] {
                let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
                s.write_all(format!("GET {target} HTTP/1.1\r\nHost: localhost\r\n\r\n").as_bytes()).await.unwrap();
                let mut page = String::new();
                s.read_to_string(&mut page).await.unwrap();
                pages.push(page);
            }
            pages
        });
        assert_eq!(receive(&listener, "st").await, Ok("abc".into()));
        let pages = browser.await.unwrap();
        assert!(pages[0].starts_with("HTTP/1.1 404"), "{}", pages[0]);
        assert!(pages[1].starts_with("HTTP/1.1 200") && pages[1].contains("已登录"), "{}", pages[1]);
    }
}
