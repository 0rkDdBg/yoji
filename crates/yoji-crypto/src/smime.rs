//! S/MIME through the system's CMS (macOS Security framework), as Apple
//! Mail does it. Certificates are checked against the system's trust
//! settings, and the user's own certificates and private keys stay in the
//! keychain (a .p12 is imported with Keychain Access). S/MIME is not
//! available on other systems.

use crate::Signature;

/// Certificate details shown in the key list.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CertInfo {
    /// SHA-256 of the DER, uppercase hex.
    pub fingerprint: String,
    pub label: String,
    /// Addresses, in lowercase.
    pub addrs: Vec<String>,
}

pub fn fingerprint(der: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(der).iter().map(|b| format!("{b:02X}")).collect()
}

/// Contents of a signed or encrypted CMS message.
#[derive(Debug, Clone, Default)]
pub struct Opaque {
    pub content: Vec<u8>,
    pub encrypted: bool,
    pub signature: Option<Signature>,
    /// The signer's certificate, in DER.
    pub cert: Option<Vec<u8>>,
}

#[cfg(target_os = "macos")]
mod imp {
    use security_framework::certificate::SecCertificate;
    use security_framework::cms::{CMSDecoder, SignedAttributes, cms_encode_content};
    use security_framework::identity::SecIdentity;
    use security_framework::item::{ItemClass, ItemSearchOptions, Limit, Reference, SearchResult};
    use security_framework::policy::SecPolicy;
    use security_framework_sys::cms::CMSSignerStatus;

    use super::{CertInfo, Opaque, fingerprint};
    use crate::{SignState, Signature};

    pub const AVAILABLE: bool = true;

    pub fn cert_info(der: &[u8]) -> Option<CertInfo> {
        let cert = SecCertificate::from_der(der).ok()?;
        Some(CertInfo {
            fingerprint: fingerprint(der),
            label: cert.subject_summary(),
            addrs: lower(cert.email_addresses().unwrap_or_default()),
        })
    }

