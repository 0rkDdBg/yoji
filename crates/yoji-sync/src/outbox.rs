//! Composing and sending: drafts created from the messages they answer,
//! their copies in the Drafts folder, and sending, with the copy for the
//! Sent folder.

use std::time::Duration;

use yoji_compose::reply::{self, Original};
use yoji_compose::{Address, Mailto};
use yoji_store::{
    AccountId, Addr, Draft, DraftId, DraftKind, Flags, MessageId, NewDraft, OpKind, Role, SentCopy, Store, now,
};

use crate::convert::{self, TLD};
use crate::crypto;
use crate::{AccountSender, Command, Db, Secret};

/// How to reach an account's SMTP server.
#[derive(Debug, Clone)]
pub struct Smtp {
    pub server: yoji_smtp::Server,
    pub user: String,
    pub secret: Secret,
    /// Timeout per step. Uploading a large message gets more time.
    pub timeout: Duration,
}

/// What a new draft starts from.
#[derive(Debug, Clone)]
pub enum Start {
    New {
        mailto: Option<Mailto>,
    },
    /// `only` is the part of the original to quote (the text selected in
    /// it). The whole original is quoted when it is `None`.
    Reply {
        message: MessageId,
        all: bool,
        only: Option<String>,
    },
    Forward {
        message: MessageId,
    },
    /// The messages, each in full, as attachments (.eml).
    ForwardAttached {
        messages: Vec<MessageId>,
    },
    /// A message's recipients, subject, text and files as a new message
    /// (作为新邮件编辑), for sending earlier mail again with changes.
    Again {
        message: MessageId,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendError {
    /// A problem with the draft or the store. Nothing was sent.
    Draft(String),
    /// A waiting or scheduled draft was withdrawn before its send time.
    TakenBack,
    Smtp(yoji_smtp::Error),
    /// Nothing was sent, and the server asked to try later or could not be
    /// reached. The draft is sent again automatically at `at`.
    Again {
        at: i64,
        error: yoji_smtp::Error,
    },
}

impl std::fmt::Display for SendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SendError::Draft(e) => write!(f, "{e}"),
            SendError::TakenBack => write!(f, "taken back"),
            SendError::Smtp(e) | SendError::Again { error: e, .. } => write!(f, "{e}"),
        }
    }
}

fn lock(db: &Db) -> std::sync::MutexGuard<'_, Store> {
    db.lock().unwrap_or_else(|e| e.into_inner())
}

fn to_compose(a: &Addr) -> Address {
    Address { name: a.name.clone(), addr: a.addr.clone() }
}

fn to_store(a: &Address) -> Addr {
    Addr { name: a.name.clone(), addr: a.addr.clone() }
}

fn from_mime(a: &yoji_mime::Address) -> Address {
    Address { name: a.name.clone(), addr: a.addr.clone() }
}

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

/// Parses the original of a reply or forward from its raw message.
fn original(raw: &[u8], charset: Option<&str>) -> Result<Original, String> {
    let parsed = yoji_mime::parse(raw, yoji_mime::Hints { tld: Some(TLD), charset }).map_err(err)?;
    let h = parsed.headers;
    let quoted = yoji_render::quoted(raw, charset);
    Ok(Original {
        from: h.from.as_ref().map(from_mime),
        reply_to: h.reply_to.iter().map(from_mime).collect(),
        to: h.to.iter().map(from_mime).collect(),
        cc: h.cc.iter().map(from_mime).collect(),
        date: h.date,
        subject: h.subject.unwrap_or_default(),
        message_id: h.message_id,
        references: h.thread,
        html: quoted.html,
        text: quoted.text,
    })
}

