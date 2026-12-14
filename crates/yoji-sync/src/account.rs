//! Per-account task: a supervisor that reconnects, and the session loop.

use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::sync::{Mutex as AsyncMutex, mpsc};
use yoji_imap::{Fetch, Session, uid_sets};
use yoji_store::{
    CursorUpdate, Flags, Ingested, LocationId, Mailbox, MailboxId, MessageId, Op, OpKind, OpOutcome, Pass, Role,
    SelectState, SentCopy, Store, Validity, now,
};

use crate::convert::{self, HEADER_ITEMS, LIGHTER_ITEMS};
use crate::{AccountConfig, Command, Db, Event, NeverJunk, Secret, Server, SyncState, Timing, roles};

pub(crate) trait Io: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Io for T {}
pub(crate) type Stream = Box<dyn Io>;
type Rx = Arc<AsyncMutex<mpsc::UnboundedReceiver<Command>>>;

/// How long the destination of a move made by this client is watched for
/// copies of the same message made by another client moving it at the same
/// time.
const DUPLICATE_WINDOW: i64 = 24 * 3600;

const ID_FIELDS: &[(&str, &str)] = &[("name", "yoji"), ("version", env!("CARGO_PKG_VERSION")), ("vendor", "yoji")];

#[derive(Debug)]
enum Failure {
    Imap(yoji_imap::Error),
    Store(yoji_store::Error),
    /// The server refused the login.
    Auth(String),
    Panicked(String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::Imap(e) => write!(f, "{e}"),
            Failure::Store(e) => write!(f, "{e}"),
            Failure::Auth(e) => write!(f, "login refused: {e}"),
            Failure::Panicked(e) => write!(f, "internal error: {e}"),
        }
    }
}

impl From<yoji_imap::Error> for Failure {
    fn from(e: yoji_imap::Error) -> Failure {
        Failure::Imap(e)
    }
}

impl From<yoji_store::Error> for Failure {
    fn from(e: yoji_store::Error) -> Failure {
        Failure::Store(e)
    }
}

enum Exit {
    Shutdown,
}

/// Exponential backoff with jitter, from `retry_min` to `retry_max`.
fn backoff(failures: u32, t: &Timing) -> Duration {
    let base = t.retry_min.saturating_mul(1 << failures.min(16).saturating_sub(1));
    let base = base.min(t.retry_max);
    // ±25%, seeded by the clock. A real RNG is not needed here.
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
    let factor = 0.75 + f64::from(nanos % 1000) / 2000.0;
    base.mul_f64(factor)
}

pub(crate) async fn supervise(
    db: Db,
    mut config: AccountConfig,
    events: mpsc::UnboundedSender<Event>,
    rx: mpsc::UnboundedReceiver<Command>,
    me: mpsc::WeakUnboundedSender<Command>,
) {
    let rx: Rx = Arc::new(AsyncMutex::new(rx));
    let account = config.account;
    let emit = |state| {
        let _ = events.send(Event::State { account, state });
    };
    let mut failures = 0u32;
    // The first session after startup does a full sweep to pick up whatever
    // changed while yoji was closed. Sessions after a dropped connection
    // skip it.
    let mut first = true;
    // Commands that must survive a dropped connection, passed on to the
    // next session.
    let mut deferred: Vec<Command> = Vec::new();
    loop {
        emit(SyncState::Connecting);
        let attempt = Instant::now();
        if let Some(tx) = me.upgrade() {
            for c in deferred.drain(..) {
                let _ = tx.send(c);
            }
        }
        let task = tokio::spawn(run_session(db.clone(), config.clone(), events.clone(), rx.clone(), me.clone(), first));
        let result = match task.await {
            Ok(r) => r,
            Err(e) => Err((Failure::Panicked(e.to_string()), false)),
        };
        let mut rx = rx.lock().await;
        if !matches!(result, Err((_, false))) {
            first = false;
        }
        match result {
            Ok(Exit::Shutdown) => return,
            Err((Failure::Auth(error), _)) => {
                emit(SyncState::AuthFailed { error });
                // Retrying with the same password could get the account
                // locked. Wait for an explicit retry.
                loop {
                    match rx.recv().await {
                        None | Some(Command::Shutdown) => return,
                        Some(Command::Retry { secret }) => {
                            if let Some(s) = secret {
                                config.secret = s;
                            }
                            break;
                        }
                        Some(Command::FetchBody { reply, .. }) => {
                            let _ = reply.send(Err("not logged in".into()));
                        }
                        Some(c @ Command::LearnSentCopy { .. }) => deferred.push(c),
                        Some(_) => {}
                    }
                }
                failures = 0;
            }
            Err((failure, logged_in)) => {
                failures = if logged_in { 1 } else { failures + 1 };
                let retry_in = backoff(failures, &config.timing);
                emit(SyncState::Offline { error: failure.to_string(), retry_in });
                let sleep = tokio::time::sleep(retry_in);
                tokio::pin!(sleep);
                loop {
                    tokio::select! {
                        _ = &mut sleep => break,
                        command = rx.recv() => match command {
                            None | Some(Command::Shutdown) => return,
                            Some(Command::Retry { .. }) => break,
                            // User-requested: reconnect now, but not on
                            // every press, or 163 sees a flood of logins.
                            Some(Command::SyncNow | Command::Focused) => {
                                if attempt.elapsed() >= config.timing.asked_reconnect_gap {
                                    break;
                                }
                            }
                            Some(Command::FetchBody { reply, .. }) => {
                                let _ = reply.send(Err(format!("offline: {failure}")));
                            }
                            Some(Command::Folder { reply, .. }) => {
                                let _ = reply.send(Err("没连上服务器，连上以后再试".into()));
                            }
                            Some(Command::Search { reply, .. }) => {
                                let _ = reply.send(Err(format!("offline: {failure}")));
                            }
                            Some(c @ Command::LearnSentCopy { .. }) => deferred.push(c),
                            Some(Command::OpsQueued | Command::InboxChanged | Command::CheckMailbox(_)) => {}
                        },
                    }
                }
            }
        }
    }
}

/// Returns the COPYUID pairs that can be trusted, which is only the case for
/// a single message. For several messages, some servers pair them up wrongly
/// (Yahoo), and Gmail lists the new UIDs in its own order. The destination's
/// sync matches those by their headers instead.
fn trusted(pairs: Vec<(u32, u32)>) -> Vec<(u32, u32)> {
    if pairs.len() == 1 { pairs } else { Vec::new() }
}

pub(crate) async fn connect(server: &Server, timeout: Duration) -> yoji_imap::Result<Session<Stream>> {
    match server {
        Server::Tls { host, port } => {
            let tls = yoji_imap::tls_stream(host, *port, timeout).await?;
            Session::start(Box::new(tls) as Stream, timeout).await
        }
        Server::StartTls { host, port } => {
            let tls = yoji_imap::starttls_stream(host, *port, timeout).await?;
            Session::after_starttls(Box::new(tls) as Stream, timeout).await
        }
        Server::Plain(addr) => {
            let tcp = tokio::time::timeout(timeout, TcpStream::connect(addr))
                .await
                .map_err(|_| yoji_imap::Error::Timeout)??;
            Session::start(Box::new(tcp) as Stream, timeout).await
        }
    }
}

/// Connects and logs in, sending ID when the server advertises it. Coremail
/// requires ID before SELECT, and some servers only advertise it after LOGIN.
pub(crate) async fn open(
    server: &Server,
    user: &str,
    secret: &Secret,
    timeout: Duration,
) -> yoji_imap::Result<Session<Stream>> {
    let mut s = connect(server, timeout).await?;
    let early = s.has_capability("ID");
    if early {
        send_id(&mut s).await?;
    }
    secret.log_in(&mut s, user).await?;
    if !early && s.has_capability("ID") {
        send_id(&mut s).await?;
    }
    Ok(s)
}

