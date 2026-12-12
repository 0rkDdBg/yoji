//! Tests that drive the fake server with raw commands and check that it
//! behaves like imap.163.com.

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};

use crate::{FakeImap, Personality, coremail};

struct Raw {
    r: BufReader<OwnedReadHalf>,
    w: OwnedWriteHalf,
    n: u32,
}

impl Raw {
    async fn connect(server: &FakeImap) -> Raw {
        let (r, w) = TcpStream::connect(server.addr()).await.unwrap().into_split();
        let mut raw = Raw { r: BufReader::new(r), w, n: 0 };
        let greeting = raw.line().await;
        assert!(greeting.starts_with("* OK"), "{greeting}");
        raw
    }

    async fn line(&mut self) -> String {
        let mut buf = Vec::new();
        self.r.read_until(b'\n', &mut buf).await.unwrap();
        // Inline literals so a whole response reads as one string.
        let mut s = String::from_utf8_lossy(&buf).into_owned();
        if let Some(open) = s.trim_end().strip_suffix('}').and_then(|t| t.rfind('{')) {
            let n: usize = s.trim_end()[open + 1..s.trim_end().len() - 1].parse().unwrap();
            let mut lit = vec![0; n];
            self.r.read_exact(&mut lit).await.unwrap();
            s.push_str(&String::from_utf8_lossy(&lit));
            s.push_str(&Box::pin(self.line()).await);
        }
        s
    }

    /// Sends a command and returns every line up to and including the
    /// tagged one.
    async fn cmd(&mut self, command: &str) -> Vec<String> {
        self.n += 1;
        let tag = format!("T{}", self.n);
        self.w.write_all(format!("{tag} {command}\r\n").as_bytes()).await.unwrap();
        let mut lines = Vec::new();
        loop {
            let line = self.line().await;
            let done = line.starts_with(&format!("{tag} "));
            lines.push(line.trim_end().to_owned());
            if done {
                return lines;
            }
        }
    }

    async fn login(&mut self) {
        assert!(self.cmd("ID (\"name\" \"yoji\")").await.last().unwrap().contains("OK"));
        assert!(self.cmd("LOGIN \"me@163.com\" \"secret\"").await.last().unwrap().contains("OK"));
    }
}

async fn coremail_with_inbox(n: usize) -> (FakeImap, Vec<u32>) {
    let server = FakeImap::start(Personality::coremail()).await.unwrap();
    server.add_user("me@163.com", "secret");
    let uids = (0..n)
        .map(|i| {
            let raw =
                format!("Message-ID: <m{i}@x>\r\nSubject: hello {i}\r\nFrom: A <a@example.com>\r\n\r\nbody {i}\r\n");
            server.deliver_at("INBOX", raw.as_bytes(), &[], 1_792_200_000 + i as i64)
        })
        .collect();
    (server, uids)
}

#[tokio::test]
async fn coremail_requires_id_and_lacks_idle() {
    let (server, _) = coremail_with_inbox(2).await;
    let mut c = Raw::connect(&server).await;
    assert!(c.cmd("LOGIN me@163.com secret").await.last().unwrap().ends_with("OK LOGIN completed"));
    let no = c.cmd("EXAMINE INBOX").await;
    assert_eq!(no.last().unwrap(), "T2 NO EXAMINE Unsafe Login. Please contact kefu@188.com for help");
    c.cmd("ID (\"name\" \"yoji\")").await;
    let ok = c.cmd("SELECT INBOX").await;
    assert_eq!(ok[0], "* 2 EXISTS");
    assert!(!ok.iter().any(|l| l.contains("UIDNEXT")), "{ok:?}");
    assert_eq!(c.cmd("IDLE").await.last().unwrap(), "T5 BAD command not support");
    let status = c.cmd("STATUS INBOX (MESSAGES UIDNEXT UIDVALIDITY UNSEEN)").await;
    assert_eq!(status[0], "* STATUS \"INBOX\" (MESSAGES 2 UIDVALIDITY 1 UNSEEN 2)");
    assert_eq!(c.cmd("STATUS INBOX (UIDNEXT)").await[0], "* STATUS \"INBOX\" ()");
    assert_eq!(server.log()[0], "LOGIN me@163.com <password>");
}