/// Returns a message as text for pasting elsewhere (`y y`): the headers, the
/// text (the HTML as text when there is no text part), and the names of the
/// attached files.
pub fn message_text(raw: &[u8], tz: i32, charset: Option<&str>) -> Result<String, String> {
    let o = original(raw, charset)?;
    let names: Vec<String> = yoji_mime::parse(raw, yoji_mime::Hints { tld: Some(TLD), charset })
        .map_err(err)?
        .attachments
        .into_iter()
        .filter(|a| !a.inline)
        .enumerate()
        .map(|(i, a)| {
            let n = i + 1;
            a.name
                .unwrap_or_else(|| if yoji_compose::english() { format!("attachment {n}") } else { format!("附件{n}") })
        })
        .collect();
    Ok(reply::as_text(&o, &names, tz))
}

/// Returns the initial body of a new message: an empty line to write on,
/// followed by the signature.
fn starting_body(signature: &str, plain: bool, text: Option<&str>) -> String {
    if plain {
        return signed(signature, true, text.unwrap_or_default());
    }
    let html = match text {
        Some(t) if !t.trim().is_empty() => {
            t.lines().map(|l| format!("<p>{}</p>", reply::text_to_html(l))).collect::<String>()
        }
        _ => "<p></p>".to_owned(),
    };
    signed(signature, false, &html)
}

/// Returns `body` with the account's signature below it, as the composer
/// adds it. `body` is text for a plain message and HTML for a rich one.
pub fn signed(signature: &str, plain: bool, body: &str) -> String {
    let signature = signature.trim();
    let mut body = body.to_owned();
    if !signature.is_empty() {
        if plain {
            body.push_str("\n\n-- \n");
            body.push_str(&yoji_render::html_to_text(signature));
        } else {
            body.push_str("<p></p>");
            body.push_str(signature);
        }
    }
    body
}

/// Replaces the old account's signature in `body` with the new account's,
/// at the last place it appears in the form it was inserted. A signature the
/// user edited is left alone. When the old account has no signature, the new
/// one is added at the end. Returns `None` when nothing changes.
fn swap_signature(body: &str, plain: bool, old: &str, new: &str) -> Option<String> {
    let (old, new) = (old.trim(), new.trim());
    if old == new {
        return None;
    }
    let block = |sig: &str| match (sig.is_empty(), plain) {
        (true, _) => String::new(),
        (false, true) => format!("\n\n-- \n{}", yoji_render::html_to_text(sig)),
        (false, false) => format!("<p></p>{sig}"),
    };
    let (old, new) = (block(old), block(new));
    if old.is_empty() {
        return Some(format!("{body}{new}"));
    }
    let at = body.rfind(&old)?;
    Some(format!("{}{new}{}", &body[..at], &body[at + old.len()..]))
}

/// Moves the draft to `account`. The signature is swapped (see
/// [`swap_signature`]), and the draft's copy in the old Drafts folder is
/// removed.
pub fn change_account(db: &Db, draft: DraftId, account: AccountId) -> Result<(), String> {
    let mut store = db.lock().unwrap_or_else(|e| e.into_inner());
    let d = store.draft(draft).map_err(err)?;
    if d.account_id == account {
        return Ok(());
    }
    let old = store.account_settings(d.account_id).map_err(err)?.signature;
    let new = store.account_settings(account).map_err(err)?.signature;
    let body = swap_signature(&d.body, d.plain, &old, &new);
    store.move_draft(draft, account, body.as_deref()).map_err(err)?;
    Ok(())
}

/// Gives the draft a Message-ID in the domain it is now sent from. The
/// original Message-ID names the account or address the draft was started
/// in, which anyone reading the headers would see.
pub fn match_message_id(db: &Db, draft: DraftId) -> Result<(), String> {
    let mut store = lock(db);
    let d = store.draft(draft).map_err(err)?;
    let from = match d.from_addr {
        Some(addr) => addr,
        None => {
            store.accounts().map_err(err)?.into_iter().find(|a| a.id == d.account_id).ok_or("no such account")?.email
        }
    };
    let domain = |a: &str| a.rsplit_once('@').map(|(_, d)| d.to_ascii_lowercase());
    if domain(&d.msgid) != domain(&from) {
        store.set_draft_msgid(draft, &yoji_compose::new_message_id(&from)).map_err(err)?;
    }
    Ok(())
}

