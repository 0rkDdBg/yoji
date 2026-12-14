//! Signatures in minisign's format, as made by `minisign` and
//! `tauri signer`. Releases are signed here and verified against the public
//! key built into yoji using the minisign-verify crate, which is independent
//! of the signing code.
//!
//! The secret key file uses yoji's own format, because minisign's is
//! scrypt-encrypted. It is one line holding the base64 of `Ed`, the key ID
//! and the Ed25519 seed. It must never be committed to the repository.

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use blake2::{Blake2b512, Digest};
use ed25519_dalek::{Signer, SigningKey};

use crate::Error;

const SECRET_COMMENT: &str = "untrusted comment: yoji update signing key; keep it secret, never commit it";

pub struct SecretKey {
    id: [u8; 8],
    key: SigningKey,
}

impl SecretKey {
    pub fn generate() -> Result<SecretKey, String> {
        let mut id = [0u8; 8];
        let mut seed = [0u8; 32];
        getrandom::fill(&mut id).map_err(|e| e.to_string())?;
        getrandom::fill(&mut seed).map_err(|e| e.to_string())?;
        Ok(SecretKey { id, key: SigningKey::from_bytes(&seed) })
    }

    /// Returns the contents of the secret key file.
    pub fn to_text(&self) -> String {
        let mut raw = b"Ed".to_vec();
        raw.extend_from_slice(&self.id);
        raw.extend_from_slice(self.key.as_bytes());
        format!("{SECRET_COMMENT}\n{}\n", B64.encode(raw))
    }

    pub fn from_text(text: &str) -> Result<SecretKey, String> {
        let line = text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with("untrusted comment:"));
        let raw = line.and_then(|l| B64.decode(l).ok()).ok_or("not a yoji signing key")?;
        if raw.len() != 42 || &raw[..2] != b"Ed" {
            return Err("not a yoji signing key".into());
        }
        let id = raw[2..10].try_into().expect("8 bytes");
        let seed: [u8; 32] = raw[10..].try_into().expect("32 bytes");
        Ok(SecretKey { id, key: SigningKey::from_bytes(&seed) })
    }

    /// Returns the key ID as minisign prints it.
    pub fn id(&self) -> String {
        format!("{:016X}", u64::from_le_bytes(self.id))
    }

    /// Returns the public key's base64 line, which yoji is built with.
    pub fn public_line(&self) -> String {
        let mut raw = b"Ed".to_vec();
        raw.extend_from_slice(&self.id);
        raw.extend_from_slice(self.key.verifying_key().as_bytes());
        B64.encode(raw)
    }

    /// Returns the contents of the public key file, which `minisign -V -p`
    /// reads.
    pub fn public_text(&self) -> String {
        format!("untrusted comment: minisign public key {}\n{}\n", self.id(), self.public_line())
    }

    /// Signs `data` with minisign's prehashed algorithm (`ED`) and returns
    /// the `.sig` file's text. `trusted` goes into the trusted comment,
    /// which is signed as well.
    pub fn sign(&self, data: &[u8], trusted: &str) -> String {
        let trusted = trusted.replace(['\r', '\n'], " ");
        let signature = self.key.sign(&Blake2b512::digest(data)).to_bytes();
        let mut line = b"ED".to_vec();
        line.extend_from_slice(&self.id);
        line.extend_from_slice(&signature);
        let mut global = signature.to_vec();
        global.extend_from_slice(trusted.as_bytes());
        let global = self.key.sign(&global).to_bytes();
        format!(
            "untrusted comment: signature from yoji secret key\n{}\ntrusted comment: {trusted}\n{}\n",
            B64.encode(line),
            B64.encode(global)
        )
    }
}

/// Returns minisign text given either as is or base64-encoded (Tauri writes
/// keys and signatures that way).
fn unwrap(text: &str) -> Option<String> {
    let text = text.trim();
    if text.starts_with("untrusted comment:") {
        return Some(text.to_owned());
    }
    let compact: String = text.split_whitespace().collect();
    let decoded = String::from_utf8(B64.decode(compact).ok()?).ok()?;
    decoded.trim_start().starts_with("untrusted comment:").then_some(decoded)
}

/// Verifies that `signature` over `data` was made with `public_key`, and
/// returns the signature's trusted comment. The key may be the file, its
/// base64 line, or the base64 of the file. The signature may be the file or
/// its base64.
pub fn verify(public_key: &str, data: &[u8], signature: &str) -> Result<String, Error> {
    let bad_key = |e: minisign_verify::Error| Error::Bad(format!("这份 yoji 里的更新公钥坏了：{e}"));
    let key = match unwrap(public_key) {
        Some(text) => minisign_verify::PublicKey::decode(&text).map_err(bad_key)?,
        None => minisign_verify::PublicKey::from_base64(public_key.trim()).map_err(bad_key)?,
    };
    let text = unwrap(signature).ok_or(Error::Signature)?;
    let signature = minisign_verify::Signature::decode(&text).map_err(|_| Error::Signature)?;
    key.verify(data, &signature, false).map_err(|_| Error::Signature)?;
    Ok(signature.trusted_comment().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minisign_verify_accepts_signatures() {
        let key = SecretKey::generate().unwrap();
        let data = b"a new yoji";
        let sig = key.sign(data, "timestamp:1\tfile:yoji.tar.gz");
        let tauri = |s: &str| B64.encode(s);
        for public in [key.public_line(), key.public_text(), tauri(&key.public_text())] {
            verify(&public, data, &sig).unwrap();
            verify(&public, data, &tauri(&sig)).unwrap();
        }
        assert_eq!(verify(&key.public_line(), b"another yoji", &sig), Err(Error::Signature));
        let other = SecretKey::generate().unwrap();
        assert_eq!(verify(&other.public_line(), data, &sig), Err(Error::Signature), "another key's");
        let forged = sig.replace("file:yoji.tar.gz", "file:evil.tar.gz");
        assert_eq!(verify(&key.public_line(), data, &forged), Err(Error::Signature), "the trusted comment is signed");
        assert_eq!(verify(&key.public_line(), data, "nonsense"), Err(Error::Signature));

        let again = SecretKey::from_text(&key.to_text()).unwrap();
        assert_eq!((again.id(), again.public_line()), (key.id(), key.public_line()));
        assert!(key.public_text().contains(&key.id()));
    }
}
