//! Signed and encrypted mail in the app: the key list, key import,
//! generation and export, the reader's signature and encryption status, and
//! what the composer can do.

use std::path::{Path, PathBuf};

use tauri::{AppHandle, Manager, State};
use yoji_crypto::{Scheme, Security, SignState, openpgp, smime};
use yoji_store::{AccountId, CryptoKey, MessageDetail};

use crate::lang::pick;
use crate::state::App;

type R<T> = Result<T, String>;

/// Returns the passphrase that locks the user's secret keys, read from the
/// credential store. With `make`, it is created the first time.
fn passphrase(make: bool) -> R<Option<String>> {
    if let Some(p) = crate::secrets::key_passphrase()? {
        return Ok(Some(p));
    }
    if !make {
        return Ok(None);
    }
    let p = yoji_store::Key::generate().map_err(|e| e.to_string())?.to_hex();
    crate::secrets::save_key_passphrase(&p)?;
    // A passphrase that cannot be read back would lock the keys for good.
    if crate::secrets::key_passphrase()?.as_deref() != Some(p.as_str()) {
        return Err("口令存进钥匙串以后读不回来".into());
    }
    Ok(Some(p))
}

/// Hands the passphrase to the store at startup when it has secret keys.
pub fn init(app: &App) {
    if !app.store(|s| s.has_secret_keys()).unwrap_or(false) {
        return;
    }
    match passphrase(false) {
        Ok(p) => {
            let _ = app.store(|s| {
                s.set_key_passphrase(p);
                Ok(())
            });
        }
        Err(e) => eprintln!("key passphrase: {e}"),
    }
}

/// Returns the keys to open `raw` with, if it may be signed or encrypted.
/// They are read under the store's lock and used outside it ([`open_with`]).
pub(crate) fn keys_for(app: &App, raw: &[u8]) -> Option<yoji_crypto::Keyring> {
    yoji_crypto::sealed(raw).then(|| app.store(|s| Ok(yoji_sync::keyring(s))).ok()).flatten()
}

/// Returns the message as displayed, decrypted and with its signature
/// removed, along with the result of opening it.
pub(crate) fn open_with(raw: Vec<u8>, keys: Option<yoji_crypto::Keyring>) -> (Vec<u8>, Option<yoji_crypto::Opened>) {
    let Some(keys) = keys else { return (raw, None) };
    let mut opened = yoji_crypto::open(&raw, &keys);
    match opened.raw.take() {
        Some(shown) => (shown, Some(opened)),
        None => (raw, Some(opened)),
    }
}

/// Returns the message as displayed, for attachments, printing and copying.
pub(crate) fn shown(app: &App, raw: Vec<u8>) -> Vec<u8> {
    let keys = keys_for(app, &raw);
    open_with(raw, keys).0
}

/// Signature and encryption status shown in the reader.
#[derive(Debug, serde::Serialize)]
pub struct SecurityNote {
    #[serde(flatten)]
    security: Security,
    /// Signed by a key or certificate for an address other than the sender's.
    other_signer: bool,
}

/// Returns the reader's security note and stores the keys a message
/// provides: the certificate attached to a good S/MIME signature and an
/// Autocrypt header's key. Keys are stored only for mail from the sender's
/// own address, and only when the receiving server verified it (see
/// [`may_learn`]).
pub(crate) fn note(
    app: &App,
    detail: &MessageDetail,
    raw: &[u8],
    opened: Option<yoji_crypto::Opened>,
) -> Option<SecurityNote> {
    let from = detail.from_addr.as_deref().unwrap_or_default().trim().to_lowercase();
    let learn = may_learn(raw, &from, detail.message_id < 0);
    if learn {
        learn_autocrypt(app, raw, &from);
    }
    let opened = opened?;
    let security = opened.security?;
    let signature = security.signature.as_ref();
    let other_signer = signature.is_some_and(|s| {
        matches!(s.state, SignState::Good | SignState::Untrusted) && !from.is_empty() && !s.addrs.contains(&from)
    });
    if let (Some(der), Some(s)) = (opened.cert.as_deref(), signature)
        && learn
        && matches!(s.state, SignState::Good | SignState::Untrusted)
        && s.addrs.contains(&from)
        && let Some(info) = smime::cert_info(der)
    {
        let _ = app.store(|st| {
            st.save_key(&CryptoKey {
                fingerprint: info.fingerprint,
                kind: "smime".into(),
                addrs: info.addrs,
                label: info.label,
                public: der.to_vec(),
                secret: None,
                created: None,
                expires: None,
                source: "signed".into(),
                added: 0,
            })
        });
    }
    Some(SecurityNote { security, other_signer })
}