/// Returns a file name for a message: its subject, sanitized.
pub fn eml_name(subject: &str) -> String {
    let cleaned: String =
        subject.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c }).take(60).collect();
    let cleaned = cleaned.trim().trim_end_matches('.');
    format!("{}.eml", if cleaned.is_empty() { "邮件" } else { cleaned })
}

/// Returns a message's headers and its body for the editor, to write it
/// again. The body is the HTML, sanitized like any message, or else the
/// text.
fn contents_of(raw: &[u8]) -> Result<(yoji_mime::Headers, String, bool), String> {
    let parsed = yoji_mime::parse(raw, yoji_mime::Hints { tld: Some(TLD), charset: None }).map_err(err)?;
    // HTML from elsewhere goes into the editor in the app's own page, so
    // sanitize it like any message first.
    let (body, plain) = match &parsed.html {
        Some(html) => (yoji_render::sanitize(html, &Default::default()), false),
        None => (parsed.text.clone().unwrap_or_default().replace("\r\n", "\n"), true),
    };
    Ok((parsed.headers, body, plain))
}

/// The non-inline attachments of a raw message, with their contents.
fn attachments_of(raw: &[u8]) -> Vec<(String, String, Vec<u8>)> {
    let Ok(parsed) = yoji_mime::parse(raw, yoji_mime::Hints { tld: Some(TLD), charset: None }) else { return vec![] };
    let mut out = Vec::new();
    for (i, a) in parsed.attachments.iter().enumerate() {
        if a.inline {
            continue;
        }
        if let Some(data) = yoji_mime::attachment_data(raw, i) {
            let name = a.name.clone().unwrap_or_else(|| format!("附件{}", i + 1));
            out.push((name, a.content_type.clone(), data));
        }
    }
    out
}

fn own_addresses(store: &Store) -> Vec<String> {
    store.own_addresses().unwrap_or_default()
}