/// Sends ID. A NO or BAD reply is ignored, since it only means the server
/// does not want ID.
pub(crate) async fn send_id(s: &mut Session<Stream>) -> yoji_imap::Result<()> {
    match s.id(ID_FIELDS).await {
        Ok(()) | Err(yoji_imap::Error::No { .. } | yoji_imap::Error::Bad { .. }) => Ok(()),
        Err(e) => Err(e),
    }
}

async fn run_session(
    db: Db,
    config: AccountConfig,
    events: mpsc::UnboundedSender<Event>,
    rx: Rx,
    me: mpsc::WeakUnboundedSender<Command>,
    first: bool,
) -> Result<Exit, (Failure, bool)> {
    let early = |e: yoji_imap::Error| (Failure::Imap(e), false);
    let mut s = connect(&config.server, config.timing.timeout).await.map_err(early)?;
    // Coremail requires ID before SELECT and accepts it before LOGIN.
    let mut id_sent = false;
    if s.has_capability("ID") {
        send_id(&mut s).await.map_err(early)?;
        id_sent = true;
    }
    match config.secret.log_in(&mut s, &config.username).await {
        Ok(()) => {}
        Err(yoji_imap::Error::No { text, .. }) => return Err((Failure::Auth(text), false)),
        Err(e) => return Err(early(e)),
    }
    if !id_sent && s.has_capability("ID") {
        send_id(&mut s).await.map_err(early)?;
    }
    // Lives as long as this session. Dropping it stops the watcher.
    let _watcher = crate::watcher::spawn(&config, me, events.clone());
    let mut rx = rx.lock().await;
    let mut ctx = Ctx {
        db,
        account: config.account,
        timing: config.timing.clone(),
        never_junk: config.never_junk.clone(),
        events,
        s,
        selected: None,
        keywords: false,
        due_now: HashSet::new(),
        list_checked: None,
        state: None,
        no_backfill: HashSet::new(),
        refused: HashSet::new(),
        just_refused: Vec::new(),
        sweep_all: first,
        full_now: HashSet::new(),
        presence: config.presence.clone(),
        // A new session checks everything anyway.
        focused_at: Instant::now(),
        quiet_inbox: 0,
        gmail: false,
        shares_messages: false,
        verify: Default::default(),
    };
    ctx.gmail = ctx.s.has_capability("X-GM-EXT-1");
    let result = ctx.main_loop(&mut rx).await;
    match result {
        Ok(exit) => {
            let _ = ctx.s.logout().await;
            Ok(exit)
        }
        Err(f) => Err((f, true)),
    }
}

struct Ctx {
    db: Db,
    account: i64,
    timing: Timing,
    never_junk: NeverJunk,
    events: mpsc::UnboundedSender<Event>,
    s: Session<Stream>,
    /// The selected mailbox and its UIDVALIDITY.
    selected: Option<(MailboxId, u32)>,
    /// Whether the selected mailbox stores keywords (PERMANENTFLAGS contains
    /// `\*`). 163 stores none.
    keywords: bool,
    /// Mailboxes to check at the next opportunity, regardless of schedule.
    due_now: HashSet<MailboxId>,
    list_checked: Option<Instant>,
    state: Option<SyncState>,
    /// Mailboxes whose backfill the server refused during this connection.
    no_backfill: HashSet<MailboxId>,
    /// Messages whose headers the server refused during this connection.
    /// They are retried only on full sweeps.
    refused: HashSet<(MailboxId, u32)>,
    /// UIDs refused by the last header fetch, already logged.
    just_refused: Vec<u32>,
    /// Sweep every mailbox fully on the first pass.
    sweep_all: bool,
    /// Mailboxes still waiting for that first full sweep.
    full_now: HashSet<MailboxId>,
    presence: crate::Presence,
    /// When the window regaining focus last triggered a sync.
    focused_at: Instant,
    /// Consecutive inbox checks that found nothing while the window was in
    /// the background.
    quiet_inbox: u32,
    /// Whether the server is Gmail (X-GM-EXT-1), whose folders are labels on
    /// a single message.
    gmail: bool,
    /// Whether one message, flags included, can be in several folders at once
    /// (Gmail and Proton labels). Such a server has an All Mail folder.
    shares_messages: bool,
    /// UIDs to check again, by mailbox. These are the other locations of
    /// messages an operation acted on, where a server that shares messages
    /// shows the change too.
    verify: std::collections::BTreeMap<MailboxId, std::collections::BTreeSet<(u32, u32)>>,
}

/// How much of a mailbox a sync looks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scope {
    /// Only whether new mail arrived.
    New,
    /// New mail, and flags and deletions among the newest messages.
    Recent,
    /// New mail, and flags and deletions of every message.
    Full,
}

/// How many times an operation is tried when the server keeps asking to try
/// again later. With the default backoff this is about an hour. The queue
/// runs in order, so an operation retried forever would hold back every
/// later one.
const LATER_ATTEMPTS: u32 = 20;

/// Why an operation failed, and whether the failure is final.
enum OpError {
    /// The connection is lost. Retry after reconnecting.
    Fatal(Failure),
    /// The server asked to try again later.
    Later(String),
    Refused(String),
}

impl From<yoji_imap::Error> for OpError {
    fn from(e: yoji_imap::Error) -> OpError {
        if e.is_connection_lost() {
            OpError::Fatal(Failure::Imap(e))
        } else if e.is_transient() && !e.is_over_limit() {
            OpError::Later(e.to_string())
        } else {
            OpError::Refused(e.to_string())
        }
    }
}

impl From<Failure> for OpError {
    fn from(f: Failure) -> OpError {
        OpError::Fatal(f)
    }
}

impl Ctx {
    fn db<T>(&self, f: impl FnOnce(&mut Store) -> yoji_store::Result<T>) -> Result<T, Failure> {
        let run = || {
            let mut store = self.db.lock().unwrap_or_else(|e| e.into_inner());
            f(&mut store).map_err(Failure::Store)
        };
        match tokio::runtime::Handle::try_current().map(|h| h.runtime_flavor()) {
            Ok(tokio::runtime::RuntimeFlavor::MultiThread) => tokio::task::block_in_place(run),
            _ => run(),
        }
    }

    fn emit(&self, event: Event) {
        let _ = self.events.send(event);
    }

    fn note(&self, mailbox: MailboxId, text: String) {
        self.emit(Event::Note { account: self.account, mailbox: Some(mailbox), text });
    }

    fn set_state(&mut self, state: SyncState) {
        if self.state.as_ref() != Some(&state) {
            self.state = Some(state.clone());
            self.emit(Event::State { account: self.account, state });
        }
    }

    async fn main_loop(&mut self, rx: &mut mpsc::UnboundedReceiver<Command>) -> Result<Exit, Failure> {
        self.set_state(SyncState::Syncing);
        self.refresh_list().await?;
        // A new connection checks every mailbox, to resume interrupted work
        // and pick up changes made while disconnected.
        self.due_now.extend(self.mailboxes()?.iter().map(|m| m.id));
        if std::mem::take(&mut self.sweep_all) {
            self.full_now.extend(self.mailboxes()?.iter().map(|m| m.id));
        }
        loop {
            if let Some(exit) = self.drain(rx).await? {
                return Ok(exit);
            }
            self.run_ops().await?;
            let mut busy = false;
            for (mailbox, scope) in self.due_mailboxes()? {
                self.set_state(SyncState::Syncing);
                match self.sync_mailbox(mailbox, scope).await {
                    Ok(()) => {}
                    // The server refused something for this mailbox. The
                    // others can still be synced. Retry it at its interval.
                    Err(Failure::Imap(e)) if !e.is_connection_lost() => self.defer(mailbox)?,
                    Err(f) => return Err(f),
                }
                busy = true;
                if let Some(exit) = self.drain(rx).await? {
                    return Ok(exit);
                }
                self.run_ops().await?;
            }
            if self.list_checked.is_none_or(|t| t.elapsed() >= self.timing.full_sweep) {
                self.refresh_list().await?;
            }
            if !busy {
                busy = match self.backfill_step(rx).await {
                    Ok(b) => b,
                    Err(Failure::Imap(e)) if !e.is_connection_lost() => {
                        // Leave the rest of this mailbox for the next connection.
                        if let Some((m, _)) = self.selected {
                            self.no_backfill.insert(m);
                        }
                        true
                    }
                    Err(f) => return Err(f),
                };
            }
            if !busy {
                busy = self.prefetch_step().await?;
            }
            if busy {
                continue;
            }
            self.set_state(SyncState::Idle);
            let wait = self.next_wake()?;
            tokio::select! {
                command = rx.recv() => match command {
                    None => return Ok(Exit::Shutdown),
                    Some(c) => if let Some(exit) = self.handle(c).await? {
                        return Ok(exit);
                    },
                },
                _ = tokio::time::sleep(wait) => {}
            }
        }
    }

