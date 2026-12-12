//! Remote image fetching for the reader. yoji fetches the images itself,
//! never the WebView, and passes them to the frame as `data:` URLs.
//!
//! - Requests go through the user's proxy when one is set, so senders see the
//!   proxy's address instead of the user's. The proxy also resolves names.
//! - Nothing on the local machine or network is fetched, not even after a
//!   redirect. Without a proxy, names that resolve to such addresses are
//!   refused too.
//! - Requests carry no cookies, no Referer, and a bare User-Agent.
//! - Only images are accepted (PNG, JPEG, GIF, WebP, AVIF, BMP, icons),
//!   detected by their bytes, up to [`MAX_BYTES`]. SVG is rendered locally
//!   to PNG.
//! - Known tracking pixels are never fetched, not even after a redirect.
//! - Images are cached on disk, so displaying a message again fetches
//!   nothing.

mod cache;
mod guard;
mod svg;

use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use url::Url;

pub use guard::{proxy_endpoint, proxy_url};

pub const MAX_BYTES: usize = 5 << 20;

/// Sites that report the address a request came from, both in China. A
/// proxy that sends domestic sites direct, as the usual rules do, is detected
/// there.
const ECHO: &[&str] = &["https://ip.3322.net/", "https://ddns.oray.com/checkip"];
const CONNECT: Duration = Duration::from_secs(10);
const TOTAL: Duration = Duration::from_secs(30);

/// Reason an image was not fetched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// Not http(s), or on the local machine or network.
    Address,
    Tracker,
    /// The response was not an image. Holds its Content-Type.
    NotImage(String),
    /// Declared as SVG, but it failed to render.
    BadSvg,
    TooBig,
    Status(u16),
    Network(String),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::Address => write!(f, "地址在本机或局域网，不取"),
            Refused::Tracker => write!(f, "是追踪像素，不取"),
            Refused::NotImage(t) if t.is_empty() => write!(f, "拿到的不是图片"),
            Refused::NotImage(t) => write!(f, "拿到的不是图片（{t}）"),
            Refused::BadSvg => write!(f, "SVG 图片画不出来"),
            Refused::TooBig => write!(f, "图片超过 {} MB", MAX_BYTES >> 20),
            Refused::Status(s) => write!(f, "服务器回了 {s}"),
            Refused::Network(e) => write!(f, "{e}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Image {
    pub mime: &'static str,
    pub bytes: Vec<u8>,
    /// Image pixels per CSS pixel. More than 1 when rendered from SVG.
    pub density: f32,
}

impl Image {
    pub fn data_url(&self) -> String {
        format!("data:{};base64,{}", self.mime, base64::engine::general_purpose::STANDARD.encode(&self.bytes))
    }
}

const TYPES: &[&str] =
    &["image/png", "image/jpeg", "image/gif", "image/webp", "image/avif", "image/bmp", "image/x-icon"];

/// Checks `t` against the types the disk cache may hold. An SVG is stored as
/// received and rendered on each use.
pub(crate) fn known_type(t: &str) -> Option<&'static str> {
    TYPES.iter().copied().chain([svg::MIME]).find(|k| *k == t)
}

/// Detects the image type from its first bytes, regardless of what the server
/// declared.
fn sniff(b: &[u8]) -> Option<&'static str> {
    let t = if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if b.starts_with(b"\xff\xd8\xff") {
        "image/jpeg"
    } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        "image/gif"
    } else if b.len() >= 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        "image/webp"
    } else if b.len() >= 12 && &b[4..8] == b"ftyp" && matches!(&b[8..12], b"avif" | b"avis") {
        "image/avif"
    } else if b.starts_with(b"BM") && b.len() > 14 {
        "image/bmp"
    } else if b.starts_with(&[0, 0, 1, 0]) {
        "image/x-icon"
    } else {
        return None;
    };
    Some(t)
}

/// Returns the first IP address in some text, such as
/// "Current IP Address: 1.2.3.4".
fn first_ip(text: &str) -> Option<IpAddr> {
    text.split(|c: char| !(c.is_ascii_hexdigit() || c == '.' || c == ':'))
        .filter(|t| t.contains('.') || t.matches(':').count() >= 2)
        .find_map(|t| t.trim_matches(['.', ':']).parse().ok())
}

/// A redirect stopped along the way, with the reason.
#[derive(Debug)]
struct Stop(Refused);

impl std::fmt::Display for Stop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for Stop {}