/// Creates a draft for the composer. Replies and forwards need the
/// original's body to be fetched first.
pub fn new_draft(db: &Db, account: AccountId, start: Start, tz: i32) -> Result<DraftId, String> {
    let mut store = lock(db);
    let me = store.accounts().map_err(err)?.into_iter().find(|a| a.id == account).ok_or("no such account")?;
    let settings = store.account_settings(account).map_err(err)?;
    let plain = settings.plain;
    let msgid = yoji_compose::new_message_id(&me.email);
    let mut d = NewDraft {
        account_id: account,
        msgid,
        kind: DraftKind::New,
        source_id: None,
        in_reply_to: None,
        references: vec![],
        to: vec![],
        cc: vec![],
        bcc: vec![],
        subject: String::new(),
        body: String::new(),
        plain,
        quote_html: None,
        quote_text: None,
        server_copy: None,
    };
    let mut forwarded = Vec::new();
    // Who the original was sent to, for replies and forwards.
    let mut addressed: Option<Vec<String>> = None;
    // How the original was signed or encrypted.
    let mut was = None;
    match start {
        Start::New { mailto } => {
            let m = mailto.unwrap_or_default();
            d.to = m.to.iter().map(to_store).collect();
            d.cc = m.cc.iter().map(to_store).collect();
            d.bcc = m.bcc.iter().map(to_store).collect();
            d.subject = m.subject.unwrap_or_default();
            d.body = starting_body(&settings.signature, plain, m.body.as_deref());
        }
        Start::Reply { message, all, only } => {
            let raw = store.raw(message).map_err(err)?.ok_or("the original's body is not here yet")?;
            let (raw, security) = crypto::opened(&store, raw);
            was = security;
            let mut o = original(&raw, store.charset_override(message).map_err(err)?.as_deref())?;
            if let Some(part) = only.map(|t| t.replace("\r\n", "\n").trim().to_owned()).filter(|t| !t.is_empty()) {
                o.html = None;
                o.text = part;
            }
            addressed = Some(o.to.iter().chain(&o.cc).map(|a| a.addr.clone()).collect());
            let (to, cc) = reply::reply_recipients(&o, &own_addresses(&store), all);
            let (parent, refs) = reply::threading(&o);
            let (html, text) = reply::reply_quote(&o, tz);
            d.kind = if all { DraftKind::ReplyAll } else { DraftKind::Reply };
            d.source_id = Some(message);
            d.in_reply_to = parent;
            d.references = refs;
            d.to = to.iter().map(to_store).collect();
            d.cc = cc.iter().map(to_store).collect();
            d.subject = reply::reply_subject(&o.subject);
            d.body = starting_body(&settings.signature, plain, None);
            d.quote_html = Some(html);
            d.quote_text = Some(text);
        }
        Start::Forward { message } => {
            let raw = store.raw(message).map_err(err)?.ok_or("the original's body is not here yet")?;
            let (raw, security) = crypto::opened(&store, raw);
            was = security;
            let o = original(&raw, store.charset_override(message).map_err(err)?.as_deref())?;
            addressed = Some(o.to.iter().chain(&o.cc).map(|a| a.addr.clone()).collect());
            let (html, text) = reply::forward_quote(&o, tz);
            d.kind = DraftKind::Forward;
            d.source_id = Some(message);
            d.subject = reply::forward_subject(&o.subject);
            d.body = starting_body(&settings.signature, plain, None);
            d.quote_html = Some(html);
            d.quote_text = Some(text);
            forwarded = attachments_of(&raw);
        }
        Start::ForwardAttached { messages } => {
            let mut subjects = Vec::new();
            for &m in &messages {
                let raw = store.raw(m).map_err(err)?.ok_or("the original's body is not here yet")?;
                let h = yoji_mime::parse_headers(&raw, Some(TLD)).unwrap_or_default();
                if addressed.is_none() {
                    addressed = Some(h.to.iter().chain(&h.cc).map(|a| a.addr.clone()).collect());
                }
                let subject = h.subject.unwrap_or_default();
                forwarded.push((eml_name(&subject), "message/rfc822".to_owned(), raw));
                subjects.push(subject);
            }
            d.kind = DraftKind::Forward;
            d.source_id = (messages.len() == 1).then(|| messages[0]);
            d.subject = match subjects.as_slice() {
                [] => return Err("没有选中邮件".into()),
                [one] => reply::forward_subject(one),
                [first, ..] if yoji_compose::english() => {
                    format!("{} ({} messages)", reply::forward_subject(first), subjects.len())
                }
                [first, ..] => format!("{}（共 {} 封）", reply::forward_subject(first), subjects.len()),
            };
            d.body = starting_body(&settings.signature, plain, None);
        }
        Start::Again { message } => {
            let raw = store.raw(message).map_err(err)?.ok_or("the message's body is not here yet")?;
            let (raw, security) = crypto::opened(&store, raw);
            was = security;
            let (h, body, was_plain) = contents_of(&raw)?;
            addressed = Some(h.from.iter().map(|a| a.addr.clone()).collect());
            d.to = h.to.iter().map(|a| to_store(&from_mime(a))).collect();
            d.cc = h.cc.iter().map(|a| to_store(&from_mime(a))).collect();
            d.bcc = h.bcc.iter().map(|a| to_store(&from_mime(a))).collect();
            d.subject = h.subject.unwrap_or_default();
            d.body = body;
            d.plain = was_plain;
            forwarded = attachments_of(&raw);
        }
    }
    let id = store.create_draft(&d).map_err(err)?;
    for (name, ct, data) in forwarded {
        store.add_draft_attachment(id, &name, &ct, &data).map_err(err)?;
    }
    crypto::follow(&mut store, id, was.as_ref());
    // Answer mail sent to another address of the account from that address.
    if let Some(i) = addressed.and_then(|to| {
        settings.identities.iter().find(|i| to.iter().any(|a| a.eq_ignore_ascii_case(i.addr.trim()))).cloned()
    }) {
        let name = Some(i.name.trim()).filter(|n| !n.is_empty());
        store.set_draft_identity(id, name, Some(i.addr.trim())).map_err(err)?;
    }
    Ok(id)
}