    /// Handles pending commands without blocking.
    async fn drain(&mut self, rx: &mut mpsc::UnboundedReceiver<Command>) -> Result<Option<Exit>, Failure> {
        while let Ok(c) = rx.try_recv() {
            if let Some(exit) = self.handle(c).await? {
                return Ok(Some(exit));
            }
        }
        Ok(None)
    }

    async fn handle(&mut self, command: Command) -> Result<Option<Exit>, Failure> {
        match command {
            Command::Shutdown => return Ok(Some(Exit::Shutdown)),
            Command::SyncNow => {
                self.quiet_inbox = 0;
                self.check_all()?;
            }
            Command::Focused => {
                self.quiet_inbox = 0;
                if self.focused_at.elapsed() >= self.timing.focus_gap {
                    self.focused_at = Instant::now();
                    self.check_all()?;
                }
            }
            Command::OpsQueued => self.run_ops().await?,
            Command::InboxChanged => {
                self.quiet_inbox = 0;
                if let Some(inbox) = self.db(|s| s.mailbox_by_role(self.account, Role::Inbox))? {
                    self.due_now.insert(inbox.id);
                }
            }
            Command::FetchBody { message, reply } => {
                let result = self.fetch_body(message).await;
                match result {
                    Ok(r) => {
                        let _ = reply.send(r);
                    }
                    Err(f) => {
                        let _ = reply.send(Err(f.to_string()));
                        return Err(f);
                    }
                }
            }
            Command::CheckMailbox(mailbox) => {
                self.due_now.insert(mailbox);
            }
            Command::Search { mailboxes, parts, reply } => match self.search(&mailboxes, &parts).await {
                Ok(r) => {
                    let _ = reply.send(r);
                }
                Err(f) => {
                    let _ = reply.send(Err(f.to_string()));
                    return Err(f);
                }
            },
            Command::Folder { change, reply } => match self.folder(change).await {
                Ok(done) => {
                    let _ = reply.send(done);
                }
                Err(f) => {
                    let _ = reply.send(Err(f.to_string()));
                    return Err(f);
                }
            },
            Command::LearnSentCopy { message, msgid } => self.learn_sent_copy(message, &msgid).await?,
            Command::Retry { .. } => {}
        }
        Ok(None)
    }

    /// Checks the Sent folder a few times for the server's own copy of a
    /// message just sent. If it is found, the server keeps sent mail.
    /// Otherwise yoji appends this message and every later one.
    async fn learn_sent_copy(&mut self, message: MessageId, msgid: &str) -> Result<(), Failure> {
        let Some(sent) = self.db(|s| s.mailbox_by_role(self.account, Role::Sent))? else { return Ok(()) };
        let mut settings = self.db(|s| s.account_settings(self.account))?;
        if settings.sent_copy.is_some() {
            return Ok(());
        }
        for wait in self.timing.sent_copy_checks.clone() {
            tokio::time::sleep(wait).await;
            self.sync_mailbox(sent.id, Scope::New).await?;
            if !msgid.is_empty() && self.db(|s| s.has_msgid(sent.id, msgid))? {
                settings.sent_copy = Some(SentCopy::Server);
                self.db(|s| s.set_account_settings(self.account, &settings))?;
                self.note(sent.id, "服务器会自己把发出的邮件存进已发送，yoji 不再另存".into());
                return Ok(());
            }
        }
        settings.sent_copy = Some(SentCopy::Client);
        self.db(|s| s.set_account_settings(self.account, &settings))?;
        self.note(sent.id, "服务器不保存发出的邮件，以后由 yoji 存进已发送".into());
        if let Some(raw) = self.db(|s| s.raw(message))? {
            let out = convert::outgoing(raw);
            self.db(|s| s.queue_append(self.account, sent.id, &out, Flags::SEEN, "存到已发送"))?;
            self.emit(Event::Changed { account: self.account, mailbox: sent.id });
            self.run_ops().await?;
        }
        Ok(())
    }

    /// Handles sent messages that yoji appended and the server also filed.
    /// One copy is removed, and the server is trusted with sent mail from
    /// then on.
    fn drop_duplicate_sent(&mut self, mailbox: MailboxId) -> Result<(), Failure> {
        let dups = self.db(|s| s.duplicate_appends(mailbox))?;
        if dups.is_empty() {
            return Ok(());
        }
        self.db(|s| s.enqueue_auto(OpKind::Expunge, &dups))?;
        let mut settings = self.db(|s| s.account_settings(self.account))?;
        settings.sent_copy = Some(SentCopy::Server);
        self.db(|s| s.set_account_settings(self.account, &settings))?;
        self.note(mailbox, format!("已发送里有 {} 封重复（服务器也存了一份），删掉 yoji 存的那份", dups.len()));
        Ok(())
    }

    /// Schedules every mailbox for a check at the next opportunity. Asking
    /// again before that pass starts has no further effect.
    fn check_all(&mut self) -> Result<(), Failure> {
        let all: Vec<MailboxId> = self.db(|s| s.mailboxes(self.account))?.into_iter().map(|m| m.id).collect();
        self.due_now.extend(all);
        Ok(())
    }

    fn mailboxes(&self) -> Result<Vec<Mailbox>, Failure> {
        let mut all: Vec<Mailbox> =
            self.db(|s| s.mailboxes(self.account))?.into_iter().filter(|m| m.selectable).collect();
        // Inbox first, then in server order.
        all.sort_by_key(|m| m.role != Some(Role::Inbox));
        Ok(all)
    }

    /// Returns how often a mailbox is checked for new mail. The inbox backs
    /// off while the window is in the background (the watcher still sees new
    /// mail immediately). Junk-like folders do not back off, so that rescuing
    /// mail from them stays quick.
    fn interval(&self, m: &Mailbox) -> Duration {
        if m.role == Some(Role::Inbox) {
            if self.presence.focused() {
                self.timing.inbox_poll
            } else {
                crate::backed_off(self.timing.inbox_poll, self.quiet_inbox, self.timing.away_inbox_max)
            }
        } else if m.junk_like() {
            self.timing.inbox_poll
        } else {
            self.timing.folder_poll
        }
    }

    fn due_mailboxes(&mut self) -> Result<Vec<(MailboxId, Scope)>, Failure> {
        let t = now();
        let mut due = Vec::new();
        for m in self.mailboxes()? {
            let since = |at: Option<i64>| at.map_or(i64::MAX, |a| t - a);
            let scope =
                if self.full_now.remove(&m.id) || since(m.last_full_sweep) >= self.timing.full_sweep.as_secs() as i64 {
                    Scope::Full
                } else if self.due_now.contains(&m.id)
                    || since(m.last_flag_sweep) >= self.timing.folder_poll.as_secs() as i64
                    || m.role == Some(Role::Inbox)
                {
                    Scope::Recent
                } else {
                    // A junk-like folder between its flag checks.
                    Scope::New
                };
            if self.due_now.remove(&m.id)
                || since(m.last_new_check) >= self.interval(&m).as_secs() as i64
                || scope == Scope::Full
            {
                due.push((m.id, scope));
            }
        }
        Ok(due)
    }