/// Returns whether keys may be learned from a message with the header block
/// `head` from `from`. The receiving server must have verified that the
/// message comes from the domain of its From address. Anyone can write a
/// From header, and a List-Id header proves nothing either, so mailing-list
/// mail that fails the checks teaches no keys. An .eml file opened from disk
/// teaches none, because its check results can claim anything.
fn may_learn(head: &[u8], from: &str, file: bool) -> bool {
    let Some((_, domain)) = from.rsplit_once('@') else { return false };
    !file && yoji_mime::sender_verified(head, domain) == Some(true)
}

/// Stores the key from an Autocrypt header in mail from `from`, unless the
/// user added a key of their own for that address, which a header may not
/// replace.
fn learn_autocrypt(app: &App, raw: &[u8], from: &str) {
    let Some(value) = yoji_mime::header_values(raw, "Autocrypt").into_iter().next() else { return };
    let Some((addr, data)) = openpgp::autocrypt(&value) else { return };
    if addr != from {
        return;
    }
    let Ok(keys) = app.store(|s| s.crypto_keys()) else { return };
    if keys
        .iter()
        .any(|k| k.kind == "pgp" && k.addrs.contains(&addr) && matches!(k.source.as_str(), "import" | "generated"))
    {
        return;
    }
    let Ok(read) = openpgp::read(&data) else { return };
    for key in read.into_iter().filter(|k| k.info.addrs.contains(&addr)) {
        let _ = app.store(|s| s.save_key(&pgp_row(&key, None, "autocrypt")));
    }
}

fn pgp_row(key: &openpgp::Key, secret: Option<Vec<u8>>, source: &str) -> CryptoKey {
    CryptoKey {
        fingerprint: key.info.fingerprint.clone(),
        kind: "pgp".into(),
        addrs: key.info.addrs.clone(),
        label: key.info.user_ids.first().cloned().unwrap_or_default(),
        public: key.public_bytes(),
        secret,
        created: Some(key.info.created),
        expires: key.info.expires,
        source: source.into(),
        added: 0,
    }
}

/// A row in the key list.
#[derive(Debug, Clone, serde::Serialize)]
pub struct KeyView {
    fingerprint: String,
    /// `pgp` or `smime`.
    kind: String,
    label: String,
    addrs: Vec<String>,
    /// The user's own key, used to sign and decrypt.
    secret: bool,
    created: Option<i64>,
    expires: Option<i64>,
    source: String,
}

fn view(k: CryptoKey) -> KeyView {
    KeyView {
        fingerprint: k.fingerprint,
        kind: k.kind,
        label: k.label,
        addrs: k.addrs,
        secret: k.secret.is_some(),
        created: k.created,
        expires: k.expires,
        source: k.source,
    }
}

#[derive(Debug, serde::Serialize)]
pub struct KeyList {
    keys: Vec<KeyView>,
    /// Whether this build verifies and creates S/MIME (macOS).
    smime: bool,
}

#[tauri::command]
pub async fn crypto_keys(app: State<'_, App>) -> R<KeyList> {
    let keys = app.store(|s| s.crypto_keys())?.into_iter().map(view).collect();
    Ok(KeyList { keys, smime: smime::AVAILABLE })
}

#[derive(Debug, Default, serde::Serialize)]
pub struct Imported {
    /// Keys and certificates added or updated.
    added: Vec<KeyView>,
    /// Secret keys locked with a passphrase the user has to supply by
    /// importing again with it.
    locked: Vec<String>,
    /// The imported files, for importing again.
    paths: Vec<String>,
    /// Files that contained nothing readable, and why.
    problems: Vec<String>,
}

/// Returns the certificate in a .cer/.crt/.pem/.der file, as DER.
fn certificate(data: &[u8]) -> Option<Vec<u8>> {
    use base64::Engine;
    let text = String::from_utf8_lossy(data);
    if let Some(start) = text.find("-----BEGIN CERTIFICATE-----") {
        let body = &text[start + 27..];
        let end = body.find("-----END CERTIFICATE-----")?;
        let b64: String = body[..end].chars().filter(|c| !c.is_whitespace()).collect();
        return base64::engine::general_purpose::STANDARD.decode(b64).ok();
    }
    (data.first() == Some(&0x30)).then(|| data.to_vec())
}