/// Returns the draft that continues a message in the Drafts folder: the
/// draft yoji created it from, or a new draft built from its contents.
pub fn draft_from_message(db: &Db, message: MessageId) -> Result<DraftId, String> {
    let mut store = lock(db);
    let detail = store.message(message).map_err(err)?;
    if let Some(msgid) = &detail.msgid
        && let Some(id) = store.draft_by_msgid(detail.account_id, msgid).map_err(err)?
    {
        return Ok(id);
    }
    let raw = store.raw(message).map_err(err)?.ok_or("the draft's body is not here yet")?;
    let (raw, was) = crypto::opened(&store, raw);
    let (h, body, plain) = contents_of(&raw)?;
    let email = store.accounts().map_err(err)?.into_iter().find(|a| a.id == detail.account_id).map(|a| a.email);
    let d = NewDraft {
        account_id: detail.account_id,
        msgid: detail.msgid.clone().unwrap_or_else(|| yoji_compose::new_message_id(email.as_deref().unwrap_or(""))),
        kind: DraftKind::New,
        source_id: None,
        in_reply_to: h.in_reply_to.clone(),
        references: h.thread.clone(),
        to: h.to.iter().map(|a| to_store(&from_mime(a))).collect(),
        cc: h.cc.iter().map(|a| to_store(&from_mime(a))).collect(),
        bcc: h.bcc.iter().map(|a| to_store(&from_mime(a))).collect(),
        subject: h.subject.clone().unwrap_or_default(),
        body,
        plain,
        quote_html: None,
        quote_text: None,
        server_copy: Some(message),
    };
    let id = store.create_draft(&d).map_err(err)?;
    for (name, ct, data) in attachments_of(&raw) {
        store.add_draft_attachment(id, &name, &ct, &data).map_err(err)?;
    }
    crypto::follow(&mut store, id, was.as_ref());
    Ok(id)
}

/// Returns the sender name for outgoing mail, or `None` until the user sets
/// one. The default is the address's local part, which says nothing.
pub fn sender_name(a: &yoji_store::Account) -> Option<String> {
    let name = a.display_name.trim();
    let local = a.email.split('@').next().unwrap_or_default();
    (!name.is_empty() && name != a.email && name != local).then(|| name.to_owned())
}

/// Builds the message for a draft, with the quote below the written text
/// and the text part generated from the HTML.
fn message_of(store: &Store, d: &Draft, date: i64, tz: i32, for_drafts: bool) -> Result<yoji_compose::Message, String> {
    let me = store.accounts().map_err(err)?.into_iter().find(|a| a.id == d.account_id).ok_or("no such account")?;
    let from = match &d.from_addr {
        Some(addr) => Address {
            name: d.from_name.clone().filter(|n| !n.trim().is_empty()).or_else(|| sender_name(&me)),
            addr: addr.clone(),
        },
        None => Address { name: sender_name(&me), addr: me.email.clone() },
    };
    let quote_text = d.quote_text.as_deref().filter(|_| d.include_quote);
    let quote_html = d.quote_html.as_deref().filter(|_| d.include_quote);
    let (html, text) = if d.plain {
        let mut text = d.body.trim_end().to_owned();
        if let Some(q) = quote_text {
            text.push_str("\n\n");
            text.push_str(q);
        }
        (None, text)
    } else {
        let mut html = d.body.clone();
        let mut text = yoji_render::html_to_text(&d.body);
        if let (Some(qh), Some(qt)) = (quote_html, quote_text) {
            html.push('\n');
            html.push_str(qh);
            text.push_str("\n\n");
            text.push_str(qt);
        }
        (Some(html), text)
    };
    let attachments = store
        .draft_attachment_data(d.id)
        .map_err(err)?
        .into_iter()
        .map(|(name, content_type, data)| yoji_compose::Attachment { name, content_type, data })
        .collect();
    let extra_headers = crypto::autocrypt(store, &from.addr);
    Ok(yoji_compose::Message {
        from,
        to: d.to.iter().map(to_compose).collect(),
        cc: d.cc.iter().map(to_compose).collect(),
        bcc: d.bcc.iter().map(to_compose).collect(),
        subject: d.subject.clone(),
        date,
        tz_offset: tz,
        message_id: d.msgid.clone(),
        in_reply_to: d.in_reply_to.clone(),
        references: d.references.clone(),
        html,
        text,
        attachments,
        keep_bcc: for_drafts,
        receipt: d.receipt,
        priority: d.priority,
        sealed: crypto::scheme_of(d).is_some(),
        extra_headers,
    })
}

