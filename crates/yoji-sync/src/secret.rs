//! Account credentials: a password, or OAuth 2 access tokens.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use tokio::io::{AsyncRead, AsyncWrite};
use yoji_imap::Session;

/// Reason an access token is unavailable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenError {
    /// The provider refused. The sign-in was revoked or has expired, and the
    /// user has to sign in again.
    Refused(String),
    /// The provider could not be reached.
    Offline(String),
}

type Fetch = dyn Fn() -> Pin<Box<dyn Future<Output = Result<String, TokenError>> + Send>> + Send + Sync;

/// Source of access tokens. It returns the current token while it is valid,
/// and a new one when it is about to expire.
#[derive(Clone)]
pub struct TokenSource(Arc<Fetch>);

impl TokenSource {
    pub fn new<F, Fut>(f: F) -> TokenSource
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<String, TokenError>> + Send + 'static,
    {
        TokenSource(Arc::new(move || Box::pin(f())))
    }

    pub async fn token(&self) -> Result<String, TokenError> {
        (self.0)().await
    }
}

#[derive(Clone)]
pub enum Secret {
    Password(String),
    OAuth(TokenSource),
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Secret::Password(_) => "Password(..)",
            Secret::OAuth(_) => "OAuth(..)",
        })
    }
}

impl Secret {
    /// Logs `s` in as `user`. Without a token it fails as a login would: with
    /// a refusal when the provider refused, and with a network error when the
    /// provider could not be reached.
    pub async fn log_in<S: AsyncRead + AsyncWrite>(&self, s: &mut Session<S>, user: &str) -> yoji_imap::Result<()> {
        match self {
            Secret::Password(p) => s.login(user, p).await,
            Secret::OAuth(source) => {
                let token = source.token().await.map_err(|e| match e {
                    TokenError::Refused(text) => yoji_imap::Error::No { command: "OAuth".into(), code: None, text },
                    TokenError::Offline(text) => yoji_imap::Error::Io(std::io::Error::other(format!("OAuth: {text}"))),
                })?;
                s.authenticate_xoauth2(user, &token).await
            }
        }
    }

    /// Returns the current SMTP credentials.
    pub async fn smtp(&self) -> Result<yoji_smtp::Auth, yoji_smtp::Error> {
        match self {
            Secret::Password(p) => Ok(yoji_smtp::Auth::Password(p.clone())),
            Secret::OAuth(source) => match source.token().await {
                Ok(token) => Ok(yoji_smtp::Auth::Token(token)),
                Err(TokenError::Refused(e)) => Err(yoji_smtp::Error::Auth(e)),
                Err(TokenError::Offline(e)) => Err(yoji_smtp::Error::Later(format!("OAuth: {e}"))),
            },
        }
    }
}
