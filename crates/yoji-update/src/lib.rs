//! Self-update. Checks a manifest (Tauri's `latest.json`) at a URL set at
//! build time for a newer yoji, downloads the archive for this platform,
//! verifies its minisign signature against the built-in public key, and
//! installs it in place of the running yoji, keeping the old copy beside it.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use semver::Version;
use url::Url;

mod install;
pub mod minisign;

pub use install::{Target, install, pack};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Network(String),
    Status(u16),
    /// A malformed manifest or archive.
    Bad(String),
    /// The manifest has no build for this platform.
    NoBuild(String),
    /// The archive does not match the release key's signature.
    Signature,
    /// The update could not be installed.
    Install(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Network(e) => write!(f, "连不上更新地址：{e}"),
            Error::Status(404) => write!(f, "更新地址上没有东西（404）"),
            Error::Status(s) => write!(f, "更新地址回了 {s}"),
            Error::Bad(e) | Error::Install(e) => f.write_str(e),
            Error::NoBuild(p) => write!(f, "新版本没有这个平台（{p}）的包"),
            Error::Signature => write!(f, "下载的文件签名对不上，可能被改过，没有装"),
        }
    }
}

impl std::error::Error for Error {}

/// The `latest.json` manifest, in the format Tauri writes.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Manifest {
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pub_date: Option<String>,
    pub platforms: BTreeMap<String, Asset>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Asset {
    pub url: String,
    /// The `.sig` file's text, as is or base64-encoded.
    pub signature: String,
}

/// An available yoji version newer than the running one.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Update {
    pub version: String,
    pub current: String,
    pub notes: Option<String>,
    /// Release date (RFC 3339), if the manifest has one.
    pub date: Option<String>,
    #[serde(skip)]
    pub asset: Asset,
}

/// Returns this platform's name as used in the manifest: `darwin-aarch64`,
/// `windows-x86_64`, ….
pub fn platform() -> String {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        os => os,
    };
    format!("{os}-{}", std::env::consts::ARCH)
}

/// Returns the file name of the update archive for a version and platform,
/// which is also the name its signature's trusted comment carries.
pub fn archive_name(version: &str, platform: &str) -> String {
    format!("yoji-{version}-{platform}.tar.gz")
}

/// Returns the `file:` field of a signature's trusted comment.
pub fn signed_file(trusted_comment: &str) -> Option<&str> {
    trusted_comment.split('\t').find_map(|field| field.strip_prefix("file:"))
}

/// Parses a version, accepting a leading `v` (`v0.2.0` gives `0.2.0`).
pub fn version(text: &str) -> Result<Version, Error> {
    let t = text.trim();
    Version::parse(t.strip_prefix('v').unwrap_or(t)).map_err(|_| Error::Bad(format!("看不懂版本号「{t}」")))
}

/// Maximum archive size accepted.
const MOST: u64 = 512 << 20;

fn client() -> Result<reqwest::Client, Error> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| Error::Network(e.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    reqwest::Client::builder()
        .tls_backend_preconfigured(tls)
        .user_agent(concat!("yoji-update/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| Error::Network(e.to_string()))
}

fn network(e: reqwest::Error) -> Error {
    if e.is_timeout() {
        return Error::Network("超时了".into());
    }
    let mut text = e.to_string();
    let mut source = std::error::Error::source(&e);
    while let Some(s) = source {
        text = format!("{text}：{s}");
        source = s.source();
    }
    Error::Network(text)
}

async fn get(url: &Url) -> Result<reqwest::Response, Error> {
    let resp = client()?.get(url.clone()).send().await.map_err(network)?;
    match resp.status().as_u16() {
        200..=299 => Ok(resp),
        s => Err(Error::Status(s)),
    }
}

/// Returns the update `manifest` offers this platform over `current`, or
/// `None` when it is not newer.
pub fn offer(manifest: Manifest, current: &Version, platform: &str) -> Result<Option<Update>, Error> {
    let newest = version(&manifest.version)?;
    if newest <= *current {
        return Ok(None);
    }
    let asset = manifest.platforms.get(platform).cloned().ok_or_else(|| Error::NoBuild(platform.to_owned()))?;
    Ok(Some(Update {
        version: newest.to_string(),
        current: current.to_string(),
        notes: manifest.notes.filter(|n| !n.trim().is_empty()),
        date: manifest.pub_date,
        asset,
    }))
}

/// Checks whether the manifest at `url` has a newer yoji than `current` for
/// this platform.
pub async fn check(url: &Url, current: &Version) -> Result<Option<Update>, Error> {
    let body = get(url).await?.bytes().await.map_err(network)?;
    let manifest: Manifest =
        serde_json::from_slice(&body).map_err(|e| Error::Bad(format!("更新地址上的 latest.json 看不懂：{e}")))?;
    offer(manifest, current, &platform())
}

/// Downloads the update's archive and verifies its signature against
/// `public_key`. `progress` receives the bytes downloaded so far and the
/// total size, when known.
pub async fn fetch(
    update: &Update,
    public_key: &str,
    mut progress: impl FnMut(u64, Option<u64>),
) -> Result<Vec<u8>, Error> {
    let url = Url::parse(&update.asset.url).map_err(|_| Error::Bad(format!("看不懂下载地址：{}", update.asset.url)))?;
    let mut resp = get(&url).await?;
    let total = resp.content_length();
    if total.is_some_and(|t| t > MOST) {
        return Err(Error::Bad("下载的文件大得不对劲，没有下".into()));
    }
    let mut data = Vec::with_capacity(total.unwrap_or(0) as usize);
    while let Some(chunk) = resp.chunk().await.map_err(network)? {
        data.extend_from_slice(&chunk);
        if data.len() as u64 > MOST {
            return Err(Error::Bad("下载的文件大得不对劲，没有下完".into()));
        }
        progress(data.len() as u64, total);
    }
    let comment = minisign::verify(public_key, &data, &update.asset.signature)?;
    // The manifest is not signed, so its version proves nothing. The signed
    // file name does: it stops an older signed archive, or another
    // platform's, from being installed as this version.
    if signed_file(&comment) != Some(archive_name(&update.version, &platform()).as_str()) {
        return Err(Error::Bad(format!("下载的更新包不是 {} 版的，没有装", update.version)));
    }
    Ok(data)
}

#[cfg(test)]
mod tests;