#[tokio::test]
async fn list_and_xlist_like_163() {
    let (server, _) = coremail_with_inbox(0).await;
    let mut c = Raw::connect(&server).await;
    c.login().await;
    let list = c.cmd("LIST \"\" \"*\"").await;
    assert_eq!(list[0], "* LIST () \"/\" \"INBOX\"");
    assert_eq!(list[1], format!("* LIST (\\Drafts) \"/\" \"{}\"", coremail::DRAFTS));
    assert_eq!(list.len(), 9);
    let xlist = c.cmd("XLIST \"\" \"*\"").await;
    assert_eq!(xlist[0], "* XLIST (\\Inbox) \"/\" \"INBOX\"");
    assert!(xlist.contains(&format!("* XLIST (\\Spam) \"/\" \"{}\"", coremail::JUNK)));
    assert_eq!(c.cmd("LIST (SPECIAL-USE) \"\" \"*\"").await.len(), 5);
}

#[tokio::test]
async fn search_fetch_and_last_uid_echo() {
    let (server, uids) = coremail_with_inbox(3).await;
    let mut c = Raw::connect(&server).await;
    c.login().await;
    c.cmd("SELECT INBOX").await;
    let all = c.cmd("UID SEARCH ALL").await;
    assert_eq!(all[0], format!("* SEARCH {} {} {}", uids[0], uids[1], uids[2]));
    // n:* past the end still matches the last message, per RFC 3501 and 163.
    let past = c.cmd(&format!("UID SEARCH UID {}:*", uids[2] + 1)).await;
    assert_eq!(past[0], format!("* SEARCH {}", uids[2]));
    assert_eq!(c.cmd("UID FETCH * (UID)").await[0], format!("* 3 FETCH (UID {})", uids[2]));

    let f = c
        .cmd(&format!("UID FETCH {} (UID FLAGS INTERNALDATE RFC822.SIZE BODYSTRUCTURE BODY.PEEK[HEADER])", uids[0]))
        .await;
    assert!(f[0].starts_with(&format!("* 1 FETCH (UID {} FLAGS () INTERNALDATE \"", uids[0])), "{f:?}");
    assert!(f[0].contains("+0800\" RFC822.SIZE "), "{f:?}");
    assert!(f[0].contains("BODYSTRUCTURE (\"text\" \"plain\""), "{f:?}");
    assert!(f[0].contains("BODY[HEADER] {"), "{f:?}");
    assert!(f.iter().any(|l| l.contains("Subject: hello 0")));
    assert!(server.messages("INBOX")[0].1.is_empty(), "PEEK leaves \\Seen alone");

    c.cmd(&format!("UID FETCH {} (BODY[])", uids[0])).await;
    assert_eq!(server.messages("INBOX")[0].1, ["\\Seen"]);

    c.w.write_all(b"T9 UID SEARCH CHARSET UTF-8 SUBJECT {7}\r\n").await.unwrap();
    assert_eq!(c.line().await.trim_end(), "+ Ready for additional command text");
    let mut lines = Vec::new();
    c.w.write_all(b"hello 1\r\n").await.unwrap();
    loop {
        let l = c.line().await;
        let done = l.starts_with("T");
        lines.push(l);
        if done {
            break;
        }
    }
    assert_eq!(lines[0].trim_end(), format!("* SEARCH {}", uids[1]));
}