    fn next_wake(&self) -> Result<Duration, Failure> {
        let t = now();
        let mut next = t + self.timing.full_sweep.as_secs() as i64;
        for m in self.mailboxes()? {
            next = next.min(m.last_new_check.unwrap_or(t) + self.interval(&m).as_secs() as i64);
            next = next.min(m.last_full_sweep.unwrap_or(t) + self.timing.full_sweep.as_secs() as i64);
        }
        if let Some(at) = self.db(|s| s.next_op_at(self.account))? {
            next = next.min(at);
        }
        Ok(Duration::from_secs((next - t).max(1) as u64))
    }

    async fn refresh_list(&mut self) -> Result<(), Failure> {
        let mut entries = self.s.list().await?;
        if !self.s.has_capability("SPECIAL-USE")
            && self.s.has_capability("XLIST")
            && let Ok(x) = self.s.xlist().await
        {
            entries = x;
        }
        self.list_checked = Some(Instant::now());
        // Every server has an INBOX. A list without one is a glitch, and
        // trusting it would drop every folder.
        if !entries.iter().any(|e| e.wire.eq_ignore_ascii_case("INBOX")) {
            return Ok(());
        }
        let listed = roles::interpret(&entries);
        self.shares_messages = self.gmail || listed.iter().any(|m| m.role == Some(Role::All));
        let key = |m: &Mailbox| (m.id, m.name.clone(), m.role, m.selectable);
        let before: Vec<_> = self.db(|s| s.mailboxes(self.account))?.iter().map(key).collect();
        let after: Vec<_> = self.db(|s| s.sync_mailbox_list(self.account, &listed))?.iter().map(key).collect();
        if before != after {
            self.emit(Event::MailboxesChanged { account: self.account });
        }
        Ok(())
    }

    /// SELECTs a mailbox and records the server's response. Returns `None` if
    /// the mailbox cannot be selected or has no UIDVALIDITY.
    async fn select(&mut self, mailbox: MailboxId) -> Result<Option<yoji_imap::Selected>, Failure> {
        let mb = self.db(|s| s.mailbox(mailbox))?;
        self.selected = None;
        let sel = match self.s.select(&mb.path_wire).await {
            Ok(sel) => sel,
            Err(e) if !e.is_connection_lost() => {
                // Gone, or not selectable after all. Refresh the list.
                self.list_checked = None;
                return Ok(None);
            }
            Err(e) => return Err(e.into()),
        };
        let Some(uidvalidity) = sel.uidvalidity else { return Ok(None) };
        let state =
            SelectState { uidvalidity, uidnext: sel.uidnext, highestmodseq: sel.highestmodseq, exists: sel.exists };
        if let Validity::Changed { .. } = self.db(|s| s.record_select(mailbox, &state))? {
            self.emit(Event::Changed { account: self.account, mailbox });
        }
        self.selected = Some((mailbox, uidvalidity));
        self.keywords = sel.permanent_flags.as_ref().is_some_and(|f| f.iter().any(|f| f == "\\*"));
        Ok(Some(sel))
    }

    /// Records a mailbox that could not be synced as if every pass had run,
    /// so that it is retried at its normal interval. Otherwise its overdue
    /// full sweep keeps it due, and the loop selects it again at once,
    /// forever, for a folder that is listed but cannot be selected.
    fn defer(&self, mailbox: MailboxId) -> Result<(), Failure> {
        let at = now();
        self.db(|s| {
            for pass in [Pass::NewCheck, Pass::FlagSweep, Pass::FullSweep] {
                s.stamp_pass(mailbox, pass, at)?;
            }
            Ok(())
        })
    }

    /// Returns the mailbox's UIDVALIDITY, selecting it first if needed.
    async fn ensure_selected(&mut self, mailbox: MailboxId) -> Result<Option<u32>, Failure> {
        if let Some((m, v)) = self.selected
            && m == mailbox
        {
            return Ok(Some(v));
        }
        Ok(self.select(mailbox).await?.and_then(|s| s.uidvalidity))
    }

    async fn sync_mailbox(&mut self, mailbox: MailboxId, scope: Scope) -> Result<(), Failure> {
        let full = scope == Scope::Full;
        let listed_at = now();
        let Some(sel) = self.select(mailbox).await? else {
            self.defer(mailbox)?;
            return Ok(());
        };
        let uv = sel.uidvalidity.unwrap_or_default();
        let mb = self.db(|s| s.mailbox(mailbox))?;
        let mut changed = false;
        if sel.exists == 0 {
            let r = self.db(|s| s.reconcile(mailbox, uv, &[], 0, u32::MAX, listed_at))?;
            changed |= !r.removed.is_empty();
            self.db(|s| s.advance_cursor(mailbox, CursorUpdate { backfill_done: true, ..Default::default() }))?;
        } else {
            let last = self.s.last_uid(sel.exists).await?.unwrap_or(0);
            match mb.highest_uid {
                None => {
                    let mut all = self.s.uid_search("ALL").await?;
                    all.retain(|&u| u <= last);
                    let take = self.timing.header_chunk.min(all.len());
                    let newest = all[all.len() - take..].to_vec();
                    let cursor = CursorUpdate {
                        lowest_uid: newest.first().copied(),
                        highest_uid: Some(last),
                        backfill_done: take == all.len(),
                    };
                    self.ingest_uids(mailbox, uv, &newest, cursor).await?;
                    changed = true;
                }
                Some(high) if last > high => {
                    // 163 returns the last UID for n:* past the end, which
                    // RFC 3501 allows. Only UIDs that are actually new count.
                    let new: Vec<u32> = self
                        .s
                        .uid_search(&format!("UID {}:*", high + 1))
                        .await?
                        .into_iter()
                        .filter(|&u| u > high && u <= last)
                        .collect();
                    let mut fresh: Vec<(MessageId, LocationId)> = Vec::new();
                    for chunk in new.rchunks(self.timing.header_chunk) {
                        let got = self.ingest_uids(mailbox, uv, chunk, CursorUpdate::default()).await?;
                        fresh.extend(got.iter().filter(|g| g.new_location).map(|g| (g.message_id, g.location_id)));
                    }
                    self.db(|s| {
                        s.advance_cursor(mailbox, CursorUpdate { highest_uid: Some(last), ..Default::default() })
                    })?;
                    if !fresh.is_empty() {
                        let doubled = self.drop_duplicate_moves(mailbox)?;
                        fresh.retain(|(m, _)| !doubled.contains(m));
                    }
                    if mb.role == Some(Role::Inbox) && !fresh.is_empty() {
                        let messages = fresh.iter().map(|f| f.0).collect();
                        self.emit(Event::NewMail { account: self.account, mailbox, messages });
                    } else if mb.junk_like() && !fresh.is_empty() {
                        self.rescue(mailbox, &fresh)?;
                    } else if mb.role == Some(Role::Sent) && !fresh.is_empty() {
                        self.drop_duplicate_sent(mailbox)?;
                    }
                    changed |= !new.is_empty();
                }
                Some(_) => {}
            }
            // Flags and deletions: check the newest UIDs every time, and all
            // of them on a full sweep.
            let mb = self.db(|s| s.mailbox(mailbox))?;
            if let Some(high) = mb.highest_uid.filter(|_| scope != Scope::New) {
                let low = if full {
                    1
                } else {
                    let known = self.db(|s| s.known_uids(mailbox, uv, 0))?;
                    known.len().checked_sub(self.timing.recent_window).map_or(1, |i| known[i].uid)
                };
                if low <= high {
                    let fetched = self.s.uid_fetch(&format!("{low}:{high}"), "(UID FLAGS)").await?;
                    let server: Vec<_> = fetched.iter().filter_map(convert::server_flags).collect();
                    if server.len() != fetched.len() {
                        self.note(mailbox, format!("{} 条 FETCH 回应没有 UID 或 FLAGS", fetched.len() - server.len()));
                    }
                    if full && server.len() != sel.exists as usize {
                        self.note(
                            mailbox,
                            format!("服务器说有 {} 封，UID FETCH 1:{high} 只列出 {} 封", sel.exists, server.len()),
                        );
                    }
                    let r = self.db(|s| s.reconcile(mailbox, uv, &server, low, high, listed_at))?;
                    changed |= !r.removed.is_empty() || r.resurrected > 0 || !r.flag_changes.is_empty();
                    if !r.flag_changes.is_empty() {
                        self.emit(Event::FlagsChanged { account: self.account, changes: r.flag_changes });
                    }
                    // Holes are messages skipped because their headers were
                    // refused, or missed some other way. They are old mail,
                    // so no new-mail event is emitted. UIDs below the lowest
                    // UID belong to the backfill, which runs in steps so that
                    // a body the user requested, or a user operation, goes
                    // first.
                    let lowest = mb.lowest_uid.unwrap_or(1);
                    let holes: Vec<u32> = r
                        .unknown
                        .into_iter()
                        .filter(|&u| u >= lowest && (full || !self.refused.contains(&(mailbox, u))))
                        .collect();
                    if !holes.is_empty() {
                        self.note(mailbox, format!("补取 {} 封之前没取到的邮件：UID {holes:?}", holes.len()));
                    }
                    for chunk in holes.chunks(self.timing.header_chunk) {
                        let got = self.ingest_uids(mailbox, uv, chunk, CursorUpdate::default()).await?;
                        changed |= !got.is_empty();
                        for &u in chunk {
                            if got.iter().any(|g| g.uid == u) {
                                self.refused.remove(&(mailbox, u));
                            } else {
                                self.refused.insert((mailbox, u));
                            }
                        }
                    }
                }
            }
        }
        self.db(|s| {
            s.stamp_pass(mailbox, Pass::NewCheck, listed_at)?;
            if scope != Scope::New {
                s.stamp_pass(mailbox, Pass::FlagSweep, listed_at)?;
            }
            if full {
                s.stamp_pass(mailbox, Pass::FullSweep, listed_at)?;
                s.drop_stale_placeholders(mailbox, listed_at - 3600)?;
            }
            Ok(())
        })?;
        if mb.role == Some(Role::Inbox) {
            self.quiet_inbox = if changed || self.presence.focused() { 0 } else { self.quiet_inbox + 1 };
        }
        if changed {
            self.emit(Event::Changed { account: self.account, mailbox });
        }
        Ok(())
    }