/// Queues a copy of the draft for the Drafts folder if the draft changed
/// since the last copy. Returns whether a copy was queued. The account task
/// carries it out when it receives [`Command::OpsQueued`].
pub fn save_copy(db: &Db, draft: DraftId, tz: i32) -> Result<bool, String> {
    let mut store = lock(db);
    let d = store.draft(draft).map_err(err)?;
    if d.rev <= d.server_rev || d.state == "sending" {
        return Ok(false);
    }
    let Some(drafts) = store.mailbox_by_role(d.account_id, Role::Drafts).map_err(err)? else { return Ok(false) };
    // Mail that is to be sent encrypted is not stored on the server in the
    // clear.
    if d.encrypt {
        return Ok(false);
    }
    // Use a later second than the last copy, so that the copies differ in
    // their Date header and therefore in their key.
    let last = d.server_copy.and_then(|m| store.message(m).ok()).and_then(|m| m.date).unwrap_or(0);
    let date = now().max(last + 1);
    let message = message_of(&store, &d, date, tz, true)?;
    let out = convert::outgoing(message.to_bytes());
    store.replace_draft_copy(draft, d.rev, drafts.id, &out).map_err(err)?;
    Ok(true)
}

/// Delays before each retry of a send that the server deferred. Greylisting
/// asks for a few minutes. If a server keeps deferring for longer than this,
/// the user should know about it.
pub const RETRY_AFTER: [i64; 4] = [60, 5 * 60, 15 * 60, 30 * 60];

