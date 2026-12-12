//! SMTP sending.
//!
//! lettre's connection handles the protocol. This crate drives the steps
//! itself, each under its own timeout (lettre's timeout only covers the
//! connect), so that a failure tells whether the message could have gone out.
//! Nothing is sent before the end of DATA. After it, a lost reply means the
//! message may have gone out, and yoji never resends it on its own. A failure
//! before that point, where the server asked to try later or could not be
//! reached, is worth retrying later ([`Error::Later`]).

use std::time::Duration;

use lettre::transport::smtp::authentication::{Credentials, Mechanism};
use lettre::transport::smtp::client::{AsyncSmtpConnection, TlsParameters};
use lettre::transport::smtp::commands::{Data, Mail, Rcpt};
use lettre::transport::smtp::extension::ClientId;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Security {
    /// Implicit TLS, as on smtp.163.com:465.
    Tls,
    StartTls,
    /// No encryption. For tests only.
    Plain,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    pub host: String,
    pub port: u16,
    pub security: Security,
}

/// How the client authenticates.
#[derive(Clone, PartialEq, Eq)]
pub enum Auth {
    Password(String),
    /// An OAuth 2 access token, sent with XOAUTH2.
    Token(String),
}

impl std::fmt::Debug for Auth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Auth::Password(_) => "Password(..)",
            Auth::Token(_) => "Token(..)",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Nothing was sent. The server refused the sender or the message, or the
    /// connection could not be secured.
    NotSent(String),
    /// Nothing was sent, and a later retry may well succeed. The server said
    /// so (a 4xx reply, as with greylisting), could not be reached, or stopped
    /// responding before it had the message.
    Later(String),
    /// The server refused the login.
    Auth(String),
    /// A recipient was refused. Nothing was sent.
    Recipient { addr: String, error: String },
    /// The message was handed over but the server's reply was lost. It may
    /// or may not have been sent.
    Unsure(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NotSent(e) | Error::Later(e) => write!(f, "{e}"),
            Error::Auth(e) => write!(f, "login refused: {e}"),
            Error::Recipient { addr, error } => write!(f, "{addr}: {error}"),
            Error::Unsure(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Error {}

fn is_loopback(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host.trim_matches(['[', ']']).parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Returns the time limit for uploading the message: one minute, plus one
/// second per 50 KB.
fn upload_time(size: usize) -> Duration {
    Duration::from_secs(60 + (size / 50_000) as u64)
}

/// A failed step, and whether a later retry may succeed.
struct Failed {
    text: String,
    later: bool,
}

impl Failed {
    fn or(self, no: impl FnOnce(String) -> Error) -> Error {
        if self.later { Error::Later(self.text) } else { no(self.text) }
    }
}

/// Returns whether the error is a 4xx reply or an unreachable server, as
/// opposed to a refusal, a TLS failure or a malformed reply.
fn later(e: &lettre::transport::smtp::Error) -> bool {
    e.is_transient() || !(e.is_permanent() || e.is_tls() || e.is_client() || e.is_response())
}

async fn step<T>(
    limit: Duration,
    what: &str,
    f: impl std::future::Future<Output = Result<T, lettre::transport::smtp::Error>>,
) -> Result<T, Failed> {
    match tokio::time::timeout(limit, f).await {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(e)) => Err(Failed { later: later(&e), text: e.to_string() }),
        Err(_) => Err(Failed { text: format!("{what}: no answer in {} s", limit.as_secs()), later: true }),
    }
}

/// Sends `raw` from `from` to `to`, logging in as `user`. `timeout` limits
/// each step except the upload, which gets more time for large messages.
pub async fn send(
    server: &Server,
    user: &str,
    auth: &Auth,
    from: &str,
    to: &[String],
    raw: &[u8],
    timeout: Duration,
) -> Result<(), Error> {
    let not_sent = Error::NotSent;
    let from: lettre::Address = from.parse().map_err(|e| not_sent(format!("{from}: {e}")))?;
    let mut recipients = Vec::new();
    for addr in to {
        let parsed = addr.parse::<lettre::Address>();
        recipients.push(parsed.map_err(|e| Error::Recipient { addr: addr.clone(), error: e.to_string() })?);
    }
    if recipients.is_empty() {
        return Err(not_sent("no recipients".into()));
    }
    // Use an address literal. A Windows machine name such as DESKTOP-1ABC is
    // not a valid domain, and some servers refuse it.
    let hello = ClientId::Ipv4(std::net::Ipv4Addr::LOCALHOST);
    // Proton Bridge on the local machine uses a self-signed certificate. The
    // connection never leaves the machine, so there is nothing to verify.
    let tls = || {
        TlsParameters::builder(server.host.clone())
            .dangerous_accept_invalid_certs(is_loopback(&server.host))
            .build_rustls()
            .map_err(|e| not_sent(e.to_string()))
    };
    let wrapper = match server.security {
        Security::Tls => Some(tls()?),
        _ => None,
    };
    let addr = (server.host.as_str(), server.port);
    let mut conn =
        step(timeout, "connect", AsyncSmtpConnection::connect_tokio1(addr, Some(timeout), &hello, wrapper, None))
            .await
            .map_err(|f| f.or(not_sent))?;
    if server.security == Security::StartTls {
        let params = tls()?;
        step(timeout, "STARTTLS", conn.starttls(params, &hello)).await.map_err(|f| f.or(not_sent))?;
    }
    let (mechanisms, secret): (&[Mechanism], &str) = match auth {
        Auth::Password(p) => (&[Mechanism::Plain, Mechanism::Login], p),
        Auth::Token(t) => (&[Mechanism::Xoauth2], t),
    };
    let credentials = Credentials::new(user.to_owned(), secret.to_owned());
    step(timeout, "login", conn.auth(mechanisms, &credentials)).await.map_err(|f| f.or(Error::Auth))?;
    step(timeout, "MAIL FROM", conn.command(Mail::new(Some(from), vec![]))).await.map_err(|f| f.or(not_sent))?;
    for (addr, r) in to.iter().zip(recipients) {
        step(timeout, "RCPT TO", conn.command(Rcpt::new(r, vec![])))
            .await
            .map_err(|f| f.or(|error| Error::Recipient { addr: addr.clone(), error }))?;
    }
    step(timeout, "DATA", conn.command(Data)).await.map_err(|f| f.or(not_sent))?;
    match tokio::time::timeout(upload_time(raw.len()), conn.message(raw)).await {
        Ok(Ok(_)) => {}
        // The server replied with a temporary or a permanent refusal.
        Ok(Err(e)) if e.is_transient() => return Err(Error::Later(e.to_string())),
        Ok(Err(e)) if e.is_permanent() => return Err(not_sent(e.to_string())),
        Ok(Err(e)) => return Err(Error::Unsure(e.to_string())),
        Err(_) => return Err(Error::Unsure("the server did not confirm the message".into())),
    }
    let _ = tokio::time::timeout(Duration::from_secs(5), conn.quit()).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use fakeimap::smtp::FakeSmtp;

    use super::*;

    const MESSAGE: &[u8] = b"From: a@b.com\r\nTo: c@d.com\r\nSubject: hi\r\n\r\n.leading dot\r\nbody\r\n";

    fn server(f: &FakeSmtp) -> Server {
        Server { host: "127.0.0.1".into(), port: f.addr().port(), security: Security::Plain }
    }

    async fn go(f: &FakeSmtp, password: &str, to: &[&str]) -> Result<(), Error> {
        let to: Vec<String> = to.iter().map(|s| s.to_string()).collect();
        let auth = Auth::Password(password.into());
        send(&server(f), "a@b.com", &auth, "a@b.com", &to, MESSAGE, Duration::from_secs(5)).await
    }

    #[tokio::test]
    async fn delivers_message_unchanged() {
        let f = FakeSmtp::start("a@b.com", "secret").await.unwrap();
        go(&f, "secret", &["c@d.com", "e@f.com"]).await.unwrap();
        let d = f.deliveries();
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].from, "a@b.com");
        assert_eq!(d[0].to, ["c@d.com", "e@f.com"]);
        // lettre ends DATA with CRLF . CRLF after the message's own CRLF.
        assert_eq!(d[0].data.strip_suffix(b"\r\n"), Some(MESSAGE), "dot-stuffing undone, nothing changed");
        assert!(f.log().iter().any(|l| l == "EHLO [127.0.0.1]"), "{:?}", f.log());
    }

    #[tokio::test]
    async fn classifies_send_failures() {
        let f = FakeSmtp::start("a@b.com", "secret").await.unwrap();
        assert!(matches!(go(&f, "wrong", &["c@d.com"]).await, Err(Error::Auth(_))));
        f.refuse_recipient("nobody@d.com");
        let e = go(&f, "secret", &["c@d.com", "nobody@d.com"]).await.unwrap_err();
        assert!(matches!(&e, Error::Recipient { addr, .. } if addr == "nobody@d.com"), "{e:?}");
        f.reject_data(Some("554 DT:SPM spam"));
        assert!(matches!(go(&f, "secret", &["c@d.com"]).await, Err(Error::NotSent(e)) if e.contains("spam")));
        f.reject_data(Some("451 4.7.1 Greylisted, try again in 5 minutes"));
        assert!(matches!(go(&f, "secret", &["c@d.com"]).await, Err(Error::Later(e)) if e.contains("Greylisted")));
        f.reject_data(None);
        f.hang_up_after_data(true);
        assert!(matches!(go(&f, "secret", &["c@d.com"]).await, Err(Error::Unsure(_))));
        assert!(matches!(go(&f, "secret", &["not an address"]).await, Err(Error::Recipient { .. })));
        assert!(matches!(go(&f, "secret", &[]).await, Err(Error::NotSent(_))));
        assert_eq!(f.deliveries().len(), 1, "only the one that hung up got there");
    }

    #[tokio::test]
    async fn unreachable_server_is_retryable() {
        let s = Server { host: "127.0.0.1".into(), port: 1, security: Security::Plain };
        let auth = Auth::Password("p".into());
        let e = send(&s, "u", &auth, "a@b.com", &["c@d.com".into()], MESSAGE, Duration::from_secs(2)).await;
        assert!(matches!(e, Err(Error::Later(_))), "{e:?}");
    }

    #[tokio::test]
    async fn logs_in_with_oauth_token() {
        // The fake server accepts its password as the token.
        let f = FakeSmtp::start("a@b.com", "token").await.unwrap();
        let send_with = |token: &str| {
            let auth = Auth::Token(token.into());
            let server = server(&f);
            async move {
                send(&server, "a@b.com", &auth, "a@b.com", &["c@d.com".into()], MESSAGE, Duration::from_secs(5)).await
            }
        };
        assert!(matches!(send_with("stale").await, Err(Error::Auth(_))));
        send_with("token").await.unwrap();
        assert_eq!(f.deliveries().len(), 1);
        assert!(f.log().iter().any(|l| l.starts_with("AUTH XOAUTH2 ")), "{:?}", f.log());
    }
}
