//! OpenPGP via rPGP: reading and generating keys, and signing, encrypting,
//! verifying and decrypting messages.

use pgp::composed::{
    ArmorOptions, CleartextSignedMessage, DecryptionOptions, Deserializable, DetachedSignature, EncryptionCaps,
    KeyType, Message, MessageBuilder, PublicOrSecret, SecretKeyParamsBuilder, SignedPublicKey, SignedSecretKey,
    SubkeyParamsBuilder, TheRing,
};
use pgp::crypto::ecc_curve::ECCCurve;
use pgp::crypto::hash::HashAlgorithm;
use pgp::crypto::sym::SymmetricKeyAlgorithm;
use pgp::packet::Signature as Sig;
use pgp::ser::Serialize as _;
use pgp::types::{KeyDetails, KeyId, Password, SigningKey};

use crate::{SignState, Signature};

/// Hash algorithm used for signatures, and its `micalg` name.
const HASH: HashAlgorithm = HashAlgorithm::Sha256;
pub const MICALG: &str = "pgp-sha256";

/// Key details shown in the key list.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct KeyInfo {
    /// Uppercase hex.
    pub fingerprint: String,
    pub user_ids: Vec<String>,
    /// Addresses from the user IDs, in lowercase.
    pub addrs: Vec<String>,
    pub created: i64,
    pub expires: Option<i64>,
    pub revoked: bool,
    pub can_encrypt: bool,
    pub can_sign: bool,
    pub secret: bool,
}

/// A parsed key: its public part, and its secret part if it came with one.
#[derive(Debug, Clone)]
pub struct Key {
    pub info: KeyInfo,
    public: SignedPublicKey,
    secret: Option<SignedSecretKey>,
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// Returns the address in a user ID, either `Name <addr>` or a bare address.
fn addr_of(uid: &str) -> Option<String> {
    let inner = match (uid.rfind('<'), uid.rfind('>')) {
        (Some(a), Some(b)) if a < b => &uid[a + 1..b],
        _ => uid,
    };
    let inner = inner.trim();
    (inner.contains('@') && !inner.contains(' ')).then(|| inner.to_lowercase())
}

/// Returns the name in a `Name <addr>` user ID.
fn name_of(uid: &str) -> Option<String> {
    let name = uid.split('<').next()?.trim().trim_matches('"').trim();
    (!name.is_empty() && !name.contains('@')).then(|| name.to_owned())
}

fn fingerprint_of(key: &impl KeyDetails) -> String {
    format!("{:X}", key.fingerprint())
}

/// Returns whether a binding or self-signature allows the bound key to do
/// `what` and has not expired.
fn flags_allow(sigs: &[Sig], created: i64, what: fn(&pgp::packet::KeyFlags) -> bool) -> bool {
    let Some(sig) = sigs.iter().max_by_key(|s| s.created().map(|t| t.as_secs())) else { return false };
    let expired =
        sig.key_expiration_time().is_some_and(|d| d.as_secs() > 0 && created + i64::from(d.as_secs()) < now());
    what(&sig.key_flags()) && !expired
}

fn encrypts(f: &pgp::packet::KeyFlags) -> bool {
    f.encrypt_comms() || f.encrypt_storage()
}

fn signs(f: &pgp::packet::KeyFlags) -> bool {
    f.sign()
}

pub(crate) fn info_of(public: &SignedPublicKey, secret: bool) -> KeyInfo {
    let created = i64::from(public.primary_key.created_at().as_secs());
    let user_ids: Vec<String> = public.details.users.iter().filter_map(|u| u.id.as_str().map(str::to_owned)).collect();
    let mut addrs: Vec<String> = user_ids.iter().filter_map(|u| addr_of(u)).collect();
    addrs.dedup();
    let self_sigs: Vec<Sig> = public.details.users.iter().flat_map(|u| u.signatures.iter().cloned()).collect();
    let expires = self_sigs
        .iter()
        .max_by_key(|s| s.created().map(|t| t.as_secs()))
        .and_then(|s| s.key_expiration_time())
        .filter(|d| d.as_secs() > 0)
        .map(|d| created + i64::from(d.as_secs()));
    let sub = |what: fn(&pgp::packet::KeyFlags) -> bool| {
        public.public_subkeys.iter().any(|k| flags_allow(&k.signatures, i64::from(k.key.created_at().as_secs()), what))
    };
    KeyInfo {
        fingerprint: fingerprint_of(&public.primary_key),
        user_ids,
        addrs,
        created,
        expires,
        revoked: !public.details.revocation_signatures.is_empty(),
        can_encrypt: sub(encrypts) || flags_allow(&self_sigs, created, encrypts),
        can_sign: sub(signs) || flags_allow(&self_sigs, created, signs),
        secret,
    }
}

impl Key {
    fn public(public: SignedPublicKey) -> Key {
        Key { info: info_of(&public, false), public, secret: None }
    }

