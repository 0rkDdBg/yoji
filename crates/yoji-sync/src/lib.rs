//! Sync engine. Each account runs one task that keeps the local store in sync
//! with the server and sends the user's queued operations.
//!
//! The first target is 163, which has no IDLE, CONDSTORE or UIDNEXT, so
//! everything works by polling: the inbox every minute, other folders every
//! 15 minutes, and a full flag-and-deletion sweep every 30 minutes. Junk and
//! the folders 163 sorts mail into on its own are checked for new mail as
//! often as the inbox, so that mail from senders that never belong there
//! can be moved back quickly.

mod account;
mod convert;
mod crypto;
mod index;
mod junk;
mod outbox;
mod probe;
mod resend;
pub mod roles;
mod secret;
mod transfer;
mod watcher;

pub use convert::redecoded;
pub use crypto::{keyring, opened};
pub use index::{body_text, index_step, spawn_indexer};
pub use junk::SenderRule;
pub use outbox::{
    RETRY_AFTER, SendError, Smtp, Start, change_account, draft_from_message, eml_name, match_message_id, message_text,
    new_draft, save_copy, send, sender_name, signed,
};
pub use probe::probe_noop;
pub use resend::{Outgoing, receipt, redirect, send_now};
pub use secret::{Secret, TokenError, TokenSource};
pub use transfer::import;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use tokio::sync::{mpsc, oneshot, watch};
use yoji_store::{AccountId, FlagChange, MailboxId, MessageId, Store};

/// The store, shared by the sync tasks and the app. Calls are short.
pub type Db = Arc<Mutex<Store>>;

/// The never-junk list, shared with the app, which updates it when the user
/// edits the rules.
pub type NeverJunk = Arc<RwLock<Vec<SenderRule>>>;

#[derive(Debug, Clone)]
pub enum Server {
    /// Implicit TLS, as on imap.163.com:993.
    Tls { host: String, port: u16 },
    /// STARTTLS before anything else, as with Proton Bridge on 127.0.0.1:1143.
    StartTls { host: String, port: u16 },
    /// Plain TCP, for tests against fakeimap.
    Plain(SocketAddr),
}

impl Server {
    pub fn new(host: &str, port: u16, security: yoji_store::Security) -> Server {
        let host = host.to_owned();
        match security {
            yoji_store::Security::Tls => Server::Tls { host, port },
            yoji_store::Security::StartTls => Server::StartTls { host, port },
        }
    }
}

/// Sync intervals, timeouts and batch sizes.
#[derive(Debug, Clone)]
pub struct Timing {
    pub inbox_poll: Duration,
    pub folder_poll: Duration,
    pub full_sweep: Duration,
    /// Timeout per command and per response read.
    pub timeout: Duration,
    /// Headers per FETCH.
    pub header_chunk: usize,
    /// Headers per backfill step. Other work can run between steps.
    pub backfill_chunk: usize,
    /// Number of newest UIDs whose flags are checked on every poll.
    pub recent_window: usize,
    pub prefetch_days: i64,
    pub prefetch_per_round: usize,
    /// Maximum bytes per prefetch round, except that one body is always
    /// fetched however large. A body the user requests waits for the current
    /// round.
    pub prefetch_round_bytes: u64,
    pub prefetch_max_size: u32,
    pub retry_min: Duration,
    pub retry_max: Duration,
    /// Interval at which a second connection asks the server whether the
    /// inbox changed (STATUS, or IDLE where the server supports it). This
    /// interval applies right after a change or after the window regains
    /// focus. It doubles after every check that found nothing, up to
    /// `watch_max`, or `away_watch_max` while the window is in the
    /// background. `None` means polling only.
    pub watch_interval: Option<Duration>,
    pub watch_max: Duration,
    pub away_watch_max: Duration,
    /// Upper limit of the inbox poll interval while the window is in the
    /// background. The interval doubles with every check that found nothing.
    pub away_inbox_max: Duration,
    /// Minimum interval between two syncs triggered by the window regaining
    /// focus (focus can flicker), and between two user-requested reconnects
    /// while offline. 163 locks accounts that log in too often.
    pub focus_gap: Duration,
    pub asked_reconnect_gap: Duration,
    /// Delays before each check of the Sent folder for the server's own
    /// copy, after the first message sent from an account.
    pub sent_copy_checks: Vec<Duration>,
}

/// Returns the backed-off interval: `base` doubled for each quiet check,
/// capped at `max` (and never less than `base`).
pub(crate) fn backed_off(base: Duration, quiet: u32, max: Duration) -> Duration {
    base.saturating_mul(1u32 << quiet.min(16)).min(max.max(base))
}

/// User activity that syncing follows: whether yoji's window has focus, and
/// how many refreshes the user has requested. The default is always
/// focused, so nothing backs off.
#[derive(Debug, Clone, Default)]
pub struct Presence(Option<watch::Receiver<(bool, u64)>>);