    /// Moves new mail that matches the never-junk list out of a junk-like
    /// folder and back to the inbox. The move is queued as an automatic
    /// operation that undo skips, since the user did not make it. Mail whose
    /// sender failed the server's authentication checks stays where it is,
    /// because anyone can write a From header.
    fn rescue(&mut self, mailbox: MailboxId, fresh: &[(MessageId, LocationId)]) -> Result<(), Failure> {
        let rules = self.never_junk.read().unwrap_or_else(|e| e.into_inner()).clone();
        if rules.is_empty() {
            return Ok(());
        }
        let Some(inbox) = self.db(|s| s.mailbox_by_role(self.account, Role::Inbox))? else { return Ok(()) };
        let mut messages = Vec::new();
        let mut locations = Vec::new();
        for &(message, location) in fresh {
            let detail = self.db(|s| s.message(message))?;
            let Some(from) = detail.from_addr else { continue };
            let headers = self.db(|s| s.raw_headers(message))?;
            if !rules.iter().any(|r| r.matches(&from, &headers)) {
                continue;
            }
            let domain = from.rsplit_once('@').map_or("", |(_, d)| d);
            if yoji_mime::sender_verified(&headers, domain) == Some(false) {
                let subject = detail.subject.unwrap_or_default();
                self.note(
                    mailbox,
                    format!("{from} 在捞回名单上，但服务器的认证结果对不上这个发件人（可能是冒充的），没捞：{subject}"),
                );
                continue;
            }
            messages.push(message);
            locations.push(location);
        }
        if locations.is_empty() {
            return Ok(());
        }
        self.db(|s| s.enqueue_auto(OpKind::Move { dest: inbox.id }, &locations))?;
        self.emit(Event::Rescued { account: self.account, from: mailbox, messages });
        Ok(())
    }

    /// Removes extra copies left in `mailbox` when a move raced another
    /// client's move of the same message. Returns the affected messages,
    /// which are not new mail.
    fn drop_duplicate_moves(&mut self, mailbox: MailboxId) -> Result<HashSet<MessageId>, Failure> {
        let dups = self.db(|s| s.duplicate_moves(mailbox, now() - DUPLICATE_WINDOW))?;
        if dups.is_empty() {
            return Ok(HashSet::new());
        }
        let locations: Vec<LocationId> = dups.iter().map(|d| d.1).collect();
        self.db(|s| s.enqueue_auto(OpKind::Expunge, &locations))?;
        self.note(mailbox, format!("{} 封重复：本机移过来的同时别处也移了一份，删掉多的", locations.len()));
        Ok(dups.into_iter().map(|d| d.0).collect())
    }

    /// Fetches the headers of `uids` and stores them with `cursor`.
    async fn ingest_uids(
        &mut self,
        mailbox: MailboxId,
        uv: u32,
        uids: &[u32],
        cursor: CursorUpdate,
    ) -> Result<Vec<Ingested>, Failure> {
        self.just_refused.clear();
        let fetched = self.fetch_headers(uids).await?;
        let wanted: HashSet<u32> = uids.iter().copied().collect();
        let mut items: Vec<_> = fetched
            .iter()
            .filter(|f| f.uid.is_some_and(|u| wanted.contains(&u)))
            .filter_map(|f| convert::ingest_item(f, mailbox, uv))
            .collect();
        // UIDs that were requested and not refused, but got no response.
        // Retry them with fewer items.
        let mut lost: Vec<u32> = uids
            .iter()
            .copied()
            .filter(|u| !items.iter().any(|i| i.uid == *u) && !self.just_refused.contains(u))
            .collect();
        if !lost.is_empty() {
            let t = self.s.transcript();
            let tail = t[t.len().saturating_sub(2)..].join(" ⏎ ");
            self.note(mailbox, format!("UID {lost:?} 要了没给，少要几项再试（{tail}）"));
        }
        for what in LIGHTER_ITEMS {
            if lost.is_empty() {
                break;
            }
            for set in uid_sets(&lost) {
                match self.s.uid_fetch(&set, what).await {
                    Ok(got) => items.extend(
                        got.iter()
                            .filter(|f| f.uid.is_some_and(|u| lost.contains(&u)))
                            .filter_map(|f| convert::ingest_item(f, mailbox, uv)),
                    ),
                    Err(e) if !e.is_connection_lost() => {}
                    Err(e) => return Err(e.into()),
                }
            }
            let before = lost.len();
            lost.retain(|u| !items.iter().any(|i| i.uid == *u));
            if lost.len() < before {
                self.note(mailbox, format!("用 {what} 取到了 {} 封", before - lost.len()));
            }
        }
        self.db(|s| s.ingest(mailbox, uv, &items, cursor))
    }

