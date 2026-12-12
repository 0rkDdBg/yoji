//! Fake IMAP server for testing yoji's sync engine.
//!
//! It implements the subset of IMAP4rev1 that a mail client uses. A
//! [`Personality`] enables the quirks of a real server. Coremail (163)
//! requires ID before SELECT and lacks IDLE, MOVE and UIDNEXT. Dovecot
//! supports all of them. Tests change mailbox contents through [`FakeImap`]
//! while the client is connected, and can inject failures.
//!
//! The server listens on plain TCP on 127.0.0.1 only. TLS is a concern of the
//! client's transport layer.

mod parse;
mod session;
pub mod smtp;
mod structure;

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::net::TcpListener;
use tokio::sync::{Notify, watch};

pub use parse::format_internal_date;

/// Behaviour of the real server to imitate.
#[derive(Debug, Clone)]
pub struct Personality {
    pub greeting: String,
    pub capabilities: Vec<String>,
    /// Whether SELECT and EXAMINE fail with "Unsafe Login" until the client
    /// has sent ID, as on Coremail.
    pub require_id_for_select: bool,
    pub uidnext_in_status: bool,
    pub uidnext_in_select: bool,
    pub idle: bool,
    pub move_command: bool,
    pub uidplus: bool,
    pub xlist: bool,
    /// Whether PERMANENTFLAGS includes `\*`. Without it, keywords are
    /// dropped.
    pub keywords: bool,
    /// Time zone offset used for INTERNALDATE.
    pub tz_offset_minutes: i64,
    pub first_uid: u32,
    /// Mailboxes of a new account, as (wire name, special-use attribute,
    /// UIDVALIDITY).
    pub mailboxes: Vec<(String, Option<String>, u32)>,
    /// Whether the server follows Gmail semantics. Every folder except All
    /// Mail, Trash and Spam is a label on the single message in All Mail.
    /// Copies share flags. Expunging removes a label and does nothing in All
    /// Mail. Copying to Trash or Spam removes the message from every label.
    pub gmail: bool,
}

impl Personality {
    /// Returns a personality that imitates imap.163.com.
    pub fn coremail() -> Personality {
        let caps = "IMAP4rev1 XLIST SPECIAL-USE ID LITERAL+ STARTTLS APPENDLIMIT=71680000 XAPPLEPUSHSERVICE UIDPLUS X-CM-EXT-1 SASL-IR AUTH=XOAUTH2";
        let mb = |name: &str, special: Option<&str>, v: u32| (name.to_owned(), special.map(str::to_owned), v);
        Personality {
            greeting: "* OK Coremail System IMap Server Ready(163com[fake])".into(),
            capabilities: caps.split(' ').map(str::to_owned).collect(),
            require_id_for_select: true,
            uidnext_in_status: false,
            uidnext_in_select: false,
            idle: false,
            move_command: false,
            uidplus: true,
            xlist: true,
            keywords: false,
            tz_offset_minutes: 480,
            first_uid: 1_000_000,
            gmail: false,
            mailboxes: vec![
                mb("INBOX", None, 1),
                mb(coremail::DRAFTS, Some("\\Drafts"), 2),
                mb(coremail::SENT, Some("\\Sent"), 3),
                mb(coremail::TRASH, Some("\\Trash"), 4),
                mb(coremail::JUNK, Some("\\Junk"), 5),
                mb(coremail::VIRUS, None, 6),
                mb(coremail::ADS, None, 7),
                mb(coremail::SUBSCRIPTIONS, None, 8),
            ],
        }
    }

