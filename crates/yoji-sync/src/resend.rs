//! Mail sent without the composer: a message redirected unchanged, and a
//! read receipt. Both are sent immediately, with no outbox and no copy in
//! the Sent folder.

use yoji_compose::Address;
use yoji_store::{MessageId, Store};

use crate::Db;
use crate::convert::TLD;
use crate::outbox::{Smtp, sender_name};

/// A message ready for SMTP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outgoing {
    pub account: yoji_store::AccountId,
    /// MAIL FROM address: the login, which every server accepts.
    pub envelope: String,
    pub to: Vec<String>,
    pub raw: Vec<u8>,
}

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

/// Returns the user's address that a message was sent to: another address
/// of the account if the message names it, otherwise the account's own, with
/// the name used for outgoing mail.
fn own_address(store: &Store, message: MessageId, headers: &yoji_mime::Headers) -> Result<(Address, String), String> {
    let account_id = store.message(message).map_err(err)?.account_id;
    let account = store.accounts().map_err(err)?.into_iter().find(|a| a.id == account_id).ok_or("没有这个账号")?;
    let settings = store.account_settings(account_id).map_err(err)?;
    let named = |a: &str| headers.to.iter().chain(&headers.cc).any(|t| t.addr.eq_ignore_ascii_case(a.trim()));
    let address = match settings.identities.iter().find(|i| named(&i.addr)) {
        Some(i) => Address {
            name: Some(i.name.trim().to_owned()).filter(|n| !n.is_empty()).or_else(|| sender_name(&account)),
            addr: i.addr.trim().to_owned(),
        },
        None => Address { name: sender_name(&account), addr: account.email.clone() },
    };
    Ok((address, account.email))
}

/// Redirects the message unchanged to `to`.
pub fn redirect(db: &Db, message: MessageId, to: &[Address], now: i64, tz: i32) -> Result<Outgoing, String> {
    if to.is_empty() {
        return Err("还没有收件人".into());
    }
    let store = db.lock().unwrap_or_else(|e| e.into_inner());
    let raw = store.raw(message).map_err(err)?.ok_or("这封邮件的原文还没取到")?;
    let headers = yoji_mime::parse_headers(&raw, Some(TLD)).unwrap_or_default();
    let (by, envelope) = own_address(&store, message, &headers)?;
    let id = yoji_compose::new_message_id(&by.addr);
    let raw = yoji_compose::redirect(&raw, &by, to, now, tz, &id);
    let mut rcpts: Vec<String> = Vec::new();
    for a in to {
        if !rcpts.iter().any(|r| r.eq_ignore_ascii_case(&a.addr)) {
            rcpts.push(a.addr.clone());
        }
    }
    Ok(Outgoing { account: store.message(message).map_err(err)?.account_id, envelope, to: rcpts, raw })
}

/// Builds the read receipt a message asks for.
pub fn receipt(db: &Db, message: MessageId, now: i64, tz: i32) -> Result<Outgoing, String> {
    let store = db.lock().unwrap_or_else(|e| e.into_inner());
    let mut head = store.raw_headers(message).map_err(err)?;
    if head.is_empty() {
        head = store.raw(message).map_err(err)?.ok_or("这封邮件的原文还没取到")?;
    }
    let asker = yoji_mime::receipt_to(&head).ok_or("这封邮件没有要回执")?;
    let headers = yoji_mime::parse_headers(&head, Some(TLD)).unwrap_or_default();
    let (me, envelope) = own_address(&store, message, &headers)?;
    let receipt = yoji_compose::Receipt {
        recipient: me.addr.clone(),
        message_id: yoji_compose::new_message_id(&me.addr),
        from: me,
        to: Address { name: asker.name, addr: asker.addr.clone() },
        subject: headers.subject.unwrap_or_default(),
        original_id: headers.message_id,
        date: now,
        tz_offset: tz,
    };
    let account = store.message(message).map_err(err)?.account_id;
    Ok(Outgoing { account, envelope, to: vec![asker.addr], raw: receipt.to_bytes() })
}

/// Sends `out` immediately.
pub async fn send_now(smtp: &Smtp, out: &Outgoing) -> Result<(), yoji_smtp::Error> {
    let auth = smtp.secret.smtp().await?;
    yoji_smtp::send(&smtp.server, &smtp.user, &auth, &out.envelope, &out.to, &out.raw, smtp.timeout).await
}