    /// Fetches headers. A batch the server refuses is split in half until the
    /// one bad message is found and skipped, so that a single bad message
    /// cannot block the whole mailbox.
    fn fetch_headers<'a>(
        &'a mut self,
        uids: &'a [u32],
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Fetch>, Failure>> + Send + 'a>> {
        Box::pin(async move {
            let mut out = Vec::new();
            let mut refused = None;
            for set in uid_sets(uids) {
                match self.s.uid_fetch(&set, HEADER_ITEMS).await {
                    Ok(mut f) => out.append(&mut f),
                    Err(e) if !e.is_connection_lost() => {
                        refused = Some(e.to_string());
                        break;
                    }
                    Err(e) => return Err(e.into()),
                }
            }
            let Some(why) = refused else { return Ok(out) };
            if uids.len() <= 1 {
                // Skip it. The flag check finds it as a hole and retries.
                if let (Some(&uid), Some((mailbox, _))) = (uids.first(), self.selected) {
                    self.note(mailbox, format!("UID {uid} 的头部被服务器拒绝：{why}"));
                    self.just_refused.push(uid);
                }
                return Ok(vec![]);
            }
            let (a, b) = uids.split_at(uids.len() / 2);
            let mut out = self.fetch_headers(a).await?;
            out.extend(self.fetch_headers(b).await?);
            Ok(out)
        })
    }

    /// Fetches older headers for the first mailbox whose backfill is not
    /// done. Returns whether there was anything to do.
    async fn backfill_step(&mut self, rx: &mpsc::UnboundedReceiver<Command>) -> Result<bool, Failure> {
        for mb in self.mailboxes()? {
            if mb.backfill_done || mb.highest_uid.is_none() || self.no_backfill.contains(&mb.id) {
                continue;
            }
            let Some(uv) = self.ensure_selected(mb.id).await? else { continue };
            let mb = self.db(|s| s.mailbox(mb.id))?;
            let Some(low) = mb.lowest_uid.filter(|&l| l > 1 && !mb.backfill_done) else {
                self.db(|s| s.advance_cursor(mb.id, CursorUpdate { backfill_done: true, ..Default::default() }))?;
                return Ok(true);
            };
            let older: Vec<u32> =
                self.s.uid_search(&format!("UID 1:{}", low - 1)).await?.into_iter().filter(|&u| u < low).collect();
            let start = older.len().saturating_sub(self.timing.backfill_chunk);
            let batch = &older[start..];
            let chunks: Vec<&[u32]> = batch.rchunks(self.timing.header_chunk).collect();
            if chunks.is_empty() {
                self.db(|s| s.advance_cursor(mb.id, CursorUpdate { backfill_done: true, ..Default::default() }))?;
            }
            for (i, chunk) in chunks.iter().enumerate() {
                let cursor = CursorUpdate {
                    lowest_uid: Some(chunk[0]),
                    highest_uid: None,
                    backfill_done: start == 0 && i == chunks.len() - 1,
                };
                self.ingest_uids(mb.id, uv, chunk, cursor).await?;
                // A body the user is waiting for, or a user operation, goes
                // first. The cursor records where to resume.
                if !rx.is_empty() {
                    break;
                }
            }
            self.emit(Event::Changed { account: self.account, mailbox: mb.id });
            return Ok(true);
        }
        Ok(false)
    }

    /// Fetches a few recent bodies ahead of time. Returns whether there was
    /// anything to do.
    async fn prefetch_step(&mut self) -> Result<bool, Failure> {
        let since = now() - self.timing.prefetch_days * 86_400;
        for mb in self.mailboxes()? {
            if matches!(mb.role, Some(Role::Trash | Role::Junk)) || mb.highest_uid.is_none() {
                continue;
            }
            let t = &self.timing;
            let (max, n, bytes) = (t.prefetch_max_size, t.prefetch_per_round, t.prefetch_round_bytes);
            let todo = self.db(|s| s.bodies_to_prefetch(mb.id, since, max, n, bytes))?;
            if todo.is_empty() {
                continue;
            }
            if self.ensure_selected(mb.id).await?.is_none() {
                continue;
            }
            let uids: Vec<u32> = todo.iter().map(|t| t.1).collect();
            let mut fetched = Vec::new();
            for set in uid_sets(&uids) {
                match self.s.uid_fetch(&set, "(UID BODY.PEEK[])").await {
                    Ok(mut f) => fetched.append(&mut f),
                    Err(e) if !e.is_connection_lost() => {}
                    Err(e) => return Err(e.into()),
                }
            }
            for (message, uid) in todo {
                match fetched.iter_mut().find(|f| f.uid == Some(uid)).and_then(|f| f.body.take()) {
                    Some(raw) => {
                        let charset = self.db(|s| s.charset_override(message))?;
                        let (snippet, attachments) = convert::body_info(&raw, charset.as_deref());
                        self.db(|s| s.save_raw(message, &raw, snippet.as_deref(), attachments))?;
                    }
                    None => self.db(|s| s.body_failed(message, "the server returned no body"))?,
                }
            }
            self.emit(Event::Changed { account: self.account, mailbox: mb.id });
            return Ok(true);
        }
        Ok(false)
    }

    /// Asks the server which messages in `mailboxes` match. Mailboxes the
    /// server refuses to search are left out. The inner error is returned
    /// when the server searches none of them.
    async fn search(
        &mut self,
        mailboxes: &[MailboxId],
        parts: &[yoji_imap::SearchPart],
    ) -> Result<Result<Vec<crate::ServerHits>, String>, Failure> {
        let mut found = Vec::new();
        let mut refused = None;
        for &mailbox in mailboxes {
            let Some(uidvalidity) = self.ensure_selected(mailbox).await? else { continue };
            match self.s.uid_search_parts(parts).await {
                Ok(uids) => found.push(crate::ServerHits { mailbox, uidvalidity, uids }),
                Err(e) if !e.is_connection_lost() => {
                    self.note(mailbox, format!("服务器没有搜这个文件夹：{e}"));
                    refused = Some(e.to_string());
                }
                Err(e) => return Err(e.into()),
            }
        }
        Ok(match refused {
            Some(e) if found.is_empty() => Err(e),
            _ => Ok(found),
        })
    }

    /// Creates, renames, deletes or empties a folder. The inner error is the
    /// server's refusal, shown to the user. The outer error means the
    /// connection is lost.
    async fn folder(&mut self, change: crate::FolderChange) -> Result<Result<Option<MailboxId>, String>, Failure> {
        use crate::FolderChange::*;
        // Pass the server's refusal to the user unchanged.
        macro_rules! ask {
            ($call:expr) => {
                match $call.await {
                    Ok(v) => v,
                    Err(e) if !e.is_connection_lost() => return Ok(Err(e.to_string())),
                    Err(e) => return Err(e.into()),
                }
            };
        }
        let all = self.db(|s| s.mailboxes(self.account))?;
        let find = |id: MailboxId| all.iter().find(|m| m.id == id).cloned();
        let delimiter = |m: Option<&Mailbox>| {
            m.and_then(|m| m.delimiter.clone())
                .or_else(|| all.iter().find_map(|m| m.delimiter.clone()))
                .unwrap_or_else(|| "/".to_owned())
        };
        let clean = |name: &str, delimiter: &str| -> Result<String, String> {
            let name = name.trim();
            if name.is_empty() {
                return Err("文件夹要有名字".into());
            }
            if name.contains(delimiter) || name.chars().any(char::is_control) {
                return Err(format!("文件夹的名字里不能有「{delimiter}」"));
            }
            Ok(name.to_owned())
        };
        match change {
            Create { name, parent } => {
                let parent = match parent {
                    Some(p) => match find(p) {
                        Some(p) => Some(p),
                        None => return Ok(Err("上一级文件夹已经不在了".into())),
                    },
                    None => None,
                };
                let d = delimiter(parent.as_ref());
                let name = match clean(&name, &d) {
                    Ok(n) => n,
                    Err(e) => return Ok(Err(e)),
                };
                let wire = match &parent {
                    Some(p) => format!("{}{d}{}", p.path_wire, yoji_imap::mutf7::encode(&name)),
                    None => yoji_imap::mutf7::encode(&name),
                };
                if all.iter().any(|m| m.path_wire == wire) {
                    return Ok(Err(format!("已经有「{name}」了")));
                }
                ask!(self.s.create(&wire));
                // For clients that only show subscribed folders.
                if let Err(e) = self.s.subscribe(&wire).await
                    && e.is_connection_lost()
                {
                    return Err(e.into());
                }
                self.refresh_list().await?;
                let now = self.db(|s| s.mailboxes(self.account))?;
                Ok(Ok(now.iter().find(|m| m.path_wire == wire).map(|m| m.id)))
            }
            Rename { mailbox, name } => {
                let Some(mb) = find(mailbox) else { return Ok(Err("这个文件夹已经不在了".into())) };
                if mb.role.is_some() {
                    return Ok(Err("收件箱、已发送这些文件夹不能改名".into()));
                }
                let d = delimiter(Some(&mb));
                let name = match clean(&name, &d) {
                    Ok(n) => n,
                    Err(e) => return Ok(Err(e)),
                };
                let within = |path: &str| path.rfind(&d).map(|i| path[..i + d.len()].to_owned()).unwrap_or_default();
                let wire = format!("{}{}", within(&mb.path_wire), yoji_imap::mutf7::encode(&name));
                let shown = format!("{}{name}", within(&mb.name));
                if wire == mb.path_wire {
                    return Ok(Ok(Some(mailbox)));
                }
                if all.iter().any(|m| m.path_wire == wire) {
                    return Ok(Err(format!("已经有「{name}」了")));
                }
                self.leave(mailbox).await?;
                ask!(self.s.rename(&mb.path_wire, &wire));
                // The rows keep their mail under the new paths. The LIST
                // that follows finds them there.
                let (old_wire, old_name) = (format!("{}{d}", mb.path_wire), format!("{}{d}", mb.name));
                self.db(|s| {
                    s.rename_mailbox(mailbox, |path, name| {
                        if path == mb.path_wire {
                            return Some((wire.clone(), shown.clone()));
                        }
                        let rest = path.strip_prefix(&old_wire)?;
                        let name_rest = name.strip_prefix(&old_name).unwrap_or(rest);
                        Some((format!("{wire}{d}{rest}"), format!("{shown}{d}{name_rest}")))
                    })
                })?;
                self.emit(Event::MailboxesChanged { account: self.account });
                self.refresh_list().await?;
                Ok(Ok(Some(mailbox)))
            }
            Delete { mailbox } => {
                let Some(mb) = find(mailbox) else { return Ok(Ok(None)) };
                if mb.role.is_some() {
                    return Ok(Err("收件箱、已发送这些文件夹不能删".into()));
                }
                let inside = format!("{}{}", mb.path_wire, delimiter(Some(&mb)));
                if all.iter().any(|m| m.path_wire.starts_with(&inside)) {
                    return Ok(Err("里面还有文件夹，先删掉或移走它们".into()));
                }
                self.leave(mailbox).await?;
                ask!(self.s.delete(&mb.path_wire));
                self.refresh_list().await?;
                Ok(Ok(None))
            }
            Empty { mailbox } => {
                let Some(mb) = find(mailbox) else { return Ok(Err("这个文件夹已经不在了".into())) };
                if !matches!(mb.role, Some(Role::Trash | Role::Junk)) {
                    return Ok(Err("只有已删除和垃圾邮件可以清空".into()));
                }
                let Some(sel) = self.select(mailbox).await? else {
                    return Ok(Err("服务器没让打开这个文件夹".into()));
                };
                if sel.exists > 0 {
                    ask!(self.s.uid_store("1:*", true, &["\\Deleted"]));
                    // Everything here is being removed, so a plain EXPUNGE
                    // removes nothing extra when UID EXPUNGE is unavailable.
                    if self.s.has_capability("UIDPLUS") {
                        ask!(self.s.uid_expunge("1:*"));
                    } else {
                        ask!(self.s.expunge());
                    }
                }
                self.sync_mailbox(mailbox, Scope::Full).await?;
                self.emit(Event::Changed { account: self.account, mailbox });
                Ok(Ok(Some(mailbox)))
            }
        }
    }

    /// Deselects `mailbox` so that the server can rename or delete it. The
    /// inbox is selected in its place.
    async fn leave(&mut self, mailbox: MailboxId) -> Result<(), Failure> {
        if self.selected.is_some_and(|(m, _)| m == mailbox) {
            self.selected = None;
            if let Err(e) = self.s.select("INBOX").await
                && e.is_connection_lost()
            {
                return Err(e.into());
            }
        }
        Ok(())
    }

    /// Fetches one body immediately. The inner error is shown to the user.
    /// The outer error means the connection is lost.
    async fn fetch_body(&mut self, message: MessageId) -> Result<Result<(), String>, Failure> {
        let Some((mailbox, uv, uid)) = self.db(|s| s.fetch_source(message))? else {
            return Ok(Err("no copy of this message is left on the server".into()));
        };
        if self.ensure_selected(mailbox).await? != Some(uv) {
            return Ok(Err("the folder changed on the server; it will sync again".into()));
        }
        let fetched = match self.s.uid_fetch(&uid.to_string(), "(UID BODY.PEEK[])").await {
            Ok(f) => f,
            Err(e) if !e.is_connection_lost() => return Ok(Err(e.to_string())),
            Err(e) => return Err(e.into()),
        };
        match fetched.into_iter().find(|f| f.uid == Some(uid)).and_then(|f| f.body) {
            Some(raw) => {
                let charset = self.db(|s| s.charset_override(message))?;
                let (snippet, attachments) = convert::body_info(&raw, charset.as_deref());
                self.db(|s| s.save_raw(message, &raw, snippet.as_deref(), attachments))?;
                self.emit(Event::BodyReady { account: self.account, message });
                Ok(Ok(()))
            }
            None => {
                self.db(|s| s.body_failed(message, "the server returned no body"))?;
                Ok(Err("the server returned no body".into()))
            }
        }
    }

    /// Runs the queued operations in order until one has to wait, then
    /// checks the other locations of the messages they acted on.
    async fn run_ops(&mut self) -> Result<(), Failure> {
        self.run_queue().await?;
        self.verify_siblings().await
    }

    /// On servers that share one message between folders, a change made in
    /// one folder shows in the others. A message read in the inbox is read in
    /// All Mail, and a deleted message is gone from every label. Those
    /// locations are checked now rather than at their next sweep.
    async fn verify_siblings(&mut self) -> Result<(), Failure> {
        while let Some((mailbox, wanted)) = self.verify.pop_first() {
            let Some(uv) = self.ensure_selected(mailbox).await? else { continue };
            let uids: Vec<u32> = wanted.into_iter().filter(|(v, _)| *v == uv).map(|(_, u)| u).collect();
            if uids.is_empty() {
                continue;
            }
            let listed_at = now();
            let mut server = Vec::new();
            for set in uid_sets(&uids) {
                let fetched = self.s.uid_fetch(&set, "(UID FLAGS)").await?;
                server.extend(fetched.iter().filter_map(convert::server_flags));
            }
            let r = self.db(|s| s.reconcile_uids(mailbox, uv, &server, &uids, listed_at))?;
            if !r.flag_changes.is_empty() {
                self.emit(Event::FlagsChanged { account: self.account, changes: r.flag_changes.clone() });
            }
            if !r.removed.is_empty() || !r.flag_changes.is_empty() {
                self.emit(Event::Changed { account: self.account, mailbox });
            }
        }
        Ok(())
    }

    async fn run_queue(&mut self) -> Result<(), Failure> {
        loop {
            let Some(op) = self.db(|s| s.next_op(self.account, now()))? else { return Ok(()) };
            self.db(|s| s.start_op(op.id))?;
            if op.uids.is_empty() && !matches!(op.kind, OpKind::Append { .. }) {
                if op.waiting_for_uids {
                    // A move's placeholder. The destination has to sync first.
                    self.due_now.insert(op.mailbox_id);
                    self.db(|s| s.fail_op(op.id, "waiting for the folder to sync", Some(now() + 30)))?;
                    return Ok(());
                }
                let outcome = match op.kind {
                    OpKind::Flags { .. } => OpOutcome::Flags,
                    OpKind::Move { .. } => OpOutcome::Moved { dest_uidvalidity: None, uid_map: vec![] },
                    OpKind::Copy { .. } => OpOutcome::Copied,
                    OpKind::Expunge => OpOutcome::Expunged,
                    OpKind::Append { .. } => unreachable!("appends are carried out"),
                };
                self.db(|s| s.finish_op(op.id, &outcome))?;
                continue;
            }
            let result = match self.execute(&op).await {
                // `attempts` was read before this run started.
                Err(OpError::Later(error)) if op.attempts + 1 >= LATER_ATTEMPTS => Err(OpError::Refused(error)),
                result => result,
            };
            match result {
                Ok(outcome) => {
                    self.db(|s| s.finish_op(op.id, &outcome))?;
                    self.emit(Event::Changed { account: self.account, mailbox: op.mailbox_id });
                    if let OpKind::Move { dest } = op.kind {
                        // The racing copy may have been synced already.
                        self.drop_duplicate_moves(dest)?;
                    }
                    if self.shares_messages {
                        for (mailbox, uv, uid) in self.db(|s| s.op_siblings(op.id))? {
                            self.verify.entry(mailbox).or_default().insert((uv, uid));
                        }
                    }
                }
                Err(OpError::Refused(error)) => {
                    let label = self.db(|s| s.op_label(op.id))?;
                    self.db(|s| s.fail_op(op.id, &error, None))?;
                    self.emit(Event::OpFailed { account: self.account, label, error });
                    self.emit(Event::Changed { account: self.account, mailbox: op.mailbox_id });
                    if let OpKind::Move { dest } = op.kind {
                        self.emit(Event::Changed { account: self.account, mailbox: dest });
                    }
                }
                Err(OpError::Later(error)) => {
                    let retry = now() + backoff(op.attempts + 1, &self.timing).as_secs().max(1) as i64;
                    self.db(|s| s.fail_op(op.id, &error, Some(retry)))?;
                    return Ok(());
                }
                Err(OpError::Fatal(f)) => {
                    let retry = now() + backoff(op.attempts + 1, &self.timing).as_secs() as i64;
                    self.db(|s| s.fail_op(op.id, &f.to_string(), Some(retry)))?;
                    return Err(f);
                }
            }
        }
    }

    async fn execute(&mut self, op: &Op) -> Result<OpOutcome, OpError> {
        if let OpKind::Append { flags } = op.kind {
            return self.append(op, flags).await;
        }
        match self.ensure_selected(op.mailbox_id).await? {
            Some(v) if v == op.uidvalidity => {}
            _ => return Err(OpError::Refused("the folder changed on the server".into())),
        }
        let sets = uid_sets(&op.uids);
        match op.kind {
            OpKind::Flags { add, remove } => {
                // Keywords the folder cannot store are kept locally only.
                let (add, remove) = match self.keywords {
                    true => (add, remove),
                    false => (add.difference(Flags::KEYWORDS), remove.difference(Flags::KEYWORDS)),
                };
                for set in &sets {
                    if !add.is_empty() {
                        self.s.uid_store(set, true, &add.imap_names()).await?;
                    }
                    if !remove.is_empty() {
                        self.s.uid_store(set, false, &remove.imap_names()).await?;
                    }
                }
                Ok(OpOutcome::Flags)
            }
            OpKind::Move { dest } => {
                let dest_mb = self.db(|s| s.mailbox(dest))?;
                let mut dest_uidvalidity = None;
                let mut pairs = Vec::new();
                if self.s.has_capability("MOVE") {
                    for set in &sets {
                        if let Some(c) = self.s.uid_move(set, &dest_mb.path_wire).await? {
                            dest_uidvalidity = Some(c.uidvalidity);
                            pairs.extend(trusted(c.pairs));
                        }
                    }
                } else {
                    // COPY is not idempotent. Record that it was done, so that
                    // a retry after a crash goes straight to the next step.
                    let progress = op.progress.as_ref();
                    if progress.and_then(|p| p.get("copied")).and_then(serde_json::Value::as_bool) == Some(true) {
                        dest_uidvalidity =
                            progress.and_then(|p| p.get("uidvalidity")).and_then(|v| v.as_u64()).map(|v| v as u32);
                        pairs = progress
                            .and_then(|p| p.get("pairs"))
                            .and_then(|v| serde_json::from_value(v.clone()).ok())
                            .unwrap_or_default();
                    } else {
                        for set in &sets {
                            if let Some(c) = self.s.uid_copy(set, &dest_mb.path_wire).await? {
                                dest_uidvalidity = Some(c.uidvalidity);
                                pairs.extend(trusted(c.pairs));
                            }
                        }
                        let progress =
                            serde_json::json!({ "copied": true, "uidvalidity": dest_uidvalidity, "pairs": pairs });
                        self.db(|s| s.op_progress(op.id, &progress))?;
                    }
                    self.delete_uids(&sets).await?;
                }
                // The destination's sync matches the new UIDs by headers.
                self.due_now.insert(dest);
                Ok(OpOutcome::Moved { dest_uidvalidity, uid_map: pairs })
            }
            OpKind::Copy { dest } => {
                let dest_mb = self.db(|s| s.mailbox(dest))?;
                // COPY is not idempotent. A retry after a crash must not
                // leave two copies.
                let copied = op.progress.as_ref().and_then(|p| p.get("copied")).and_then(serde_json::Value::as_bool);
                if copied != Some(true) {
                    for set in &sets {
                        self.s.uid_copy(set, &dest_mb.path_wire).await?;
                    }
                    self.db(|s| s.op_progress(op.id, &serde_json::json!({ "copied": true })))?;
                }
                self.due_now.insert(dest);
                Ok(OpOutcome::Copied)
            }
            OpKind::Expunge => {
                let trash = self.db(|s| s.mailbox_by_role(self.account, Role::Trash))?;
                match trash.filter(|t| self.gmail && t.id != op.mailbox_id) {
                    Some(trash) => self.expunge_through(&trash, &sets).await?,
                    None => self.delete_uids(&sets).await?,
                }
                Ok(OpOutcome::Expunged)
            }
            OpKind::Append { .. } => unreachable!("handled above"),
        }
    }

    /// APPENDs a message written in yoji. APPEND is not idempotent, but a
    /// retry after a lost response only risks a second copy, which the next
    /// sync shows and the user can delete. Losing a draft would be worse.
    async fn append(&mut self, op: &Op, flags: Flags) -> Result<OpOutcome, OpError> {
        let mb = self.db(|s| s.mailbox(op.mailbox_id))?;
        let raw = match self.db(|s| s.append_message(op.id))? {
            Some(m) => self.db(|s| s.raw(m))?,
            None => None,
        };
        let Some(raw) = raw else { return Err(OpError::Refused("the message to save is gone".into())) };
        // Large messages take longer to upload.
        let limit = self.timing.timeout + Duration::from_secs(raw.len() as u64 / 50_000);
        self.s.set_timeout(limit);
        let result = self.s.append(&mb.path_wire, &flags.imap_names(), &raw).await;
        self.s.set_timeout(self.timing.timeout);
        let appended = result?;
        // Without APPENDUID, the mailbox's next sync finds the message.
        self.due_now.insert(op.mailbox_id);
        Ok(OpOutcome::Appended { uidvalidity: appended.map(|a| a.0), uid: appended.map(|a| a.1) })
    }

    /// Deletes messages permanently on Gmail. Expunging from a folder only
    /// removes that label, and the message stays in All Mail. To delete it for
    /// good, it is moved to the trash and expunged there (Thunderbird does the
    /// same).
    async fn expunge_through(&mut self, trash: &Mailbox, sets: &[String]) -> yoji_imap::Result<()> {
        let mut there = Vec::new();
        for set in sets {
            if let Some(c) = self.s.uid_move(set, &trash.path_wire).await? {
                there.extend(c.pairs.iter().map(|p| p.1));
            }
        }
        // Without COPYUID the message stays in the trash, which Gmail
        // empties after 30 days.
        if !there.is_empty() {
            there.sort_unstable();
            there.dedup();
            self.selected = None;
            self.s.select(&trash.path_wire).await?;
            self.delete_uids(&uid_sets(&there)).await?;
        }
        self.due_now.insert(trash.id);
        Ok(())
    }

    /// Sets `\Deleted`, then runs UID EXPUNGE on just these UIDs. Never sends
    /// a plain EXPUNGE, which would also remove messages that other clients
    /// only marked as deleted. Without UIDPLUS the messages stay marked for
    /// the server to clean up.
    async fn delete_uids(&mut self, sets: &[String]) -> yoji_imap::Result<()> {
        for set in sets {
            self.s.uid_store(set, true, &["\\Deleted"]).await?;
        }
        if self.s.has_capability("UIDPLUS") {
            for set in sets {
                self.s.uid_expunge(set).await?;
            }
        }
        Ok(())
    }
}