    /// Returns a standards-compliant server with IDLE, MOVE and keywords.
    pub fn dovecot() -> Personality {
        let caps = "IMAP4rev1 SASL-IR LOGIN-REFERRALS ID ENABLE IDLE SORT LITERAL+ MOVE SPECIAL-USE UIDPLUS AUTH=PLAIN";
        let mb = |name: &str, special: Option<&str>, v: u32| (name.to_owned(), special.map(str::to_owned), v);
        Personality {
            greeting: "* OK [CAPABILITY IMAP4rev1 LITERAL+ SASL-IR ID ENABLE IDLE AUTH=PLAIN] Dovecot ready.".into(),
            capabilities: caps.split(' ').map(str::to_owned).collect(),
            require_id_for_select: false,
            uidnext_in_status: true,
            uidnext_in_select: true,
            idle: true,
            move_command: true,
            uidplus: true,
            xlist: false,
            keywords: true,
            tz_offset_minutes: 0,
            first_uid: 1,
            gmail: false,
            mailboxes: vec![
                mb("INBOX", None, 1_700_000_001),
                mb("Drafts", Some("\\Drafts"), 1_700_000_002),
                mb("Sent", Some("\\Sent"), 1_700_000_003),
                mb("Trash", Some("\\Trash"), 1_700_000_004),
                mb("Junk", Some("\\Junk"), 1_700_000_005),
                mb("Archive", Some("\\Archive"), 1_700_000_006),
            ],
        }
    }
}

impl Personality {
    /// Returns a personality that imitates imap.gmail.com, with labels as
    /// folders under `[Gmail]/`, X-GM-EXT-1, IDLE, MOVE and CONDSTORE.
    pub fn gmail() -> Personality {
        let caps = "IMAP4rev1 UNSELECT IDLE NAMESPACE QUOTA ID XLIST CHILDREN X-GM-EXT-1 UIDPLUS COMPRESS=DEFLATE ENABLE MOVE CONDSTORE ESEARCH UTF8=ACCEPT LIST-EXTENDED LIST-STATUS LITERAL- SPECIAL-USE APPENDLIMIT=35651584";
        let mb = |name: &str, special: Option<&str>, v: u32| (name.to_owned(), special.map(str::to_owned), v);
        Personality {
            greeting: "* OK Gimap ready for requests from 127.0.0.1 fake".into(),
            capabilities: caps.split(' ').map(str::to_owned).collect(),
            require_id_for_select: false,
            uidnext_in_status: true,
            uidnext_in_select: true,
            idle: true,
            move_command: true,
            uidplus: true,
            xlist: true,
            keywords: true,
            tz_offset_minutes: 0,
            first_uid: 1,
            gmail: true,
            mailboxes: vec![
                mb("INBOX", None, 1),
                mb(gmail::PARENT, Some("\\Noselect"), 2),
                mb(gmail::ALL, Some("\\All"), 3),
                mb(gmail::DRAFTS, Some("\\Drafts"), 4),
                mb(gmail::IMPORTANT, Some("\\Important"), 5),
                mb(gmail::SENT, Some("\\Sent"), 6),
                mb(gmail::SPAM, Some("\\Junk"), 7),
                mb(gmail::STARRED, Some("\\Flagged"), 8),
                mb(gmail::TRASH, Some("\\Trash"), 9),
            ],
        }
    }
}

/// Gmail folder names for an English-language account.
pub mod gmail {
    pub const PARENT: &str = "[Gmail]";
    pub const ALL: &str = "[Gmail]/All Mail";
    pub const DRAFTS: &str = "[Gmail]/Drafts";
    pub const IMPORTANT: &str = "[Gmail]/Important";
    pub const SENT: &str = "[Gmail]/Sent Mail";
    pub const SPAM: &str = "[Gmail]/Spam";
    pub const STARRED: &str = "[Gmail]/Starred";
    pub const TRASH: &str = "[Gmail]/Trash";
}

/// 163 folder names as sent on the wire, in modified UTF-7.
pub mod coremail {
    /// 草稿箱
    pub const DRAFTS: &str = "&g0l6P3ux-";
    /// 已发送
    pub const SENT: &str = "&XfJT0ZAB-";
    /// 已删除
    pub const TRASH: &str = "&XfJSIJZk-";
    /// 垃圾邮件
    pub const JUNK: &str = "&V4NXPpCuTvY-";
    /// 病毒文件夹
    pub const VIRUS: &str = "&dcVr0mWHTvZZOQ-";
    /// 广告邮件
    pub const ADS: &str = "&Xn9USpCuTvY-";
    /// 订阅邮件
    pub const SUBSCRIPTIONS: &str = "&i6KWBZCuTvY-";
}

