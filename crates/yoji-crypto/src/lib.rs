//! Signed and encrypted mail: OpenPGP (PGP/MIME per RFC 3156, and inline
//! PGP) and S/MIME (RFC 8551).
//!
//! For incoming mail, [`open`] splits a message where its signature or
//! encryption begins, verifies or decrypts it, and returns the message to
//! display: the sender's headers over the inner content. The decrypted
//! message is never stored. For outgoing mail, [`seal`] wraps a message's
//! body in a signature, an encryption, or both.

pub mod entity;
pub mod openpgp;
pub mod smime;

use pgp::composed::{SignedPublicKey, SignedSecretKey};

/// Signature and encryption scheme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scheme {
    Pgp,
    Smime,
}

impl Scheme {
    pub fn parse(s: &str) -> Option<Scheme> {
        match s {
            "pgp" => Some(Scheme::Pgp),
            "smime" => Some(Scheme::Smime),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Scheme::Pgp => "pgp",
            Scheme::Smime => "smime",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SignState {
    /// Made by the named key over the displayed content. For S/MIME, the
    /// system also trusts the signing certificate.
    Good,
    /// S/MIME only. The signature is valid, but the system does not trust
    /// its certificate (self-signed, expired, or from an unknown authority).
    Untrusted,
    /// The signing key is available and the signature does not match. The
    /// message was altered in transit, or it was not signed by that key.
    Bad,
    /// OpenPGP only. The signing key is not available.
    Unknown,
    /// The signature could not be verified.
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Signature {
    pub state: SignState,
    /// The name on the key, or the certificate's subject.
    pub signer: Option<String>,
    /// The addresses on the key or certificate, lowercase.
    pub addrs: Vec<String>,
    /// The key's fingerprint, the issuer's key ID when the key is not
    /// available, or the certificate's SHA-256.
    pub key: Option<String>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Security {
    pub scheme: Scheme,
    /// Whether the message arrived encrypted.
    pub encrypted: bool,
    /// Why the message could not be decrypted locally.
    pub locked: Option<String>,
    pub signature: Option<Signature>,
    /// The inner subject, when it differs from the outer one (Thunderbird
    /// hides it as "...").
    pub subject: Option<String>,
    /// Inline PGP with text around the signed or encrypted block. That text
    /// is not covered by the signature or encryption.
    pub partial: bool,
}

/// An opened message.
#[derive(Debug, Clone, Default)]
pub struct Opened {
    /// The message to display, when it differs from the input.
    pub raw: Option<Vec<u8>>,
    pub security: Option<Security>,
    /// The certificate (DER) that came with an S/MIME signature, used to
    /// encrypt to the signer later.
    pub cert: Option<Vec<u8>>,
}

/// A recipient's certificate, used for encryption.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cert {
    pub addrs: Vec<String>,
    pub der: Vec<u8>,
}

/// Keys used to open and seal messages.
#[derive(Debug, Clone, Default)]
pub struct Keyring {
    public: Vec<SignedPublicKey>,
    secret: Vec<SignedSecretKey>,
    passphrase: String,
    certs: Vec<Cert>,
}

impl Keyring {
    /// Creates a keyring. `public` holds every OpenPGP public key in binary
    /// form, including the user's own. `secret` holds the user's secret
    /// keys, locked with `passphrase`. Keys that fail to parse are skipped.
    pub fn new(public: &[Vec<u8>], secret: &[Vec<u8>], passphrase: Option<&str>, certs: Vec<Cert>) -> Keyring {
        Keyring {
            public: public.iter().filter_map(|k| openpgp::parse_public(k)).collect(),
            secret: secret.iter().filter_map(|k| openpgp::parse_secret(k)).collect(),
            passphrase: passphrase.unwrap_or_default().to_owned(),
            certs,
        }
    }

    fn public_for(&self, addr: &str) -> Option<&SignedPublicKey> {
        let addr = addr.to_lowercase();
        // Pick the newest key that can encrypt and is neither revoked nor
        // expired.
        self.public
            .iter()
            .map(|k| (k, openpgp_info(k)))
            .filter(|(_, i)| i.addrs.contains(&addr) && i.can_encrypt && !i.revoked)
            .filter(|(_, i)| i.expires.is_none_or(|e| e > now()))
            .max_by_key(|(_, i)| i.created)
            .map(|(k, _)| k)
    }

    fn secret_for(&self, addr: &str) -> Option<&SignedSecretKey> {
        let addr = addr.to_lowercase();
        self.secret.iter().find(|k| openpgp_info(&k.to_public_key()).addrs.contains(&addr))
    }

    fn cert_for(&self, addr: &str) -> Option<&Cert> {
        self.certs.iter().rev().find(|c| c.addrs.iter().any(|a| a.eq_ignore_ascii_case(addr)))
    }

    /// Returns whether a message from `from` can be signed, and which
    /// recipients in `to` it cannot be encrypted to because their key is
    /// missing.
    pub fn readiness(&self, scheme: Scheme, from: &str, to: &[String]) -> (bool, Vec<String>) {
        match scheme {
            Scheme::Pgp => {
                (self.secret_for(from).is_some(), to.iter().filter(|a| self.public_for(a).is_none()).cloned().collect())
            }
            Scheme::Smime => {
                let mine = smime::own_cert(from).is_some();
                (mine, to.iter().filter(|a| self.cert_for(a).is_none()).cloned().collect())
            }
        }
    }

    /// Returns the scheme `from` has a key for, preferring OpenPGP.
    pub fn scheme_for(&self, from: &str) -> Option<Scheme> {
        if self.secret_for(from).is_some() {
            Some(Scheme::Pgp)
        } else if smime::AVAILABLE && smime::own_cert(from).is_some() {
            Some(Scheme::Smime)
        } else {
            None
        }
    }
}

fn openpgp_info(k: &SignedPublicKey) -> openpgp::KeyInfo {
    openpgp::info_of(k, false)
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// One signature or encryption layer removed from a message.
struct Step {
    scheme: Scheme,
    encrypted: bool,
    locked: Option<String>,
    signature: Option<Signature>,
    entity: Option<Vec<u8>>,
    cert: Option<Vec<u8>>,
    partial: bool,
}

impl Step {
    fn new(scheme: Scheme) -> Step {
        Step { scheme, encrypted: false, locked: None, signature: None, entity: None, cert: None, partial: false }
    }
}

/// Returns whether the message may be signed or encrypted, that is,
/// whether it is worth passing to [`open`].
pub fn sealed(raw: &[u8]) -> bool {
    let (head, body) = entity::split(raw);
    match entity::content_type(head).mime.as_str() {
        "multipart/signed" | "multipart/encrypted" | "application/pkcs7-mime" | "application/x-pkcs7-mime" => true,
        "text/plain" => body.windows(15).any(|w| w == b"-----BEGIN PGP "),
        _ => false,
    }
}

/// Returns the message to display, along with the state of its signature
/// and encryption.
pub fn open(raw: &[u8], keys: &Keyring) -> Opened {
    let mut out = Opened::default();
    let mut current = raw.to_vec();
    // Layers can nest (encrypted with a signature inside), but only a few
    // deep.
    for round in 0..4 {
        let (head, body) = entity::split(&current);
        let ct = entity::content_type(head);
        let step = match ct.mime.as_str() {
            "multipart/encrypted" if ct.param_lower("protocol") == "application/pgp-encrypted" => {
                pgp_encrypted(body, &ct, keys)
            }
            "multipart/signed" => match ct.param_lower("protocol").as_str() {
                "application/pgp-signature" => pgp_signed(body, &ct, keys),
                "application/pkcs7-signature" | "application/x-pkcs7-signature" => smime_signed(body, &ct),
                _ => None,
            },
            "application/pkcs7-mime" | "application/x-pkcs7-mime" => smime_opaque(head, body),
            "text/plain" if round == 0 => inline(&current, keys),
            _ => None,
        };
        let Some(step) = step else { break };
        let sec = out.security.get_or_insert(Security {
            scheme: step.scheme,
            encrypted: false,
            locked: None,
            signature: None,
            subject: None,
            partial: false,
        });
        sec.encrypted |= step.encrypted;
        sec.partial |= step.partial;
        if sec.locked.is_none() {
            sec.locked = step.locked;
        }
        if sec.signature.is_none() {
            sec.signature = step.signature;
        }
        out.cert = out.cert.take().or(step.cert);
        match step.entity {
            Some(e) => current = entity::rebody(&current, &e),
            None => break,
        }
    }
    if out.security.is_some() && current != raw {
        let subject = |r: &[u8]| yoji_mime::parse_headers(r, None).and_then(|h| h.subject);
        let inside = subject(&current);
        if let Some(sec) = out.security.as_mut()
            && inside.is_some()
            && inside != subject(raw)
        {
            sec.subject = inside;
        }
        out.raw = Some(current);
    }
    out
}

fn pgp_encrypted(body: &[u8], ct: &entity::ContentType, keys: &Keyring) -> Option<Step> {
    let parts = entity::parts(body, ct.param("boundary")?);
    let (head, data) = entity::split(parts.get(1)?);
    let data = entity::decoded(head, data);
    let mut step = Step::new(Scheme::Pgp);
    step.encrypted = true;
    match openpgp::decrypt(&data, &keys.secret, &keys.passphrase, &keys.public) {
        Ok((plain, signature)) => {
            step.entity = Some(plain);
            step.signature = signature;
        }
        Err(openpgp::Locked::NoKey) => step.locked = Some("这台电脑上没有能解开它的私钥".into()),
        Err(openpgp::Locked::Failed(e)) => step.locked = Some(format!("解密失败：{e}")),
    }
    Some(step)
}

fn pgp_signed(body: &[u8], ct: &entity::ContentType, keys: &Keyring) -> Option<Step> {
    let parts = entity::parts(body, ct.param("boundary")?);
    let (signed, sig) = (parts.first()?, parts.get(1)?);
    let (head, data) = entity::split(sig);
    let mut step = Step::new(Scheme::Pgp);
    step.signature = Some(openpgp::verify_detached(&entity::crlf(signed), &entity::decoded(head, data), &keys.public));
    step.entity = Some(signed.to_vec());
    Some(step)
}

fn smime_signed(body: &[u8], ct: &entity::ContentType) -> Option<Step> {
    let parts = entity::parts(body, ct.param("boundary")?);
    let (signed, sig) = (parts.first()?, parts.get(1)?);
    let (head, data) = entity::split(sig);
    let (signature, cert) = smime::verify_detached(&entity::crlf(signed), &entity::decoded(head, data));
    let mut step = Step::new(Scheme::Smime);
    step.signature = Some(signature);
    step.cert = cert;
    step.entity = Some(signed.to_vec());
    Some(step)
}

fn smime_opaque(head: &[u8], body: &[u8]) -> Option<Step> {
    let ct = entity::content_type(head);
    let kind = ct.param_lower("smime-type");
    let mut step = Step::new(Scheme::Smime);
    // Older clients omit smime-type. In that case, go by what the content
    // turns out to be.
    step.encrypted = kind == "enveloped-data" || kind == "authenveloped-data";
    if kind == "certs-only" || kind == "compressed-data" {
        return None;
    }
    match smime::open(&entity::decoded(head, body)) {
        Ok(o) => {
            step.encrypted |= o.encrypted;
            step.signature = o.signature;
            step.cert = o.cert;
            step.entity = Some(o.content);
        }
        Err(e) => {
            step.encrypted = kind != "signed-data";
            step.locked = Some(e);
        }
    }
    Some(step)
}

const SIGNED_BEGIN: &str = "-----BEGIN PGP SIGNED MESSAGE-----";
const SIGNED_END: &str = "-----END PGP SIGNATURE-----";
const MESSAGE_BEGIN: &str = "-----BEGIN PGP MESSAGE-----";
const MESSAGE_END: &str = "-----END PGP MESSAGE-----";

/// Handles inline PGP: a text message containing a signed or encrypted
/// block.
fn inline(raw: &[u8], keys: &Keyring) -> Option<Step> {
    let mark = b"-----BEGIN PGP ";
    if !raw.windows(mark.len()).any(|w| w == mark) {
        return None;
    }
    let message = std::panic::catch_unwind(|| mail_parser::MessageParser::default().parse(raw)).ok().flatten()?;
    if message.parts.len() != 1 {
        return None;
    }
    let text = message.body_text(0)?.replace("\r\n", "\n");
    let block = |begin: &str, end: &str| {
        let start = text.find(begin)?;
        let stop = start + text[start..].find(end)? + end.len();
        Some((start, stop))
    };
    let mut step = Step::new(Scheme::Pgp);
    let (start, stop, inner) = if let Some((start, stop)) = block(SIGNED_BEGIN, SIGNED_END) {
        match openpgp::verify_cleartext(&text[start..stop], &keys.public) {
            Ok((signed, signature)) => {
                step.signature = Some(signature);
                (start, stop, signed)
            }
            Err(e) => {
                step.signature =
                    Some(Signature { state: SignState::Error, signer: None, addrs: vec![], key: None, note: Some(e) });
                return Some(step);
            }
        }
    } else if let Some((start, stop)) = block(MESSAGE_BEGIN, MESSAGE_END) {
        step.encrypted = true;
        match openpgp::decrypt(&text.as_bytes()[start..stop], &keys.secret, &keys.passphrase, &keys.public) {
            Ok((plain, signature)) => {
                step.signature = signature;
                let plain = match String::from_utf8(plain) {
                    Ok(s) => s,
                    Err(e) => yoji_mime::charset::decode_unlabeled(e.as_bytes(), None, Some(b"cn")),
                };
                (start, stop, plain)
            }
            Err(openpgp::Locked::NoKey) => {
                step.locked = Some("这台电脑上没有能解开它的私钥".into());
                return Some(step);
            }
            Err(openpgp::Locked::Failed(e)) => {
                step.locked = Some(format!("解密失败：{e}"));
                return Some(step);
            }
        }
    } else {
        return None;
    };
    let (before, after) = (&text[..start], &text[stop..]);
    step.partial = !before.trim().is_empty() || !after.trim().is_empty();
    let whole = format!("{before}{}{after}", inner.trim_end_matches('\n'));
    step.entity = Some(entity::text_entity(&whole));
    Some(step)
}

/// Signing and encryption to apply to an outgoing message.
#[derive(Debug, Clone)]
pub struct Plan<'a> {
    pub scheme: Scheme,
    pub sign: bool,
    pub encrypt: bool,
    /// The sending address.
    pub from: &'a str,
    /// All recipients, including Bcc.
    pub to: &'a [String],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SealError {
    /// The user has no key for the sending address.
    NoOwnKey(String),
    /// Recipients without a key to encrypt to.
    NoKeys(Vec<String>),
    Failed(String),
}

impl std::fmt::Display for SealError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SealError::NoOwnKey(a) => write!(f, "没有 {a} 自己的密钥，签不了名也加不了密"),
            SealError::NoKeys(a) => write!(f, "没有这些收件人的公钥，没法加密：{}", a.join("、")),
            SealError::Failed(e) => f.write_str(e),
        }
    }
}

/// Builds the message from `head` (its header fields, except Content-Type)
/// and `body` (the MIME entity, from its Content-Type on), with the body
/// signed, encrypted, or both. An encrypted message is also encrypted to the
/// sender, so the copy in the Sent folder stays readable.
pub fn seal(head: &[u8], body: &[u8], plan: &Plan<'_>, keys: &Keyring) -> Result<Vec<u8>, SealError> {
    let body = entity::crlf(body);
    let sealed = match plan.scheme {
        Scheme::Pgp => seal_pgp(&body, plan, keys)?,
        Scheme::Smime => seal_smime(&body, plan, keys)?,
    };
    let mut out = head.to_vec();
    out.extend_from_slice(&sealed);
    Ok(out)
}

fn missing(to: &[String], has: impl Fn(&str) -> bool) -> Result<(), SealError> {
    let missing: Vec<String> = to.iter().filter(|a| !has(a)).cloned().collect();
    if missing.is_empty() { Ok(()) } else { Err(SealError::NoKeys(missing)) }
}

fn seal_pgp(body: &[u8], plan: &Plan<'_>, keys: &Keyring) -> Result<Vec<u8>, SealError> {
    let secret = keys.secret_for(plan.from).ok_or_else(|| SealError::NoOwnKey(plan.from.to_owned()))?;
    let b = entity::boundary();
    if !plan.encrypt {
        let sig = openpgp::sign_detached(body, secret, &keys.passphrase).map_err(SealError::Failed)?;
        let mut out = format!(
            "Content-Type: multipart/signed; micalg={};\r\n protocol=\"application/pgp-signature\";\r\n boundary=\"{b}\"\r\n\r\n\
             This is an OpenPGP/MIME signed message (RFC 4880 and 3156)\r\n--{b}\r\n",
            openpgp::MICALG
        )
        .into_bytes();
        out.extend_from_slice(body);
        out.extend_from_slice(
            format!(
                "\r\n--{b}\r\nContent-Type: application/pgp-signature; name=\"signature.asc\"\r\n\
                 Content-Description: OpenPGP digital signature\r\n\
                 Content-Disposition: attachment; filename=\"signature.asc\"\r\n\r\n{}\r\n--{b}--\r\n",
                String::from_utf8_lossy(&entity::crlf(sig.trim_end().as_bytes()))
            )
            .as_bytes(),
        );
        return Ok(out);
    }
    missing(plan.to, |a| keys.public_for(a).is_some())?;
    let own = secret.to_public_key();
    let mut to: Vec<&SignedPublicKey> = plan.to.iter().filter_map(|a| keys.public_for(a)).collect();
    to.push(&own);
    let signer = plan.sign.then_some((secret, keys.passphrase.as_str()));
    let armored = openpgp::encrypt(body, &to, signer).map_err(SealError::Failed)?;
    let armored = String::from_utf8_lossy(&entity::crlf(armored.trim_end().as_bytes())).into_owned();
    Ok(format!(
        "Content-Type: multipart/encrypted;\r\n protocol=\"application/pgp-encrypted\";\r\n boundary=\"{b}\"\r\n\r\n\
         This is an OpenPGP/MIME encrypted message (RFC 4880 and 3156)\r\n\
         --{b}\r\nContent-Type: application/pgp-encrypted\r\nContent-Description: PGP/MIME version identification\r\n\r\n\
         Version: 1\r\n\r\n\
         --{b}\r\nContent-Type: application/octet-stream; name=\"encrypted.asc\"\r\n\
         Content-Description: OpenPGP encrypted message\r\n\
         Content-Disposition: inline; filename=\"encrypted.asc\"\r\n\r\n{armored}\r\n--{b}--\r\n"
    )
    .into_bytes())
}

fn seal_smime(body: &[u8], plan: &Plan<'_>, keys: &Keyring) -> Result<Vec<u8>, SealError> {
    let own = smime::own_cert(plan.from).ok_or_else(|| SealError::NoOwnKey(plan.from.to_owned()))?;
    let signed = if plan.sign {
        let der = smime::sign_detached(body, plan.from).map_err(SealError::Failed)?;
        let b = entity::boundary();
        let mut out = format!(
            "Content-Type: multipart/signed; protocol=\"application/pkcs7-signature\";\r\n micalg=sha-256;\r\n boundary=\"{b}\"\r\n\r\n\
             This is an S/MIME signed message\r\n--{b}\r\n"
        )
        .into_bytes();
        out.extend_from_slice(body);
        out.extend_from_slice(
            format!(
                "\r\n--{b}\r\nContent-Type: application/pkcs7-signature; name=\"smime.p7s\"\r\n\
                 Content-Transfer-Encoding: base64\r\n\
                 Content-Disposition: attachment; filename=\"smime.p7s\"\r\n\
                 Content-Description: S/MIME Cryptographic Signature\r\n\r\n"
            )
            .as_bytes(),
        );
        out.extend_from_slice(&entity::base64_lines(&der));
        out.extend_from_slice(format!("\r\n--{b}--\r\n").as_bytes());
        out
    } else {
        body.to_vec()
    };
    if !plan.encrypt {
        return Ok(signed);
    }
    missing(plan.to, |a| keys.cert_for(a).is_some())?;
    let mut certs: Vec<Vec<u8>> = plan.to.iter().filter_map(|a| keys.cert_for(a)).map(|c| c.der.clone()).collect();
    certs.push(own);
    let der = smime::encrypt(&signed, &certs).map_err(SealError::Failed)?;
    let mut out = b"Content-Type: application/pkcs7-mime; smime-type=enveloped-data;\r\n name=\"smime.p7m\"\r\n\
Content-Transfer-Encoding: base64\r\n\
Content-Disposition: attachment; filename=\"smime.p7m\"\r\n\
Content-Description: S/MIME Encrypted Message\r\n\r\n"
        .to_vec();
    out.extend_from_slice(&entity::base64_lines(&der));
    Ok(out)
}

#[cfg(test)]
mod tests;
