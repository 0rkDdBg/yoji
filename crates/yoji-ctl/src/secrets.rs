//! Account passwords in the system credential store: Windows Credential
//! Manager (local, not roaming) or the macOS keychain.
//!
//! Each account's password is one entry. An OAuth refresh token can be longer
//! than Windows allows in one entry (2560 bytes, as UTF-16), so it is stored
//! in pieces.

use std::collections::HashMap;

use keyring_core::Entry;

const SERVICE: &str = crate::paths::IDENTIFIER;

pub fn init() -> Result<(), String> {
    #[cfg(windows)]
    {
        keyring_core::set_default_store(windows_native_keyring_store::Store::new().map_err(|e| e.to_string())?);
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        keyring_core::set_default_store(apple_native_keyring_store::keychain::Store::new().map_err(|e| e.to_string())?);
        Ok(())
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        Err("no credential store on this platform".into())
    }
}

fn named(user: &str) -> keyring_core::Result<Entry> {
    if cfg!(windows) {
        Entry::new_with_modifiers(SERVICE, user, &HashMap::from([("persistence", "Local")]))
    } else {
        Entry::new(SERVICE, user)
    }
}

fn entry(email: &str) -> keyring_core::Result<Entry> {
    named(&format!("imap:{email}"))
}

/// Number of characters in one piece of a refresh token.
const PIECE: usize = 1000;

fn token_piece(email: &str, i: usize) -> keyring_core::Result<Entry> {
    named(&if i == 0 { format!("oauth:{email}") } else { format!("oauth:{email}#{i}") })
}

/// Saves an account's OAuth refresh token in as many pieces as needed.
pub fn save_token(email: &str, token: &str) -> Result<(), String> {
    if !token.is_ascii() {
        return Err("登录凭据里有看不懂的字符".into());
    }
    let pieces: Vec<&str> = (0..token.len()).step_by(PIECE).map(|i| &token[i..token.len().min(i + PIECE)]).collect();
    for (i, piece) in pieces.iter().enumerate() {
        token_piece(email, i).and_then(|e| e.set_password(piece)).map_err(|e| format!("保存登录凭据失败：{e}"))?;
    }
    drop_pieces(email, pieces.len());
    Ok(())
}

pub fn load_token(email: &str) -> Option<String> {
    let mut token = String::new();
    for i in 0.. {
        match token_piece(email, i).and_then(|e| e.get_password()) {
            Ok(piece) => token.push_str(&piece),
            Err(_) => break,
        }
    }
    (!token.is_empty()).then_some(token)
}

/// Deletes the token pieces from index `from` onwards.
fn drop_pieces(email: &str, from: usize) {
    for i in from.. {
        if token_piece(email, i).and_then(|e| e.delete_credential()).is_err() {
            break;
        }
    }
}

pub fn save(email: &str, password: &str) -> Result<(), String> {
    entry(email).and_then(|e| e.set_password(password)).map_err(|e| format!("保存密码失败：{e}"))
}

pub fn load(email: &str) -> Option<String> {
    entry(email).and_then(|e| e.get_password()).ok()
}

/// Deletes an account's password and refresh token. Missing entries are
/// ignored.
pub fn delete(email: &str) {
    let _ = entry(email).and_then(|e| e.delete_credential());
    drop_pieces(email, 0);
}

/// Returns the key that local data is encrypted with, as hex. Returns
/// `Ok(None)` if there is none, and an error if the store could not be
/// queried.
pub fn data_key() -> Result<Option<String>, String> {
    match named("data-key").and_then(|e| e.get_password()) {
        Ok(k) => Ok(Some(k)),
        Err(keyring_core::Error::NoEntry) => Ok(None),
        Err(e) => Err(format!("读不了钥匙串里的密钥：{e}")),
    }
}

/// Returns the passphrase yoji locks the user's OpenPGP secret keys with, or
/// `Ok(None)` if there is none yet.
pub fn key_passphrase() -> Result<Option<String>, String> {
    match named("key-passphrase").and_then(|e| e.get_password()) {
        Ok(k) => Ok(Some(k)),
        Err(keyring_core::Error::NoEntry) => Ok(None),
        Err(e) => Err(format!("读不了钥匙串里私钥的口令：{e}")),
    }
}

pub fn save_key_passphrase(passphrase: &str) -> Result<(), String> {
    named("key-passphrase").and_then(|e| e.set_password(passphrase)).map_err(|e| format!("口令存不进钥匙串：{e}"))
}

/// Saves the password of a CardDAV or CalDAV server that has its own
/// password.
pub fn save_dav(server: i64, password: &str) -> Result<(), String> {
    named(&format!("dav:{server}")).and_then(|e| e.set_password(password)).map_err(|e| format!("密码存不进钥匙串：{e}"))
}

pub fn load_dav(server: i64) -> Option<String> {
    named(&format!("dav:{server}")).and_then(|e| e.get_password()).ok()
}

pub fn delete_dav(server: i64) {
    let _ = named(&format!("dav:{server}")).and_then(|e| e.delete_credential());
}

pub fn save_data_key(hex: &str) -> Result<(), String> {
    named("data-key").and_then(|e| e.set_password(hex)).map_err(|e| format!("密钥存不进钥匙串：{e}"))
}
