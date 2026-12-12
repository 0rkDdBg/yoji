//! Who a message is really from. Covers what the reader says when the
//! receiving server could not verify the sender or when replies would go
//! somewhere else, and the senders whose remote images load automatically.

use tauri::State;
use yoji_store::{Addr, Draft, DraftKind, MessageDetail, MessageId};

use crate::state::App;

type R<T> = Result<T, String>;

#[derive(Debug, Default, serde::Serialize)]
pub struct SenderNote {
    /// The receiving server checked and found that the message does not come
    /// from the domain of its From address.
    unverified: bool,
    /// Addresses outside the sender's organization that replies go to.
    reply_elsewhere: Vec<Addr>,
    /// Entry that lets the message's remote images load automatically: the
    /// address, or `@domain`.
    images: Option<String>,
}

impl SenderNote {
    pub fn unverified(&self) -> bool {
        self.unverified
    }
}

/// Returns a message's header block, as stored or taken from the whole
/// message.
fn head(app: &App, message: MessageId) -> Vec<u8> {
    if message >= 0 {
        let kept = app.store(|s| s.raw_headers(message)).unwrap_or_default();
        if !kept.is_empty() {
            return kept;
        }
    }
    crate::files::raw_here(app, message).ok().flatten().unwrap_or_default()
}

/// Returns what the reader says about the sender of the message it shows,
/// which is nothing for the user's own mail. The check results in an .eml
/// file opened from disk are ignored, because none of the user's servers
/// added them and the file can claim anything.
pub fn note(app: &App, detail: &MessageDetail) -> SenderNote {
    let file = detail.message_id < 0;
    let from = detail.from_addr.as_deref().unwrap_or_default().trim().to_lowercase();
    let own = if file { vec![] } else { app.store(|s| s.own_addresses()).unwrap_or_default() };
    if own.iter().any(|o| o.eq_ignore_ascii_case(&from)) {
        return SenderNote::default();
    }
    let head = head(app, detail.message_id);
    let domain = from.rsplit_once('@').map_or("", |(_, d)| d);
    // A mailing list forwards mail as its members wrote it, so their
    // domain's checks fail more often than not.
    let list = !yoji_mime::header_values(&head, "List-Id").is_empty();
    let unverified = !file
        && !list
        && !domain.is_empty()
        && yoji_mime::sender_checked(&head)
        && yoji_mime::sender_verified(&head, domain) == Some(false);
    let reply_elsewhere =
        yoji_mime::reply_elsewhere(&head).into_iter().map(|a| Addr { name: a.name, addr: a.addr }).collect();
    let images = if from.is_empty() { None } else { app.store(|s| s.images_allowed(&from)).ok().flatten() };
    SenderNote { unverified, reply_elsewhere, images }
}

/// A reply that goes where the original message asked, not to its sender.
#[derive(Debug, serde::Serialize)]
pub struct ReplyNote {
    /// Author of the original message.
    sender: String,
    /// The reply's recipients that the original message asked replies to go
    /// to.
    to: Vec<String>,
}

pub fn reply_note(app: &App, draft: &Draft) -> Option<ReplyNote> {
    if !matches!(draft.kind, DraftKind::Reply | DraftKind::ReplyAll) {
        return None;
    }
    let source = draft.source_id?;
    let sender = app.store(|s| s.message(source)).ok()?.from_addr?;
    let to: Vec<String> = yoji_mime::reply_elsewhere(&head(app, source))
        .into_iter()
        .map(|a| a.addr)
        .filter(|a| draft.to.iter().chain(&draft.cc).any(|t| t.addr.trim().eq_ignore_ascii_case(a)))
        .collect();
    (!to.is_empty()).then_some(ReplyNote { sender, to })
}

/// Lets the remote images of `pattern` (an address, or `@domain`) load
/// automatically, or stops that when `allow` is false.
#[tauri::command]
pub async fn allow_images(app: State<'_, App>, pattern: String, allow: bool) -> R<()> {
    app.store(|s| s.allow_images(&pattern, allow))
}

/// Returns the senders whose remote images load automatically.
#[tauri::command]
pub async fn image_senders(app: State<'_, App>) -> R<Vec<String>> {
    app.store(|s| s.image_senders())
}
