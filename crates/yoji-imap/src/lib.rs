//! IMAP client for yoji.
//!
//! It is written for the sync engine instead of using async-imap. A
//! response line that cannot be parsed is kept as [`Untagged::Unparsed`] and
//! logged instead of ending the session. Nothing here can panic on server
//! text (imap-proto#210). Quirks of the supported servers (163's missing
//! UIDNEXT, Gmail's X-GM attributes) are handled where they show up.

mod fetch;
pub mod mutf7;
mod response;
mod session;
mod structure;
mod value;

use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_rustls::{TlsConnector, client::TlsStream, rustls};

pub use fetch::{Fetch, parse_internal_date};
pub use response::{Code, ListEntry, Status, Untagged, expand_set};
pub use session::{CopyUid, MailboxStatus, SearchPart, Selected, Session, uid_sets};
pub use structure::BodyStructure;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("network: {0}")]
    Io(#[from] std::io::Error),
    #[error("the server stopped answering")]
    Timeout,
    #[error("TLS: {0}")]
    Tls(String),
    #[error("the server closed the connection")]
    Closed,
    #[error("the server closed the connection: {0}")]
    Bye(String),
    #[error("{command} refused: {text}")]
    No { command: String, code: Option<Code>, text: String },
    #[error("{command} rejected as malformed: {text}")]
    Bad { command: String, text: String },
    #[error("protocol: {0}")]
    Protocol(String),
}

impl Error {
    /// Returns whether the connection is unusable. Any other error is a
    /// server response on a connection that still works.
    pub fn is_connection_lost(&self) -> bool {
        matches!(
            self,
            Error::Io(_) | Error::Timeout | Error::Closed | Error::Bye(_) | Error::Protocol(_) | Error::Tls(_)
        )
    }

    /// Returns whether the operation is worth retrying later on a new
    /// connection. A NO is the server's answer and usually final, except for
    /// response codes that mean "not now".
    pub fn is_transient(&self) -> bool {
        match self {
            Error::Io(_) | Error::Timeout | Error::Closed | Error::Bye(_) | Error::Protocol(_) | Error::Tls(_) => true,
            Error::No { code: Some(Code::Other(c)), .. } => {
                let c = c.to_ascii_uppercase();
                ["UNAVAILABLE", "INUSE", "LIMIT", "SERVERBUG", "OVERQUOTA"].iter().any(|k| c.starts_with(k))
            }
            Error::No { .. } | Error::Bad { .. } => false,
        }
    }

    /// Returns whether the server refused because a limit or quota would be
    /// exceeded (RFC 5530 LIMIT and OVERQUOTA). Repeating the same command
    /// fails the same way until the user changes something, such as freeing
    /// space.
    pub fn is_over_limit(&self) -> bool {
        match self {
            Error::No { code: Some(Code::Other(c)), .. } => {
                let c = c.to_ascii_uppercase();
                c.starts_with("LIMIT") || c.starts_with("OVERQUOTA")
            }
            _ => false,
        }
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Connects with implicit TLS (port 993), checking the certificate against
/// the Mozilla root store.
pub async fn connect_tls(host: &str, port: u16, timeout: Duration) -> Result<Session<TlsStream<TcpStream>>> {
    Session::start(tls_stream(host, port, timeout).await?, timeout).await
}

/// Connects in plain text and switches to TLS with STARTTLS before anything
/// else (Proton Bridge on 127.0.0.1:1143). A server that does not offer
/// STARTTLS is never used in plain text.
pub async fn connect_starttls(host: &str, port: u16, timeout: Duration) -> Result<Session<TlsStream<TcpStream>>> {
    Session::after_starttls(starttls_stream(host, port, timeout).await?, timeout).await
}

/// Opens the TLS stream that [`connect_starttls`] uses, for callers that
/// wrap it. [`Session::after_starttls`] continues from there.
pub async fn starttls_stream(host: &str, port: u16, timeout: Duration) -> Result<TlsStream<TcpStream>> {
    Session::start(tcp(host, port, timeout).await?, timeout).await?.into_tls(host).await
}

/// Opens the TLS stream that [`connect_tls`] uses, for callers that wrap it.
pub async fn tls_stream(host: &str, port: u16, timeout: Duration) -> Result<TlsStream<TcpStream>> {
    handshake(tcp(host, port, timeout).await?, host, timeout).await
}

async fn tcp(host: &str, port: u16, timeout: Duration) -> Result<TcpStream> {
    tokio::time::timeout(timeout, TcpStream::connect((host, port)))
        .await
        .map_err(|_| Error::Timeout)?
        .map_err(Error::Io)
}

/// Returns whether `host` is the local machine, where Proton Bridge serves
/// IMAP and SMTP with a self-signed certificate.
pub fn is_loopback(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host.trim_matches(['[', ']']).parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Performs the TLS handshake over `stream`. The certificate is checked
/// against the Mozilla roots, except on the loopback interface. There the
/// connection never leaves the machine, so checking a self-signed
/// certificate would add no protection.
pub(crate) async fn handshake<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    host: &str,
    timeout: Duration,
) -> Result<TlsStream<S>> {
    let config = if is_loopback(host) {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        rustls::ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .map_err(|e| Error::Tls(e.to_string()))?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Loopback(provider)))
            .with_no_client_auth()
    } else {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        rustls::ClientConfig::builder().with_root_certificates(roots).with_no_client_auth()
    };
    let name = rustls::pki_types::ServerName::try_from(host.trim_matches(['[', ']']).to_owned())
        .map_err(|e| Error::Tls(e.to_string()))?;
    tokio::time::timeout(timeout, TlsConnector::from(Arc::new(config)).connect(name, stream))
        .await
        .map_err(|_| Error::Timeout)?
        .map_err(|e| Error::Tls(e.to_string()))
}

/// Certificate verifier that accepts any certificate but still checks that
/// the server holds its key.
#[derive(Debug)]
struct Loopback(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for Loopback {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> std::result::Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// Connects over plain TCP, for the fake server in tests.
pub async fn connect_plain(addr: std::net::SocketAddr, timeout: Duration) -> Result<Session<TcpStream>> {
    let tcp = tokio::time::timeout(timeout, TcpStream::connect(addr)).await.map_err(|_| Error::Timeout)??;
    Session::start(tcp, timeout).await
}

#[cfg(test)]
mod tests;