fn refusal(e: reqwest::Error) -> Refused {
    let mut source: Option<&dyn std::error::Error> = Some(&e);
    while let Some(s) = source {
        if let Some(Stop(r)) = s.downcast_ref::<Stop>() {
            return r.clone();
        }
        source = s.source();
    }
    if e.is_timeout() {
        return Refused::Network("超时".into());
    }
    let mut text = e.to_string();
    let mut source = std::error::Error::source(&e);
    while let Some(s) = source {
        text = format!("{text}：{s}");
        source = s.source();
    }
    Refused::Network(text)
}

pub struct Fetcher {
    client: reqwest::Client,
    /// The same client, but it follows no redirects. Used for unsubscribing.
    post: reqwest::Client,
    proxied: bool,
    loopback: bool,
    cache: cache::Cache,
}

impl Fetcher {
    /// Creates a fetcher. `proxy` is in the form [`proxy_url`] returns, and
    /// `cache` is a dedicated directory.
    pub fn new(proxy: Option<&str>, cache: PathBuf) -> Result<Fetcher, String> {
        Fetcher::build(proxy, cache, false)
    }

    fn build(proxy: Option<&str>, cache: PathBuf, loopback: bool) -> Result<Fetcher, String> {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let mut tls = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|e| e.to_string())?
            .with_root_certificates(roots)
            .with_no_client_auth();
        tls.alpn_protocols = vec![b"http/1.1".to_vec()];
        let policy = reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= 3 {
                attempt.error(Stop(Refused::Network("跳转太多次".into())))
            } else if !guard::allowed(attempt.url(), loopback) {
                attempt.error(Stop(Refused::Address))
            } else if yoji_render::is_tracker(attempt.url().as_str()) {
                attempt.error(Stop(Refused::Tracker))
            } else {
                attempt.follow()
            }
        });
        let client = |tls: rustls::ClientConfig, policy: reqwest::redirect::Policy| {
            let builder = reqwest::Client::builder()
                .tls_backend_preconfigured(tls)
                .referer(false)
                .user_agent("Mozilla/5.0")
                .connect_timeout(CONNECT)
                .timeout(TOTAL)
                .redirect(policy);
            let builder = match proxy {
                Some(p) => builder.proxy(reqwest::Proxy::all(p).map_err(|e| format!("代理地址不对：{e}"))?),
                None => builder.no_proxy().dns_resolver(guard::Public { loopback }),
            };
            builder.build().map_err(|e| e.to_string())
        };
        let post = client(tls.clone(), reqwest::redirect::Policy::none())?;
        let client = client(tls, policy)?;
        Ok(Fetcher { client, post, proxied: proxy.is_some(), loopback, cache: cache::Cache::new(cache) })
    }

    /// Returns whether images go through a proxy.
    pub fn proxied(&self) -> bool {
        self.proxied
    }

    /// Returns the image at `url` as a `data:` URL if it was fetched before,
    /// without touching the network. SVG images are excluded because they
    /// have to be rendered.
    pub fn cached(&self, url: &str) -> Option<String> {
        let url = Url::parse(url.trim()).ok()?;
        let image = self.cache.get(url.as_str()).filter(|i| i.mime != svg::MIME)?;
        Some(image.data_url())
    }

    /// Fetches the image at `url`, reading it from disk if it was fetched
    /// before.
    pub async fn get(&self, url: &str) -> Result<Image, Refused> {
        let url = Url::parse(url.trim()).map_err(|_| Refused::Address)?;
        if !guard::allowed(&url, self.loopback) {
            return Err(Refused::Address);
        }
        if yoji_render::is_tracker(url.as_str()) {
            return Err(Refused::Tracker);
        }
        if let Some(image) = self.cache.get(url.as_str()) {
            if image.mime == svg::MIME {
                return svg::draw(image.bytes).await.ok_or(Refused::BadSvg);
            }
            return Ok(image);
        }
        let mut res = self
            .client
            .get(url.clone())
            .header(reqwest::header::ACCEPT, "image/avif,image/webp,image/png,image/svg+xml,image/*;q=0.8")
            .send()
            .await
            .map_err(refusal)?;
        if !res.status().is_success() {
            return Err(Refused::Status(res.status().as_u16()));
        }
        if res.content_length().is_some_and(|n| n > MAX_BYTES as u64) {
            return Err(Refused::TooBig);
        }
        let said = res
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|v| v.split(';').next().unwrap_or("").trim().to_ascii_lowercase())
            .unwrap_or_default();
        let mut bytes = Vec::new();
        while let Some(chunk) = res.chunk().await.map_err(refusal)? {
            if bytes.len() + chunk.len() > MAX_BYTES {
                return Err(Refused::TooBig);
            }
            bytes.extend_from_slice(&chunk);
        }
        if let Some(mime) = sniff(&bytes) {
            let image = Image { mime, bytes, density: 1.0 };
            self.cache.put(url.as_str(), &image);
            return Ok(image);
        }
        if said != svg::MIME && !svg::looks_like(&bytes) {
            return Err(Refused::NotImage(said));
        }
        let Some(drawn) = svg::draw(bytes.clone()).await else {
            return Err(if said == svg::MIME { Refused::BadSvg } else { Refused::NotImage(said) });
        };
        self.cache.put(url.as_str(), &Image { mime: svg::MIME, bytes, density: 1.0 });
        Ok(drawn)
    }

    /// Unsubscribes as RFC 8058 describes: one POST of
    /// `List-Unsubscribe=One-Click` to the list's address, as bare as an
    /// image request. Redirects are not followed. The RFC forbids the sender
    /// from redirecting, and a redirected POST turns into a different request.
    /// Returns the status the list replied with.
    pub async fn one_click(&self, url: &str) -> Result<u16, Refused> {
        let url = Url::parse(url.trim()).map_err(|_| Refused::Address)?;
        if !guard::allowed(&url, self.loopback) {
            return Err(Refused::Address);
        }
        let res = self
            .post
            .post(url)
            .header(reqwest::header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body("List-Unsubscribe=One-Click")
            .send()
            .await
            .map_err(refusal)?;
        match res.status() {
            s if s.is_success() => Ok(s.as_u16()),
            s => Err(Refused::Status(s.as_u16())),
        }
    }

    /// POSTs `form` to `url` the way an OAuth token request is sent. Returns
    /// the status and up to 64 KB of the response body. Redirects are not
    /// followed.
    pub async fn post_form(&self, url: &str, form: &[(&str, &str)]) -> Result<(u16, String), Refused> {
        let url = Url::parse(url).map_err(|_| Refused::Address)?;
        if !guard::allowed(&url, self.loopback) {
            return Err(Refused::Address);
        }
        let body = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(form).finish();
        let mut res = self
            .post
            .post(url)
            .header(reqwest::header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(reqwest::header::ACCEPT, "application/json")
            .body(body)
            .send()
            .await
            .map_err(refusal)?;
        let status = res.status().as_u16();
        let mut text = Vec::new();
        while let Some(chunk) = res.chunk().await.map_err(refusal)? {
            if text.len() + chunk.len() > 64 << 10 {
                return Err(Refused::TooBig);
            }
            text.extend_from_slice(&chunk);
        }
        Ok((status, String::from_utf8_lossy(&text).into_owned()))
    }

    /// Fetches up to 256 KB of text at `url`, such as a mail server's
    /// settings or a DNS-over-HTTPS answer. Redirects are followed as for
    /// images. Any non-success status is refused.
    pub async fn get_text(&self, url: &str, timeout: Duration) -> Result<String, Refused> {
        let url = Url::parse(url).map_err(|_| Refused::Address)?;
        if !guard::allowed(&url, self.loopback) {
            return Err(Refused::Address);
        }
        let mut res = self.client.get(url).timeout(timeout).send().await.map_err(refusal)?;
        if !res.status().is_success() {
            return Err(Refused::Status(res.status().as_u16()));
        }
        let mut text = Vec::new();
        while let Some(chunk) = res.chunk().await.map_err(refusal)? {
            if text.len() + chunk.len() > 256 << 10 {
                return Err(Refused::TooBig);
            }
            text.extend_from_slice(&chunk);
        }
        Ok(String::from_utf8_lossy(&text).into_owned())
    }

    /// Returns the address requests leave from, as a site in China sees it.
    pub async fn exit_ip(&self) -> Result<IpAddr, String> {
        let mut last = String::new();
        for url in ECHO {
            match self.echo(url).await {
                Ok(ip) => return Ok(ip),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    async fn echo(&self, url: &str) -> Result<IpAddr, String> {
        let mut res =
            self.client.get(url).timeout(Duration::from_secs(10)).send().await.map_err(|e| refusal(e).to_string())?;
        let mut text = Vec::new();
        while let Some(chunk) = res.chunk().await.map_err(|e| refusal(e).to_string())? {
            text.extend_from_slice(&chunk);
            if text.len() > 4096 {
                break;
            }
        }
        first_ip(&String::from_utf8_lossy(&text)).ok_or_else(|| format!("{url} 没给出地址"))
    }

    /// Limits the disk cache to the last month and a few hundred MB.
    pub fn prune(&self) -> usize {
        self.cache.prune(Duration::from_secs(30 * 24 * 3600), 300 << 20)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
    const BADGE: &[u8] = br#"<?xml version="1.0"?>
<svg xmlns="http://www.w3.org/2000/svg" width="90" height="20"><rect width="90" height="20" fill="green"/></svg>"#;

    /// Starts a server that answers every request with `reply(request line)`
    /// and records the requests it receives.
    async fn serve(reply: fn(&str) -> Vec<u8>) -> (u16, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let log = log.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    let end = loop {
                        if let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break at + 4;
                        }
                        match s.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    };
                    let head = String::from_utf8_lossy(&buf[..end]).to_ascii_lowercase();
                    let body: usize = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .and_then(|n| n.trim().parse().ok())
                        .unwrap_or(0);
                    while buf.len() < end + body {
                        match s.read(&mut chunk).await {
                            Ok(0) | Err(_) => break,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                    let request = String::from_utf8_lossy(&buf).into_owned();
                    let line = request.lines().next().unwrap_or("").to_owned();
                    log.lock().unwrap().push(request);
                    // Each connection serves one request. Without this header
                    // the client may send the next request on a connection the
                    // server has already closed.
                    let mut response = reply(&line);
                    let at = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(response.len());
                    response.splice(at..at, *b"\r\nConnection: close");
                    let _ = s.write_all(&response).await;
                });
            }
        });
        (port, seen)
    }

    fn ok(content_type: &str, body: &[u8]) -> Vec<u8> {
        let mut r =
            format!("HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\r\n", body.len())
                .into_bytes();
        r.extend_from_slice(body);
        r
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("yoji-fetch-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn reply(line: &str) -> Vec<u8> {
        if line.contains("/a.png") {
            ok("image/png", PNG)
        } else if line.contains("/mislabelled") {
            ok("application/octet-stream", PNG)
        } else if line.contains("/config.xml") {
            ok("text/xml", b"<clientConfig/>")
        } else if line.contains("/to-config") {
            b"HTTP/1.1 301 Moved\r\nLocation: /config.xml\r\nContent-Length: 0\r\n\r\n".to_vec()
        } else if line.contains("/page") {
            ok("text/html", b"<html>hi</html>")
        } else if line.contains("/badge.svg") {
            ok("image/svg+xml", BADGE)
        } else if line.contains("/raw-svg") {
            ok("text/plain", BADGE)
        } else if line.contains("/broken.svg") {
            ok("image/svg+xml", b"<svg xmlns='http://www.w3.org/2000/svg'><rect")
        } else if line.contains("/huge") {
            b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: 99999999\r\n\r\n".to_vec()
        } else if line.starts_with("POST /unsub ") {
            b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_vec()
        } else if line.starts_with("POST /token ") {
            b"HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: 25\r\n\r\n{\"error\":\"invalid_grant\"}"
                .to_vec()
        } else if line.starts_with("POST /unsub-moved ") {
            b"HTTP/1.1 302 Found\r\nLocation: /unsub\r\nContent-Length: 0\r\n\r\n".to_vec()
        } else if line.contains("/to-lan") {
            b"HTTP/1.1 302 Found\r\nLocation: http://192.168.0.1/a.png\r\nContent-Length: 0\r\n\r\n".to_vec()
        } else if line.contains("/to-pixel") {
            b"HTTP/1.1 302 Found\r\nLocation: https://us5.list-manage.com/track/open.php?u=1\r\nContent-Length: 0\r\n\r\n"
                .to_vec()
        } else {
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec()
        }
    }

    #[tokio::test]
    async fn fetches_image_once_and_bare() {
        let (port, seen) = serve(reply).await;
        let f = Fetcher::build(None, dir("once"), true).unwrap();
        let url = format!("http://127.0.0.1:{port}/a.png");
        let image = f.get(&url).await.unwrap();
        assert_eq!((image.mime, image.bytes.as_slice()), ("image/png", PNG));
        assert!(image.data_url().starts_with("data:image/png;base64,iVBORw0KGgo"));
        assert_eq!(f.get(&url).await.unwrap(), image);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1, "the second time comes from the disk");
        let request = seen[0].to_ascii_lowercase();
        assert!(request.contains("user-agent: mozilla/5.0\r\n"), "{request}");
        assert!(!request.contains("cookie") && !request.contains("referer"), "{request}");
    }

    #[tokio::test]
    async fn form_post_returns_status_and_body() {
        let (port, seen) = serve(reply).await;
        let f = Fetcher::build(None, dir("form"), true).unwrap();
        let url = format!("http://127.0.0.1:{port}/token");
        let got = f.post_form(&url, &[("grant_type", "refresh_token"), ("refresh_token", "a b&c")]).await;
        assert_eq!(got, Ok((400, r#"{"error":"invalid_grant"}"#.into())));
        let request = seen.lock().unwrap()[0].clone();
        assert!(request.ends_with("\r\n\r\ngrant_type=refresh_token&refresh_token=a+b%26c"), "{request}");
        assert_eq!(f.post_form("http://10.0.0.1/token", &[]).await, Err(Refused::Address));
    }

    #[tokio::test]
    async fn text_follows_redirects_and_refuses_errors() {
        let (port, _) = serve(reply).await;
        let f = Fetcher::build(None, dir("text"), true).unwrap();
        let t = Duration::from_secs(5);
        let url = |path: &str| format!("http://127.0.0.1:{port}{path}");
        assert_eq!(f.get_text(&url("/to-config"), t).await, Ok("<clientConfig/>".into()));
        assert_eq!(f.get_text(&url("/nothing"), t).await, Err(Refused::Status(404)));
        assert_eq!(f.get_text("http://192.168.1.1/config.xml", t).await, Err(Refused::Address));
    }

    #[tokio::test]
    async fn one_click_posts_once_without_redirect() {
        let (port, seen) = serve(reply).await;
        let f = Fetcher::build(None, dir("unsub"), true).unwrap();
        assert_eq!(f.one_click(&format!("http://127.0.0.1:{port}/unsub")).await, Ok(200));
        assert_eq!(f.one_click(&format!("http://127.0.0.1:{port}/unsub-moved")).await, Err(Refused::Status(302)));
        assert_eq!(f.one_click("http://192.168.1.1/unsub").await, Err(Refused::Address));
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2, "the redirect is not followed: {seen:?}");
        let request = seen[0].to_ascii_lowercase();
        assert!(request.starts_with("post /unsub "), "{request}");
        assert!(request.contains("content-type: application/x-www-form-urlencoded\r\n"), "{request}");
        assert!(request.ends_with("\r\n\r\nlist-unsubscribe=one-click"), "{request}");
        assert!(!request.contains("cookie") && !request.contains("referer"), "{request}");
    }

    #[tokio::test]
    async fn rejects_non_images_and_oversize() {
        let (port, _) = serve(reply).await;
        let f = Fetcher::build(None, dir("types"), true).unwrap();
        let at = |p: &str| format!("http://127.0.0.1:{port}{p}");
        assert_eq!(f.get(&at("/mislabelled")).await.unwrap().mime, "image/png");
        assert_eq!(f.get(&at("/page")).await, Err(Refused::NotImage("text/html".into())));
        assert_eq!(f.get(&at("/broken.svg")).await, Err(Refused::BadSvg));
        assert_eq!(f.get(&at("/huge")).await, Err(Refused::TooBig));
        assert_eq!(f.get(&at("/gone")).await, Err(Refused::Status(404)));
    }

    #[tokio::test]
    async fn renders_svg_at_double_density() {
        let (port, seen) = serve(reply).await;
        let f = Fetcher::build(None, dir("svg"), true).unwrap();
        let url = format!("http://127.0.0.1:{port}/badge.svg");
        let image = f.get(&url).await.unwrap();
        assert_eq!((image.mime, image.density), ("image/png", 2.0));
        assert_eq!(sniff(&image.bytes), Some("image/png"));
        // The IHDR chunk holds the width and height, 180 by 40 pixels.
        assert_eq!(&image.bytes[16..24], &[0, 0, 0, 180, 0, 0, 0, 40]);
        assert_eq!(f.get(&url).await.unwrap(), image, "drawn again from the disk");
        assert_eq!(seen.lock().unwrap().len(), 1);
        let raw = f.get(&format!("http://127.0.0.1:{port}/raw-svg")).await.unwrap();
        assert_eq!(raw.bytes, image.bytes, "told by its bytes too");
    }

    #[test]
    fn svg_reads_no_local_files() {
        let d = dir("local");
        std::fs::create_dir_all(&d).unwrap();
        let mut red = resvg::tiny_skia::Pixmap::new(4, 4).unwrap();
        red.fill(resvg::tiny_skia::Color::from_rgba8(255, 0, 0, 255));
        let file = d.join("red.png");
        std::fs::write(&file, red.encode_png().unwrap()).unwrap();
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><image href="{}" width="4" height="4"/></svg>"#,
            file.display()
        );
        let image = svg::draw_now(svg.as_bytes()).unwrap();
        let drawn = resvg::tiny_skia::Pixmap::decode_png(&image.bytes).unwrap();
        assert!(drawn.pixels().iter().all(|p| p.alpha() == 0), "the file was read");
        let inline = svg.replace(&file.display().to_string(), &red_url(&red));
        let drawn = resvg::tiny_skia::Pixmap::decode_png(&svg::draw_now(inline.as_bytes()).unwrap().bytes).unwrap();
        assert_eq!(drawn.pixel(0, 0).map(|p| (p.red(), p.alpha())), Some((255, 255)), "data: still works");
        let _ = std::fs::remove_dir_all(d);
    }

    fn red_url(p: &resvg::tiny_skia::Pixmap) -> String {
        Image { mime: "image/png", bytes: p.encode_png().unwrap(), density: 1.0 }.data_url()
    }

    #[test]
    fn huge_svg_drawn_smaller() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="100000" height="100000"/>"#;
        let image = svg::draw_now(svg).unwrap();
        assert!(image.density < 0.03, "{}", image.density);
        assert!(svg::draw_now(b"<html><svg></html>").is_none());
    }

    #[tokio::test]
    async fn blocks_local_addresses_after_redirect() {
        let (port, seen) = serve(reply).await;
        let real = Fetcher::new(None, dir("here")).unwrap();
        assert_eq!(real.get(&format!("http://127.0.0.1:{port}/a.png")).await, Err(Refused::Address));
        assert_eq!(real.get("http://localhost/a.png").await, Err(Refused::Address));
        assert!(seen.lock().unwrap().is_empty());
        let f = Fetcher::build(None, dir("redirect"), true).unwrap();
        assert_eq!(f.get(&format!("http://127.0.0.1:{port}/to-lan")).await, Err(Refused::Address));
        assert_eq!(f.get(&format!("http://127.0.0.1:{port}/to-pixel")).await, Err(Refused::Tracker));
        assert_eq!(f.get("https://us5.list-manage.com/track/open.php?u=1").await, Err(Refused::Tracker));
    }

    #[tokio::test]
    async fn proxy_resolves_names() {
        // The proxy receives the full URL, so no name is resolved locally.
        let (port, seen) = serve(reply).await;
        let f = Fetcher::new(Some(&format!("http://127.0.0.1:{port}")), dir("proxy")).unwrap();
        assert!(f.proxied());
        let image = f.get("http://images.yoji-test.invalid/a.png").await.unwrap();
        assert_eq!(image.mime, "image/png");
        let seen = seen.lock().unwrap();
        assert!(seen[0].starts_with("GET http://images.yoji-test.invalid/a.png HTTP/1.1"), "{}", seen[0]);
    }

    #[test]
    fn reads_ip_from_page() {
        assert_eq!(first_ip("Current IP Address: 203.0.113.7\n"), Some("203.0.113.7".parse().unwrap()));
        assert_eq!(first_ip("203.0.113.7"), Some("203.0.113.7".parse().unwrap()));
        assert_eq!(first_ip("当前 IP：2001:db8::1  来自于：中国"), Some("2001:db8::1".parse().unwrap()));
        assert_eq!(first_ip("<html>no address 1.2</html>"), None);
    }

    #[test]
    fn prunes_cache() {
        let d = dir("prune");
        let c = cache::Cache::new(d.clone());
        let image = Image { mime: "image/png", bytes: vec![0; 1000], density: 1.0 };
        for i in 0..5 {
            c.put(&format!("https://x.example/{i}.png"), &image);
        }
        assert!(c.get("https://x.example/4.png").is_some());
        assert_eq!(c.prune(Duration::from_secs(3600), 3000), 3);
        assert_eq!(c.prune(Duration::ZERO, u64::MAX), 2);
        let _ = std::fs::remove_dir_all(d);
    }
}