#[derive(Debug, Clone)]
pub(crate) struct Msg {
    pub uid: u32,
    pub flags: BTreeSet<String>,
    pub internal_date: i64,
    pub raw: Arc<[u8]>,
    /// Gmail ID shared by every copy (label) of the same message. Always 0
    /// on other servers.
    pub gm_id: u64,
}

#[derive(Debug, Clone)]
pub(crate) struct Mbox {
    pub name: String,
    pub special: Option<String>,
    pub uidvalidity: u32,
    pub uidnext: u32,
    pub msgs: Vec<Msg>,
}

impl Mbox {
    pub fn unseen(&self) -> usize {
        self.msgs.iter().filter(|m| !m.flags.contains("\\Seen")).count()
    }
}

pub(crate) struct World {
    pub personality: Personality,
    pub users: Vec<(String, String)>,
    pub mailboxes: Vec<Mbox>,
    pub next_validity: u32,
    pub next_gm_id: u64,
    pub log: Vec<String>,
    pub faults: Vec<(String, String)>,
    pub connections: usize,
    pub max_connections: usize,
}

impl World {
    pub fn mailbox(&self, name: &str) -> Option<&Mbox> {
        self.mailboxes.iter().find(|m| same_name(&m.name, name))
    }

    pub fn mailbox_mut(&mut self, name: &str) -> Option<&mut Mbox> {
        self.mailboxes.iter_mut().find(|m| same_name(&m.name, name))
    }

    /// Removes and returns the fault queued for `command`, if any. A fault
    /// matches by command name or by a substring of the logged command line.
    pub fn take_fault(&mut self, command: &str, line: &str) -> Option<String> {
        let i = self.faults.iter().position(|(c, _)| c.eq_ignore_ascii_case(command) || line.contains(c.as_str()))?;
        Some(self.faults.remove(i).1)
    }

    pub fn add(&mut self, mailbox: &str, raw: &[u8], flags: &[&str], internal_date: i64) -> Option<u32> {
        let keywords = self.personality.keywords;
        let flags: BTreeSet<String> =
            flags.iter().filter(|f| keywords || f.starts_with('\\')).map(|f| canonical_flag(f)).collect();
        let gm_id = if self.personality.gmail {
            self.next_gm_id += 1;
            self.next_gm_id
        } else {
            0
        };
        let uid = self.push(mailbox, raw.into(), flags.clone(), internal_date, gm_id)?;
        if gm_id != 0
            && self.is_label(mailbox)
            && let Some(all) = self.special("\\All")
        {
            self.push(&all, raw.into(), flags, internal_date, gm_id);
        }
        Some(uid)
    }

    fn push(
        &mut self,
        mailbox: &str,
        raw: Arc<[u8]>,
        flags: BTreeSet<String>,
        internal_date: i64,
        gm_id: u64,
    ) -> Option<u32> {
        let mb = self.mailbox_mut(mailbox)?;
        let uid = mb.uidnext;
        mb.uidnext += 1;
        mb.msgs.push(Msg { uid, flags, internal_date, raw, gm_id });
        Some(uid)
    }

    /// Returns the name of the mailbox with this special-use attribute.
    pub fn special(&self, attr: &str) -> Option<String> {
        self.mailboxes.iter().find(|m| m.special.as_deref() == Some(attr)).map(|m| m.name.clone())
    }

    /// Returns whether a Gmail folder is a label rather than a location of
    /// its own.
    pub fn is_label(&self, mailbox: &str) -> bool {
        self.mailbox(mailbox)
            .is_some_and(|m| !matches!(m.special.as_deref(), Some("\\All" | "\\Trash" | "\\Junk" | "\\Noselect")))
    }