/// Sends the draft immediately or, with `due`, sends a waiting or scheduled
/// draft whose time has come (unless it was withdrawn). On success the draft
/// is removed, its copy in the Drafts folder is deleted, the Sent folder gets
/// the message (from the server or from yoji, see [`SentCopy`]), and the
/// message replied to is marked as answered. On failure the draft waits in
/// the outbox for the user. It is retried automatically only when nothing
/// was sent and the server asked to try later or could not be reached
/// ([`RETRY_AFTER`]).
pub async fn send(
    db: &Db,
    smtp: &Smtp,
    draft: DraftId,
    tz: i32,
    task: &AccountSender,
    due: bool,
) -> Result<(), SendError> {
    let (message, account, envelope, draft_row, keys) = {
        let mut store = lock(db);
        let d = store.draft(draft).map_err(|e| SendError::Draft(e.to_string()))?;
        if due {
            if !store.claim_due(draft, now()).map_err(|e| SendError::Draft(e.to_string()))? {
                return Err(SendError::TakenBack);
            }
        } else {
            store.start_sending(draft).map_err(|e| SendError::Draft(e.to_string()))?;
        }
        if d.to.is_empty() && d.cc.is_empty() && d.bcc.is_empty() {
            let _ = store.send_failed(draft, "no recipients", false);
            return Err(SendError::Draft("no recipients".into()));
        }
        // The envelope sender is the login address, which every server
        // accepts. The From header may be another address of the account.
        let envelope =
            store.accounts().ok().and_then(|a| a.into_iter().find(|a| a.id == d.account_id)).map(|a| a.email);
        match message_of(&store, &d, now(), tz, false) {
            Ok(m) => {
                let envelope = envelope.unwrap_or_else(|| m.from.addr.clone());
                let keys = crypto::scheme_of(&d).map(|_| crypto::keyring(&store)).unwrap_or_default();
                (m, d.account_id, envelope, d, keys)
            }
            Err(e) => {
                let _ = store.send_failed(draft, &e, false);
                return Err(SendError::Draft(e));
            }
        }
    };
    let raw = match crypto::seal(&message, &draft_row, &keys) {
        Ok(raw) => raw,
        Err(e) => {
            let e = e.to_string();
            let _ = lock(db).send_failed(draft, &e, false);
            return Err(SendError::Draft(e));
        }
    };
    let to = message.recipients();
    let sent = match smtp.secret.smtp().await {
        Ok(auth) => yoji_smtp::send(&smtp.server, &smtp.user, &auth, &envelope, &to, &raw, smtp.timeout).await,
        Err(e) => Err(e),
    };
    if let Err(e) = sent {
        let store = lock(db);
        if let yoji_smtp::Error::Later(text) = &e
            && let Ok(Some(at)) = store.send_later(draft, text, tz, now(), &RETRY_AFTER)
        {
            return Err(SendError::Again { at, error: e });
        }
        let unsure = matches!(e, yoji_smtp::Error::Unsure(_));
        let _ = store.send_failed(draft, &e.to_string(), unsure);
        return Err(SendError::Smtp(e));
    }
    let out = convert::outgoing(raw);
    let mut store = lock(db);
    // The message was sent. What follows is bookkeeping, and a failure in it
    // must not put the draft back in the outbox to be sent twice.
    let d = store.draft(draft).ok();
    let sent = store.mailbox_by_role(account, Role::Sent).ok().flatten();
    let mut settings = store.account_settings(account).unwrap_or_default();
    match (sent, settings.sent_copy) {
        (None, _) => {}
        (Some(m), Some(SentCopy::Client)) => {
            let _ = store.queue_append(account, m.id, &out, Flags::SEEN, "存到已发送");
        }
        (Some(m), Some(SentCopy::Server)) => {
            let _ = store.store_sent(account, &out);
            task.send(Command::CheckMailbox(m.id));
        }
        (Some(_), None) => {
            if let Ok(message) = store.store_sent(account, &out) {
                task.send(Command::LearnSentCopy { message, msgid: message_id_of(&out) });
            } else {
                settings.sent_copy = Some(SentCopy::Client);
                let _ = store.set_account_settings(account, &settings);
            }
        }
    }
    if let Some(d) = d {
        if matches!(d.kind, DraftKind::Reply | DraftKind::ReplyAll)
            && let Some(source) = d.source_id
            && let Ok(detail) = store.message(source)
        {
            let locations: Vec<_> = detail.locations.iter().map(|l| l.0).collect();
            let _ = store.enqueue_auto(OpKind::Flags { add: Flags::ANSWERED, remove: Flags::NONE }, &locations);
        }
        let _ = store.finish_draft(draft);
    }
    drop(store);
    task.send(Command::OpsQueued);
    Ok(())
}