/// Imports keys from files: OpenPGP keys (public keys, or the user's own
/// secret keys, which `passphrase` unlocks when they are locked) and other
/// people's S/MIME certificates. With no `paths`, the user picks the files.
#[tauri::command]
pub async fn import_keys(
    handle: AppHandle,
    paths: Option<Vec<String>>,
    passphrase: Option<String>,
) -> R<Option<Imported>> {
    use tauri_plugin_dialog::DialogExt;
    let paths: Vec<PathBuf> = match paths {
        Some(p) => p.into_iter().map(PathBuf::from).collect(),
        None => {
            let kinds = ["asc", "gpg", "pgp", "key", "pub", "sec", "cer", "crt", "pem", "der"];
            let picker = handle
                .dialog()
                .file()
                .set_title(pick("导入密钥或证书", "Import keys or certificates"))
                .add_filter(pick("密钥和证书", "Keys and certificates"), &kinds);
            let picked = tauri::async_runtime::spawn_blocking(move || picker.blocking_pick_files())
                .await
                .map_err(|e| e.to_string())?
                .unwrap_or_default();
            picked.into_iter().filter_map(|p| p.into_path().ok()).collect()
        }
    };
    if paths.is_empty() {
        return Ok(None);
    }
    let app = handle.state::<App>();
    let mut out = Imported { paths: paths.iter().map(|p| p.display().to_string()).collect(), ..Default::default() };
    for path in &paths {
        if let Err(e) = import_file(&app, path, passphrase.as_deref(), &mut out) {
            out.problems.push(format!("{}：{e}", name_of(path)));
        }
    }
    Ok(Some(out))
}

