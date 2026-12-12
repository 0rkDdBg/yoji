//! Requests from yoji-cli and their replies. Over the app's local socket
//! each is one line of JSON. When yoji-cli uses the store itself, the same
//! values go to [`crate::service::handle`] directly.
//!
//! Messages are named by their message id and drafts by their draft id.
//! Addresses are written as `Name <addr>`, and times in local time.

use serde::{Deserialize, Serialize};
use yoji_store::{AccountId, DraftId, MailboxId, MessageId};

/// A request from yoji-cli.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    Status,
    Folders {
        account: Option<String>,
    },
    /// Lists a folder, newest first. `folder` is an id, a role (`inbox`,
    /// `sent`, `收件箱`…), `unread`, or a folder name. The default is the
    /// inbox of every account.
    List {
        folder: Option<String>,
        account: Option<String>,
        offset: usize,
        limit: usize,
    },
    /// Searches with the app's syntax, such as `from:alice is:unread
    /// after:7d invoice`.
    Search {
        query: String,
        limit: usize,
    },
    /// Shows a message with its body as text, or as sanitized HTML. The
    /// body is fetched from the server if it is not stored yet. Showing a
    /// message does not mark it as read.
    Show {
        message: MessageId,
        html: bool,
    },
    /// Returns the raw message, headers included.
    Raw {
        message: MessageId,
    },
    /// Lists the conversation a message belongs to.
    Thread {
        message: MessageId,
    },
    /// Returns attachment `index` of a message.
    Attachment {
        message: MessageId,
        index: usize,
    },
    /// Runs one of [`crate::actions::ACTIONS`]. `folder` is the destination
    /// of `move` and `copy`.
    Act {
        action: String,
        messages: Vec<MessageId>,
        folder: Option<String>,
    },
    /// Checks every folder of every account now, waiting up to `timeout`
    /// seconds for it to finish.
    Sync {
        timeout: u64,
    },
    /// Creates a draft.
    Write(Write),
    /// Shows a draft.
    Draft {
        draft: DraftId,
    },
    /// Lists drafts that are waiting to be sent or failed to send.
    Outbox,
    /// Deletes a draft.
    Discard {
        draft: DraftId,
    },
    /// Sends a draft, or with `[cli] confirm_send` opens it in the composer
    /// for the user to send. Waits up to `wait` seconds for the outcome.
    Send {
        draft: DraftId,
        wait: u64,
    },
    /// Waits up to `wait` more seconds for the outcome of a draft handed
    /// over for sending.
    Wait {
        draft: DraftId,
        wait: u64,
    },
}

/// A reply on the socket.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reply {
    Ok(serde_json::Value),
    Error(String),
}

/// Reply to [`Request::Status`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Status {
    /// `app` when the running app answered, `cli` when yoji-cli used the
    /// store itself.
    pub by: String,
    pub data_dir: String,
    /// Whether sending waits for the user to press send in the app.
    pub confirm_send: bool,
    pub accounts: Vec<AccountStatus>,
}

/// An account and its connection state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountStatus {
    pub id: AccountId,
    pub email: String,
    /// One of `connecting`, `syncing`, `idle`, `offline`, `auth_failed` and
    /// `no_password`, or `not_running` when yoji-cli has not started it.
    pub state: String,
    pub error: Option<String>,
    /// Time the inbox was last checked.
    pub inbox_checked: Option<String>,
}

/// A folder and its counts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Folder {
    pub id: MailboxId,
    pub account: String,
    /// Display name, as the app shows it: the role's name, or the path
    /// without `[Gmail]/`.
    pub name: String,
    /// Path on the server.
    pub path: String,
    pub role: Option<String>,
    pub total: u32,
    pub unread: u32,
    /// Junk or a similar folder. Its unread count is meaningless, and
    /// `from_inbox` counts the unread mail the server moved there from the
    /// inbox.
    pub junk_like: bool,
    pub from_inbox: u32,
}

/// Messages in a folder, search results or a conversation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Listing {
    /// Description of what was listed, such as "Inbox · me@example.com".
    pub what: String,
    pub rows: Vec<Row>,
    /// Parts of the search query that were not understood.
    pub problems: Vec<String>,
}