/// The app's side of [`Presence`].
#[derive(Debug)]
pub struct PresenceHandle(watch::Sender<(bool, u64)>);

impl PresenceHandle {
    /// Sets the focus state and returns whether the window had focus before.
    pub fn set_focused(&self, focused: bool) -> bool {
        let mut was = false;
        self.0.send_modify(|(f, _)| {
            was = *f;
            *f = focused;
        });
        was
    }

    /// Records a user-requested refresh, which resets the backoff.
    pub fn refreshed(&self) {
        self.0.send_modify(|(_, n)| *n += 1);
    }
}

impl Presence {
    pub fn new(focused: bool) -> (PresenceHandle, Presence) {
        let (tx, rx) = watch::channel((focused, 0));
        (PresenceHandle(tx), Presence(Some(rx)))
    }

    pub fn focused(&self) -> bool {
        self.0.as_ref().is_none_or(|r| r.borrow().0)
    }

    pub(crate) fn refreshes(&self) -> u64 {
        self.0.as_ref().map_or(0, |r| r.borrow().1)
    }

    /// Resolves when either value changes. Never resolves for the default.
    pub(crate) async fn changed(&mut self) {
        if let Some(r) = &mut self.0
            && r.changed().await.is_ok()
        {
            return;
        }
        std::future::pending().await
    }
}

impl Default for Timing {
    fn default() -> Timing {
        Timing {
            inbox_poll: Duration::from_secs(60),
            folder_poll: Duration::from_secs(15 * 60),
            full_sweep: Duration::from_secs(30 * 60),
            timeout: Duration::from_secs(60),
            header_chunk: 50,
            backfill_chunk: 200,
            recent_window: 500,
            prefetch_days: 90,
            prefetch_per_round: 20,
            prefetch_round_bytes: 1024 * 1024,
            prefetch_max_size: 10 * 1024 * 1024,
            retry_min: Duration::from_secs(2),
            retry_max: Duration::from_secs(300),
            // 1, 2, 4, 8, then every 10 seconds.
            watch_interval: Some(Duration::from_secs(1)),
            watch_max: Duration::from_secs(10),
            away_watch_max: Duration::from_secs(30),
            away_inbox_max: Duration::from_secs(300),
            focus_gap: Duration::from_secs(10),
            asked_reconnect_gap: Duration::from_secs(30),
            sent_copy_checks: vec![Duration::from_secs(2), Duration::from_secs(3), Duration::from_secs(5)],
        }
    }
}

#[derive(Debug, Clone)]
pub struct AccountConfig {
    pub account: AccountId,
    pub server: Server,
    pub username: String,
    pub secret: Secret,
    pub timing: Timing,
    pub never_junk: NeverJunk,
    pub presence: Presence,
}

/// A request from the app to an account's task.
#[derive(Debug)]
pub enum Command {
    /// Check every mailbox now, as the user requested. While offline,
    /// reconnect at most once per `asked_reconnect_gap`.
    SyncNow,
    /// The window regained focus. Acts like `SyncNow`, at most once per
    /// `focus_gap`, and resets the polling backoff.
    Focused,
    /// Operations were queued. Run them.
    OpsQueued,
    /// The inbox watcher saw new or removed mail. Check the inbox now.
    InboxChanged,
    /// Check this mailbox at the next opportunity (for example, when a
    /// message was just sent to it).
    CheckMailbox(MailboxId),
    /// The account's first message was sent. Find out whether the server
    /// files sent mail itself. If not, append `message` to the Sent folder,
    /// and do so for every later message.
    LearnSentCopy {
        message: MessageId,
        msgid: String,
    },
    /// Fetch a message's body now, ahead of everything else.
    FetchBody {
        message: MessageId,
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// Ask the server which messages in these mailboxes match. Used for mail
    /// whose body is not available locally for searching.
    Search {
        mailboxes: Vec<MailboxId>,
        parts: Vec<yoji_imap::SearchPart>,
        reply: oneshot::Sender<Result<Vec<ServerHits>, String>>,
    },
    /// Change the account's folders on the server, or empty one.
    Folder {
        change: FolderChange,
        reply: oneshot::Sender<Result<Option<MailboxId>, String>>,
    },
    /// Log in again, e.g. after the password was fixed or the user
    /// signed in again.
    Retry {
        secret: Option<Secret>,
    },
    Shutdown,
}

/// A change to an account's folders. Folder changes are not queued. They run
/// while the server is connected to accept or refuse them, and cannot be
/// undone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderChange {
    /// A new folder named `name`, inside `parent` or at the top level.
    Create { name: String, parent: Option<MailboxId> },
    /// A new last component for the folder's path. Subfolders move with it.
    Rename { mailbox: MailboxId, name: String },
    /// Removal of the folder and the mail in it.
    Delete { mailbox: MailboxId },
    /// Permanent removal of everything in the trash or the junk folder.
    Empty { mailbox: MailboxId },
}

