//! WebDAV HTTP client: PROPFIND, REPORT, GET, PUT and DELETE with the user's
//! credentials. Redirects are followed here so that a PROPFIND stays a
//! PROPFIND, and credentials are sent only within the same site.

use std::sync::Arc;
use std::time::Duration;

use reqwest::{Method, header};
use url::Url;

use crate::xml::{self, Multistatus};

/// Credentials for the server.
#[derive(Clone)]
pub enum Login {
    Basic {
        user: String,
        password: String,
    },
    /// An OAuth access token.
    Bearer(String),
}

impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Login::Basic { .. } => "Basic(..)",
            Login::Bearer(_) => "Bearer(..)",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The server rejected the credentials.
    Login(u16),
    /// The resource changed on the server meanwhile (412).
    Changed,
    NotFound,
    Status(u16, String),
    Network(String),
    /// A response that makes no sense, or nothing was found.
    Bad(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Login(s) => write!(
                f,
                "登录不上（{s}）：用户名或密码不对，或者这个服务器要单独的密码（应用专用密码、授权码），或者没开通讯录/日历同步"
            ),
            Error::Changed => write!(f, "服务器上的已经被改过了"),
            Error::NotFound => write!(f, "服务器上没有这个地址（404）"),
            Error::Status(s, t) if t.is_empty() => write!(f, "服务器回了 {s}"),
            Error::Status(s, t) => write!(f, "服务器回了 {s}：{t}"),
            Error::Network(e) | Error::Bad(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for Error {}

const CONNECT: Duration = Duration::from_secs(15);
const TOTAL: Duration = Duration::from_secs(120);

/// An HTTP response.
#[derive(Debug, Clone)]
pub struct Reply {
    pub status: u16,
    pub etag: Option<String>,
    pub body: String,
    /// Final URL after redirects. Hrefs in the body are resolved against it.
    pub url: Url,
}

/// Precondition for a PUT.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Put {
    /// Only if no resource exists yet (If-None-Match: *).
    New,
    /// Only over the resource with this ETag (If-Match), or over anything.
    Over(Option<String>),
}

pub struct Client {
    http: reqwest::Client,
    login: Login,
}

fn network(e: reqwest::Error) -> Error {
    if e.is_timeout() {
        return Error::Network("连接超时".into());
    }
    let mut text = e.to_string();
    let mut source = std::error::Error::source(&e);
    while let Some(s) = source {
        text = format!("{text}：{s}");
        source = s.source();
    }
    Error::Network(text)
}

/// Returns whether a redirect from `from` to `to` may carry the credentials.
/// This holds for the same origin, or over HTTPS within the same domain
/// (contacts.icloud.com to p03-contacts.icloud.com).
fn keeps_login(from: &Url, to: &Url) -> bool {
    if from.origin() == to.origin() {
        return true;
    }
    if to.scheme() != "https" {
        return false;
    }
    let (Some(a), Some(b)) = (from.host_str(), to.host_str()) else { return false };
    let base = match a.split_once('.') {
        Some((_, rest)) if rest.contains('.') => rest,
        _ => a,
    };
    b == base || b.ends_with(&format!(".{base}"))
}

/// Maps an unsuccessful response to an error.
pub fn failure(r: &Reply) -> Error {
    match r.status {
        401 => Error::Login(401),
        404 | 410 => Error::NotFound,
        412 => Error::Changed,
        s => {
            // One line of the server's message, if it is plain text.
            let said: String = r.body.chars().filter(|c| !c.is_control()).take(160).collect();
            let said = if said.trim_start().starts_with('<') { String::new() } else { said.trim().to_owned() };
            Error::Status(s, said)
        }
    }
}

impl Client {
    pub fn new(login: Login) -> Result<Client, Error> {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let mut tls = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|e| Error::Network(e.to_string()))?
            .with_root_certificates(roots)
            .with_no_client_auth();
        tls.alpn_protocols = vec![b"http/1.1".to_vec()];
        let http = reqwest::Client::builder()
            .tls_backend_preconfigured(tls)
            .user_agent("yoji")
            .connect_timeout(CONNECT)
            .timeout(TOTAL)
            .redirect(reqwest::redirect::Policy::none())
            // Like mail, ignore any proxy set in the environment.
            .no_proxy()
            .build()
            .map_err(|e| Error::Network(e.to_string()))?;
        Ok(Client { http, login })
    }

    /// Sends one request, following redirects.
    pub async fn send(
        &self,
        method: &str,
        url: &Url,
        headers: &[(&str, String)],
        body: Option<&str>,
    ) -> Result<Reply, Error> {
        let method = Method::from_bytes(method.as_bytes()).map_err(|e| Error::Bad(e.to_string()))?;
        let mut url = url.clone();
        let mut login = true;
        for _ in 0..6 {
            let mut req = self.http.request(method.clone(), url.clone());
            for (k, v) in headers {
                req = req.header(*k, v);
            }
            if let Some(b) = body {
                req = req.body(b.to_owned());
            }
            if login {
                req = match &self.login {
                    Login::Basic { user, password } => req.basic_auth(user, Some(password)),
                    Login::Bearer(token) => req.bearer_auth(token),
                };
            }
            let resp = req.send().await.map_err(network)?;
            let status = resp.status().as_u16();
            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                let next = resp
                    .headers()
                    .get(header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|l| url.join(l).ok())
                    .ok_or_else(|| Error::Bad(format!("服务器让跳转（{status}），但没说去哪")))?;
                login = login && keeps_login(&url, &next);
                url = next;
                continue;
            }
            let etag = resp.headers().get(header::ETAG).and_then(|v| v.to_str().ok()).map(str::to_owned);
            let body = resp.text().await.map_err(network)?;
            return Ok(Reply { status, etag, body, url });
        }
        Err(Error::Bad("服务器跳转太多次".into()))
    }

    async fn multistatus(&self, method: &str, url: &Url, depth: &str, body: &str) -> Result<(Multistatus, Url), Error> {
        let headers = [("Depth", depth.to_owned()), ("Content-Type", "application/xml; charset=utf-8".to_owned())];
        let r = self.send(method, url, &headers, Some(body)).await?;
        if r.status != 207 {
            return Err(match r.status {
                200..=299 => Error::Bad(format!("{url} 不像 WebDAV 服务器（{method} 回了 {}）", r.status)),
                _ => failure(&r),
            });
        }
        Ok((xml::multistatus(&r.body).map_err(Error::Bad)?, r.url))
    }

    /// Returns the properties requested in `body` for `url` (depth 0) or for
    /// its members as well (depth 1), together with the URL that answered.
    pub async fn propfind(&self, url: &Url, depth: &str, body: &str) -> Result<(Multistatus, Url), Error> {
        self.multistatus("PROPFIND", url, depth, body).await
    }

    pub async fn report(&self, url: &Url, depth: &str, body: &str) -> Result<(Multistatus, Url), Error> {
        self.multistatus("REPORT", url, depth, body).await
    }

    /// Returns the resource and its ETag.
    pub async fn get(&self, url: &Url) -> Result<(String, Option<String>), Error> {
        let r = self.send("GET", url, &[], None).await?;
        match r.status {
            200..=299 => Ok((r.body, r.etag)),
            _ => Err(failure(&r)),
        }
    }

    /// Stores `body` at `url` and returns the new ETag, if the server sends
    /// one.
    pub async fn put(&self, url: &Url, body: &str, content_type: &str, how: Put) -> Result<Option<String>, Error> {
        let mut headers = vec![("Content-Type", content_type.to_owned())];
        match how {
            Put::New => headers.push(("If-None-Match", "*".to_owned())),
            Put::Over(Some(etag)) => headers.push(("If-Match", etag)),
            Put::Over(None) => {}
        }
        let r = self.send("PUT", url, &headers, Some(body)).await?;
        match r.status {
            200..=299 => Ok(r.etag),
            _ => Err(failure(&r)),
        }
    }

    /// Deletes `url` if it has the ETag `etag`, or unconditionally without
    /// one. A resource that is already gone counts as deleted.
    pub async fn delete(&self, url: &Url, etag: Option<&str>) -> Result<(), Error> {
        let headers: Vec<(&str, String)> = etag.map(|e| ("If-Match", e.to_owned())).into_iter().collect();
        let r = self.send("DELETE", url, &headers, None).await?;
        match r.status {
            200..=299 | 404 | 410 => Ok(()),
            _ => Err(failure(&r)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_stay_within_site() {
        let u = |s: &str| Url::parse(s).unwrap();
        assert!(keeps_login(&u("https://contacts.icloud.com/"), &u("https://p03-contacts.icloud.com/1/")));
        assert!(keeps_login(&u("https://example.com/.well-known/carddav"), &u("https://dav.example.com/")));
        assert!(keeps_login(&u("http://127.0.0.1:8080/a"), &u("http://127.0.0.1:8080/b")));
        assert!(!keeps_login(&u("https://dav.example.com/"), &u("http://dav.example.com/")), "not to plain HTTP");
        assert!(!keeps_login(&u("https://example.com/"), &u("https://evil.com/")));
        assert!(!keeps_login(&u("https://a.example.com/"), &u("https://example.org/")));
    }
}
