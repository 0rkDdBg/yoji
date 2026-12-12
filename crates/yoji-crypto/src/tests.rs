use super::*;

/// A MIME entity, signed by GnuPG and OpenSSL in testdata/.
const ENTITY: &[u8] = include_bytes!("../testdata/entity.txt");

fn head(from: &str) -> String {
    format!("From: {from}\r\nTo: someone@example.com\r\nSubject: hello\r\nMIME-Version: 1.0\r\n")
}

fn key(name: &str, addr: &str) -> openpgp::Key {
    openpgp::generate(Some(name), addr, "pass").unwrap()
}

fn ring(public: &[&openpgp::Key], secret: &[&openpgp::Key]) -> Keyring {
    let public: Vec<Vec<u8>> = public.iter().map(|k| k.public_bytes()).collect();
    let secret: Vec<Vec<u8>> = secret.iter().filter_map(|k| k.secret_bytes()).collect();
    Keyring::new(&public, &secret, Some("pass"), vec![])
}

fn plan<'a>(from: &'a str, to: &'a [String], sign: bool, encrypt: bool) -> Plan<'a> {
    Plan { scheme: Scheme::Pgp, sign, encrypt, from, to }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// Asserts that the displayed message ends with the sealed entity, under
/// the sender's headers.
fn shows_entity(o: &Opened, from: &str) {
    let raw = o.raw.as_deref().expect("a message to show");
    assert!(raw.starts_with(format!("From: {from}\r\n").as_bytes()), "{}", String::from_utf8_lossy(raw));
    assert!(raw.ends_with(ENTITY), "{}", String::from_utf8_lossy(raw));
    assert!(!contains(raw, b"multipart/"), "{}", String::from_utf8_lossy(raw));
}

#[test]
fn pgp_mime_signature_verifies() {
    let (alice, bob) = (key("Alice", "alice@example.com"), key("Bob", "bob@example.com"));
    let to = vec!["bob@example.com".to_owned()];
    let sealed = seal(
        head("alice@example.com").as_bytes(),
        ENTITY,
        &plan("alice@example.com", &to, true, false),
        &ring(&[&alice], &[&alice]),
    )
    .unwrap();
    assert!(contains(&sealed, b"protocol=\"application/pgp-signature\""));

    let o = open(&sealed, &ring(&[&alice, &bob], &[&bob]));
    let sec = o.security.clone().unwrap();
    assert_eq!(sec.scheme, Scheme::Pgp);
    assert!(!sec.encrypted);
    let sig = sec.signature.unwrap();
    assert_eq!(sig.state, SignState::Good);
    assert_eq!(sig.addrs, vec!["alice@example.com"]);
    assert_eq!(sig.signer.as_deref(), Some("Alice"));
    assert_eq!(sig.key.as_deref(), Some(alice.info.fingerprint.as_str()));
    shows_entity(&o, "alice@example.com");

    // Without Alice's key the signature cannot be verified, but the message
    // is still shown.
    let o = open(&sealed, &ring(&[&bob], &[&bob]));
    assert_eq!(o.security.clone().unwrap().signature.unwrap().state, SignState::Unknown);
    shows_entity(&o, "alice@example.com");

    // Altered in transit.
    let at = sealed.windows(6).position(|w| w == b"GnuPG.").unwrap();
    let mut changed = sealed.clone();
    changed[at + 4] = b'H';
    let o = open(&changed, &ring(&[&alice], &[]));
    assert_eq!(o.security.unwrap().signature.unwrap().state, SignState::Bad);
}

#[test]
fn encrypts_and_signs_for_recipient() {
    let (alice, bob, carol) =
        (key("Alice", "alice@example.com"), key("Bob", "bob@example.com"), key("Carol", "carol@example.com"));
    let to = vec!["Bob@Example.com".to_owned()];
    let sealed = seal(
        head("alice@example.com").as_bytes(),
        ENTITY,
        &plan("alice@example.com", &to, true, true),
        &ring(&[&alice, &bob], &[&alice]),
    )
    .unwrap();
    assert!(!contains(&sealed, b"GnuPG"), "the text is not in the clear");
    assert!(contains(&sealed, b"-----BEGIN PGP MESSAGE-----"));

    for reader in [&bob, &alice] {
        let o = open(&sealed, &ring(&[&alice, &bob], &[reader]));
        let sec = o.security.clone().unwrap();
        assert!(sec.encrypted);
        assert_eq!(sec.locked, None);
        assert_eq!(sec.signature.unwrap().state, SignState::Good);
        shows_entity(&o, "alice@example.com");
    }

    let o = open(&sealed, &ring(&[&alice, &carol], &[&carol]));
    let sec = o.security.unwrap();
    assert!(sec.encrypted);
    assert!(sec.locked.is_some());
    assert!(o.raw.is_none());
}

#[test]
fn seal_reports_missing_keys() {
    let alice = key("Alice", "alice@example.com");
    let to = vec!["nobody@example.com".to_owned()];
    let keys = ring(&[&alice], &[&alice]);
    let head = head("alice@example.com");
    let e = seal(head.as_bytes(), ENTITY, &plan("alice@example.com", &to, true, true), &keys).unwrap_err();
    assert_eq!(e, SealError::NoKeys(to.clone()));
    let e = seal(head.as_bytes(), ENTITY, &plan("other@example.com", &to, true, false), &keys).unwrap_err();
    assert_eq!(e, SealError::NoOwnKey("other@example.com".into()));
    assert_eq!(keys.readiness(Scheme::Pgp, "alice@example.com", &to), (true, to.clone()));
    assert_eq!(keys.scheme_for("ALICE@example.com"), Some(Scheme::Pgp));
    assert_eq!(keys.scheme_for("nobody@example.com"), None);
}

#[test]
fn shows_protected_subject() {
    let alice = key("Alice", "alice@example.com");
    let body =
        b"Content-Type: text/plain; charset=utf-8; protected-headers=\"v1\"\r\nSubject: the real one\r\n\r\nbody\r\n";
    let sealed = seal(
        head("alice@example.com").as_bytes(),
        body,
        &plan("alice@example.com", &[], false, true),
        &ring(&[&alice], &[&alice]),
    )
    .unwrap();
    let o = open(&sealed, &ring(&[&alice], &[&alice]));
    assert_eq!(o.security.unwrap().subject.as_deref(), Some("the real one"));
    let raw = String::from_utf8(o.raw.unwrap()).unwrap();
    assert!(raw.contains("Subject: the real one") && !raw.contains("Subject: hello"), "{raw}");
}

#[test]
fn inline_pgp_signed_and_encrypted() {
    let (alice, bob) = (key("Alice", "alice@example.com"), key("Bob", "bob@example.com"));
    let secret = openpgp::parse_secret(&alice.secret_bytes().unwrap()).unwrap();
    let signed = pgp::composed::CleartextSignedMessage::sign(
        rand::thread_rng(),
        "签了名的一段话\n- 第二行\n",
        &secret.primary_key,
        &pgp::types::Password::from("pass"),
    )
    .unwrap()
    .to_armored_string(Default::default())
    .unwrap();
    let message =
        format!("{}Content-Type: text/plain; charset=utf-8\r\n\r\n你好\r\n\r\n{signed}\r\n", head("alice@example.com"));
    let o = open(message.as_bytes(), &ring(&[&alice], &[]));
    let sec = o.security.clone().unwrap();
    assert_eq!(sec.signature.unwrap().state, SignState::Good);
    assert!(sec.partial, "the greeting is not signed");
    let shown = yoji_mime::parse(&o.raw.unwrap(), yoji_mime::Hints::default()).unwrap().text.unwrap();
    assert!(shown.contains("你好") && shown.contains("签了名的一段话") && shown.contains("- 第二行"), "{shown}");
    assert!(!shown.contains("BEGIN PGP"), "{shown}");

    let bob_public = openpgp::parse_public(&bob.public_bytes()).unwrap();
    let armored = openpgp::encrypt("只给 Bob 看".as_bytes(), &[&bob_public], None).unwrap();
    let message =
        format!("{}Content-Type: text/plain\r\n\r\n{}\r\n", head("alice@example.com"), armored.replace('\n', "\r\n"));
    let o = open(message.as_bytes(), &ring(&[&bob], &[&bob]));
    let sec = o.security.clone().unwrap();
    assert!(sec.encrypted && !sec.partial && sec.signature.is_none());
    let shown = yoji_mime::parse(&o.raw.unwrap(), yoji_mime::Hints::default()).unwrap().text.unwrap();
    assert_eq!(shown.trim(), "只给 Bob 看");
}

#[test]
fn reads_gnupg_output() {
    let mut keys = openpgp::read(include_bytes!("../testdata/bob.sec.asc")).unwrap();
    assert_eq!(keys.len(), 1);
    let mut bob = keys.remove(0);
    assert!(bob.info.secret && bob.locked());
    assert_eq!(bob.info.addrs, vec!["bob@example.org"]);
    assert!(bob.info.can_encrypt && bob.info.can_sign);
    assert!(bob.relock("wrong", "pass").is_err());
    bob.relock("gpg pass", "pass").unwrap();
    let public = openpgp::read(include_bytes!("../testdata/bob.pub.asc")).unwrap();
    assert_eq!(public[0].info.fingerprint, bob.info.fingerprint);
    assert!(!public[0].info.secret);

    let keys = ring(&[&bob], &[&bob]);
    let sig = openpgp::verify_detached(ENTITY, include_bytes!("../testdata/entity.sig"), &keys.public);
    assert_eq!(sig.state, SignState::Good);
    assert_eq!(sig.signer.as_deref(), Some("Gpg Bob"));

    let (plain, sig) =
        openpgp::decrypt(include_bytes!("../testdata/entity.enc"), &keys.secret, "pass", &keys.public).unwrap();
    assert_eq!(plain, ENTITY);
    assert_eq!(sig.unwrap().state, SignState::Good);
}

#[test]
fn autocrypt_header_round_trip() {
    let alice = key("Alice", "alice@example.com");
    let header = openpgp::autocrypt_header("alice@example.com", &alice.public_bytes());
    assert!(header.lines().all(|l| l.len() <= 78), "{header}");
    let value = header.trim_end().strip_prefix("Autocrypt:").unwrap();
    let (addr, key) = openpgp::autocrypt(value.as_bytes()).unwrap();
    assert_eq!(addr, "alice@example.com");
    assert_eq!(key, alice.public_bytes());
    assert_eq!(openpgp::read(&key).unwrap()[0].info.fingerprint, alice.info.fingerprint);
    assert!(openpgp::autocrypt(b"addr=a@b.c; critical=1; keydata=AAAA").is_none());
}

#[cfg(target_os = "macos")]
mod smime_by_openssl {
    use super::*;

    const CAROL: &[u8] = include_bytes!("../testdata/carol.der");

    fn signed(entity: &[u8]) -> Vec<u8> {
        let mut m = format!(
            "{}Content-Type: multipart/signed; protocol=\"application/pkcs7-signature\"; micalg=sha-256; boundary=\"b\"\r\n\r\n--b\r\n",
            head("carol@example.net")
        )
        .into_bytes();
        m.extend_from_slice(entity);
        m.extend_from_slice(b"\r\n--b\r\nContent-Type: application/pkcs7-signature; name=smime.p7s\r\nContent-Transfer-Encoding: base64\r\n\r\n");
        m.extend_from_slice(&entity::base64_lines(include_bytes!("../testdata/entity.p7s")));
        m.extend_from_slice(b"--b--\r\n");
        m
    }

    #[test]
    fn verifies_detached_signature() {
        let o = open(&signed(ENTITY), &Keyring::default());
        let sec = o.security.clone().unwrap();
        assert_eq!(sec.scheme, Scheme::Smime);
        let sig = sec.signature.unwrap();
        // Valid, but made with a test certificate the system does not trust.
        assert_eq!(sig.state, SignState::Untrusted, "{sig:?}");
        assert!(sig.addrs.contains(&"carol@example.net".to_owned()), "{sig:?}");
        assert_eq!(o.cert.as_deref(), Some(CAROL));
        shows_entity(&o, "carol@example.net");

        let changed: Vec<u8> = ENTITY.iter().map(|&b| if b == b'G' { b'H' } else { b }).collect();
        let o = open(&signed(&changed), &Keyring::default());
        assert_eq!(o.security.unwrap().signature.unwrap().state, SignState::Bad);
    }

    #[test]
    fn opens_opaque_signature() {
        let mut m = format!(
            "{}Content-Type: application/pkcs7-mime; smime-type=signed-data; name=smime.p7m\r\nContent-Transfer-Encoding: base64\r\n\r\n",
            head("carol@example.net")
        )
        .into_bytes();
        m.extend_from_slice(&entity::base64_lines(include_bytes!("../testdata/entity-opaque.p7m")));
        let o = open(&m, &Keyring::default());
        let sec = o.security.clone().unwrap();
        assert!(!sec.encrypted);
        assert_eq!(sec.signature.unwrap().state, SignState::Untrusted);
        shows_entity(&o, "carol@example.net");
        let info = smime::cert_info(CAROL).unwrap();
        assert_eq!(info.addrs, vec!["carol@example.net"]);
        assert_eq!(info.fingerprint, smime::fingerprint(CAROL));
    }
}
