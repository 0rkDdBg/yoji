//! Client tests against the fake server.

use std::time::Duration;

use fakeimap::{FakeImap, Personality, coremail};

use crate::{Error, Session, connect_plain};

const T: Duration = Duration::from_secs(5);

fn message(i: u32, extra: &str) -> Vec<u8> {
    format!("Message-ID: <m{i}@x>\r\nSubject: =?utf-8?b?5Y+R56Wo?= {i}\r\nFrom: A <a@example.com>\r\n{extra}\r\nbody {i}\r\n").into_bytes()
}

async fn server(p: Personality, n: u32) -> (FakeImap, Vec<u32>) {
    let s = FakeImap::start(p).await.unwrap();
    s.add_user("me@163.com", "secret");
    let uids = (0..n).map(|i| s.deliver("INBOX", &message(i, ""), &[])).collect();
    (s, uids)
}

async fn logged_in(s: &FakeImap) -> Session<tokio::net::TcpStream> {
    let mut c = connect_plain(s.addr(), T).await.unwrap();
    c.id(&[("name", "yoji"), ("version", "0.1")]).await.unwrap();
    c.login("me@163.com", "secret").await.unwrap();
    c
}

#[tokio::test]
async fn coremail_session_end_to_end() {
    let (s, uids) = server(Personality::coremail(), 3).await;
    let mut c = logged_in(&s).await;
    assert!(c.has_capability("UIDPLUS") && !c.has_capability("IDLE"));

    let list = c.list().await.unwrap();
    let drafts = list.iter().find(|l| l.has_attr("\\Drafts")).unwrap();
    assert_eq!((drafts.name.as_str(), drafts.wire.as_str()), ("草稿箱", coremail::DRAFTS));

    let sel = c.select("INBOX").await.unwrap();
    assert_eq!((sel.exists, sel.uidvalidity, sel.uidnext, sel.read_only), (3, Some(1), None, false));
    let last = c.last_uid(sel.exists).await.unwrap().unwrap();
    assert_eq!(last, uids[2]);
    // n:* past the end returns the last UID. The caller filters it out.
    assert_eq!(c.uid_search(&format!("UID {}:*", last + 1)).await.unwrap(), [last]);

    let fetched = c
        .uid_fetch(
            &format!("{}:{}", uids[0], uids[2]),
            "(UID FLAGS INTERNALDATE RFC822.SIZE BODYSTRUCTURE BODY.PEEK[HEADER])",
        )
        .await
        .unwrap();
    assert_eq!(fetched.len(), 3);
    assert!(fetched[0].header.as_ref().unwrap().starts_with(b"Message-ID: <m0@x>"));
    assert!(fetched[0].internal_date.is_some() && fetched[0].size.is_some());
    assert!(!fetched[0].structure.as_ref().unwrap().has_attachments());

    // A non-ASCII search is sent as a literal, with CHARSET.
    assert_eq!(c.uid_search_text("SUBJECT", "发票 1").await.unwrap(), [uids[1]]);
    assert!(s.log().iter().any(|l| l.starts_with("UID SEARCH CHARSET UTF-8 SUBJECT {8}")), "{:?}", s.log());

    // Mixed keys and texts, as sent when searching for a whole query.
    use crate::SearchPart::{Key, Text};
    let parts =
        [Key("SUBJECT".into()), Text("发票 1".into()), Key("NOT".into()), Key("SUBJECT".into()), Text("发票 0".into())];
    assert_eq!(c.uid_search_parts(&parts).await.unwrap(), [uids[1]]);
    let parts =
        [Key("SUBJECT".into()), Text("发票".into()), Key("NOT".into()), Key("TEXT".into()), Text("body 1".into())];
    assert!(!c.uid_search_parts(&parts).await.unwrap().contains(&uids[1]));
    assert_eq!(c.uid_search_parts(&[Key("TEXT".into()), Text("no such \"thing\"".into())]).await.unwrap(), []);

    c.uid_store(&uids[0].to_string(), true, &["\\Seen"]).await.unwrap();
    assert_eq!(s.messages("INBOX")[0].1, ["\\Seen"]);
    let copy = c.uid_copy(&format!("{}:{}", uids[0], uids[1]), coremail::TRASH).await.unwrap().unwrap();
    assert_eq!(copy.uidvalidity, 4);
    assert_eq!(copy.pairs.iter().map(|p| p.0).collect::<Vec<_>>(), [uids[0], uids[1]]);
    c.uid_store(&format!("{}:{}", uids[0], uids[1]), true, &["\\Deleted"]).await.unwrap();
    c.uid_expunge(&format!("{}:{}", uids[0], uids[1])).await.unwrap();
    assert_eq!(s.messages("INBOX").len(), 1);
    assert!(c.take_unsolicited().iter().any(|u| matches!(u, crate::Untagged::Expunge(_))));
    assert!(matches!(c.uid_move("1", coremail::TRASH).await, Err(Error::Bad { .. })));
    c.logout().await.unwrap();
    assert!(c.transcript().iter().any(|l| l.contains("LOGIN \"me@163.com\" <password>")));
    assert!(!c.transcript().iter().any(|l| l.contains("secret")));
}