    /// Lowercases and deduplicates addresses. A certificate names its
    /// address in its subject and again as an alternative name.
    fn lower(addrs: Vec<String>) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for a in addrs {
            let a = a.to_lowercase();
            if !out.contains(&a) {
                out.push(a);
            }
        }
        out
    }

    /// Returns the signature state of a decoded message and the signer's
    /// certificate.
    fn status(d: &CMSDecoder) -> (Signature, Option<Vec<u8>>) {
        let unchecked = |note: String| Signature {
            state: SignState::Error,
            signer: None,
            addrs: vec![],
            key: None,
            note: Some(note),
        };
        let st = match d.get_signer_status(0, &[SecPolicy::create_x509()]) {
            Ok(st) => st,
            Err(e) => return (unchecked(format!("验不了签名：{e}")), None),
        };
        // The signer's certificate is the leaf of the verified chain.
        // chain() requires macOS 12.
        #[allow(deprecated)]
        let leaf = st.sec_trust.certificate_at_index(0);
        let der = leaf.as_ref().map(SecCertificate::to_der);
        let mut addrs = lower(leaf.as_ref().and_then(|c| c.email_addresses().ok()).unwrap_or_default());
        if let Ok(a) = d.get_signer_email_address(0) {
            let a = a.to_lowercase();
            if !addrs.contains(&a) {
                addrs.push(a);
            }
        }
        let state = match st.signer_status {
            CMSSignerStatus::kCMSSignerValid => SignState::Good,
            CMSSignerStatus::kCMSSignerInvalidCert => SignState::Untrusted,
            CMSSignerStatus::kCMSSignerInvalidSignature => SignState::Bad,
            _ => SignState::Error,
        };
        let note = match (&state, &st.cert_verify_result) {
            (SignState::Untrusted, Err(e)) => Some(e.to_string()),
            _ => None,
        };
        let signature = Signature {
            state,
            signer: leaf.as_ref().map(SecCertificate::subject_summary),
            addrs,
            key: der.as_deref().map(fingerprint),
            note,
        };
        (signature, der)
    }

    pub fn verify_detached(content: &[u8], der: &[u8]) -> (Signature, Option<Vec<u8>>) {
        let d = match CMSDecoder::create() {
            Ok(d) => d,
            Err(e) => return (super::error(e.to_string()), None),
        };
        let fed =
            d.set_detached_content(content).and_then(|()| d.update_message(der)).and_then(|()| d.finalize_message());
        match fed {
            Ok(()) => status(&d),
            Err(e) => (super::error(format!("签名读不出来：{e}")), None),
        }
    }

    pub fn open(der: &[u8]) -> Result<Opaque, String> {
        let d = CMSDecoder::create().map_err(|e| e.to_string())?;
        d.update_message(der).map_err(|e| format!("读不出来：{e}"))?;
        // Fails here for an enveloped message the keychain has no key for.
        d.finalize_message().map_err(|e| format!("钥匙串里没有能解开它的证书私钥（{e}）"))?;
        let encrypted = d.is_content_encrypted().unwrap_or(false);
        let content = d.get_content().map_err(|e| e.to_string())?;
        let (signature, cert) = match d.get_num_signers() {
            Ok(n) if n > 0 => {
                let (s, c) = status(&d);
                (Some(s), c)
            }
            _ => (None, None),
        };
        Ok(Opaque { content, encrypted, signature, cert })
    }

    /// Finds the user's certificate and private key for `addr` in the
    /// keychain.
    fn identity(addr: &str) -> Option<SecIdentity> {
        let found =
            ItemSearchOptions::new().class(ItemClass::identity()).load_refs(true).limit(Limit::All).search().ok()?;
        found.into_iter().find_map(|r| match r {
            SearchResult::Ref(Reference::Identity(id)) => {
                let cert = id.certificate().ok()?;
                let addrs = cert.email_addresses().ok()?;
                addrs.iter().any(|a| a.eq_ignore_ascii_case(addr)).then_some(id)
            }
            _ => None,
        })
    }

    pub fn own_cert(addr: &str) -> Option<Vec<u8>> {
        identity(addr)?.certificate().ok().map(|c| c.to_der())
    }

    pub fn sign_detached(content: &[u8], addr: &str) -> Result<Vec<u8>, String> {
        let id = identity(addr).ok_or_else(|| format!("钥匙串里没有 {addr} 的 S/MIME 证书和私钥"))?;
        let attrs = SignedAttributes::SMIME_CAPABILITIES | SignedAttributes::SIGNING_TIME;
        cms_encode_content(&[id], &[], None, true, attrs, content).map_err(|e| format!("S/MIME 签名失败：{e}"))
    }

    pub fn encrypt(content: &[u8], certs: &[Vec<u8>]) -> Result<Vec<u8>, String> {
        let certs: Vec<SecCertificate> = certs
            .iter()
            .map(|der| SecCertificate::from_der(der))
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?;
        cms_encode_content(&[], &certs, None, false, SignedAttributes::empty(), content)
            .map_err(|e| format!("S/MIME 加密失败：{e}"))
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::{CertInfo, Opaque};
    use crate::Signature;

    pub const AVAILABLE: bool = false;
    const NONE: &str = "这个版本的 yoji 不支持 S/MIME（目前只有 macOS 版支持）";

    pub fn cert_info(_: &[u8]) -> Option<CertInfo> {
        None
    }

    pub fn verify_detached(_: &[u8], _: &[u8]) -> (Signature, Option<Vec<u8>>) {
        (super::error(NONE.into()), None)
    }

    pub fn open(_: &[u8]) -> Result<Opaque, String> {
        Err(NONE.into())
    }

    pub fn own_cert(_: &str) -> Option<Vec<u8>> {
        None
    }

    pub fn sign_detached(_: &[u8], _: &str) -> Result<Vec<u8>, String> {
        Err(NONE.into())
    }

    pub fn encrypt(_: &[u8], _: &[Vec<u8>]) -> Result<Vec<u8>, String> {
        Err(NONE.into())
    }
}

pub use imp::{AVAILABLE, cert_info, encrypt, open, own_cert, sign_detached, verify_detached};

fn error(note: String) -> Signature {
    Signature { state: crate::SignState::Error, signer: None, addrs: vec![], key: None, note: Some(note) }
}
