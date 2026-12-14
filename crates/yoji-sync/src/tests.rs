//! Sync engine tests against fakeimap's 163 personality.

use std::time::Duration;

use fakeimap::{FakeImap, Personality, coremail, gmail};
use tokio::sync::mpsc;
use yoji_store::{Flags, NewAccount, OpKind, Role, Security, Store};

use crate::{AccountConfig, AccountHandle, Command, Db, Event, Server, SyncState, Timing, spawn_account};

struct World {
    server: FakeImap,
    db: Db,
    account: i64,
    events: mpsc::UnboundedReceiver<Event>,
    handle: Option<AccountHandle>,
    _dir: tempfile::TempDir,
}

fn mail(i: u32) -> Vec<u8> {
    format!(
        "Message-ID: <m{i}@example.com>\r\nDate: Sat, 17 Oct 2026 09:30:00 +0800\r\nFrom: =?utf-8?b?5byg5LyfIA==?= <zw@example.com>\r\nSubject: =?gb2312?B?u+HS6c2o1qo=?= {i}\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n第 {i} 封信的正文\r\n"
    )
    .into_bytes()
}

fn timing() -> Timing {
    Timing {
        inbox_poll: Duration::from_secs(3600),
        folder_poll: Duration::from_secs(3600),
        full_sweep: Duration::from_secs(3600),
        timeout: Duration::from_secs(5),
        header_chunk: 20,
        backfill_chunk: 40,
        retry_min: Duration::from_millis(50),
        retry_max: Duration::from_millis(200),
        // Most tests count commands, and the watcher's would get in the way.
        watch_interval: None,
        // Tests request syncs back to back.
        focus_gap: Duration::ZERO,
        ..Timing::default()
    }
}

async fn world(inbox: u32, password: &str) -> World {
    world_with(Personality::coremail(), inbox, password, timing()).await
}

async fn world_with(personality: Personality, inbox: u32, password: &str, timing: Timing) -> World {
    world_present(personality, inbox, password, timing, crate::Presence::default()).await
}

async fn world_present(
    personality: Personality,
    inbox: u32,
    password: &str,
    timing: Timing,
    presence: crate::Presence,
) -> World {
    world_secret(personality, inbox, crate::Secret::Password(password.into()), timing, presence).await
}

async fn world_secret(
    personality: Personality,
    inbox: u32,
    secret: crate::Secret,
    timing: Timing,
    presence: crate::Presence,
) -> World {
    let coremail = personality.require_id_for_select;
    let server = FakeImap::start(personality).await.unwrap();
    server.add_user("me@163.com", "secret");
    for i in 0..inbox {
        server.deliver("INBOX", &mail(i), if i % 3 == 0 { &["\\Seen"] } else { &[] });
    }
    if coremail {
        server.deliver(coremail::JUNK, &mail(1000), &[]);
    }
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let account = store
        .add_account(&NewAccount {
            email: "me@163.com".into(),
            display_name: "Me".into(),
            imap_host: "imap.163.com".into(),
            imap_port: 993,
            imap_security: Security::Tls,
            smtp_host: None,
            smtp_port: None,
            smtp_security: Security::Tls,
            username: "me@163.com".into(),
            auth: yoji_store::Auth::Password,
        })
        .unwrap();
    let db: Db = std::sync::Arc::new(std::sync::Mutex::new(store));
    let (tx, events) = mpsc::unbounded_channel();
    let config = AccountConfig {
        account,
        server: Server::Plain(server.addr()),
        username: "me@163.com".into(),
        secret,
        timing,
        never_junk: std::sync::Arc::new(std::sync::RwLock::new(vec![
            crate::SenderRule::parse("notifications@github.com -x-github-reason:ci_activity").unwrap(),
        ])),
        presence,
    };
    let handle = spawn_account(db.clone(), config, tx);
    World { server, db, account, events, handle: Some(handle), _dir: dir }
}