fn message_id_of(out: &yoji_store::Outgoing) -> String {
    out.header.msgid.clone().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swaps_signature_on_account_change() {
        let html = super::starting_body("<p>李雷</p>", false, None);
        let typed = html.replacen("<p></p>", "<p>你好</p>", 1);
        assert_eq!(
            super::swap_signature(&typed, false, "<p>李雷</p>", "<p>Lei</p>").unwrap(),
            "<p>你好</p><p></p><p>Lei</p>"
        );
        assert_eq!(super::swap_signature(&typed, false, "<p>李雷</p>", "").unwrap(), "<p>你好</p>");
        assert_eq!(super::swap_signature("<p>hi</p>", false, "", "<p>Lei</p>").unwrap(), "<p>hi</p><p></p><p>Lei</p>");
        assert_eq!(super::swap_signature("<p>hi</p><p>改过的</p>", false, "<p>李雷</p>", "<p>Lei</p>"), None);
        assert_eq!(super::swap_signature(&typed, false, "<p>李雷</p>", " <p>李雷</p>"), None);
        let text = super::starting_body("<p>李雷</p>", true, Some("hi"));
        assert_eq!(super::swap_signature(&text, true, "<p>李雷</p>", "<p>Lei</p>").unwrap(), "hi\n\n-- \nLei");
    }

    #[test]
    fn message_id_follows_sender_domain() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let add = |email: &str| {
            store
                .add_account(&yoji_store::NewAccount {
                    email: email.into(),
                    display_name: "Me".into(),
                    imap_host: "imap.example.com".into(),
                    imap_port: 993,
                    imap_security: yoji_store::Security::Tls,
                    smtp_host: None,
                    smtp_port: None,
                    smtp_security: yoji_store::Security::Tls,
                    username: email.into(),
                    auth: yoji_store::Auth::Password,
                })
                .unwrap()
        };
        let (mine, other) = (add("me@163.com"), add("me@example.org"));
        let db: Db = std::sync::Arc::new(std::sync::Mutex::new(store));
        let draft = new_draft(&db, mine, Start::New { mailto: None }, 480).unwrap();
        let msgid = || lock(&db).draft(draft).unwrap().msgid;
        assert!(msgid().ends_with("@163.com"));

        change_account(&db, draft, other).unwrap();
        match_message_id(&db, draft).unwrap();
        let moved = msgid();
        assert!(moved.ends_with("@example.org"), "{moved}");
        match_message_id(&db, draft).unwrap();
        assert_eq!(msgid(), moved, "kept while the domain is right");

        lock(&db).set_draft_identity(draft, None, Some("Me@Alias.Example")).unwrap();
        match_message_id(&db, draft).unwrap();
        assert!(msgid().ends_with("@Alias.Example"), "{}", msgid());
    }

    #[test]
    fn message_text_from_gbk_html_mail() {
        let raw = b"From: =?GBK?B?1cXOsA==?= <z@example.com>\r\n\
To: me@163.com\r\n\
Subject: =?GBK?B?vL62yLGouOY=?=\r\n\
Date: Sun, 18 Oct 2026 08:00:00 +0800\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=m\r\n\
\r\n\
--m\r\n\
Content-Type: multipart/related; boundary=r\r\n\
\r\n\
--r\r\n\
Content-Type: text/html; charset=gbk\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
PHA+uPfOu7rDo6w8L3A+PHVsPjxsaT7K1cjrICZhbXA7INans/Y8L2xpPjwvdWw+PGltZyBzcmM9ImNpZDpsb2dvIiBhbHQ9IrHq1r4iPg==\r\n\
--r\r\n\
Content-Type: image/png; name=logo.png\r\n\
Content-ID: <logo>\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
iVBORw0KGgo=\r\n\
--r--\r\n\
--m\r\n\
Content-Type: application/pdf; name=\"=?GBK?B?sai45i5wZGY=?=\"\r\n\
Content-Disposition: attachment; filename=\"=?GBK?B?sai45i5wZGY=?=\"\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
JVBERi0=\r\n\
--m--\r\n";
        let text = message_text(raw, 480, None).unwrap();
        assert!(
            text.starts_with("发件人：张伟 <z@example.com>\n日期：2026年10月18日 08:00\n收件人：me@163.com\n主题：季度报告\n\n各位好，\n"),
            "{text}"
        );
        assert!(text.contains("收入 & 支出") && !text.contains("<li>"), "{text}");
        assert!(text.ends_with("\n\n附件：报告.pdf\n"), "the inline logo is not an attachment: {text}");
    }

    #[test]
    fn starting_body_leaves_room_before_signature() {
        assert_eq!(starting_body("", false, None), "<p></p>");
        assert_eq!(starting_body("<p>李雷</p>", false, None), "<p></p><p></p><p>李雷</p>");
        assert_eq!(starting_body("<p>李雷</p>", true, None), "\n\n-- \n李雷");
        assert_eq!(starting_body("", false, Some("a\nb<c>")), "<p>a</p><p>b&lt;c&gt;</p>");
        assert_eq!(starting_body("", true, Some("hi")), "hi");
    }
}