#[tokio::test]
async fn select_without_id_fails_permanently() {
    let (s, _) = server(Personality::coremail(), 0).await;
    let mut c = connect_plain(s.addr(), T).await.unwrap();
    c.login("me@163.com", "secret").await.unwrap();
    let err = c.examine("INBOX").await.unwrap_err();
    assert!(matches!(&err, Error::No { text, .. } if text.contains("Unsafe Login")), "{err}");
    assert!(!err.is_transient());
    let bad_login = connect_plain(s.addr(), T).await.unwrap().login("me@163.com", "wrong").await.unwrap_err();
    assert!(matches!(bad_login, Error::No { .. }));
}

#[tokio::test]
async fn unsolicited_changes_and_disconnects() {
    let (s, uids) = server(Personality::coremail(), 2).await;
    let mut c = logged_in(&s).await;
    c.select("INBOX").await.unwrap();
    s.deliver("INBOX", &message(9, ""), &[]);
    s.set_flags("INBOX", uids[0], &["\\Seen"]);
    c.noop().await.unwrap();
    let u = c.take_unsolicited();
    assert!(u.contains(&crate::Untagged::Exists(3)), "{u:?}");
    assert!(u.iter().any(|x| matches!(x, crate::Untagged::Fetch(f) if f.has_flag("\\Seen"))), "{u:?}");

    s.disconnect_all();
    let err = c.noop().await.unwrap_err();
    assert!(err.is_transient(), "{err}");
    assert!(c.is_closed());
    assert!(matches!(c.noop().await, Err(Error::Closed)));
}

#[tokio::test]
async fn literals_wait_for_continuation_without_literal_plus() {
    let mut p = Personality::dovecot();
    p.capabilities.retain(|c| c != "LITERAL+");
    let (s, uids) = server(p, 2).await;
    let mut c = connect_plain(s.addr(), T).await.unwrap();
    c.login("me@163.com", "secret").await.unwrap();
    c.select("INBOX").await.unwrap();
    assert_eq!(c.uid_search_text("SUBJECT", "发票 0").await.unwrap(), [uids[0]]);
    let appended = c.append("INBOX", &["\\Seen"], &message(5, "")).await.unwrap();
    assert_eq!(appended, Some((s.uidvalidity("INBOX"), uids[1] + 1)));
}

#[tokio::test]
async fn move_and_idle_when_supported() {
    let (s, uids) = server(Personality::dovecot(), 2).await;
    let mut c = logged_in(&s).await;
    let sel = c.select("INBOX").await.unwrap();
    assert_eq!(sel.uidnext, Some(uids[1] + 1));
    let moved = c.uid_move(&uids[0].to_string(), "Trash").await.unwrap().unwrap();
    assert_eq!(moved.pairs, [(uids[0], 1)]);

    let s2 = s.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        s2.deliver("INBOX", &message(7, ""), &[]);
    });
    let seen = c.idle(Duration::from_secs(10), std::future::pending()).await.unwrap();
    assert!(seen.iter().any(|u| matches!(u, crate::Untagged::Exists(2))), "{seen:?}");
    // Woken by the caller, with nothing to report.
    let woke = c.idle(Duration::from_secs(10), tokio::time::sleep(Duration::from_millis(50))).await.unwrap();
    assert!(woke.is_empty(), "{woke:?}");
    c.noop().await.unwrap();
}