impl World {
    async fn wait(&mut self, what: &str, mut pred: impl FnMut(&Event) -> bool) -> Event {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            match tokio::time::timeout_at(deadline, self.events.recv()).await {
                Ok(Some(e)) if pred(&e) => return e,
                Ok(Some(_)) => {}
                Ok(None) => panic!("events closed while waiting for {what}"),
                Err(_) => panic!("timed out waiting for {what}"),
            }
        }
    }

    async fn idle(&mut self) {
        self.wait("idle", |e| matches!(e, Event::State { state: SyncState::Idle, .. })).await;
    }

    fn send(&self, c: Command) {
        assert!(self.handle.as_ref().unwrap().send(c));
    }

    /// Requests a sync and waits until it finishes.
    async fn sync(&mut self) {
        self.send(Command::SyncNow);
        self.wait("syncing", |e| matches!(e, Event::State { state: SyncState::Syncing, .. })).await;
        self.idle().await;
    }

    fn store<T>(&self, f: impl FnOnce(&mut Store) -> T) -> T {
        f(&mut self.db.lock().unwrap())
    }

    fn mailbox(&self, role: Role) -> i64 {
        self.store(|s| s.mailbox_by_role(self.account, role).unwrap().unwrap().id)
    }

    fn subjects(&self, mailbox: i64) -> Vec<String> {
        self.store(|s| s.list(mailbox, 0, 1000).unwrap()).into_iter().map(|r| r.subject.unwrap_or_default()).collect()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn first_sync_backfills_and_prefetches() {
    let mut w = world(95, "secret").await;
    w.idle().await;
    let inbox = w.mailbox(Role::Inbox);
    let subjects = w.subjects(inbox);
    assert_eq!(subjects.len(), 95);
    assert_eq!(subjects.iter().filter(|s| s.starts_with("会议通知 ")).count(), 95, "{:?}", &subjects[..3]);
    let mb = w.store(|s| s.mailbox(inbox).unwrap());
    assert!(mb.backfill_done);
    assert_eq!(mb.highest_uid, Some(w.server.messages("INBOX").last().unwrap().0));
    let counts = w.store(|s| s.counts(w.account).unwrap());
    assert_eq!(counts.iter().find(|c| c.mailbox_id == inbox).unwrap().unread, 95 - 32);
    // The 163 folders, with their names and roles.
    let names: Vec<(String, Option<Role>)> =
        w.store(|s| s.mailboxes(w.account).unwrap()).into_iter().map(|m| (m.name, m.role)).collect();
    assert!(names.contains(&("已删除".into(), Some(Role::Trash))));
    assert!(names.contains(&("广告邮件".into(), None)));
    assert_eq!(w.subjects(w.mailbox(Role::Junk)).len(), 1);
    // Bodies of recent inbox mail are on disk. Junk is not prefetched.
    let rows = w.store(|s| s.list(inbox, 0, 1000).unwrap());
    let fetched = rows.iter().filter(|r| w.store(|s| s.raw(r.message_id).unwrap()).is_some()).count();
    assert!(fetched >= 20, "{fetched}");
    assert!(rows.iter().any(|r| r.snippet.as_deref().is_some_and(|s| s.contains("封信的正文"))));
    let seen = w.server.messages("INBOX").iter().filter(|m| m.1.contains(&"\\Seen".to_owned())).count();
    assert_eq!(seen, 32, "prefetching left \\Seen alone");
    assert!(!w.server.log().iter().any(|l| l.contains("ENVELOPE")));
}

#[tokio::test(flavor = "multi_thread")]
async fn syncs_remote_mail_flags_and_deletions() {
    let mut w = world(5, "secret").await;
    w.idle().await;
    let inbox = w.mailbox(Role::Inbox);
    let uids: Vec<u32> = w.server.messages("INBOX").iter().map(|m| m.0).collect();

    let new_uid = w.server.deliver("INBOX", &mail(77), &[]);
    w.server.set_flags("INBOX", uids[1], &["\\Seen", "\\Flagged"]);
    w.server.expunge("INBOX", uids[2]);
    w.send(Command::SyncNow);
    let Event::NewMail { messages, .. } = w.wait("new mail", |e| matches!(e, Event::NewMail { .. })).await else {
        unreachable!()
    };
    assert_eq!(messages.len(), 1);
    let detail = w.store(|s| s.message(messages[0]).unwrap());
    assert_eq!(detail.subject.as_deref(), Some("会议通知 77"));
    assert_eq!(detail.from_name.as_deref(), Some("张伟"));
    let Event::FlagsChanged { changes, .. } = w.wait("flags", |e| matches!(e, Event::FlagsChanged { .. })).await else {
        unreachable!()
    };
    assert_eq!(changes.len(), 1);
    assert!(changes[0].new.contains(Flags::SEEN.union(Flags::FLAGGED)));
    w.idle().await;
    let subjects = w.subjects(inbox);
    assert_eq!(subjects.len(), 5);
    assert!(!subjects.contains(&"会议通知 2".to_owned()));
    let known: Vec<u32> = w.store(|s| s.known_uids(inbox, 1, 0).unwrap()).iter().map(|k| k.uid).collect();
    assert!(known.contains(&new_uid));
}

#[tokio::test(flavor = "multi_thread")]
async fn over_quota_op_fails_without_blocking_queue() {
    let mut w = world(3, "secret").await;
    w.idle().await;
    let (inbox, trash) = (w.mailbox(Role::Inbox), w.mailbox(Role::Trash));
    let rows = w.store(|s| s.list(inbox, 0, 10).unwrap());
    let unread = rows.iter().find(|r| !r.flags.contains(Flags::SEEN)).unwrap().clone();
    w.server.fail_next("UID COPY", "NO [OVERQUOTA] quota exceeded");
    w.store(|s| s.enqueue("copy", OpKind::Copy { dest: trash }, &[rows[0].location_id]).unwrap());
    w.store(|s| {
        s.enqueue("read", OpKind::Flags { add: Flags::SEEN, remove: Flags::NONE }, &[unread.location_id]).unwrap()
    });
    w.send(Command::OpsQueued);
    w.wait("copy refused", |e| matches!(e, Event::OpFailed { label, .. } if label == "copy")).await;
    let seen = |w: &World| w.server.messages("INBOX").iter().filter(|m| m.1.contains(&"\\Seen".to_owned())).count();
    until("the later op", || seen(&w) == 2).await;
    assert!(w.server.messages(coremail::TRASH).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn ops_and_undo_avoid_bare_expunge() {
    let mut w = world(4, "secret").await;
    w.idle().await;
    let (inbox, trash) = (w.mailbox(Role::Inbox), w.mailbox(Role::Trash));
    let rows = w.store(|s| s.list(inbox, 0, 10).unwrap());
    let (first, second) = (rows[0].location_id, rows[1].location_id);
    // Another client marked a message deleted. UID EXPUNGE must spare it.
    let other = w.server.messages("INBOX")[0].0;
    w.server.set_flags("INBOX", other, &["\\Deleted"]);

    w.store(|s| s.enqueue("delete", OpKind::Move { dest: trash }, &[first]).unwrap());
    w.store(|s| s.enqueue("read", OpKind::Flags { add: Flags::SEEN, remove: Flags::NONE }, &[second]).unwrap());
    assert_eq!(w.subjects(inbox).len(), 3, "the UI shows the delete at once");
    w.send(Command::OpsQueued);
    w.wait("trash synced", |e| matches!(e, Event::Changed { mailbox, .. } if *mailbox == trash)).await;
    w.idle().await;

    assert_eq!(w.server.messages("INBOX").len(), 3);
    assert!(w.server.messages("INBOX").iter().any(|m| m.0 == other), "the other client's \\Deleted message survived");
    assert_eq!(w.server.messages(coremail::TRASH).len(), 1);
    assert!(w.server.messages("INBOX").iter().any(|m| m.1.contains(&"\\Seen".to_owned())));
    assert!(!w.server.log().iter().any(|l| l == "EXPUNGE"), "{:?}", w.server.log());
    let in_trash = w.store(|s| s.known_uids(trash, 4, 0).unwrap());
    assert_eq!(in_trash.len(), 1, "the trash copy has its UID");

    // Undo (u) brings the deleted message back.
    let undone = w.store(|s| s.undo_last().unwrap().unwrap());
    assert_eq!(undone.label, "read");
    let undone = w.store(|s| s.undo_last().unwrap().unwrap());
    assert_eq!((undone.label.as_str(), undone.reversed), ("delete", 1));
    assert_eq!(w.subjects(inbox).len(), 4);
    w.send(Command::OpsQueued);
    w.wait("inbox synced", |e| matches!(e, Event::Changed { mailbox, .. } if *mailbox == inbox)).await;
    w.idle().await;
    assert_eq!(w.server.messages("INBOX").len(), 4);
    assert!(w.server.messages(coremail::TRASH).is_empty());
    let flags_of = |w: &World, msgid: &str| {
        let uid = w
            .server
            .messages("INBOX")
            .iter()
            .map(|m| m.0)
            .find(|&u| String::from_utf8_lossy(&w.server.raw("INBOX", u).unwrap()).contains(msgid));
        w.server.messages("INBOX").into_iter().find(|m| Some(m.0) == uid).unwrap().1
    };
    assert!(!flags_of(&w, "<m2@example.com>").contains(&"\\Seen".to_owned()), "mark-read was undone");
    assert!(flags_of(&w, "<m3@example.com>").contains(&"\\Seen".to_owned()), "the moved message kept its flags");
    w.sync().await;
    assert_eq!(w.subjects(inbox).len(), 4, "no duplicate after the move back");
}

#[tokio::test(flavor = "multi_thread")]
async fn refused_batch_split_without_loss() {
    let mut w = world(0, "secret").await;
    w.idle().await;
    for i in 0..12 {
        w.server.deliver("INBOX", &mail(i), &[]);
    }
    w.server.clear_log();
    w.server.fail_next("BODY.PEEK[HEADER]", "NO [SERVERBUG] cannot parse message");
    w.sync().await;
    assert_eq!(w.subjects(w.mailbox(Role::Inbox)).len(), 12);
    let header_fetches = w.server.log().iter().filter(|l| l.contains("BODY.PEEK[HEADER]")).count();
    assert_eq!(header_fetches, 3, "the whole batch, then its two halves");

    // A command refused outside any batch costs that mailbox one round, but
    // not the connection.
    w.server.deliver("INBOX", &mail(12), &[]);
    w.server.fail_next("UID FETCH * (UID)", "NO try later");
    w.sync().await;
    w.sync().await;
    assert_eq!(w.subjects(w.mailbox(Role::Inbox)).len(), 13);
    assert_eq!(
        w.server.log().iter().filter(|l| l.starts_with("LOGIN")).count(),
        0,
        "no reconnect since the log was cleared"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn unselectable_folder_waits_for_interval() {
    let mut w = world_with(Personality::dovecot(), 3, "secret", timing()).await;
    w.idle().await;
    w.server.create_mailbox("Locked", None);
    for _ in 0..20 {
        w.server.fail_next("\"Locked\"", "NO [NOPERM] no read right");
    }
    // A new connection lists the folder and checks every mailbox.
    w.server.clear_log();
    w.server.disconnect_all();
    w.send(Command::SyncNow);
    w.wait("offline", |e| matches!(e, Event::State { state: SyncState::Offline { .. }, .. })).await;
    w.idle().await;
    let tries = w.server.log().iter().filter(|l| l.starts_with("SELECT") && l.contains("Locked")).count();
    assert_eq!(tries, 1, "{:?}", w.server.log());
}

#[tokio::test(flavor = "multi_thread")]
async fn reconnects_and_resyncs_rebuilt_folder() {
    let mut w = world(3, "secret").await;
    w.idle().await;
    w.server.disconnect_all();
    w.server.deliver("INBOX", &mail(50), &[]);
    // Polling notices at the next check.
    w.send(Command::SyncNow);
    w.wait("offline", |e| matches!(e, Event::State { state: SyncState::Offline { .. }, .. })).await;
    w.idle().await;
    let inbox = w.mailbox(Role::Inbox);
    assert_eq!(w.subjects(inbox).len(), 4);

    let before = w.store(|s| s.list(inbox, 0, 10).unwrap());
    w.server.rebuild("INBOX");
    w.sync().await;
    // Sync again in case the first sync hit the BYE.
    w.sync().await;
    let after = w.store(|s| s.list(inbox, 0, 10).unwrap());
    assert_eq!(after.len(), 4);
    let ids = |rows: &[yoji_store::ListRow]| {
        let mut v: Vec<i64> = rows.iter().map(|r| r.message_id).collect();
        v.sort();
        v
    };
    assert_eq!(ids(&before), ids(&after), "the same messages, under new UIDs");
    assert_eq!(w.store(|s| s.mailbox(inbox).unwrap()).uidvalidity, Some(w.server.uidvalidity("INBOX")));
}

#[tokio::test(flavor = "multi_thread")]
async fn refused_login_waits_for_new_password() {
    let mut w = world(2, "wrong").await;
    w.wait("auth failure", |e| matches!(e, Event::State { state: SyncState::AuthFailed { .. }, .. })).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let logins = w.server.log().iter().filter(|l| l.starts_with("LOGIN")).count();
    assert_eq!(logins, 1, "no retry with the same password");
    w.send(Command::Retry { secret: Some(crate::Secret::Password("secret".into())) });
    w.idle().await;
    assert_eq!(w.subjects(w.mailbox(Role::Inbox)).len(), 2);
    let body = w.handle.as_ref().unwrap();
    let inbox = w.mailbox(Role::Inbox);
    let row = w.store(|s| s.list(inbox, 0, 1).unwrap())[0].clone();
    body.fetch_body(row.message_id).await.unwrap();
    assert!(w.store(|s| s.raw(row.message_id).unwrap()).is_some());
    w.handle.take().unwrap().shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn oauth_requests_token_per_login() {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    use crate::{Secret, TokenError, TokenSource};
    let withdrawn = TokenSource::new(|| async { Err(TokenError::Refused("invalid_grant".into())) });
    let mut w = world_secret(Personality::gmail(), 2, Secret::OAuth(withdrawn), timing(), Default::default()).await;
    w.wait(
        "auth failure",
        |e| matches!(e, Event::State { state: SyncState::AuthFailed { error }, .. } if error.contains("invalid_grant")),
    )
    .await;
    assert!(w.server.log().iter().all(|l| !l.starts_with("AUTHENTICATE")), "no token, nothing sent");
    // The fake server accepts the password as the access token.
    let asked = std::sync::Arc::new(AtomicUsize::new(0));
    let counted = asked.clone();
    let fresh = TokenSource::new(move || {
        counted.fetch_add(1, SeqCst);
        async { Ok("secret".to_owned()) }
    });
    w.send(Command::Retry { secret: Some(Secret::OAuth(fresh)) });
    w.idle().await;
    assert_eq!(w.subjects(w.mailbox(Role::Inbox)).len(), 2);
    assert!(asked.load(SeqCst) >= 1);
    let log = w.server.log();
    assert!(log.iter().any(|l| l == "AUTHENTICATE XOAUTH2 <token>"), "{log:?}");
    assert!(log.iter().all(|l| !l.starts_with("LOGIN")), "{log:?}");
    w.handle.take().unwrap().shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn body_fetch_preempts_backfill() {
    // One backfill step would be 150 header fetches. The body fetch comes
    // between two of them.
    let timing = Timing { backfill_chunk: 3000, ..timing() };
    let w = world_with(Personality::dovecot(), 3000, "secret", timing).await;
    let headers = |log: &[String]| log.iter().filter(|l| l.contains("BODY.PEEK[HEADER]")).count();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while headers(&w.server.log()) < 3 {
        assert!(tokio::time::Instant::now() < deadline, "the backfill never started");
        tokio::task::yield_now().await;
    }
    let inbox = w.mailbox(Role::Inbox);
    let row = w.store(|s| s.list(inbox, 0, 1).unwrap())[0].clone();
    let asked = headers(&w.server.log());
    w.handle.as_ref().unwrap().fetch_body(row.message_id).await.unwrap();
    let log = w.server.log();
    let at = log.iter().position(|l| l.contains("BODY.PEEK[]")).unwrap();
    assert!(headers(&log[..at]) < asked + 3, "asked after {asked}, {} header fetches first", headers(&log[..at]));
    assert!(w.store(|s| s.raw(row.message_id).unwrap()).is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn searches_server_for_missing_bodies() {
    // Nothing is prefetched, so only the headers are stored locally.
    let timing = Timing { prefetch_days: 0, ..timing() };
    let mut w = world_with(Personality::coremail(), 5, "secret", timing).await;
    w.idle().await;
    let (inbox, junk) = (w.mailbox(Role::Inbox), w.mailbox(Role::Junk));
    let sender = w.handle.as_ref().unwrap().sender();
    let q = yoji_search::parse("\"第 3 封信\"", yoji_store::now(), 0);
    let boxes = w.store(|s| s.server_search_mailboxes(w.account, &q).unwrap());
    assert_eq!(boxes, [inbox, junk], "the folders with mail, the inbox first");
    let hits = sender.search(boxes, &q).await.unwrap().unwrap();
    let hits: Vec<_> = hits.into_iter().map(|h| (h.mailbox, h.uidvalidity, h.uids)).collect();
    let rows = w.store(|s| s.search_server_hits(&q, &hits, 10).unwrap());
    assert_eq!(rows.iter().map(|r| r.subject.clone().unwrap_or_default()).collect::<Vec<_>>(), ["会议通知 3"]);
    assert!(w.server.log().iter().any(|l| l.starts_with("UID SEARCH CHARSET UTF-8 TEXT {")), "{:?}", w.server.log());
    // A search on headers alone needs nothing from the server.
    let headers = yoji_search::parse("from:zw is:unread", yoji_store::now(), 0);
    assert_eq!(sender.search(vec![inbox], &headers).await.unwrap(), None);
    // Syncing continues as before.
    w.server.deliver("INBOX", &mail(7), &[]);
    w.sync().await;
    assert_eq!(w.subjects(inbox).len(), 6);
}

#[tokio::test(flavor = "multi_thread")]
async fn manages_folders_on_server() {
    use crate::FolderChange;
    let mut w = world(4, "secret").await;
    w.idle().await;
    let inbox = w.mailbox(Role::Inbox);
    let sender = w.handle.as_ref().unwrap().sender();
    let names = |w: &World| -> Vec<String> {
        w.store(|s| s.mailboxes(w.account).unwrap()).into_iter().filter(|m| m.role.is_none()).map(|m| m.name).collect()
    };

    let made = sender.folder(FolderChange::Create { name: " 项目 ".into(), parent: None }).await.unwrap().unwrap();
    assert!(names(&w).contains(&"项目".to_owned()));
    assert!(w.server.messages("&mHl27g-").is_empty(), "made on the server, under its modified UTF-7 name");
    let inside =
        sender.folder(FolderChange::Create { name: "2026".into(), parent: Some(made) }).await.unwrap().unwrap();
    assert_eq!(w.store(|s| s.mailbox(inside).unwrap()).name, "项目/2026");
    let again = sender.folder(FolderChange::Create { name: "项目".into(), parent: None }).await;
    assert!(again.unwrap_err().contains("已经有"));
    let slash = sender.folder(FolderChange::Create { name: "a/b".into(), parent: None }).await;
    assert!(slash.is_err(), "one folder at a time");

    // Copied mail: the original stays, and undo cannot revert the copy.
    let rows = w.store(|s| s.list(inbox, 0, 10).unwrap());
    let locations: Vec<i64> = rows.iter().take(2).map(|r| r.location_id).collect();
    w.store(|s| s.enqueue("复制", OpKind::Copy { dest: inside }, &locations).unwrap());
    w.send(Command::OpsQueued);
    w.wait("copies seen", |e| matches!(e, Event::Changed { mailbox, .. } if *mailbox == inside)).await;
    w.idle().await;
    assert_eq!(w.subjects(inside).len(), 2);
    assert_eq!(w.subjects(inbox).len(), 4);
    assert_eq!(w.store(|s| s.undo_last().unwrap()).unwrap().irreversible, 1);

    // Rename: the subfolder moves along, and both keep their rows and mail.
    let renamed = sender.folder(FolderChange::Rename { mailbox: made, name: "客户".into() }).await.unwrap();
    assert_eq!(renamed, Some(made));
    assert_eq!(w.store(|s| s.mailbox(made).unwrap()).name, "客户");
    assert_eq!(w.store(|s| s.mailbox(inside).unwrap()).name, "客户/2026");
    assert!(!names(&w).iter().any(|n| n.starts_with("项目")), "{:?}", names(&w));
    assert_eq!(w.subjects(inside).len(), 2, "nothing was fetched again");
    w.sync().await;
    assert_eq!(w.subjects(inside).len(), 2);
    assert_eq!(w.server.messages("&W6JiNw-/2026").len(), 2);
    let taken = sender.folder(FolderChange::Rename { mailbox: inbox, name: "x".into() }).await;
    assert!(taken.is_err(), "the inbox keeps its name");

    // Delete: not while a subfolder exists, and never for a role folder.
    let full = sender.folder(FolderChange::Delete { mailbox: made }).await;
    assert!(full.unwrap_err().contains("里面还有文件夹"));
    assert!(sender.folder(FolderChange::Delete { mailbox: w.mailbox(Role::Trash) }).await.is_err());
    sender.folder(FolderChange::Delete { mailbox: inside }).await.unwrap();
    sender.folder(FolderChange::Delete { mailbox: made }).await.unwrap();
    assert!(!names(&w).iter().any(|n| n.starts_with("客户")));
    assert!(w.server.log().iter().any(|l| l.starts_with("DELETE ")), "{:?}", w.server.log());

    // Empty: only the trash and junk, and everything in them is removed.
    let junk = w.mailbox(Role::Junk);
    w.server.deliver(coremail::JUNK, &mail(1001), &[]);
    assert!(sender.folder(FolderChange::Empty { mailbox: inbox }).await.is_err());
    sender.folder(FolderChange::Empty { mailbox: junk }).await.unwrap();
    assert!(w.server.messages(coremail::JUNK).is_empty());
    assert!(w.subjects(junk).is_empty());
    assert_eq!(w.subjects(inbox).len(), 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn rescues_never_junk_senders() {
    let mut w = world(2, "secret").await;
    w.idle().await;
    let github = b"Message-ID: <pr@github.com>\r\nDate: Sat, 17 Oct 2026 09:30:00 +0800\r\nFrom: octocat <notifications@github.com>\r\nSubject: [octo-org/octo-repo] fix: idle timeout (PR #1)\r\nContent-Type: text/plain\r\n\r\nmerged\r\n";
    let ad = b"Message-ID: <ad@shop.example>\r\nDate: Sat, 17 Oct 2026 09:31:00 +0800\r\nFrom: Shop <ads@shop.example>\r\nSubject: sale\r\nContent-Type: text/plain\r\n\r\nbuy\r\n";
    w.server.deliver(coremail::JUNK, github, &[]);
    w.server.deliver(coremail::ADS, ad, &[]);
    w.send(Command::SyncNow);
    let Event::Rescued { messages, .. } = w.wait("rescue", |e| matches!(e, Event::Rescued { .. })).await else {
        unreachable!()
    };
    assert_eq!(messages.len(), 1);
    let inbox = w.mailbox(Role::Inbox);
    w.wait("inbox synced", |e| matches!(e, Event::Changed { mailbox, .. } if *mailbox == inbox)).await;
    w.idle().await;
    let in_inbox = w.server.messages("INBOX");
    assert_eq!(in_inbox.len(), 3);
    assert!(String::from_utf8_lossy(&w.server.raw("INBOX", in_inbox.last().unwrap().0).unwrap()).contains("octo-repo"));
    assert_eq!(w.server.messages(coremail::JUNK).len(), 1, "the other junk stays");
    assert_eq!(w.server.messages(coremail::ADS).len(), 1, "the ad stays");
    assert!(w.subjects(w.mailbox(Role::Inbox)).iter().any(|s| s.contains("octo-repo")));
    assert_eq!(w.store(|s| s.undo_last().unwrap()), None, "undo does not take it back to junk");
}

fn github(id: &str, reason: &str, auth: &str) -> Vec<u8> {
    format!(
        "Authentication-Results: mx1.example.net; {auth}\r\nMessage-ID: <{id}@github.com>\r\nDate: Sat, 17 Oct 2026 09:30:00 +0800\r\nFrom: octocat <notifications@github.com>\r\nSubject: [octo-org/octo-repo] {id}\r\nX-GitHub-Reason: {reason}\r\nContent-Type: text/plain\r\n\r\nbody\r\n"
    )
    .into_bytes()
}

/// The authentication results 163 adds to genuine GitHub mail, folded the way
/// 163 folds them.
const FROM_GITHUB: &str = "spf=pass smtp.mail=noreply@g\r\n\tithub.com; dkim=pass header.i=@github.com";

#[tokio::test(flavor = "multi_thread")]
async fn rescue_honors_conditions_skips_forgeries() {
    let mut w = world(2, "secret").await;
    w.idle().await;
    w.server.deliver(coremail::JUNK, &github("mention", "mention", FROM_GITHUB), &[]);
    // The test world's rule leaves CI mail in junk.
    w.server.deliver(coremail::JUNK, &github("ci", "ci_activity", FROM_GITHUB), &[]);
    w.server.deliver(coremail::JUNK, &github("forged", "mention", "spf=pass smtp.mail=a@evil.example; dkim=none"), &[]);
    w.send(Command::SyncNow);
    let Event::Note { text, .. } =
        w.wait("note", |e| matches!(e, Event::Note { text, .. } if text.contains("冒充"))).await
    else {
        unreachable!()
    };
    assert!(text.contains("forged"), "{text}");
    let Event::Rescued { messages, .. } = w.wait("rescue", |e| matches!(e, Event::Rescued { .. })).await else {
        unreachable!()
    };
    assert_eq!(messages.len(), 1);
    until("moved", || w.server.messages("INBOX").len() == 3).await;
    let moved = w.server.messages("INBOX").last().unwrap().0;
    assert!(String::from_utf8_lossy(&w.server.raw("INBOX", moved).unwrap()).contains("<mention@github.com>"));
    assert_eq!(w.server.messages(coremail::JUNK).len(), 3, "the CI mail, the forged one and the old junk stay");
}

#[tokio::test(flavor = "multi_thread")]
async fn racing_move_duplicate_removed_silently() {
    // Another client rescued the same mail at the same moment. 163 has no
    // MOVE, so both copied it to the inbox before either removed it.
    let mut w = world(2, "secret").await;
    w.idle().await;
    let mail = github("pr", "mention", FROM_GITHUB);
    w.server.deliver(coremail::JUNK, &mail, &[]);
    w.send(Command::SyncNow);
    w.wait("rescue", |e| matches!(e, Event::Rescued { .. })).await;
    let inbox = w.mailbox(Role::Inbox);
    w.wait("inbox synced", |e| matches!(e, Event::Changed { mailbox, .. } if *mailbox == inbox)).await;
    w.idle().await;
    let ours = w.server.messages("INBOX").last().unwrap().0;
    let theirs = w.server.deliver("INBOX", &mail, &[]);
    w.send(Command::SyncNow);
    let (mut noted, mut announced) = (false, false);
    loop {
        match w.wait("the copy noticed", |_| true).await {
            Event::NewMail { .. } => announced = true,
            Event::Note { text, .. } if text.contains("重复") => noted = true,
            Event::State { state: SyncState::Idle, .. } if noted => break,
            _ => {}
        }
    }
    assert!(!announced, "no card for mail that only moved");
    until("one copy left", || w.server.messages("INBOX").len() == 3).await;
    let left: Vec<u32> = w.server.messages("INBOX").into_iter().map(|m| m.0).collect();
    assert!(left.contains(&ours) && !left.contains(&theirs), "the lowest UID stays: {left:?}");
    w.sync().await;
    assert_eq!(w.subjects(inbox).iter().filter(|s| s.contains("pr")).count(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn junk_counts_mail_moved_from_inbox() {
    // 163 files mail in the inbox and moves some of it to junk minutes
    // later, after its notification card was shown, sometimes as two
    // copies.
    let mut w = world(2, "secret").await;
    w.idle().await;
    let alert = b"Message-ID: <alert@accounts.google.com>\r\nDate: Sat, 31 Oct 2026 21:00:00 +0800\r\nFrom: Google <no-reply@accounts.google.com>\r\nSubject: Security alert\r\nContent-Type: text/plain\r\n\r\nnew sign-in\r\n";
    let uid = w.server.deliver("INBOX", alert, &[]);
    w.send(Command::SyncNow);
    w.wait("new mail", |e| matches!(e, Event::NewMail { .. })).await;
    w.idle().await;
    w.server.expunge("INBOX", uid);
    w.server.deliver(coremail::JUNK, alert, &[]);
    w.server.deliver(coremail::JUNK, alert, &[]);
    w.server.deliver(coremail::JUNK, &mail(9), &[]);
    w.sync().await;
    let (account, junk) = (w.account, w.mailbox(Role::Junk));
    let counts = w.store(|s| s.counts(account).unwrap());
    assert_eq!(counts.iter().find(|c| c.mailbox_id == junk).unwrap().from_inbox, 1);
    let rows = w.store(|s| s.list(junk, 0, 100).unwrap());
    let alerts: Vec<_> = rows.iter().filter(|r| r.subject.as_deref() == Some("Security alert")).collect();
    assert_eq!(alerts.len(), 1, "two copies, one row");
    assert!(alerts[0].from_inbox);
    assert_eq!(rows.iter().filter(|r| r.from_inbox).count(), 1, "junk that came straight there is not counted");
}

#[tokio::test(flavor = "multi_thread")]
async fn indexes_synced_mail_with_body() {
    let mut w = world(3, "secret").await;
    w.idle().await;
    while crate::index_step(&w.db, 50).unwrap() > 0 {}
    let q = yoji_search::parse("封信的正文 from:zw", 0, 0);
    let hits = w.store(|s| s.search(&q, 10).unwrap());
    assert_eq!(hits.len(), 3, "bodies prefetched by the sync are searchable");
    let q = yoji_search::parse("会议通知 in:垃圾邮件", 0, 0);
    assert_eq!(w.store(|s| s.search(&q, 10).unwrap()).len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn refused_headers_fetched_later() {
    let mut w = world(1, "secret").await;
    w.idle().await;
    let inbox = w.mailbox(Role::Inbox);
    let refuse = |w: &World, times: usize| {
        for _ in 0..times {
            w.server.fail_next("BODY.PEEK[HEADER]", "NO [SERVERBUG] cannot parse message");
        }
    };
    // Refused once: the message is skipped, then found as a hole by the flag
    // check in the same pass and fetched again.
    w.server.deliver("INBOX", &mail(1), &[]);
    refuse(&w, 1);
    w.sync().await;
    assert_eq!(w.subjects(inbox).len(), 2);

    // Refused every time: the message is left for the next full sweep and is
    // not requested again on every poll.
    w.server.deliver("INBOX", &mail(2), &[]);
    refuse(&w, 2);
    w.sync().await;
    assert_eq!(w.subjects(inbox).len(), 2);
    w.server.clear_log();
    w.sync().await;
    assert_eq!(w.subjects(inbox).len(), 2);
    assert!(!w.server.log().iter().any(|l| l.contains("BODY.PEEK[HEADER]")), "{:?}", w.server.log());
}

#[tokio::test(flavor = "multi_thread")]
async fn empty_fetch_retries_with_fewer_items() {
    let mut w = world(0, "secret").await;
    w.idle().await;
    let inbox = w.mailbox(Role::Inbox);
    // 163 replies OK and sends no data for some messages.
    let nothing = "OK Fetch completed";
    w.server.deliver("INBOX", &mail(1), &[]);
    w.server.fail_next("BODYSTRUCTURE BODY.PEEK[HEADER]", nothing);
    w.sync().await;
    assert_eq!(w.subjects(inbox), ["会议通知 1"], "headers without BODYSTRUCTURE");

    // Not even the headers: listed by date and size, without a subject.
    w.server.deliver("INBOX", &mail(2), &[]);
    w.server.fail_next("BODYSTRUCTURE BODY.PEEK[HEADER]", nothing);
    w.server.fail_next("RFC822.SIZE BODY.PEEK[HEADER])", nothing);
    w.sync().await;
    let rows = w.store(|s| s.list(inbox, 0, 10).unwrap());
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().any(|r| r.subject.is_none() && r.from_addr.is_none()));
}

#[tokio::test(flavor = "multi_thread")]
async fn watcher_reports_changes_without_polling() {
    for personality in [Personality::coremail(), Personality::dovecot()] {
        let has_idle = personality.idle;
        let timing = Timing {
            watch_interval: Some(Duration::from_millis(100)),
            watch_max: Duration::from_millis(200),
            ..timing()
        };
        let mut w = world_with(personality, 1, "secret", timing).await;
        w.idle().await;
        // Polls are an hour apart, so only the watcher can pick these up.
        let uid = w.server.deliver("INBOX", &mail(9), &[]);
        let Event::NewMail { messages, .. } = w.wait("new mail", |e| matches!(e, Event::NewMail { .. })).await else {
            unreachable!()
        };
        assert_eq!(messages.len(), 1);
        w.idle().await;
        // Read in another client, so the notification card can be dismissed.
        w.server.set_flags("INBOX", uid, &["\\Seen"]);
        w.wait("read elsewhere", |e| matches!(e, Event::FlagsChanged { .. })).await;
        let log = w.server.log();
        assert_eq!(log.iter().any(|l| l == "IDLE"), has_idle, "IDLE where the server has it");
        assert_eq!(log.iter().any(|l| l.starts_with("STATUS")), !has_idle, "STATUS otherwise");
        assert!(!log.iter().any(|l| l == "NOOP"));
    }
}

#[test]
fn backoff_doubles_up_to_cap() {
    let s = Duration::from_secs;
    assert_eq!(crate::backed_off(s(60), 0, s(300)), s(60));
    assert_eq!(crate::backed_off(s(60), 2, s(300)), s(240));
    assert_eq!(crate::backed_off(s(60), 9, s(300)), s(300));
    assert_eq!(crate::backed_off(s(60), 99, s(300)), s(300));
    assert_eq!(crate::backed_off(s(60), 3, s(10)), s(60), "never below the usual interval");
    // The watcher after a change or after the window regains focus.
    let after: Vec<Duration> = (0..6).map(|q| crate::backed_off(s(1), q, s(10))).collect();
    assert_eq!(after, [s(1), s(2), s(4), s(8), s(10), s(10)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn focus_flicker_triggers_single_sync() {
    let (presence_handle, presence) = crate::Presence::new(false);
    let timing = Timing { focus_gap: Duration::from_millis(500), ..timing() };
    let mut w = world_present(Personality::coremail(), 1, "secret", timing, presence).await;
    w.idle().await;
    // The session's own first pass counts as a focus-triggered sync.
    tokio::time::sleep(Duration::from_millis(600)).await;
    let inbox_checks = |w: &World| w.server.log().iter().filter(|l| *l == "SELECT \"INBOX\"").count();

    presence_handle.set_focused(true);
    w.server.clear_log();
    w.send(Command::Focused);
    w.send(Command::Focused);
    w.send(Command::SyncNow);
    w.wait("syncing", |e| matches!(e, Event::State { state: SyncState::Syncing, .. })).await;
    w.idle().await;
    assert_eq!(inbox_checks(&w), 1, "{:?}", w.server.log());
    let selects: Vec<String> = w.server.log().into_iter().filter(|l| l.starts_with("SELECT")).collect();
    assert!(selects.len() >= 8, "every folder: {selects:?}");

    // A refresh is never held back.
    w.server.clear_log();
    w.sync().await;
    assert_eq!(inbox_checks(&w), 1, "a refresh right after");

    tokio::time::sleep(Duration::from_millis(600)).await;
    w.server.clear_log();
    w.send(Command::Focused);
    w.wait("syncing", |e| matches!(e, Event::State { state: SyncState::Syncing, .. })).await;
    w.idle().await;
    assert_eq!(inbox_checks(&w), 1, "focus again once the gap has passed");
}

#[tokio::test(flavor = "multi_thread")]
async fn refresh_resets_watcher_backoff() {
    let (handle, presence) = crate::Presence::new(true);
    let timing =
        Timing { watch_interval: Some(Duration::from_millis(100)), watch_max: Duration::from_secs(3600), ..timing() };
    let mut w = world_present(Personality::coremail(), 1, "secret", timing, presence).await;
    w.idle().await;
    // Quiet checks at 0.1, 0.2, 0.4, 0.8, 1.6 s… The next is seconds away.
    tokio::time::sleep(Duration::from_millis(2000)).await;
    w.server.clear_log();
    handle.refreshed();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let statuses = w.server.log().iter().filter(|l| l.starts_with("STATUS")).count();
    assert!(statuses >= 2, "at once, then 0.1 s later: {:?}", w.server.log());
}

/// Waits until `f` holds, checking every 50 ms.
async fn until(what: &str, mut f: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !f() {
        assert!(tokio::time::Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn smtp_of(f: &fakeimap::smtp::FakeSmtp) -> crate::Smtp {
    crate::Smtp {
        server: yoji_smtp::Server {
            host: "127.0.0.1".into(),
            port: f.addr().port(),
            security: yoji_smtp::Security::Plain,
        },
        user: "me@163.com".into(),
        secret: crate::Secret::Password("secret".into()),
        timeout: Duration::from_secs(5),
    }
}

/// Returns the UIDs and flags of messages in a server mailbox that contain
/// `needle`.
fn on_server(w: &World, mailbox: &str, needle: &str) -> Vec<(u32, Vec<String>)> {
    w.server
        .messages(mailbox)
        .into_iter()
        .filter(|(uid, _)| {
            let raw = w.server.raw(mailbox, *uid).unwrap_or_default();
            String::from_utf8_lossy(&raw).contains(needle)
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn reply_drafted_saved_and_sent() {
    let timing = Timing { sent_copy_checks: vec![Duration::from_millis(100); 3], ..timing() };
    let mut w = world_with(Personality::coremail(), 3, "secret", timing).await;
    w.idle().await;
    let smtp = fakeimap::smtp::FakeSmtp::start("me@163.com", "secret").await.unwrap();
    // 163 keeps a copy of the mail it sends.
    smtp.save_to(&w.server, coremail::SENT);
    let inbox = w.mailbox(Role::Inbox);
    let row = w
        .store(|s| s.list(inbox, 0, 10).unwrap())
        .into_iter()
        .find(|r| r.subject.as_deref() == Some("会议通知 2"))
        .unwrap();
    let sender = w.handle.as_ref().unwrap().sender();
    sender.fetch_body(row.message_id).await.unwrap();

    let draft = crate::new_draft(
        &w.db,
        w.account,
        crate::Start::Reply { message: row.message_id, all: false, only: None },
        480,
    )
    .unwrap();
    let d = w.store(|s| s.draft(draft).unwrap());
    assert_eq!(d.subject, "Re: 会议通知 2");
    assert_eq!(d.to.iter().map(|a| a.addr.as_str()).collect::<Vec<_>>(), ["zw@example.com"]);
    assert_eq!(d.in_reply_to.as_deref(), Some("m2@example.com"));
    assert!(d.quote_text.as_deref().unwrap().contains("> 第 2 封信的正文"), "{:?}", d.quote_text);

    // With text selected in the original, only that text is quoted, as text.
    let only = Some("\n第 2 封\r\n信的\n".to_owned());
    let part =
        crate::new_draft(&w.db, w.account, crate::Start::Reply { message: row.message_id, all: false, only }, 480);
    let p = w.store(|s| s.draft(part.unwrap()).unwrap());
    assert_eq!(p.quote_text.as_deref().unwrap().lines().skip(1).collect::<Vec<_>>(), ["> 第 2 封", "> 信的"]);
    let html = p.quote_html.as_deref().unwrap();
    assert!(html.contains("第 2 封<br>\n信的") && !html.contains("正文"), "{html}");
    w.store(|s| s.delete_draft(p.id).unwrap());

    // A copy goes to 草稿箱, and the next copy replaces it.
    let edit = |body: &str| yoji_store::DraftEdit {
        to: d.to.clone(),
        bcc: vec![yoji_store::Addr { name: None, addr: "hidden@example.com".into() }],
        subject: d.subject.clone(),
        body: body.into(),
        include_quote: true,
        ..Default::default()
    };
    w.store(|s| s.edit_draft(draft, &edit("<p>第一稿</p>")).unwrap());
    assert!(crate::save_copy(&w.db, draft, 480).unwrap());
    assert!(!crate::save_copy(&w.db, draft, 480).unwrap(), "unchanged, no new copy");
    w.send(Command::OpsQueued);
    until("the first copy", || on_server(&w, coremail::DRAFTS, "In-Reply-To: <m2@example.com>").len() == 1).await;
    let copy = on_server(&w, coremail::DRAFTS, "In-Reply-To: <m2@example.com>");
    assert!(copy[0].1.contains(&"\\Draft".to_owned()), "{copy:?}");
    let raw = String::from_utf8(w.server.raw(coremail::DRAFTS, copy[0].0).unwrap()).unwrap();
    assert!(raw.contains("Bcc: hidden@example.com"), "a draft keeps Bcc");
    w.store(|s| s.edit_draft(draft, &edit("<p>第二稿</p>")).unwrap());
    assert!(crate::save_copy(&w.db, draft, 480).unwrap());
    w.send(Command::OpsQueued);
    until("the second copy alone", || {
        let all = w.server.messages(coremail::DRAFTS);
        all.len() == 1 && all[0].0 != copy[0].0
    })
    .await;

    crate::send(&w.db, &smtp_of(&smtp), draft, 480, &sender, false).await.unwrap();
    let sent = smtp.deliveries();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].to, ["zw@example.com", "hidden@example.com"]);
    let text = String::from_utf8_lossy(&sent[0].data).into_owned();
    assert!(!text.contains("hidden@"), "no Bcc in what is sent");
    assert!(text.contains("In-Reply-To: <m2@example.com>"));
    let parsed = yoji_mime::parse(&sent[0].data, yoji_mime::Hints::default()).unwrap();
    let body = parsed.text.unwrap();
    assert!(body.contains("第二稿") && body.contains("> 第 2 封信的正文"), "{body}");
    assert!(w.store(|s| s.draft(draft)).is_err(), "the draft is gone");
    until("the draft copy deleted", || w.server.messages(coremail::DRAFTS).is_empty()).await;
    until("answered on the server", || {
        w.server.messages("INBOX").iter().any(|(_, f)| f.contains(&"\\Answered".to_owned()))
    })
    .await;
    // The server kept a copy, so yoji learns not to append one.
    until("learned", || w.store(|s| s.account_settings(w.account).unwrap().sent_copy).is_some()).await;
    assert_eq!(w.store(|s| s.account_settings(w.account).unwrap().sent_copy), Some(yoji_store::SentCopy::Server));
    assert_eq!(w.server.messages(coremail::SENT).len(), 1, "one copy, the server's");
    let sent_box = w.mailbox(Role::Sent);
    until("the copy synced", || w.subjects(sent_box) == ["Re: 会议通知 2"]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn files_sent_mail_without_server_copy() {
    let timing = Timing { sent_copy_checks: vec![Duration::from_millis(100); 2], ..timing() };
    let mut w = world_with(Personality::coremail(), 1, "secret", timing).await;
    w.idle().await;
    let smtp = fakeimap::smtp::FakeSmtp::start("me@163.com", "secret").await.unwrap();
    let sender = w.handle.as_ref().unwrap().sender();
    let mailto = yoji_compose::parse_mailto("mailto:hmm@example.com?subject=%E4%BD%A0%E5%A5%BD").unwrap();
    for n in 0..2 {
        let draft =
            crate::new_draft(&w.db, w.account, crate::Start::New { mailto: Some(mailto.clone()) }, 480).unwrap();
        let mut d = w.store(|s| s.draft(draft).unwrap());
        d.body = format!("<p>第 {n} 封</p>");
        w.store(|s| {
            s.edit_draft(
                draft,
                &yoji_store::DraftEdit { to: d.to, subject: d.subject, body: d.body, ..Default::default() },
            )
            .unwrap()
        });
        crate::send(&w.db, &smtp_of(&smtp), draft, 480, &sender, false).await.unwrap();
        until("filed in 已发送", || w.server.messages(coremail::SENT).len() == n + 1).await;
    }
    assert_eq!(w.store(|s| s.account_settings(w.account).unwrap().sent_copy), Some(yoji_store::SentCopy::Client));
    let raw = w.server.raw(coremail::SENT, w.server.messages(coremail::SENT)[1].0).unwrap();
    assert!(String::from_utf8_lossy(&raw).contains("Subject: =?UTF-8?B?5L2g5aW9?="));

    // A failed send waits in the outbox and is not retried automatically.
    smtp.refuse_recipient("hmm@example.com");
    let draft = crate::new_draft(&w.db, w.account, crate::Start::New { mailto: Some(mailto) }, 480).unwrap();
    let e = crate::send(&w.db, &smtp_of(&smtp), draft, 480, &sender, false).await.unwrap_err();
    assert!(matches!(e, crate::SendError::Smtp(yoji_smtp::Error::Recipient { .. })), "{e:?}");
    let outbox = w.store(|s| s.outbox().unwrap());
    assert_eq!((outbox.len(), outbox[0].unsure), (1, false));
    assert_eq!(smtp.deliveries().len(), 2);

    // Deferred by the server: nothing was sent, and it is retried
    // automatically.
    smtp.reject_data(Some("451 4.7.1 Greylisted, try again later"));
    let later = yoji_compose::parse_mailto("mailto:lily@example.com?subject=greylisted").unwrap();
    let draft = crate::new_draft(&w.db, w.account, crate::Start::New { mailto: Some(later) }, 480).unwrap();
    let before = yoji_store::now();
    let e = crate::send(&w.db, &smtp_of(&smtp), draft, 480, &sender, false).await.unwrap_err();
    let crate::SendError::Again { at, .. } = e else { panic!("{e:?}") };
    assert!((before + crate::RETRY_AFTER[0]..=yoji_store::now() + crate::RETRY_AFTER[0]).contains(&at));
    let d = w.store(|s| s.draft(draft).unwrap());
    assert_eq!((d.state.as_str(), d.send_at), ("retry", Some(at)));
    assert!(d.error.as_deref().is_some_and(|e| e.contains("Greylisted")), "{:?}", d.error);
    assert_eq!(smtp.deliveries().len(), 2);
    smtp.reject_data(None);
    assert!(w.store(|s| s.unschedule(draft).unwrap()), "taken back while it waits");

    // Scheduled: withdrawn in time, it is not sent. When due, it is sent from
    // another address of the account, with the login as envelope sender.
    let mut settings = w.store(|s| s.account_settings(w.account).unwrap());
    settings.identities =
        vec![yoji_store::Identity { name: "李雷（工作）".into(), addr: "work@example.com".into() }];
    w.store(|s| s.set_account_settings(w.account, &settings).unwrap());
    let mailto = yoji_compose::parse_mailto("mailto:lily@example.com?subject=later").unwrap();
    let draft = crate::new_draft(&w.db, w.account, crate::Start::New { mailto: Some(mailto) }, 480).unwrap();
    w.store(|s| s.set_draft_identity(draft, Some("李雷（工作）"), Some("work@example.com")).unwrap());
    let d = w.store(|s| s.draft(draft).unwrap());
    let edit = yoji_store::DraftEdit { to: d.to, subject: d.subject, receipt: true, ..Default::default() };
    w.store(|s| s.edit_draft(draft, &edit).unwrap());
    w.store(|s| s.schedule_send(draft, yoji_store::now() - 1, 480, true).unwrap());
    assert!(w.store(|s| s.unschedule(draft).unwrap()));
    let e = crate::send(&w.db, &smtp_of(&smtp), draft, 480, &sender, true).await.unwrap_err();
    assert_eq!(e, crate::SendError::TakenBack);
    w.store(|s| s.schedule_send(draft, yoji_store::now() - 1, 480, true).unwrap());
    crate::send(&w.db, &smtp_of(&smtp), draft, 480, &sender, true).await.unwrap();
    let sent = smtp.deliveries();
    assert_eq!(sent.len(), 3);
    assert_eq!(sent[2].from, "me@163.com");
    let text = String::from_utf8_lossy(&sent[2].data).into_owned();
    assert!(text.contains("<work@example.com>\r\nTo: lily@example.com"), "{text}");
    assert!(text.contains("Disposition-Notification-To: "), "{text}");
}

/// Saves an OpenPGP key in the store, with or without its secret part.
fn keep_key(w: &World, key: &yoji_crypto::openpgp::Key, secret: bool) {
    let k = yoji_store::CryptoKey {
        fingerprint: key.info.fingerprint.clone(),
        kind: "pgp".into(),
        addrs: key.info.addrs.clone(),
        label: key.info.user_ids[0].clone(),
        public: key.public_bytes(),
        secret: key.secret_bytes().filter(|_| secret),
        created: Some(key.info.created),
        expires: None,
        source: "import".into(),
        added: 0,
    };
    w.store(|s| s.save_key(&k).unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn encrypted_mail_and_reply_stay_sealed() {
    let mut w = world(1, "secret").await;
    w.idle().await;
    let smtp = fakeimap::smtp::FakeSmtp::start("me@163.com", "secret").await.unwrap();
    let sender = w.handle.as_ref().unwrap().sender();
    let me = yoji_crypto::openpgp::generate(Some("李雷"), "me@163.com", "pass").unwrap();
    let zw = yoji_crypto::openpgp::generate(Some("张伟"), "zw@example.com", "pass").unwrap();
    keep_key(&w, &me, true);
    keep_key(&w, &zw, false);
    w.store(|s| s.set_key_passphrase(Some("pass".into())));

    let mailto = yoji_compose::parse_mailto("mailto:zw@example.com?subject=plans").unwrap();
    let draft = crate::new_draft(&w.db, w.account, crate::Start::New { mailto: Some(mailto) }, 480).unwrap();
    let d = w.store(|s| s.draft(draft).unwrap());
    let edit = yoji_store::DraftEdit {
        to: d.to.clone(),
        subject: d.subject.clone(),
        body: "<p>机密的计划</p>".into(),
        crypto: Some("pgp".into()),
        sign: true,
        encrypt: true,
        ..Default::default()
    };
    w.store(|s| s.edit_draft(draft, &edit).unwrap());
    assert!(!crate::save_copy(&w.db, draft, 480).unwrap(), "no copy in the clear on the server");

    crate::send(&w.db, &smtp_of(&smtp), draft, 480, &sender, false).await.unwrap();
    let sent = smtp.deliveries();
    let text = String::from_utf8_lossy(&sent[0].data).into_owned();
    assert!(text.contains("Content-Type: multipart/encrypted;"), "{text}");
    assert!(text.contains("Autocrypt: addr=me@163.com; keydata="), "{text}");
    assert!(text.contains("Subject: plans"), "{text}");
    let theirs = yoji_crypto::Keyring::new(&[me.public_bytes()], &[zw.secret_bytes().unwrap()], Some("pass"), vec![]);
    let opened = yoji_crypto::open(&sent[0].data, &theirs);
    let sec = opened.security.unwrap();
    assert_eq!(sec.signature.unwrap().state, yoji_crypto::SignState::Good);
    let body = yoji_mime::parse(&opened.raw.unwrap(), yoji_mime::Hints::default()).unwrap().html.unwrap();
    assert!(body.contains("机密的计划"), "{body}");

    // The local copy opens with the sender's own key. A reply to it is
    // encrypted too, and quotes its contents.
    let sent_box = w.mailbox(Role::Sent);
    until("the sent copy", || w.subjects(sent_box) == ["plans"]).await;
    let copy = w.store(|s| s.list(sent_box, 0, 1).unwrap())[0].message_id;
    let reply =
        crate::new_draft(&w.db, w.account, crate::Start::Reply { message: copy, all: false, only: None }, 480).unwrap();
    let r = w.store(|s| s.draft(reply).unwrap());
    assert_eq!((r.crypto.as_deref(), r.sign, r.encrypt), (Some("pgp"), true, true));
    assert!(r.quote_text.as_deref().unwrap().contains("机密的计划"), "{:?}", r.quote_text);

    // A recipient without a local key: the draft waits in the outbox, unsent.
    let mailto = yoji_compose::parse_mailto("mailto:nokey@example.com?subject=x").unwrap();
    let draft = crate::new_draft(&w.db, w.account, crate::Start::New { mailto: Some(mailto) }, 480).unwrap();
    let d = w.store(|s| s.draft(draft).unwrap());
    let edit = yoji_store::DraftEdit {
        to: d.to,
        subject: d.subject,
        crypto: Some("pgp".into()),
        encrypt: true,
        ..Default::default()
    };
    w.store(|s| s.edit_draft(draft, &edit).unwrap());
    let e = crate::send(&w.db, &smtp_of(&smtp), draft, 480, &sender, false).await.unwrap_err();
    assert!(e.to_string().contains("nokey@example.com"), "{e}");
    assert_eq!(smtp.deliveries().len(), 1);
    assert_eq!(w.store(|s| s.outbox().unwrap()).len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn forward_keeps_attachments() {
    let mut w = world(0, "secret").await;
    let raw = b"Message-ID: <att@example.com>\r\nFrom: a@example.com\r\nTo: me@163.com\r\nSubject: =?UTF-8?B?5oql5ZGK?=\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nsee attached\r\n--b\r\nContent-Type: application/pdf; name=\"q.pdf\"\r\nContent-Disposition: attachment; filename=\"q.pdf\"\r\nContent-Transfer-Encoding: base64\r\n\r\nJVBERi0=\r\n--b--\r\n";
    w.server.deliver("INBOX", raw, &[]);
    w.idle().await;
    let inbox = w.mailbox(Role::Inbox);
    let row = w.store(|s| s.list(inbox, 0, 10).unwrap())[0].clone();
    w.handle.as_ref().unwrap().fetch_body(row.message_id).await.unwrap();
    let draft = crate::new_draft(&w.db, w.account, crate::Start::Forward { message: row.message_id }, 480).unwrap();
    let d = w.store(|s| s.draft(draft).unwrap());
    assert_eq!(d.subject, "Fw: 报告");
    assert!(d.to.is_empty());
    assert_eq!(d.attachments.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["q.pdf"]);
    assert_eq!(w.store(|s| s.draft_attachment_data(draft).unwrap())[0].2, b"%PDF-");
    assert!(d.quote_text.unwrap().contains("发件人：a@example.com"));

    // Opening yoji's own copy from the Drafts folder continues the draft.
    w.store(|s| {
        s.edit_draft(draft, &yoji_store::DraftEdit { subject: d.subject.clone(), ..Default::default() }).unwrap()
    });
    crate::save_copy(&w.db, draft, 480).unwrap();
    w.send(Command::OpsQueued);
    let drafts = w.mailbox(Role::Drafts);
    w.send(Command::CheckMailbox(drafts));
    until("the copy listed", || w.store(|s| s.list(drafts, 0, 10).unwrap()).iter().any(|r| !r.pending)).await;
    let copy = w.store(|s| s.list(drafts, 0, 10).unwrap())[0].message_id;
    assert_eq!(crate::draft_from_message(&w.db, copy).unwrap(), draft);
    // A draft written elsewhere becomes a new draft, with its attachment.
    w.store(|s| s.delete_draft(draft).unwrap());
    w.server.deliver(coremail::DRAFTS, b"Message-ID: <web@163.com>\r\nFrom: me@163.com\r\nTo: x@example.com\r\nBcc: y@example.com\r\nSubject: web\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>hi<img src=\"https://t.example/p.gif\"></p>\r\n", &["\\Draft"]);
    w.send(Command::CheckMailbox(drafts));
    until("the web draft", || w.subjects(drafts).contains(&"web".to_owned())).await;
    let web =
        w.store(|s| s.list(drafts, 0, 10).unwrap()).into_iter().find(|r| r.subject.as_deref() == Some("web")).unwrap();
    w.handle.as_ref().unwrap().fetch_body(web.message_id).await.unwrap();
    let id = crate::draft_from_message(&w.db, web.message_id).unwrap();
    let d = w.store(|s| s.draft(id).unwrap());
    assert_eq!((d.msgid.as_str(), d.server_copy, d.bcc.len()), ("web@163.com", Some(web.message_id), 1));
    assert!(d.body.contains("hi") && !d.body.contains("t.example"), "made safe: {}", d.body);
}

#[tokio::test(flavor = "multi_thread")]
async fn gmail_labels_share_one_message() {
    let mut w = world_with(Personality::gmail(), 4, "secret", timing()).await;
    w.idle().await;
    let (inbox, all, trash) = (w.mailbox(Role::Inbox), w.mailbox(Role::All), w.mailbox(Role::Trash));
    assert_eq!((w.subjects(inbox).len(), w.subjects(all).len()), (4, 4));
    let important = w.store(|s| s.mailboxes(w.account).unwrap()).into_iter().find(|m| m.path_wire == gmail::IMPORTANT);
    assert!(important.is_some_and(|m| !m.selectable), "Important is not synced");
    let rows = w.store(|s| s.list(inbox, 0, 10).unwrap());
    assert_eq!(w.store(|s| s.message(rows[0].message_id).unwrap()).locations.len(), 2, "one message, two places");
    let all_flags = |w: &World, message: i64| {
        let rows = w.store(|s| s.list(all, 0, 10).unwrap());
        rows.iter().find(|r| r.message_id == message).map(|r| r.flags)
    };

    // Read in the inbox means read in All Mail too, without waiting for a
    // sweep.
    let unread = rows.iter().find(|r| !r.flags.contains(Flags::SEEN)).unwrap().clone();
    w.store(|s| {
        s.enqueue("read", OpKind::Flags { add: Flags::SEEN, remove: Flags::NONE }, &[unread.location_id]).unwrap()
    });
    w.send(Command::OpsQueued);
    w.wait("All Mail checked", |e| matches!(e, Event::Changed { mailbox, .. } if *mailbox == all)).await;
    assert!(all_flags(&w, unread.message_id).unwrap().contains(Flags::SEEN));

    // Archive: removed from the inbox, still once in All Mail.
    let archived = rows.iter().find(|r| r.message_id != unread.message_id).unwrap().clone();
    w.store(|s| s.enqueue("archive", OpKind::Move { dest: all }, &[archived.location_id]).unwrap());
    assert_eq!(w.subjects(all).len(), 4, "no placeholder next to the copy that is there");
    w.send(Command::OpsQueued);
    w.wait("inbox done", |e| matches!(e, Event::Changed { mailbox, .. } if *mailbox == inbox)).await;
    w.idle().await;
    assert_eq!((w.server.messages("INBOX").len(), w.server.messages(gmail::ALL).len()), (3, 4));
    assert_eq!((w.subjects(inbox).len(), w.subjects(all).len()), (3, 4));

    // Delete: moved to the trash, and removed from All Mail immediately.
    let left = w.store(|s| s.list(inbox, 0, 10).unwrap());
    let deleted = left[0].clone();
    w.store(|s| s.enqueue("delete", OpKind::Move { dest: trash }, &[deleted.location_id]).unwrap());
    w.send(Command::OpsQueued);
    w.wait("All Mail checked", |e| matches!(e, Event::Changed { mailbox, .. } if *mailbox == all)).await;
    w.idle().await;
    assert_eq!(w.server.messages(gmail::ALL).len(), 3);
    assert_eq!(w.server.messages(gmail::TRASH).len(), 1);
    assert_eq!(all_flags(&w, deleted.message_id), None);
    assert_eq!(w.subjects(trash).len(), 1);

    // Permanent deletion from the inbox goes through the trash. Expunging in
    // the inbox would only remove the label and leave the message in All
    // Mail.
    let doomed = w.store(|s| s.list(inbox, 0, 10).unwrap())[0].clone();
    w.store(|s| s.enqueue("delete for good", OpKind::Expunge, &[doomed.location_id]).unwrap());
    w.send(Command::OpsQueued);
    w.wait("All Mail checked", |e| matches!(e, Event::Changed { mailbox, .. } if *mailbox == all)).await;
    w.idle().await;
    assert_eq!(w.server.messages("INBOX").len(), 1);
    assert_eq!(w.server.messages(gmail::ALL).len(), 2);
    assert_eq!(w.server.messages(gmail::TRASH).len(), 1, "only the one deleted before");
    assert_eq!(all_flags(&w, doomed.message_id), None);
    let detail = w.store(|s| s.message(doomed.message_id));
    assert!(detail.is_err() || detail.unwrap().locations.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn forward_as_file_redirect_and_receipt() {
    let mut w = world(0, "secret").await;
    let raw = b"Return-Path: <b@example.com>\r\nDelivered-To: me@163.com\r\nMessage-ID: <ask@example.com>\r\nFrom: Boss <boss@example.com>\r\nTo: me@163.com\r\nDisposition-Notification-To: boss@example.com\r\nSubject: =?UTF-8?B?5oql5ZGK?=\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nplease read\r\n";
    w.server.deliver("INBOX", raw, &[]);
    w.idle().await;
    let inbox = w.mailbox(Role::Inbox);
    let row = w.store(|s| s.list(inbox, 0, 10).unwrap())[0].clone();
    w.handle.as_ref().unwrap().fetch_body(row.message_id).await.unwrap();

    // Forward as attachment: the whole message, as a .eml.
    let start = crate::Start::ForwardAttached { messages: vec![row.message_id] };
    let draft = crate::new_draft(&w.db, w.account, start, 480).unwrap();
    let d = w.store(|s| s.draft(draft).unwrap());
    assert_eq!((d.subject.as_str(), d.quote_text.is_none()), ("Fw: 报告", true));
    let files = w.store(|s| s.draft_attachment_data(draft).unwrap());
    assert_eq!((files[0].0.as_str(), files[0].1.as_str()), ("报告.eml", "message/rfc822"));
    assert!(files[0].2.ends_with(b"please read\r\n"));

    // Edit as new: its recipients, subject and text, as a new message.
    let draft = crate::new_draft(&w.db, w.account, crate::Start::Again { message: row.message_id }, 480).unwrap();
    let d = w.store(|s| s.draft(draft).unwrap());
    assert_eq!((d.subject.as_str(), d.to[0].addr.as_str(), d.plain), ("报告", "me@163.com", true));
    assert!(d.body.contains("please read") && d.in_reply_to.is_none());
    assert_ne!(d.msgid, "ask@example.com");

    let smtp = fakeimap::smtp::FakeSmtp::start("me@163.com", "secret").await.unwrap();
    let to = [yoji_compose::Address { name: None, addr: "lily@example.com".into() }];
    let out = crate::redirect(&w.db, row.message_id, &to, 1_792_281_600, 480).unwrap();
    crate::send_now(&smtp_of(&smtp), &out).await.unwrap();
    let out = crate::receipt(&w.db, row.message_id, 1_792_281_600, 480).unwrap();
    crate::send_now(&smtp_of(&smtp), &out).await.unwrap();
    let sent = smtp.deliveries();
    assert_eq!((sent[0].from.as_str(), sent[0].to.as_slice()), ("me@163.com", &["lily@example.com".to_owned()][..]));
    let text = String::from_utf8_lossy(&sent[0].data).into_owned();
    assert!(text.starts_with("Resent-From: ") && text.lines().next().unwrap().contains("me@163.com"), "{text}");
    assert!(text.contains("From: Boss <boss@example.com>") && !text.contains("Delivered-To"), "{text}");
    assert_eq!(sent[1].to, ["boss@example.com"]);
    let text = String::from_utf8_lossy(&sent[1].data).into_owned();
    assert!(
        text.contains("Original-Message-ID: <ask@example.com>") && text.contains("Final-Recipient: rfc822; me@163.com")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn receipt_marked_where_keywords_stored() {
    for (personality, keeps) in [(Personality::dovecot(), true), (Personality::coremail(), false)] {
        let mut w = world_with(personality, 1, "secret", timing()).await;
        w.idle().await;
        let inbox = w.mailbox(Role::Inbox);
        let message = w.store(|s| s.list(inbox, 0, 10).unwrap())[0].message_id;
        let msgid = w.store(|s| s.message(message).unwrap()).msgid.unwrap();
        w.store(|s| s.answer_receipt(message, &msgid, true, "receipt").unwrap());
        w.send(Command::OpsQueued);
        w.wait("marked", |e| matches!(e, Event::Changed { mailbox, .. } if *mailbox == inbox)).await;
        let flags = w.server.messages("INBOX")[0].1.clone();
        assert_eq!(flags.contains(&"$MDNSent".to_owned()), keeps, "{flags:?}");
        assert!(w.store(|s| s.failed_ops_since(0).unwrap()).is_empty());
        let asked = w.server.log().iter().any(|l| l.contains("$MDNSent"));
        assert_eq!(asked, keeps, "163 is not asked to keep a keyword it cannot");
        // The local state matches the server.
        w.sync().await;
        assert_eq!(w.store(|s| s.mdn_sent(message).unwrap()), keeps);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn imports_mbox_into_folder() {
    let mut w = world(2, "secret").await;
    w.idle().await;
    let inbox = w.mailbox(Role::Inbox);
    let mut file = yoji_mime::mbox::entry(b"From: a@example.com\nSubject: one\n\nFrom the past\n", "a@example.com", 0);
    file.extend(yoji_mime::mbox::entry(b"From: b@example.com\r\nSubject: two\r\n\r\nhi\r\n", "", 1_792_281_600));
    let messages = yoji_mime::mbox::split(&file);
    let (account, n) = crate::import(&w.db, inbox, messages).unwrap();
    assert_eq!((account, n), (w.account, 2));
    let subjects = w.subjects(inbox);
    assert!(
        subjects.contains(&"one".to_owned()) && subjects.contains(&"two".to_owned()),
        "shown at once: {subjects:?}"
    );
    w.send(Command::OpsQueued);
    w.wait("inbox synced", |e| matches!(e, Event::Changed { mailbox, .. } if *mailbox == inbox)).await;
    w.idle().await;
    let on_server = w.server.messages("INBOX");
    assert_eq!(on_server.len(), 4);
    let raw = w.server.raw("INBOX", on_server[2].0).unwrap();
    assert_eq!(raw, b"From: a@example.com\r\nSubject: one\r\n\r\nFrom the past\r\n", "CRLF, the From line given back");
    assert!(on_server[3].1.contains(&"\\Seen".to_owned()));
    assert_eq!(w.subjects(inbox).len(), 4, "one row each once synced");
}