#[tokio::test]
async fn store_copy_and_uid_expunge_without_move() {
    let (server, uids) = coremail_with_inbox(3).await;
    let mut c = Raw::connect(&server).await;
    c.login().await;
    c.cmd("SELECT INBOX").await;
    let set = format!("{}:{}", uids[0], uids[1]);
    let stored = c.cmd(&format!("UID STORE {set} +FLAGS (\\Seen $Junk)")).await;
    assert_eq!(stored[0], format!("* 1 FETCH (FLAGS (\\Seen) UID {})", uids[0]));
    assert_eq!(
        c.cmd(&format!("UID MOVE {set} {}", coremail::TRASH)).await.last().unwrap(),
        "T5 BAD command not support"
    );
    let copied = c.cmd(&format!("UID COPY {set} \"{}\"", coremail::TRASH)).await;
    let first = 1_000_000;
    assert_eq!(copied[0], format!("T6 OK [COPYUID 4 {set} {first}:{}] COPY completed", first + 1));
    // A message marked deleted by another client must survive our UID EXPUNGE.
    server.set_flags("INBOX", uids[2], &["\\Deleted"]);
    c.cmd(&format!("UID STORE {set} +FLAGS.SILENT (\\Deleted)")).await;
    let expunged = c.cmd(&format!("UID EXPUNGE {set}")).await;
    assert_eq!(&expunged[..2], ["* 2 EXPUNGE", "* 1 EXPUNGE"]);
    assert_eq!(server.messages("INBOX").len(), 1);
    assert_eq!(server.messages(coremail::TRASH).len(), 2);
}

#[tokio::test]
async fn noop_reports_other_clients_changes() {
    let (server, uids) = coremail_with_inbox(2).await;
    let mut c = Raw::connect(&server).await;
    c.login().await;
    c.cmd("SELECT INBOX").await;
    server.expunge("INBOX", uids[0]);
    server.set_flags("INBOX", uids[1], &["\\Seen"]);
    let new = server.deliver("INBOX", b"Subject: new\r\n\r\nx\r\n", &[]);
    let noop = c.cmd("NOOP").await;
    assert_eq!(noop[0], "* 1 EXPUNGE");
    assert_eq!(noop[1], format!("* 1 FETCH (UID {} FLAGS (\\Seen))", uids[1]));
    assert_eq!(noop[2], "* 2 EXISTS");
    assert_eq!(c.cmd("UID SEARCH UNSEEN").await[0], format!("* SEARCH {new}"));
}

#[tokio::test]
async fn faults_rebuilds_and_disconnects() {
    let (server, _) = coremail_with_inbox(1).await;
    let mut c = Raw::connect(&server).await;
    c.login().await;
    server.fail_next("SELECT", "NO [UNAVAILABLE] try later");
    assert_eq!(c.cmd("SELECT INBOX").await.last().unwrap(), "T3 NO [UNAVAILABLE] try later");
    c.cmd("SELECT INBOX").await;
    server.rebuild("INBOX");
    assert_eq!(c.cmd("NOOP").await[0], "* BYE mailbox changed under you");

    let mut d = Raw::connect(&server).await;
    d.login().await;
    let sel = d.cmd("SELECT INBOX").await;
    assert!(sel.iter().any(|l| l.contains("[UIDVALIDITY 9]")), "{sel:?}");
    server.disconnect_all();
    let mut buf = String::new();
    let n = d.r.read_line(&mut buf).await.unwrap();
    assert_eq!(n, 0, "connection closed");
    assert!(server.max_connections() >= 1);
}

#[tokio::test]
async fn dovecot_has_idle_move_and_uidnext() {
    let server = FakeImap::start(Personality::dovecot()).await.unwrap();
    server.add_user("u", "p");
    server.deliver("INBOX", b"Subject: a\r\n\r\nx\r\n", &["$Label1"]);
    let mut c = Raw::connect(&server).await;
    c.cmd("LOGIN u p").await;
    let sel = c.cmd("SELECT INBOX").await;
    assert!(sel.contains(&"* OK [UIDNEXT 2] Predicted next UID".to_owned()), "{sel:?}");
    assert_eq!(server.messages("INBOX")[0].1, ["$Label1"]);
    let moved = c.cmd("UID MOVE 1 Trash").await;
    assert_eq!(moved, ["* OK [COPYUID 1700000004 1 1] Moved", "* 1 EXPUNGE", "T3 OK MOVE completed"]);

    c.w.write_all(b"T9 IDLE\r\n").await.unwrap();
    assert_eq!(c.line().await.trim_end(), "+ idling");
    server.deliver("INBOX", b"Subject: b\r\n\r\ny\r\n", &[]);
    assert_eq!(c.line().await.trim_end(), "* 1 EXISTS");
    c.w.write_all(b"DONE\r\n").await.unwrap();
    assert_eq!(c.line().await.trim_end(), "T9 OK IDLE terminated");
}