/// Starts a server that offers STARTTLS with a self-signed certificate, as
/// Proton Bridge does. `inject` is sent in plain text right after the OK.
async fn starttls_server(inject: &'static [u8]) -> std::net::SocketAddr {
    use std::sync::Arc;

    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio_rustls::rustls::pki_types::pem::PemObject;
    use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
    use tokio_rustls::rustls::{self, ServerConfig};

    let cert = CertificateDer::from_pem_slice(include_bytes!("../testdata/loopback-cert.pem")).unwrap();
    let key = PrivateKeyDer::from_pem_slice(include_bytes!("../testdata/loopback-key.pem")).unwrap();
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)
        .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut tcp, _) = listener.accept().await.unwrap();
        tcp.write_all(b"* OK [CAPABILITY IMAP4rev1 STARTTLS LOGINDISABLED] Bridge ready\r\n").await.unwrap();
        let mut line = String::new();
        let mut r = BufReader::new(&mut tcp);
        r.read_line(&mut line).await.unwrap();
        assert_eq!(line, "Y1 STARTTLS\r\n");
        drop(r);
        tcp.write_all(&[b"Y1 OK begin TLS\r\n".as_slice(), inject].concat()).await.unwrap();
        let Ok(tls) = acceptor.accept(tcp).await else { return };
        let mut tls = BufReader::new(tls);
        loop {
            line.clear();
            if tls.read_line(&mut line).await.unwrap_or(0) == 0 {
                return;
            }
            let (tag, command) = line.trim_end().split_once(' ').unwrap();
            let reply = match command {
                "CAPABILITY" => format!("* CAPABILITY IMAP4rev1 IDLE MOVE AUTH=PLAIN\r\n{tag} OK done\r\n"),
                c if c.starts_with("LOGIN ") => format!("{tag} OK logged in\r\n"),
                _ => format!("{tag} BAD what\r\n"),
            };
            tls.get_mut().write_all(reply.as_bytes()).await.unwrap();
        }
    });
    addr
}

#[tokio::test]
async fn starttls_on_loopback_accepts_self_signed_cert() {
    let addr = starttls_server(b"").await;
    let mut c = crate::connect_starttls("127.0.0.1", addr.port(), T).await.unwrap();
    assert!(c.has_capability("IDLE") && !c.has_capability("STARTTLS"), "asked again once encrypted");
    c.login("me@proton.me", "bridge").await.unwrap();
}

#[tokio::test]
async fn bytes_injected_before_handshake_abort_session() {
    let addr = starttls_server(b"* CAPABILITY IMAP4rev1 AUTH=PLAIN\r\n").await;
    let e = crate::connect_starttls("127.0.0.1", addr.port(), T).await.err().unwrap();
    assert!(matches!(e, Error::Protocol(_)), "{e}");
}

#[test]
fn detects_loopback_hosts() {
    for host in ["127.0.0.1", "localhost", "::1", "[::1]", "127.0.0.2"] {
        assert!(crate::is_loopback(host), "{host}");
    }
    for host in ["imap.163.com", "10.0.0.1", "127.0.0.1.example.com"] {
        assert!(!crate::is_loopback(host), "{host}");
    }
}

#[tokio::test]
async fn no_plain_text_without_starttls() {
    let (s, _) = server(Personality::dovecot(), 0).await;
    let c = connect_plain(s.addr(), T).await.unwrap();
    let e = c.starttls("127.0.0.1").await.err().unwrap();
    assert!(matches!(e, Error::Tls(_)), "{e}");
}

#[tokio::test]
async fn xoauth2_with_and_without_initial_response() {
    for p in [Personality::coremail(), Personality::gmail()] {
        let with_ir = p.capabilities.iter().any(|c| c == "SASL-IR");
        let (s, _) = server(p, 1).await;
        let mut c = connect_plain(s.addr(), T).await.unwrap();
        let e = c.authenticate_xoauth2("me@163.com", "expired").await.unwrap_err();
        assert!(matches!(&e, Error::No { text, .. } if text.contains("Invalid credentials")), "{e:?}");
        c.authenticate_xoauth2("me@163.com", "secret").await.unwrap();
        c.id(&[("name", "yoji")]).await.unwrap();
        assert_eq!(c.select("INBOX").await.unwrap().exists, 1, "SASL-IR: {with_ir}");
        assert!(s.log().iter().all(|l| !l.contains("secret")), "{:?}", s.log());
        let t = c.transcript();
        assert!(t.iter().any(|l| l.ends_with("AUTHENTICATE XOAUTH2 <token for me@163.com>")), "{t:?}");
        assert!(t.iter().all(|l| !l.contains("dXNlcj")), "the token is not in the transcript: {t:?}");
    }
}