    fn secret(secret: SignedSecretKey) -> Key {
        let public = secret.to_public_key();
        Key { info: info_of(&public, true), public, secret: Some(secret) }
    }

    /// Returns the transferable public key in binary form.
    pub fn public_bytes(&self) -> Vec<u8> {
        self.public.to_bytes().unwrap_or_default()
    }

    /// Returns the transferable secret key in binary form, with its
    /// passphrase protection as it is.
    pub fn secret_bytes(&self) -> Option<Vec<u8>> {
        self.secret.as_ref().and_then(|s| s.to_bytes().ok())
    }

    /// Returns whether the secret parts are locked with a passphrase.
    pub fn locked(&self) -> bool {
        self.secret.as_ref().is_some_and(|s| {
            s.primary_key.secret_params().is_encrypted()
                || s.secret_subkeys.iter().any(|k| k.key.secret_params().is_encrypted())
        })
    }

    /// Changes the passphrase of the secret parts from `old` (empty when
    /// they were not locked) to `new`. Fails when `old` is wrong.
    pub fn relock(&mut self, old: &str, new: &str) -> Result<(), String> {
        let Some(secret) = self.secret.as_mut() else { return Ok(()) };
        let wrong = |_| "口令不对".to_owned();
        let (old, new) = (Password::from(old), Password::from(new));
        let mut rng = rand::thread_rng();
        if secret.primary_key.secret_params().is_encrypted() {
            secret.primary_key.remove_password(&old).map_err(wrong)?;
        }
        for sub in &mut secret.secret_subkeys {
            if sub.key.secret_params().is_encrypted() {
                sub.key.remove_password(&old).map_err(wrong)?;
            }
        }
        secret.primary_key.set_password(&mut rng, &new).map_err(|e| e.to_string())?;
        for sub in &mut secret.secret_subkeys {
            sub.key.set_password(&mut rng, &new).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

/// Parses the keys in a file or pasted text: armored or binary, public or
/// secret, one or many.
pub fn read(data: &[u8]) -> Result<Vec<Key>, String> {
    let (keys, _) = PublicOrSecret::from_reader_many(data).map_err(|e| format!("读不出密钥：{e}"))?;
    let mut out = Vec::new();
    for key in keys {
        match key.map_err(|e| format!("读不出密钥：{e}"))? {
            PublicOrSecret::Public(k) => {
                k.verify_bindings().map_err(|e| format!("密钥的自签名不对：{e}"))?;
                out.push(Key::public(k));
            }
            PublicOrSecret::Secret(k) => {
                k.verify_bindings().map_err(|e| format!("密钥的自签名不对：{e}"))?;
                out.push(Key::secret(k));
            }
        }
    }
    if out.is_empty() {
        return Err("里面没有密钥".into());
    }
    Ok(out)
}

/// Generates a new key for `addr`, locked with `passphrase`. It uses Ed25519
/// for signing and Curve25519 for encryption, which GnuPG 2.2 and
/// Thunderbird can read.
pub fn generate(name: Option<&str>, addr: &str, passphrase: &str) -> Result<Key, String> {
    let uid = match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => format!("{n} <{addr}>"),
        None => format!("<{addr}>"),
    };
    let encrypt = SubkeyParamsBuilder::default()
        .key_type(KeyType::ECDH(ECCCurve::Curve25519Legacy))
        .can_sign(false)
        .can_encrypt(EncryptionCaps::All)
        .can_authenticate(false)
        .build()
        .map_err(|e| e.to_string())?;
    let params = SecretKeyParamsBuilder::default()
        .key_type(KeyType::Ed25519Legacy)
        .can_certify(true)
        .can_sign(true)
        .can_encrypt(EncryptionCaps::None)
        .primary_user_id(uid)
        .subkeys(vec![encrypt])
        .build()
        .map_err(|e| e.to_string())?;
    let secret = params.generate(rand::thread_rng()).map_err(|e| e.to_string())?;
    let mut key = Key::secret(secret);
    key.relock("", passphrase)?;
    Ok(key)
}

/// Returns a public key armored, for sharing as a file.
pub fn armored(public: &[u8]) -> Result<String, String> {
    let (key, _) = SignedPublicKey::from_reader_single(public).map_err(|e| e.to_string())?;
    key.to_armored_string(ArmorOptions::default()).map_err(|e| e.to_string())
}

/// Parses the keys a [`crate::Keyring`] uses.
pub(crate) fn parse_public(data: &[u8]) -> Option<SignedPublicKey> {
    SignedPublicKey::from_reader_single(data).ok().map(|(k, _)| k)
}

pub(crate) fn parse_secret(data: &[u8]) -> Option<SignedSecretKey> {
    SignedSecretKey::from_reader_single(data).ok().map(|(k, _)| k)
}

/// Parses an Autocrypt header (autocrypt.org Level 1) and returns its
/// address and the key in binary form.
pub fn autocrypt(value: &[u8]) -> Option<(String, Vec<u8>)> {
    use base64::Engine;
    let value: Vec<u8> = value.iter().copied().filter(|&b| b != b'\r' && b != b'\n').collect();
    let value = String::from_utf8(value).ok()?;
    let mut addr = None;
    let mut keydata = None;
    for attr in value.split(';') {
        let (k, v) = attr.split_once('=')?;
        match k.trim() {
            "addr" => addr = Some(v.trim().to_lowercase()),
            "keydata" => keydata = Some(v.chars().filter(|c| !c.is_whitespace()).collect::<String>()),
            "prefer-encrypt" => {}
            // An unknown critical attribute means the header must be ignored.
            other if !other.starts_with('_') => return None,
            _ => {}
        }
    }
    let key = base64::engine::general_purpose::STANDARD.decode(keydata?).ok()?;
    Some((addr?, key))
}

/// Builds a folded Autocrypt header that publishes `public` for `addr`.
pub fn autocrypt_header(addr: &str, public: &[u8]) -> String {
    use base64::Engine;
    let data = base64::engine::general_purpose::STANDARD.encode(public);
    let mut out = format!("Autocrypt: addr={addr}; keydata=");
    for (i, chunk) in data.as_bytes().chunks(72).enumerate() {
        if i > 0 || out.len() + chunk.len() > 76 {
            out.push_str("\r\n ");
        }
        out.push_str(std::str::from_utf8(chunk).unwrap_or_default());
    }
    out.push_str("\r\n");
    out
}

/// Returns the first of `keys` whose primary key (tested with `primary`) or
/// one of whose subkeys (tested with `sub`) made the signature.
fn first_good(
    keys: &[SignedPublicKey],
    primary: impl Fn(&pgp::packet::PublicKey) -> bool,
    sub: impl Fn(&pgp::packet::PublicSubkey) -> bool,
) -> Option<&SignedPublicKey> {
    keys.iter().find(|k| primary(&k.primary_key) || k.public_subkeys.iter().any(|s| sub(&s.key)))
}

/// Returns whether one of `keys` is the issuer named in the signature.
fn issuer_known(sig: &Sig, keys: &[SignedPublicKey]) -> bool {
    let ids: Vec<&KeyId> = sig.issuer_key_id();
    let fps = sig.issuer_fingerprint();
    keys.iter().any(|k| {
        let mine = std::iter::once(k.primary_key.legacy_key_id())
            .chain(k.public_subkeys.iter().map(|s| s.key.legacy_key_id()))
            .collect::<Vec<_>>();
        let fp = std::iter::once(k.primary_key.fingerprint())
            .chain(k.public_subkeys.iter().map(|s| s.key.fingerprint()))
            .collect::<Vec<_>>();
        ids.iter().any(|i| mine.contains(i)) || fps.iter().any(|f| fp.contains(f))
    })
}

fn issuer_text(sig: &Sig) -> Option<String> {
    if let Some(f) = sig.issuer_fingerprint().first() {
        return Some(format!("{f:X}"));
    }
    sig.issuer_key_id().first().map(|id| id.as_ref().iter().map(|b| format!("{b:02X}")).collect())
}

/// Builds the result for a good signature by `key`, naming the signer.
fn good(key: &SignedPublicKey) -> Signature {
    let info = info_of(key, false);
    let uid = info.user_ids.first().cloned();
    Signature {
        state: SignState::Good,
        signer: uid.as_deref().map(|u| name_of(u).unwrap_or_else(|| u.to_owned())),
        addrs: info.addrs,
        key: Some(info.fingerprint),
        note: None,
    }
}

fn not_good(sig: Option<&Sig>, keys: &[SignedPublicKey]) -> Signature {
    let known = sig.is_some_and(|s| issuer_known(s, keys));
    Signature {
        state: if known { SignState::Bad } else { SignState::Unknown },
        signer: None,
        addrs: vec![],
        key: sig.and_then(issuer_text),
        note: None,
    }
}

fn error(note: String) -> Signature {
    Signature { state: SignState::Error, signer: None, addrs: vec![], key: None, note: Some(note) }
}

/// Verifies a detached signature (PGP/MIME, RFC 3156 §5) over `content`.
pub fn verify_detached(content: &[u8], signature: &[u8], keys: &[SignedPublicKey]) -> Signature {
    let sig = match DetachedSignature::from_reader_single(signature) {
        Ok((s, _)) => s,
        Err(e) => return error(format!("签名读不出来：{e}")),
    };
    match first_good(keys, |k| sig.verify(k, content).is_ok(), |k| sig.verify(k, content).is_ok()) {
        Some(key) => good(key),
        None => not_good(Some(&sig.signature), keys),
    }
}

/// Verifies a cleartext-signed text (inline PGP) and returns its text and
/// the signature.
pub fn verify_cleartext(block: &str, keys: &[SignedPublicKey]) -> Result<(String, Signature), String> {
    let (msg, _) = CleartextSignedMessage::from_string(block).map_err(|e| format!("签名读不出来：{e}"))?;
    let text = msg.text().to_owned();
    match first_good(keys, |k| msg.verify(k).is_ok(), |k| msg.verify(k).is_ok()) {
        Some(key) => Ok((text, good(key))),
        None => Ok((text, not_good(msg.signatures().first(), keys))),
    }
}

/// Reason a message could not be decrypted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Locked {
    /// The message was not encrypted to any of the available secret keys.
    NoKey,
    Failed(String),
}

/// Decrypts an OpenPGP message (armored or binary). Returns its content
/// and, if it was also signed, the signature inside.
pub fn decrypt(
    data: &[u8],
    secret: &[SignedSecretKey],
    passphrase: &str,
    public: &[SignedPublicKey],
) -> Result<(Vec<u8>, Option<Signature>), Locked> {
    if secret.is_empty() {
        return Err(Locked::NoKey);
    }
    let msg = Message::from_reader(std::io::BufReader::new(data))
        .map(|(m, _)| m)
        .map_err(|e| Locked::Failed(format!("读不出加密的内容：{e}")))?;
    let pw = Password::from(passphrase);
    // GnuPG 2.4 encrypts to keys it generated using its own OCB packet
    // (LibrePGP), which is not part of RFC 9580.
    let ring = TheRing {
        secret_keys: secret.iter().collect(),
        key_passwords: secret.iter().map(|_| &pw).collect(),
        decrypt_options: DecryptionOptions::new().enable_gnupg_aead(),
        ..Default::default()
    };
    let (msg, _) = msg.decrypt_the_ring(ring, true).map_err(|e| match e {
        pgp::errors::Error::MissingKey => Locked::NoKey,
        e => Locked::Failed(e.to_string()),
    })?;
    let mut msg = if msg.is_compressed() { msg.decompress().map_err(|e| Locked::Failed(e.to_string()))? } else { msg };
    let data = msg.as_data_vec().map_err(|e| Locked::Failed(e.to_string()))?;
    if !msg.is_signed() {
        return Ok((data, None));
    }
    if let Some(key) = first_good(public, |k| msg.verify(k).is_ok(), |k| msg.verify(k).is_ok()) {
        return Ok((data, Some(good(key))));
    }
    let sig = match &msg {
        Message::Signed { reader, .. } => reader.signature(0).cloned(),
        _ => None,
    };
    Ok((data, Some(not_good(sig.as_ref(), public))))
}

/// Returns the signing subkey of `secret`, if it has one. Otherwise the
/// primary key signs.
fn signing_subkey(secret: &SignedSecretKey) -> Option<&pgp::packet::SecretSubkey> {
    secret
        .secret_subkeys
        .iter()
        .find(|sub| flags_allow(&sub.signatures, i64::from(sub.key.created_at().as_secs()), signs))
        .map(|sub| &sub.key)
}

fn signer(secret: &SignedSecretKey) -> &dyn SigningKey {
    match signing_subkey(secret) {
        Some(sub) => sub,
        None => &secret.primary_key,
    }
}

/// Creates an armored detached signature over `content`.
pub fn sign_detached(content: &[u8], secret: &SignedSecretKey, passphrase: &str) -> Result<String, String> {
    let pw = Password::from(passphrase);
    let rng = rand::thread_rng();
    let sig = match signing_subkey(secret) {
        Some(sub) => DetachedSignature::sign_binary_data(rng, sub, &pw, HASH, content),
        None => DetachedSignature::sign_binary_data(rng, &secret.primary_key, &pw, HASH, content),
    }
    .map_err(|e| format!("签名失败：{e}"))?;
    sig.to_armored_string(ArmorOptions::default()).map_err(|e| e.to_string())
}

/// Encrypts `content` to `to`, signing it with `secret` first when given,
/// and returns the result armored.
pub fn encrypt(
    content: &[u8],
    to: &[&SignedPublicKey],
    secret: Option<(&SignedSecretKey, &str)>,
) -> Result<String, String> {
    let mut rng = rand::thread_rng();
    let mut builder =
        MessageBuilder::from_bytes("", content.to_vec()).seipd_v1(&mut rng, SymmetricKeyAlgorithm::AES256);
    let failed = |e: pgp::errors::Error| format!("加密失败：{e}");
    for key in to {
        let subs: Vec<_> = key
            .public_subkeys
            .iter()
            .filter(|k| flags_allow(&k.signatures, i64::from(k.key.created_at().as_secs()), encrypts))
            .collect();
        if subs.is_empty() {
            // No encryption subkey, so the primary key encrypts.
            builder.encrypt_to_key(&mut rng, &key.primary_key).map_err(failed)?;
        }
        for sub in subs {
            builder.encrypt_to_key(&mut rng, &sub.key).map_err(failed)?;
        }
    }
    if let Some((secret, passphrase)) = secret {
        builder.sign(signer(secret), Password::from(passphrase), HASH);
    }
    builder.to_armored_string(&mut rng, ArmorOptions::default()).map_err(|e| format!("加密失败：{e}"))
}