/// Server search results for one mailbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerHits {
    pub mailbox: MailboxId,
    pub uidvalidity: u32,
    pub uids: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncState {
    Connecting,
    Syncing,
    Idle,
    /// The connection was lost. Retrying in `retry_in`.
    Offline {
        error: String,
        retry_in: Duration,
    },
    /// The server refused the login. Nothing more happens until `Retry`.
    AuthFailed {
        error: String,
    },
}

/// A notification from an account's task to the app.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    State {
        account: AccountId,
        state: SyncState,
    },
    MailboxesChanged {
        account: AccountId,
    },
    /// A mailbox's contents changed. Refresh any view that shows it.
    Changed {
        account: AccountId,
        mailbox: MailboxId,
    },
    /// Mail that arrived since the last check, excluding what the first sync
    /// or the backfill found.
    NewMail {
        account: AccountId,
        mailbox: MailboxId,
        messages: Vec<MessageId>,
    },
    /// Mail from a never-junk sender turned up in junk (or a folder the
    /// server sorted it into) and is being moved to the inbox.
    Rescued {
        account: AccountId,
        from: MailboxId,
        messages: Vec<MessageId>,
    },
    /// Flags changed on the server by another client.
    FlagsChanged {
        account: AccountId,
        changes: Vec<FlagChange>,
    },
    OpFailed {
        account: AccountId,
        label: String,
        error: String,
    },
    BodyReady {
        account: AccountId,
        message: MessageId,
    },
    /// Unusual server behavior worth logging, such as a refused header or a
    /// count that does not add up.
    Note {
        account: AccountId,
        mailbox: Option<MailboxId>,
        text: String,
    },
}

/// A running account task.
pub struct AccountHandle {
    tx: AccountSender,
    join: tokio::task::JoinHandle<()>,
}

/// A cheap, cloneable sender for an account's task.
#[derive(Clone)]
pub struct AccountSender(mpsc::UnboundedSender<Command>);

impl AccountSender {
    pub fn send(&self, command: Command) -> bool {
        self.0.send(command).is_ok()
    }

    pub async fn fetch_body(&self, message: MessageId) -> Result<(), String> {
        let (reply, rx) = oneshot::channel();
        if !self.send(Command::FetchBody { message, reply }) {
            return Err("the account is not running".into());
        }
        rx.await.unwrap_or_else(|_| Err("the account stopped".into()))
    }

    /// Asks the server which messages in `mailboxes` match `query`, between
    /// two sync steps. Returns `Ok(None)` when nothing in the query is better
    /// answered by the server than by the local index.
    pub async fn search(
        &self,
        mailboxes: Vec<MailboxId>,
        query: &yoji_search::Query,
    ) -> Result<Option<Vec<ServerHits>>, String> {
        let Some(parts) = query.server_search() else { return Ok(None) };
        let parts = parts
            .into_iter()
            .map(|p| match p {
                yoji_search::ServerPart::Key(k) => yoji_imap::SearchPart::Key(k),
                yoji_search::ServerPart::Text(t) => yoji_imap::SearchPart::Text(t),
            })
            .collect();
        let (reply, rx) = oneshot::channel();
        if !self.send(Command::Search { mailboxes, parts, reply }) {
            return Err("the account is not running".into());
        }
        rx.await.unwrap_or_else(|_| Err("the account is not connected".into())).map(Some)
    }
}

impl AccountSender {
    /// Applies `change` on the server between two sync steps. A new folder's
    /// id is returned.
    pub async fn folder(&self, change: FolderChange) -> Result<Option<MailboxId>, String> {
        let (reply, rx) = oneshot::channel();
        if !self.send(Command::Folder { change, reply }) {
            return Err("这个账号没有在运行".into());
        }
        rx.await.unwrap_or_else(|_| Err("和服务器的连接断了，连上以后再试".into()))
    }
}

impl AccountHandle {
    pub fn sender(&self) -> AccountSender {
        self.tx.clone()
    }

    pub fn send(&self, command: Command) -> bool {
        self.tx.send(command)
    }

    pub async fn fetch_body(&self, message: MessageId) -> Result<(), String> {
        self.tx.fetch_body(message).await
    }

    pub async fn shutdown(self) {
        let _ = self.tx.send(Command::Shutdown);
        let _ = self.join.await;
    }
}

/// Starts an account's task. Operations left running by a crash are reset
/// first so they are retried.
pub fn spawn_account(db: Db, config: AccountConfig, events: mpsc::UnboundedSender<Event>) -> AccountHandle {
    if let Ok(store) = db.lock() {
        let _ = store.reset_running();
    }
    let (tx, rx) = mpsc::unbounded_channel();
    // Weak, so that dropping the handle still ends the task.
    let join = tokio::spawn(account::supervise(db, config, events, rx, tx.downgrade()));
    AccountHandle { tx: AccountSender(tx), join }
}

#[cfg(test)]
mod tests;