fn name_of(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

fn import_file(app: &App, path: &Path, passphrase: Option<&str>, out: &mut Imported) -> R<()> {
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let keys = match openpgp::read(&data) {
        Ok(keys) => keys,
        Err(pgp_error) => {
            let Some(der) = certificate(&data) else { return Err(pgp_error) };
            let info = smime::cert_info(&der).ok_or("这个版本读不了 S/MIME 证书（目前只有 macOS 版能）")?;
            let row = CryptoKey {
                fingerprint: info.fingerprint,
                kind: "smime".into(),
                addrs: info.addrs,
                label: info.label,
                public: der,
                secret: None,
                created: None,
                expires: None,
                source: "import".into(),
                added: 0,
            };
            app.store(|s| s.save_key(&row))?;
            out.added.push(view(row));
            return Ok(());
        }
    };
    for mut key in keys {
        let secret = if key.info.secret {
            let label = key.info.user_ids.first().cloned().unwrap_or_else(|| key.info.fingerprint.clone());
            let given = match (key.locked(), passphrase) {
                (false, _) => "",
                (true, Some(p)) => p,
                (true, None) => {
                    out.locked.push(label);
                    continue;
                }
            };
            let ours = self::passphrase(true)?.ok_or("没有口令")?;
            key.relock(given, &ours).map_err(|e| format!("{label}：{e}"))?;
            app.store(|s| {
                s.set_key_passphrase(Some(ours.clone()));
                Ok(())
            })?;
            key.secret_bytes()
        } else {
            None
        };
        let row = pgp_row(&key, secret, "import");
        app.store(|s| s.save_key(&row))?;
        out.added.push(view(row));
    }
    Ok(())
}

/// Generates an OpenPGP key for an address of `account` (its own, or
/// `addr`).
#[tauri::command]
pub async fn generate_key(app: State<'_, App>, account: AccountId, addr: Option<String>) -> R<KeyView> {
    let a = app.store(|s| s.accounts())?.into_iter().find(|a| a.id == account).ok_or("没有这个账号")?;
    let addr =
        addr.map(|a| a.trim().to_lowercase()).filter(|a| !a.is_empty()).unwrap_or_else(|| a.email.to_lowercase());
    let name = yoji_sync::sender_name(&a);
    let ours = passphrase(true)?.ok_or("没有口令")?;
    let key = tauri::async_runtime::spawn_blocking(move || openpgp::generate(name.as_deref(), &addr, &ours))
        .await
        .map_err(|e| e.to_string())??;
    let row = pgp_row(&key, key.secret_bytes(), "generated");
    let ours = passphrase(false)?;
    app.store(|s| {
        s.set_key_passphrase(ours);
        s.save_key(&row)
    })?;
    Ok(view(row))
}

/// Exports a public key (armored) or certificate (DER) to a file the user
/// picks. Returns the path.
#[tauri::command]
pub async fn export_key(handle: AppHandle, fingerprint: String) -> R<Option<String>> {
    use tauri_plugin_dialog::DialogExt;
    let app = handle.state::<App>();
    let k = app.store(|s| s.crypto_key(&fingerprint))?.ok_or("没有这把密钥")?;
    let (bytes, name) = match k.kind.as_str() {
        "pgp" => {
            let who = k
                .addrs
                .first()
                .cloned()
                .unwrap_or_else(|| k.fingerprint[k.fingerprint.len().saturating_sub(16)..].to_owned());
            (openpgp::armored(&k.public)?.into_bytes(), format!("{who}.asc"))
        }
        _ => (k.public.clone(), format!("{}.cer", k.addrs.first().cloned().unwrap_or_else(|| "certificate".into()))),
    };
    let mut dialog = handle.dialog().file().set_title(pick("导出公钥", "Export public key")).set_file_name(&name);
    if let Ok(dir) = handle.path().document_dir() {
        dialog = dialog.set_directory(dir);
    }
    let picked =
        tauri::async_runtime::spawn_blocking(move || dialog.blocking_save_file()).await.map_err(|e| e.to_string())?;
    let Some(picked) = picked else { return Ok(None) };
    let path = picked.into_path().map_err(|e| e.to_string())?;
    std::fs::write(&path, bytes).map_err(|e| format!("存不了：{e}"))?;
    Ok(Some(path.display().to_string()))
}

#[tauri::command]
pub async fn delete_key(app: State<'_, App>, fingerprint: String) -> R<bool> {
    app.store(|s| s.delete_key(&fingerprint))
}

/// What the composer can do for a message from `from` to `to`.
#[derive(Debug, serde::Serialize)]
pub struct Readiness {
    /// Scheme to use: the requested one, else the one `from` has a key for.
    scheme: Option<Scheme>,
    /// Whether `from` has a signing key in that scheme.
    can_sign: bool,
    /// Recipients the message cannot be encrypted to because their key is
    /// missing.
    missing: Vec<String>,
    /// Whether this build supports S/MIME.
    smime: bool,
}

#[tauri::command]
pub async fn crypto_readiness(
    app: State<'_, App>,
    from: String,
    to: Vec<String>,
    scheme: Option<String>,
) -> R<Readiness> {
    let keys = app.store(|s| Ok(yoji_sync::keyring(s)))?;
    let to: Vec<String> = to.into_iter().map(|a| a.trim().to_lowercase()).filter(|a| !a.is_empty()).collect();
    let from = from.trim().to_lowercase();
    // The keychain may be slow to respond, so keep this off the UI thread.
    tauri::async_runtime::spawn_blocking(move || {
        let scheme = scheme.as_deref().and_then(Scheme::parse).or_else(|| keys.scheme_for(&from));
        let (can_sign, missing) = match scheme {
            Some(s) => keys.readiness(s, &from, &to),
            None => (false, to.clone()),
        };
        Readiness { scheme, can_sign, missing, smime: smime::AVAILABLE }
    })
    .await
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::may_learn;

    fn head(results: &str) -> Vec<u8> {
        format!("{results}From: alice@example.com\r\nSubject: hi\r\n\r\n").into_bytes()
    }

    #[test]
    fn learns_from_verified_sender() {
        let h = head("Authentication-Results: mx.example.net; dkim=pass header.i=@example.com\r\n");
        assert!(may_learn(&h, "alice@example.com", false));
    }

    #[test]
    fn unchecked_list_mail_teaches_nothing() {
        let h = head("List-Id: <x.lists.example.net>\r\n");
        assert!(!may_learn(&h, "alice@example.com", false));
    }

    #[test]
    fn failed_or_foreign_checks_teach_nothing() {
        let h = head("Authentication-Results: mx.example.net; dkim=fail header.i=@example.com\r\n");
        assert!(!may_learn(&h, "alice@example.com", false));
        let h = head("Authentication-Results: mx.example.net; dkim=pass header.i=@evil.example\r\n");
        assert!(!may_learn(&h, "alice@example.com", false));
    }

    #[test]
    fn files_teach_nothing() {
        let h = head("Authentication-Results: mx.example.net; dkim=pass header.i=@example.com\r\n");
        assert!(!may_learn(&h, "alice@example.com", true));
    }
}