    /// Performs a Gmail COPY. The message gets the label `dest`, or moves to
    /// Trash or Spam and loses every label. Returns its UID in `dest`.
    pub fn gmail_copy(&mut self, m: &Msg, dest: &str) -> Option<u32> {
        if let Some(there) = self.mailbox(dest)?.msgs.iter().find(|x| x.gm_id == m.gm_id) {
            return Some(there.uid);
        }
        let leaving = matches!(self.mailbox(dest)?.special.as_deref(), Some("\\Trash" | "\\Junk"));
        if leaving {
            for mb in self.mailboxes.iter_mut().filter(|mb| mb.name != dest) {
                mb.msgs.retain(|x| x.gm_id != m.gm_id);
            }
        }
        let uid = self.push(dest, m.raw.clone(), m.flags.clone(), m.internal_date, m.gm_id)?;
        // Moving out of Trash or Spam into a label puts it back in All Mail.
        if !leaving
            && self.is_label(dest)
            && let Some(all) = self.special("\\All")
            && !self.mailbox(&all)?.msgs.iter().any(|x| x.gm_id == m.gm_id)
        {
            self.push(&all, m.raw.clone(), m.flags.clone(), m.internal_date, m.gm_id);
        }
        Some(uid)
    }

    /// Applies `flags` to every copy of a Gmail message, since Gmail flags
    /// belong to the message.
    pub fn share_flags(&mut self, gm_id: u64, flags: &BTreeSet<String>) {
        if gm_id == 0 {
            return;
        }
        for mb in &mut self.mailboxes {
            for x in mb.msgs.iter_mut().filter(|x| x.gm_id == gm_id) {
                x.flags = flags.clone();
            }
        }
    }
}

/// Compares mailbox names. INBOX is case-insensitive and other names are not.
fn same_name(a: &str, b: &str) -> bool {
    if a.eq_ignore_ascii_case("INBOX") { b.eq_ignore_ascii_case("INBOX") } else { a == b }
}

pub(crate) fn canonical_flag(f: &str) -> String {
    match f.to_ascii_lowercase().as_str() {
        "\\seen" => "\\Seen".into(),
        "\\answered" => "\\Answered".into(),
        "\\flagged" => "\\Flagged".into(),
        "\\deleted" => "\\Deleted".into(),
        "\\draft" => "\\Draft".into(),
        "\\recent" => "\\Recent".into(),
        _ => f.to_owned(),
    }
}

pub(crate) struct Shared {
    pub world: Mutex<World>,
    /// Notified whenever mailbox contents change, for IDLE.
    pub changed: Notify,
    pub kill: watch::Sender<u64>,
}

