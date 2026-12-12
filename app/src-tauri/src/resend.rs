//! Redirecting a message and answering a read receipt request. Both are sent
//! at once through the account's SMTP server, without the composer.

use tauri::State;
use yoji_store::{Addr, MessageDetail, MessageId};

use crate::lang::pick;
use crate::state::App;

type R<T> = Result<T, String>;

async fn send(app: &App, out: yoji_sync::Outgoing) -> R<()> {
    let smtp = app.smtp(out.account).ok_or("这个账号还不能发信")?;
    yoji_sync::send_now(&smtp, &out).await.map_err(|e| format!("没发出去：{e}"))
}

/// Redirects the message unchanged to `to` (addresses as typed). Returns the
/// number of recipients.
#[tauri::command]
pub async fn redirect_message(app: State<'_, App>, message: MessageId, to: String, tz_offset: i32) -> R<usize> {
    let to = yoji_compose::parse_addresses(&to).map_err(|e| format!("收件人：{e}"))?;
    let db = app.db.clone();
    let now = yoji_store::now();
    let out = tauri::async_runtime::spawn_blocking(move || yoji_sync::redirect(&db, message, &to, now, tz_offset))
        .await
        .map_err(|e| e.to_string())??;
    let n = out.to.len();
    send(&app, out).await?;
    Ok(n)
}

/// Returns who requests a read receipt for the message, while the user has
/// not answered it in yoji or in another client. Returns `None` for mail from
/// the user's own addresses.
pub fn asked(app: &App, detail: &MessageDetail) -> Option<Addr> {
    let msgid = detail.msgid.as_deref()?;
    let mut head = app.store(|s| s.raw_headers(detail.message_id)).ok()?;
    if head.is_empty() {
        head = app.store(|s| s.raw(detail.message_id)).ok()??;
    }
    let asker = yoji_mime::receipt_to(&head)?;
    if app.store(|s| s.receipt(msgid)).ok()?.is_some() || app.store(|s| s.mdn_sent(detail.message_id)).ok()? {
        return None;
    }
    let own = app.store(|s| s.own_addresses()).unwrap_or_default();
    let from = detail.from_addr.as_deref().unwrap_or_default();
    if own.iter().any(|o| o.eq_ignore_ascii_case(from) || o.eq_ignore_ascii_case(&asker.addr)) {
        return None;
    }
    Some(Addr { name: asker.name, addr: asker.addr })
}

/// Sends the read receipt the message requests (`send_it`), or declines it.
/// Either way the user is not asked again. Other clients do not ask either
/// once the message's copies on the server are marked.
#[tauri::command]
pub async fn answer_receipt(app: State<'_, App>, message: MessageId, send_it: bool, tz_offset: i32) -> R<()> {
    let detail = app.store(|s| s.message(message))?;
    let msgid = detail.msgid.ok_or("这封邮件没有 Message-ID")?;
    if send_it {
        let db = app.db.clone();
        let now = yoji_store::now();
        let out = tauri::async_runtime::spawn_blocking(move || yoji_sync::receipt(&db, message, now, tz_offset))
            .await
            .map_err(|e| e.to_string())??;
        send(&app, out).await?;
    }
    let label = pick("标记回执已处理", "Mark the read receipt answered");
    app.store(|s| s.answer_receipt(message, &msgid, send_it, label))?;
    if let Some(sender) = app.sender(detail.account_id) {
        sender.send(yoji_sync::Command::OpsQueued);
    }
    Ok(())
}