/// A message in a list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Row {
    pub id: MessageId,
    pub thread: i64,
    pub account: String,
    pub folder: String,
    pub date: Option<String>,
    pub from: String,
    pub subject: String,
    pub snippet: Option<String>,
    pub unread: bool,
    pub flagged: bool,
    pub answered: bool,
    pub attachments: bool,
    /// An action on the message has not reached the server yet.
    pub pending: bool,
}

/// Reply to [`Request::Show`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub id: MessageId,
    pub thread: i64,
    pub account: String,
    pub msgid: Option<String>,
    pub date: Option<String>,
    pub from: Option<String>,
    pub reply_to: Vec<String>,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub subject: Option<String>,
    pub folders: Vec<String>,
    pub unread: bool,
    pub flagged: bool,
    pub answered: bool,
    pub attachments: Vec<Attachment>,
    /// Body as text, with HTML converted and links written out, or as
    /// sanitized HTML when `html` is set. `None` when the body could not be
    /// loaded, in which case `error` says why.
    pub body: Option<String>,
    pub html: bool,
    pub error: Option<String>,
}

/// An attachment of a message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Attachment {
    pub index: usize,
    pub name: Option<String>,
    pub content_type: String,
    pub size: usize,
    /// An image shown in the HTML body rather than an attached file.
    pub inline: bool,
}

/// A file with its contents in base64.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct File {
    pub name: String,
    pub content_type: String,
    pub data: String,
}

/// Reply to [`Request::Act`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Acted {
    pub label: String,
    pub messages: usize,
}

/// Reply to [`Request::Sync`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Synced {
    /// Whether every account finished, or gave up, in time.
    pub done: bool,
    pub accounts: Vec<AccountStatus>,
}

/// A message to write: a new one, or a reply to or forward of `message`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Write {
    /// One of `new`, `reply`, `reply_all` and `forward`.
    pub kind: String,
    pub message: Option<MessageId>,
    /// Address to send from: an account's address or one of its other
    /// addresses. New mail without it is sent from the first account.
    pub from: Option<String>,
    /// Recipients. When given, they replace the recipients of a reply.
    pub to: Option<Vec<String>>,
    pub cc: Option<Vec<String>>,
    pub bcc: Option<Vec<String>>,
    /// When given, it replaces the subject of a reply or forward.
    pub subject: Option<String>,
    /// Markdown for a rich message, text for a plain one. The account's
    /// signature is added below it.
    pub body: String,
    /// Whether the message is plain text. `None` uses the account's
    /// setting.
    pub plain: Option<bool>,
    /// Whether `body` is HTML already. Rich messages only.
    pub html: bool,
    /// Whether a reply or forward quotes the original below the text.
    pub quote: bool,
    pub attachments: Vec<File>,
    /// Whether to save a copy in the server's drafts folder, as the app
    /// does.
    pub upload: bool,
}

/// A draft as yoji-cli shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DraftInfo {
    pub id: DraftId,
    pub account: String,
    /// Sender, as `Name <addr>`.
    pub from: String,
    pub kind: String,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub subject: String,
    pub plain: bool,
    /// Text of the body.
    pub body: String,
    /// Whether the original is quoted below the text.
    pub quote: bool,
    pub attachments: Vec<DraftFile>,
    /// One of `editing`, `waiting`, `scheduled`, `sending` and `failed`.
    pub state: String,
    pub error: Option<String>,
    pub send_at: Option<String>,
}

/// An attachment of a draft.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DraftFile {
    pub name: String,
    pub size: i64,
}

/// Reply to [`Request::Send`], [`Request::Wait`] and [`Request::Discard`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sending {
    pub draft: DraftId,
    #[serde(flatten)]
    pub outcome: Outcome,
}

/// Outcome of a draft handed over for sending.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Outcome {
    Sent,
    Failed {
        error: String,
        /// Whether the message may have been sent anyway.
        unsure: bool,
    },
    /// Nothing was sent, and the server asked to try later or could not be
    /// reached. The draft is sent again at `at`, if the app is running.
    Retry {
        at: String,
        error: String,
    },
    /// The user discarded it.
    Discarded,
    /// The user closed it without sending. It is still a draft.
    Kept,
    /// The user scheduled it. It is sent then, if the app is running.
    Scheduled {
        at: String,
    },
    /// No outcome within the time given.
    Pending {
        why: String,
    },
}