impl Shared {
    pub fn world(&self) -> MutexGuard<'_, World> {
        self.world.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Running fake server. A clone is another handle to the same server.
#[derive(Clone)]
pub struct FakeImap {
    shared: Arc<Shared>,
    addr: SocketAddr,
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

impl FakeImap {
    /// Starts a server on a free local port.
    pub async fn start(personality: Personality) -> std::io::Result<FakeImap> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let first_uid = personality.first_uid;
        let mailboxes = personality
            .mailboxes
            .iter()
            .map(|(name, special, v)| Mbox {
                name: name.clone(),
                special: special.clone(),
                uidvalidity: *v,
                uidnext: first_uid,
                msgs: vec![],
            })
            .collect();
        let next_validity = personality.mailboxes.iter().map(|m| m.2).max().unwrap_or(0) + 1;
        let shared = Arc::new(Shared {
            world: Mutex::new(World {
                personality,
                users: vec![],
                mailboxes,
                next_validity,
                next_gm_id: 0,
                log: vec![],
                faults: vec![],
                connections: 0,
                max_connections: 0,
            }),
            changed: Notify::new(),
            kill: watch::channel(0).0,
        });
        let accept = shared.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(session::run(accept.clone(), stream));
            }
        });
        Ok(FakeImap { shared, addr })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn add_user(&self, user: &str, password: &str) {
        self.shared.world().users.push((user.into(), password.into()));
    }

    fn changed(&self) {
        self.shared.changed.notify_waiters();
    }

    /// Delivers a message dated now and returns its UID.
    pub fn deliver(&self, mailbox: &str, raw: &[u8], flags: &[&str]) -> u32 {
        self.deliver_at(mailbox, raw, flags, now())
    }

    pub fn deliver_at(&self, mailbox: &str, raw: &[u8], flags: &[&str], internal_date: i64) -> u32 {
        let uid = self.shared.world().add(mailbox, raw, flags, internal_date).expect("no such mailbox");
        self.changed();
        uid
    }

    /// Changes a message's flags, as another client would.
    pub fn set_flags(&self, mailbox: &str, uid: u32, flags: &[&str]) {
        {
            let mut w = self.shared.world();
            let keywords = w.personality.keywords;
            let mb = w.mailbox_mut(mailbox).expect("no such mailbox");
            let m = mb.msgs.iter_mut().find(|m| m.uid == uid).expect("no such uid");
            m.flags = flags.iter().filter(|f| keywords || f.starts_with('\\')).map(|f| canonical_flag(f)).collect();
            let (gm_id, flags) = (m.gm_id, m.flags.clone());
            w.share_flags(gm_id, &flags);
        }
        self.changed();
    }

    /// Expunges a message, as another client would.
    pub fn expunge(&self, mailbox: &str, uid: u32) {
        self.shared.world().mailbox_mut(mailbox).expect("no such mailbox").msgs.retain(|m| m.uid != uid);
        self.changed();
    }

    /// Simulates a server-side rebuild of the mailbox, which assigns a new
    /// UIDVALIDITY and new UIDs. Connected sessions that have it selected
    /// are dropped.
    pub fn rebuild(&self, mailbox: &str) {
        {
            let mut w = self.shared.world();
            let validity = w.next_validity;
            w.next_validity += 1;
            let first = w.personality.first_uid;
            let mb = w.mailbox_mut(mailbox).expect("no such mailbox");
            mb.uidvalidity = validity;
            for (i, m) in mb.msgs.iter_mut().enumerate() {
                m.uid = first + i as u32;
            }
            mb.uidnext = first + mb.msgs.len() as u32;
        }
        self.changed();
    }

    pub fn create_mailbox(&self, name: &str, special: Option<&str>) {
        let mut w = self.shared.world();
        let validity = w.next_validity;
        w.next_validity += 1;
        let first = w.personality.first_uid;
        w.mailboxes.push(Mbox {
            name: name.into(),
            special: special.map(str::to_owned),
            uidvalidity: validity,
            uidnext: first,
            msgs: vec![],
        });
    }

    pub fn delete_mailbox(&self, name: &str) {
        self.shared.world().mailboxes.retain(|m| m.name != name);
        self.changed();
    }

    /// Returns the UIDs and flags of the mailbox's messages, in UID order.
    pub fn messages(&self, mailbox: &str) -> Vec<(u32, Vec<String>)> {
        let w = self.shared.world();
        let mb = w.mailbox(mailbox).expect("no such mailbox");
        mb.msgs.iter().map(|m| (m.uid, m.flags.iter().cloned().collect())).collect()
    }

    pub fn raw(&self, mailbox: &str, uid: u32) -> Option<Vec<u8>> {
        let w = self.shared.world();
        w.mailbox(mailbox)?.msgs.iter().find(|m| m.uid == uid).map(|m| m.raw.to_vec())
    }

    pub fn uidvalidity(&self, mailbox: &str) -> u32 {
        self.shared.world().mailbox(mailbox).expect("no such mailbox").uidvalidity
    }

    /// Returns every command received, with tags stripped and passwords
    /// hidden.
    pub fn log(&self) -> Vec<String> {
        self.shared.world().log.clone()
    }

    pub fn clear_log(&self) {
        self.shared.world().log.clear();
    }

    /// Answers the next `command` with `response` instead of running it.
    ///
    /// `command` is a command name such as "UID COPY", or any substring of a
    /// command line such as "BODY.PEEK[HEADER]". `response` is a tagged reply
    /// such as `NO [TRYCREATE] gone`, or `BYE` to drop the connection.
    pub fn fail_next(&self, command: &str, response: &str) {
        self.shared.world().faults.push((command.into(), response.into()));
    }

    /// Drops every open connection.
    pub fn disconnect_all(&self) {
        self.shared.kill.send_modify(|g| *g += 1);
    }

    /// Returns the largest number of connections that were open at once.
    pub fn max_connections(&self) -> usize {
        self.shared.world().max_connections
    }
}

pub(crate) fn b64_decode(s: &str) -> Option<Vec<u8>> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.trim().bytes().filter(|&c| c != b'=') {
        acc = acc << 6 | ALPHABET.iter().position(|&a| a == c)? as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests;
