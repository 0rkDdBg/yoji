//! Keys from the store, and opening and sealing messages with them.

use yoji_crypto::{Cert, Keyring, Plan, Scheme, Security};
use yoji_store::{Draft, Store};

/// Returns a keyring of every key in the store. Secret keys use the
/// passphrase the store was given.
pub fn keyring(store: &Store) -> Keyring {
    let keys = store.crypto_keys().unwrap_or_default();
    let public: Vec<Vec<u8>> = keys.iter().filter(|k| k.kind == "pgp").map(|k| k.public.clone()).collect();
    let secret: Vec<Vec<u8>> = keys.iter().filter(|k| k.kind == "pgp").filter_map(|k| k.secret.clone()).collect();
    let certs = keys
        .iter()
        .filter(|k| k.kind == "smime")
        .map(|k| Cert { addrs: k.addrs.clone(), der: k.public.clone() })
        .collect();
    Keyring::new(&public, &secret, store.key_passphrase(), certs)
}

/// Returns the message as it is shown and quoted, decrypted and with its
/// signature removed, together with its security status. A message that is
/// neither signed nor encrypted is returned unchanged.
pub fn opened(store: &Store, raw: Vec<u8>) -> (Vec<u8>, Option<Security>) {
    if !yoji_crypto::sealed(&raw) {
        return (raw, None);
    }
    let o = yoji_crypto::open(&raw, &keyring(store));
    (o.raw.unwrap_or(raw), o.security)
}

/// Marks a reply to, or a forward of, encrypted mail to be encrypted too.
pub(crate) fn follow(store: &mut Store, draft: yoji_store::DraftId, was: Option<&Security>) {
    if let Some(s) = was.filter(|s| s.encrypted && s.locked.is_none()) {
        let _ = store.set_draft_crypto(draft, Some(s.scheme.as_str()), true, true);
    }
}

/// Returns how the draft is to be signed and encrypted, if at all.
pub(crate) fn scheme_of(d: &Draft) -> Option<Scheme> {
    (d.sign || d.encrypt).then(|| d.crypto.as_deref().and_then(Scheme::parse).unwrap_or(Scheme::Pgp))
}

/// Returns the message signed and/or encrypted as the draft requests, or
/// unchanged.
pub(crate) fn seal(
    message: &yoji_compose::Message,
    d: &Draft,
    keys: &Keyring,
) -> Result<Vec<u8>, yoji_crypto::SealError> {
    let Some(scheme) = scheme_of(d) else { return Ok(message.to_bytes()) };
    let (head, body) = message.to_parts();
    let to = message.recipients();
    let plan = Plan { scheme, sign: d.sign, encrypt: d.encrypt, from: &message.from.addr, to: &to };
    yoji_crypto::seal(&head, &body, &plan, keys)
}

/// Returns the Autocrypt header that publishes the user's OpenPGP key for
/// `addr`, if the user has one.
pub(crate) fn autocrypt(store: &Store, addr: &str) -> String {
    let addr = addr.trim().to_lowercase();
    let keys = store.crypto_keys().unwrap_or_default();
    keys.iter()
        .filter(|k| k.kind == "pgp" && k.secret.is_some() && k.addrs.contains(&addr))
        .max_by_key(|k| k.created)
        .map(|k| yoji_crypto::openpgp::autocrypt_header(&addr, &k.public))
        .unwrap_or_default()
}
