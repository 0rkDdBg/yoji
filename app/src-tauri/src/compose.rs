//! Mail composition: commands for the composer and for attachments in the
//! reader.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use tauri::{Emitter, Manager, State};
use yoji_store::{AccountId, Draft, DraftAttachment, DraftEdit, DraftId, MessageId, OutboxRow};
use yoji_sync::{Command, SendError, Start};

use crate::lang::pick;
use crate::state::App;
use yoji_compose::content_type;
use yoji_ctl::files::mark_of_the_web;
use yoji_ctl::proto::Outcome;
use yoji_ctl::service::{send_error_text, send_outcome};

type R<T> = Result<T, String>;

/// Maximum total size of a draft's attachments. Base64 makes them a third
/// larger, and 163 accepts about 50 MB per message.
const MAX_ATTACHMENTS: i64 = 35 * 1024 * 1024;

#[derive(serde::Serialize)]
pub struct DraftView {
    draft: Draft,
    /// The quote as shown in the composer, sanitized again so that remote
    /// images kept for the recipients are not loaded here.
    quote_preview: Option<String>,
    /// Sender as `Name <address>`, or the address alone.
    from: String,
    /// The address alone.
    from_addr: String,
    /// No sender name is set, so the composer shows where to set one.
    unnamed: bool,
    /// Note for a reply that goes where the original message asked, not to
    /// its sender.
    reply_note: Option<crate::trust::ReplyNote>,
}

fn view(app: &App, id: DraftId) -> R<DraftView> {
    let draft = app.store(|s| s.draft(id))?;
    let account = app.store(|s| s.accounts())?.into_iter().find(|a| a.id == draft.account_id).ok_or("没有这个账号")?;
    let name = draft.from_name.clone().filter(|n| !n.trim().is_empty()).or_else(|| yoji_sync::sender_name(&account));
    let addr = draft.from_addr.clone().unwrap_or_else(|| account.email.clone());
    let from_addr = addr.clone();
    let unnamed = name.is_none();
    let from = match name {
        Some(name) => format!("{name} <{addr}>"),
        None => addr,
    };
    let quote_preview = draft.quote_html.as_deref().map(|h| yoji_render::sanitize(h, &Default::default()));
    let reply_note = crate::trust::reply_note(app, &draft);
    Ok(DraftView { draft, quote_preview, from, from_addr, unnamed, reply_note })
}

/// Ensures a message's raw body is stored, fetching it from the server if
/// needed.
async fn ensure_body(app: &App, message: MessageId) -> R<()> {
    if app.store(|s| s.raw(message))?.is_some() {
        return Ok(());
    }
    let account = app.store(|s| s.message(message))?.account_id;
    let sender = app.sender(account).ok_or("这个账号没有在同步")?;
    sender.fetch_body(message).await.map_err(|e| format!("取原文失败：{e}"))
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> R<T> + Send + 'static) -> R<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

/// Creates a new draft. `kind` is `new` (with an optional `mailto:` link),
/// `reply`, `reply_all` or `forward` of `message`, or `again`, which writes
/// `message` anew. A reply quotes only `selection` when the text selected in
/// the message is passed. `tz_offset` is minutes east of UTC, for the dates
/// in quotes.
#[tauri::command]
pub async fn compose(
    app: State<'_, App>,
    kind: String,
    message: Option<MessageId>,
    account: Option<AccountId>,
    mailto: Option<String>,
    selection: Option<String>,
    tz_offset: i32,
) -> R<DraftView> {
    let (start, account) = match kind.as_str() {
        "new" => {
            let account = match account {
                Some(a) => a,
                None => app.store(|s| s.accounts())?.first().map(|a| a.id).ok_or("还没有添加账号")?,
            };
            (Start::New { mailto: mailto.as_deref().and_then(yoji_compose::parse_mailto) }, account)
        }
        "reply" | "reply_all" | "forward" | "again" => {
            let m = message.ok_or("没有选中邮件")?;
            ensure_body(&app, m).await?;
            let account = app.store(|s| s.message(m))?.account_id;
            let start = match kind.as_str() {
                "forward" => Start::Forward { message: m },
                "again" => Start::Again { message: m },
                k => Start::Reply { message: m, all: k == "reply_all", only: selection },
            };
            (start, account)
        }
        other => return Err(format!("不认识的写信方式 {other}")),
    };
    let db = app.db.clone();
    let id = blocking(move || yoji_sync::new_draft(&db, account, start, tz_offset)).await?;
    view(&app, id)
}

/// Creates a forward of `messages`, each attached whole, from the first
/// message's account.
#[tauri::command]
pub async fn forward_attached(app: State<'_, App>, messages: Vec<MessageId>, tz_offset: i32) -> R<DraftView> {
    let first = *messages.first().ok_or("没有选中邮件")?;
    for &m in &messages {
        ensure_body(&app, m).await?;
    }
    let account = app.store(|s| s.message(first))?.account_id;
    let db = app.db.clone();
    let start = Start::ForwardAttached { messages };
    let id = blocking(move || yoji_sync::new_draft(&db, account, start, tz_offset)).await?;
    view(&app, id)
}

/// Opens a message from the drafts folder for editing.
#[tauri::command]
pub async fn open_draft(app: State<'_, App>, message: MessageId) -> R<DraftView> {
    ensure_body(&app, message).await?;
    let db = app.db.clone();
    let id = blocking(move || yoji_sync::draft_from_message(&db, message)).await?;
    view(&app, id)
}

/// An address mail can be sent from: the account's own address or one of
/// its other addresses.
#[derive(serde::Serialize)]
pub struct FromAddress {
    account: AccountId,
    /// `None` for the account's own address.
    identity: Option<String>,
    /// `Name <address>`, as the recipient sees it.
    label: String,
}

/// Returns every address mail can be sent from, grouped by account.
#[tauri::command]
pub async fn senders(app: State<'_, App>) -> R<Vec<FromAddress>> {
    let mut out = Vec::new();
    for a in app.store(|s| s.accounts())? {
        let name = yoji_sync::sender_name(&a);
        let show = |name: Option<&str>, addr: &str| match name {
            Some(n) => format!("{n} <{addr}>"),
            None => addr.to_owned(),
        };
        out.push(FromAddress { account: a.id, identity: None, label: show(name.as_deref(), &a.email) });
        for i in app.store(|s| s.account_settings(a.id))?.identities {
            let n = Some(i.name.trim()).filter(|n| !n.is_empty()).or(name.as_deref());
            out.push(FromAddress { account: a.id, identity: Some(i.addr.clone()), label: show(n, &i.addr) });
        }
    }
    Ok(out)
}

/// Changes the address the draft is sent from. The composer's content is
/// saved, and the Message-ID moves to the new address's domain. When the
/// account changes, the signature follows and the copy in the old account's
/// drafts folder is removed.
#[tauri::command]
pub async fn set_draft_from(
    app: State<'_, App>,
    id: DraftId,
    account: AccountId,
    identity: Option<String>,
    edit: DraftEdit,
) -> R<DraftView> {
    let old = app.store(|s| s.draft(id))?.account_id;
    app.store(|s| s.edit_draft(id, &edit))?;
    let db = app.db.clone();
    blocking(move || yoji_sync::change_account(&db, id, account)).await?;
    if let Some(sender) = app.sender(old) {
        sender.send(Command::OpsQueued);
    }
    let found = match &identity {
        Some(addr) => Some(
            app.store(|s| s.account_settings(account))?
                .identities
                .into_iter()
                .find(|i| i.addr.eq_ignore_ascii_case(addr))
                .ok_or("这个账号没有这个发件地址")?,
        ),
        None => None,
    };
    let name = found.as_ref().map(|i| i.name.trim().to_owned()).filter(|n| !n.is_empty());
    let addr = found.as_ref().map(|i| i.addr.trim().to_owned());
    app.store(|s| s.set_draft_identity(id, name.as_deref(), addr.as_deref()))?;
    let db = app.db.clone();
    blocking(move || yoji_sync::match_message_id(&db, id)).await?;
    view(&app, id)
}

#[tauri::command]
pub async fn draft(app: State<'_, App>, id: DraftId) -> R<DraftView> {
    view(&app, id)
}

/// Queues a copy for the drafts folder if the draft changed since the last
/// copy.
async fn upload(app: &App, id: DraftId, tz_offset: i32) -> R<()> {
    let db = app.db.clone();
    let account = app.store(|s| s.draft(id))?.account_id;
    if blocking(move || yoji_sync::save_copy(&db, id, tz_offset)).await?
        && let Some(sender) = app.sender(account)
    {
        sender.send(Command::OpsQueued);
    }
    Ok(())
}

/// Saves the composer's content. With `upload`, a copy also goes to the
/// drafts folder. Returns the draft's revision.
#[tauri::command]
pub async fn save_draft(app: State<'_, App>, id: DraftId, edit: DraftEdit, upload: bool, tz_offset: i32) -> R<i64> {
    let rev = app.store(|s| s.edit_draft(id, &edit))?;
    if upload {
        self::upload(&app, id, tz_offset).await?;
    }
    Ok(rev)
}

/// Discards the draft and its copy in the drafts folder.
#[tauri::command]
pub async fn discard_draft(app: State<'_, App>, id: DraftId) -> R<()> {
    let account = app.store(|s| s.draft(id))?.account_id;
    app.store(|s| s.delete_draft(id))?;
    app.outcomes.record(id, Outcome::Discarded);
    if let Some(sender) = app.sender(account) {
        sender.send(Command::OpsQueued);
    }
    Ok(())
}

/// Records what became of a draft when the composer closes, for yoji-cli
/// waiting on it. A draft closed without sending is kept. A sent or
/// discarded draft has its outcome recorded elsewhere.
#[tauri::command]
pub async fn composer_closed(app: State<'_, App>, id: DraftId) -> R<()> {
    let Ok(d) = app.store(|s| s.draft(id)) else { return Ok(()) };
    match d.state.as_str() {
        "editing" | "failed" => app.outcomes.record(id, Outcome::Kept),
        "scheduled" => app.outcomes.record(id, yoji_ctl::service::draft_now(&app.db, id)),
        _ => {}
    }
    Ok(())
}

#[derive(Clone, serde::Serialize)]
struct Sent {
    draft: DraftId,
    subject: String,
    ok: bool,
    error: Option<String>,
    /// The message may have been sent anyway.
    unsure: bool,
    /// Time the server deferred the send to. It is retried automatically
    /// then.
    retry_at: Option<i64>,
}

/// Sends the draft in the background. `due` marks a waiting or scheduled
/// draft whose time has come. The `yoji://sent` event reports the result. A
/// failed send waits in the outbox, and only a send the server deferred is
/// retried automatically.
fn dispatch(handle: &tauri::AppHandle, id: DraftId, tz_offset: i32, due: bool) -> R<()> {
    let app = handle.state::<App>();
    let d = app.store(|s| s.draft(id))?;
    let smtp = app.smtp(d.account_id).ok_or("这个账号没有发信服务器，或还没登录")?;
    let sender = app.sender(d.account_id).ok_or("这个账号没有在同步")?;
    let db = app.db.clone();
    let handle = handle.clone();
    tauri::async_runtime::spawn(async move {
        let result = yoji_sync::send(&db, &smtp, id, tz_offset, &sender, due).await;
        if let Some(outcome) = send_outcome(&result) {
            handle.state::<App>().outcomes.record(id, outcome);
        }
        let sent = match &result {
            Ok(()) => Sent { draft: id, subject: d.subject, ok: true, error: None, unsure: false, retry_at: None },
            Err(SendError::TakenBack) => return,
            Err(e) => Sent {
                draft: id,
                subject: d.subject,
                ok: false,
                error: Some(send_error_text(e)),
                unsure: matches!(e, SendError::Smtp(yoji_smtp::Error::Unsure(_))),
                retry_at: match e {
                    SendError::Again { at, .. } => Some(*at),
                    _ => None,
                },
            },
        };
        if sent.retry_at.is_some() {
            handle.state::<App>().schedule.notify_one();
        }
        let _ = handle.emit("yoji://sent", sent);
        // Rank the recipients just written to higher next time.
        *handle.state::<App>().contacts.lock().unwrap_or_else(|e| e.into_inner()) = None;
    });
    Ok(())
}

#[derive(serde::Serialize)]
pub struct Sending {
    /// When the message is sent: shortly, while it can still be undone, or
    /// at the picked time. `None` when it is being sent now.
    pub at: Option<i64>,
}

/// Saves the draft and sends it at `at` (seconds since 1970), after the
/// `undo_send` undo window in seconds (view.toml), or at once.
#[tauri::command]
pub async fn send_draft(
    handle: tauri::AppHandle,
    app: State<'_, App>,
    id: DraftId,
    edit: DraftEdit,
    at: Option<i64>,
    tz_offset: i32,
) -> R<Sending> {
    if edit.to.is_empty() && edit.cc.is_empty() && edit.bcc.is_empty() {
        return Err("还没有收件人".into());
    }
    app.store(|s| s.edit_draft(id, &edit))?;
    let now = yoji_store::now();
    if let Some(at) = at {
        if at <= now {
            return Err("这个时间已经过去了".into());
        }
        // Keep a copy on the server too until then.
        upload(&app, id, tz_offset).await?;
        app.store(|s| s.schedule_send(id, at, tz_offset, true))?;
        app.schedule.notify_one();
        return Ok(Sending { at: Some(at) });
    }
    let account = app.store(|s| s.draft(id))?.account_id;
    if app.smtp(account).is_none() {
        return Err("这个账号没有发信服务器，或还没登录".into());
    }
    send_soon(&handle, &app, id, tz_offset)
}

/// Sends the draft after the `undo_send` undo window, or at once.
pub(crate) fn send_soon(handle: &tauri::AppHandle, app: &App, id: DraftId, tz_offset: i32) -> R<Sending> {
    let delay = crate::view::load(&app.config_dir).view.compose.undo_send;
    if delay == 0 {
        dispatch(handle, id, tz_offset, false)?;
        return Ok(Sending { at: None });
    }
    let at = yoji_store::now() + i64::from(delay);
    app.store(|s| s.schedule_send(id, at, tz_offset, false))?;
    app.schedule.notify_one();
    Ok(Sending { at: Some(at) })
}

/// Replies to a meeting invitation's organizer (RFC 5546 REPLY) from the
/// address the invitation was sent to. `answer` is accept, tentative or
/// decline. The reply is sent like any mail, with the undo window, and lands
/// in the sent folder. Returns the draft it was sent as, and when.
#[tauri::command]
pub async fn answer_invite(
    handle: tauri::AppHandle,
    app: State<'_, App>,
    message: MessageId,
    answer: String,
    tz_offset: i32,
) -> R<Answered> {
    // Text the organizer reads, in this yoji's UI language.
    let (partstat, verb, said) = match answer.as_str() {
        "accept" => ("ACCEPTED", pick("已接受", "Accepted"), pick("接受了邀请", "accepted the invitation")),
        "tentative" => ("TENTATIVE", pick("暂定", "Tentative"), pick("暂定参加", "tentatively accepted")),
        "decline" => ("DECLINED", pick("已拒绝", "Declined"), pick("拒绝了邀请", "declined the invitation")),
        other => return Err(format!("不认识的答复：{other}")),
    };
    let colon = pick("：", ": ");
    let detail = app.store(|s| s.message(message))?;
    let raw = crate::crypto::shown(&app, crate::commands::raw_of(&app, &detail).await?);
    let calendar = yoji_mime::calendar(&raw).ok_or("这封邮件里没有会议邀请")?;
    let invite = yoji_mime::ics::parse(&calendar).ok_or("这封邮件里没有会议邀请")?;
    let organizer = invite.organizer.clone().ok_or("邀请里没写组织者，回复不了")?;
    let account = detail.account_id;
    if app.smtp(account).is_none() {
        return Err("这个账号没有发信服务器，或还没登录".into());
    }
    let me = app.store(|s| s.accounts())?.into_iter().find(|a| a.id == account).ok_or("没有这个账号")?;
    let addr = crate::commands::invited_as(&app, account, &invite)?.unwrap_or_else(|| me.email.to_lowercase());
    // Invited at another address of the account: reply from that address.
    let identity = match addr.eq_ignore_ascii_case(&me.email) {
        true => None,
        false => app
            .store(|s| s.account_settings(account))?
            .identities
            .into_iter()
            .find(|i| i.addr.eq_ignore_ascii_case(&addr)),
    };
    let identity_name = identity.as_ref().map(|i| i.name.trim().to_owned()).filter(|n| !n.is_empty());
    let name = identity_name.clone().or_else(|| yoji_sync::sender_name(&me));
    let ics = yoji_mime::ics::reply(&invite, &addr, name.as_deref(), partstat, yoji_store::now());

    let db = app.db.clone();
    let id = blocking(move || yoji_sync::new_draft(&db, account, Start::New { mailto: None }, tz_offset)).await?;
    if let Some(i) = &identity {
        let set = app.store(|s| s.set_draft_identity(id, identity_name.as_deref(), Some(i.addr.trim())));
        let db = app.db.clone();
        let set = match set {
            Ok(_) => blocking(move || yoji_sync::match_message_id(&db, id)).await,
            Err(e) => Err(e),
        };
        if let Err(e) = set {
            let _ = app.store(|s| s.delete_draft(id));
            return Err(e);
        }
    }
    let title =
        invite.summary.clone().or_else(|| detail.subject.clone()).unwrap_or_else(|| pick("会议", "Meeting").into());
    let made = (|| -> R<()> {
        let plain = app.store(|s| s.draft(id))?.plain;
        let who = name.clone().unwrap_or_else(|| addr.clone());
        let text = format!("{who} {said}{colon}{title}");
        let edit = DraftEdit {
            to: vec![yoji_store::Addr { name: organizer.name.clone(), addr: organizer.addr.clone() }],
            subject: format!("{verb}{colon}{title}"),
            body: if plain { text } else { format!("<p>{}</p>", html_escape(&text)) },
            plain,
            ..Default::default()
        };
        app.store(|s| s.edit_draft(id, &edit))?;
        app.store(|s| s.add_draft_attachment(id, "invite.ics", "text/calendar; method=REPLY", ics.as_bytes()))?;
        Ok(())
    })();
    if let Err(e) = made {
        let _ = app.store(|s| s.delete_draft(id));
        return Err(e);
    }
    let sending = send_soon(&handle, &app, id, tz_offset)?;
    app.store(|s| s.record_invite_answer(account, &invite.uid, partstat, invite.sequence))?;
    crate::dav::answered(&handle, account, calendar, addr.clone(), partstat);
    Ok(Answered { draft: id, at: sending.at, subject: format!("{verb}{colon}{title}") })
}

#[derive(serde::Serialize)]
pub struct Answered {
    draft: DraftId,
    at: Option<i64>,
    subject: String,
}

fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Opens a message's calendar data in the system calendar app (Calendar on
/// macOS, Outlook or Calendar on Windows), which offers to add the event.
#[tauri::command]
pub async fn open_invite(handle: tauri::AppHandle, message: MessageId) -> R<()> {
    use tauri_plugin_opener::OpenerExt;
    let app = handle.state::<App>();
    let detail = crate::files::detail(&app, message)?;
    let raw = crate::crypto::shown(&app, crate::commands::raw_of(&app, &detail).await?);
    let calendar = yoji_mime::calendar(&raw).ok_or("这封邮件里没有日历")?;
    let dir = app.data_dir.join("opened").join(format!("{message}-invite"));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join("invite.ics");
    std::fs::write(&path, calendar).map_err(|e| format!("存不了：{e}"))?;
    mark_of_the_web(&path);
    handle.opener().open_path(path.display().to_string(), None::<&str>).map_err(|e| format!("打不开：{e}"))
}

/// Sends a message to the account's own address to check that sending works
/// and how the sent folder gets its copy.
#[tauri::command]
pub async fn send_test(handle: tauri::AppHandle, app: State<'_, App>, account: AccountId, tz_offset: i32) -> R<String> {
    let email = app.store(|s| s.accounts())?.into_iter().find(|a| a.id == account).ok_or("没有这个账号")?.email;
    let db = app.db.clone();
    let id = blocking(move || yoji_sync::new_draft(&db, account, Start::New { mailto: None }, tz_offset)).await?;
    let d = app.store(|s| s.draft(id))?;
    let text = pick(
        "这是 yoji 发的测试信：收到了就说明发信没问题。\n已发送文件夹里也应该有一份（服务器自己存的，或者 yoji 存的）。",
        "This is a test message from yoji: if it arrived, sending works.\n\
         There should be a copy in the Sent folder too (saved by the server, or by yoji).",
    );
    let body = if d.plain { text.to_owned() } else { text.lines().map(|l| format!("<p>{l}</p>")).collect() };
    let edit = DraftEdit {
        to: vec![yoji_store::Addr { name: None, addr: email.clone() }],
        subject: pick("yoji 测试信", "yoji test message").into(),
        body,
        plain: d.plain,
        ..Default::default()
    };
    app.store(|s| s.edit_draft(id, &edit))?;
    if let Err(e) = dispatch(&handle, id, tz_offset, false) {
        let _ = app.store(|s| s.delete_draft(id));
        return Err(e);
    }
    Ok(email)
}

/// Moves a waiting or scheduled message back to the composer.
#[tauri::command]
pub async fn unsend(app: State<'_, App>, id: DraftId) -> R<DraftView> {
    match app.store(|s| s.unschedule(id)) {
        Ok(true) => view(&app, id),
        Ok(false) => Err("已经在发了，撤不回来".into()),
        Err(_) => Err("已经发出去了，撤不回来".into()),
    }
}

/// A scheduled message whose account is still not running this long after
/// its send time fails, rather than waiting unnoticed.
const ACCOUNT_GRACE: i64 = 10 * 60;

/// Returns whether a scheduled message whose account is not running has
/// waited long enough to fail. The wait counts from its send time, or from
/// when the accounts were started if that is later, so that mail that came
/// due while yoji was closed gets the same grace. `started` is 0 until the
/// accounts have been started.
fn gives_up(now: i64, send_at: i64, started: i64) -> bool {
    started > 0 && now - send_at.max(started) > ACCOUNT_GRACE
}

/// Sends waiting and scheduled mail when its time comes. The loop wakes on
/// [`App::schedule`] or when the next message is due. Mail that came due
/// while yoji was closed is sent once its account is running.
pub fn spawn_scheduler(handle: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        let app = handle.state::<App>();
        loop {
            let now = yoji_store::now();
            for due in app.store(|s| s.due_sends(now)).unwrap_or_default() {
                if app.smtp(due.account_id).is_some() && app.sender(due.account_id).is_some() {
                    if let Err(e) = dispatch(&handle, due.id, due.tz, true) {
                        eprintln!("scheduled send: {e}");
                    }
                } else if gives_up(now, due.send_at, app.accounts_started.load(std::sync::atomic::Ordering::Relaxed))
                    && app.store(|s| s.claim_due(due.id, now)).unwrap_or(false)
                {
                    let error = "到点时这个账号还没登录，没发出去".to_owned();
                    let _ = app.store(|s| s.send_failed(due.id, &error, false));
                    app.outcomes.record(due.id, Outcome::Failed { error: error.clone(), unsure: false });
                    let subject = app.store(|s| s.draft(due.id)).map(|d| d.subject).unwrap_or_default();
                    let sent =
                        Sent { draft: due.id, subject, ok: false, error: Some(error), unsure: false, retry_at: None };
                    let _ = handle.emit("yoji://sent", sent);
                }
            }
            // Claimed messages are no longer due. One still waiting for its
            // account is checked again in a while.
            let next = app.store(|s| s.next_send_at()).ok().flatten();
            let wait = next.map_or(60, |t| (t - yoji_store::now()).clamp(1, 60)) as u64;
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(wait)) => {}
                _ = app.schedule.notified() => {}
            }
        }
    });
}

#[tauri::command]
pub async fn outbox(app: State<'_, App>) -> R<Vec<OutboxRow>> {
    app.store(|s| s.outbox())
}

fn attach(app: &App, id: DraftId, paths: &[PathBuf]) -> R<Vec<DraftAttachment>> {
    let mut total: i64 = app.store(|s| s.draft(id))?.attachments.iter().map(|a| a.size).sum();
    for path in paths {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "附件".into());
        if path.is_dir() {
            return Err(format!("「{name}」是文件夹，请先压缩成一个文件"));
        }
        let data = std::fs::read(path).map_err(|e| format!("读不了「{name}」：{e}"))?;
        total += data.len() as i64;
        if total > MAX_ATTACHMENTS {
            return Err(format!("加上「{name}」附件就超过 35 MB 了，服务器可能拒收；大文件请用网盘分享"));
        }
        app.store(|s| s.add_draft_attachment(id, &name, content_type(&name), &data))?;
    }
    Ok(app.store(|s| s.draft(id))?.attachments)
}

/// Images larger than this are attached instead. In the body, an image is
/// saved with every keystroke and is sent as a separate part anyway.
const MAX_INLINE_IMAGE: u64 = 8 * 1024 * 1024;

#[derive(serde::Serialize)]
pub struct InlineImages {
    /// `data:` URLs, in order.
    urls: Vec<String>,
    /// Images too large for the body, to be attached instead.
    too_big: Vec<String>,
}

fn inline_images(paths: &[PathBuf]) -> R<InlineImages> {
    let mut out = InlineImages { urls: vec![], too_big: vec![] };
    for path in paths {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let ct = content_type(&name);
        if !ct.starts_with("image/") || ct == "image/svg+xml" || ct == "image/heic" {
            return Err(format!("「{name}」不是能放进正文的图片（PNG、JPEG、GIF、WebP、BMP）"));
        }
        let size = std::fs::metadata(path).map_err(|e| format!("读不了「{name}」：{e}"))?.len();
        if size > MAX_INLINE_IMAGE {
            out.too_big.push(path.display().to_string());
            continue;
        }
        let data = std::fs::read(path).map_err(|e| format!("读不了「{name}」：{e}"))?;
        out.urls.push(yoji_compose::data_url(ct, &data));
    }
    Ok(out)
}

/// Lets the user pick images to insert in the body.
#[tauri::command]
pub async fn pick_images(handle: tauri::AppHandle) -> R<InlineImages> {
    use tauri_plugin_dialog::DialogExt;
    let picker = handle
        .dialog()
        .file()
        .set_title(pick("插入图片", "Insert image"))
        .add_filter(pick("图片", "Images"), &["png", "jpg", "jpeg", "gif", "webp", "bmp"]);
    let picked = blocking(move || Ok(picker.blocking_pick_files())).await?;
    let paths: Vec<PathBuf> = picked.unwrap_or_default().into_iter().filter_map(|p| p.into_path().ok()).collect();
    blocking(move || inline_images(&paths)).await
}

/// Handles image files dropped onto the text.
#[tauri::command]
pub async fn image_paths(paths: Vec<String>) -> R<InlineImages> {
    let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
    blocking(move || inline_images(&paths)).await
}

/// Lets the user pick files to attach.
#[tauri::command]
pub async fn attach_files(handle: tauri::AppHandle, id: DraftId) -> R<Vec<DraftAttachment>> {
    use tauri_plugin_dialog::DialogExt;
    let picker = handle.dialog().file().set_title(pick("添加附件", "Attach files"));
    let picked = blocking(move || Ok(picker.blocking_pick_files())).await?;
    let paths: Vec<PathBuf> = picked.unwrap_or_default().into_iter().filter_map(|p| p.into_path().ok()).collect();
    let app = handle.state::<App>();
    if paths.is_empty() {
        return Ok(app.store(|s| s.draft(id))?.attachments);
    }
    attach(&app, id, &paths)
}

/// Attaches files dropped onto the window.
#[tauri::command]
pub async fn attach_paths(app: State<'_, App>, id: DraftId, paths: Vec<String>) -> R<Vec<DraftAttachment>> {
    let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
    attach(&app, id, &paths)
}

#[tauri::command]
pub async fn remove_attachment(app: State<'_, App>, id: DraftId, attachment: i64) -> R<Vec<DraftAttachment>> {
    app.store(|s| s.remove_draft_attachment(id, attachment))?;
    Ok(app.store(|s| s.draft(id))?.attachments)
}

/// Returns recipients matching `query` by address, by name, or by the name's
/// pinyin or initials ("zw" finds 张伟). Contacts in the address book come
/// first, then its groups, then people mail was exchanged with.
#[tauri::command]
pub async fn contacts(app: State<'_, App>, query: String, limit: usize) -> R<Vec<crate::contacts::Suggestion>> {
    let all = {
        let cached = app.contacts.lock().unwrap_or_else(|e| e.into_inner()).clone();
        match cached {
            Some((at, list)) if at.elapsed() < Duration::from_secs(300) => list,
            _ => {
                let list = app.store(|s| s.contacts(5000))?;
                *app.contacts.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), list.clone()));
                list
            }
        }
    };
    let book = app.store(|s| s.people())?;
    Ok(crate::contacts::suggest(&book, all, &query, limit))
}

/// Saves an attachment to a location the user picks. Returns the path.
#[tauri::command]
pub async fn save_attachment(handle: tauri::AppHandle, message: MessageId, index: usize) -> R<Option<String>> {
    use tauri_plugin_dialog::DialogExt;
    let crate::attachments::File { name, data, .. } =
        crate::attachments::load_one(&handle.state::<App>(), message, index)?;
    let mut dialog = handle.dialog().file().set_title(pick("保存附件", "Save attachment")).set_file_name(&name);
    if let Ok(downloads) = handle.path().download_dir() {
        dialog = dialog.set_directory(downloads);
    }
    let Some(picked) = blocking(move || Ok(dialog.blocking_save_file())).await? else { return Ok(None) };
    let path = picked.into_path().map_err(|e| e.to_string())?;
    std::fs::write(&path, &data).map_err(|e| format!("存不了：{e}"))?;
    mark_of_the_web(&path);
    Ok(Some(path.display().to_string()))
}

/// File extensions that run code when opened. Such files can be saved but
/// are never opened from yoji.
const RUNNABLE: &[&str] = &[
    "exe",
    "com",
    "bat",
    "cmd",
    "msi",
    "msix",
    "msixbundle",
    "appx",
    "appxbundle",
    "ps1",
    "psm1",
    "vbs",
    "vbe",
    "js",
    "jse",
    "wsf",
    "wsh",
    "scr",
    "pif",
    "lnk",
    "hta",
    "cpl",
    "reg",
    "jar",
    "scf",
    "url",
    "inf",
    "application",
    "gadget",
    "msc",
    "chm",
    "iso",
    "img",
    "vhd",
    "vhdx",
    "app",
    "command",
    "sh",
    "pkg",
    "dmg",
    "terminal",
    "tool",
    "fileloc",
    "inetloc",
    "appref-ms",
    "settingcontent-ms",
    "library-ms",
    "rdp",
    "xll",
    "msp",
    "wsc",
    "py",
    "pyw",
    "jnlp",
];

/// Opens an attachment with the system's default app, from a copy in yoji's
/// data folder.
#[tauri::command]
pub async fn open_attachment(handle: tauri::AppHandle, message: MessageId, index: usize) -> R<()> {
    use tauri_plugin_opener::OpenerExt;
    let app = handle.state::<App>();
    let file = crate::attachments::load_one(&app, message, index)?;
    let ext = file.name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    if RUNNABLE.contains(&ext.as_str()) {
        return Err(format!("「{}」是可以直接运行的文件，yoji 不替你打开；要用的话先另存为，确认来源再说", file.name));
    }
    let path = crate::attachments::copy_out(&app, message, index, &file)?;
    handle.opener().open_path(path.display().to_string(), None::<&str>).map_err(|e| format!("打不开：{e}"))
}

/// Converts the editor's HTML to text, for switching a message to plain
/// text.
#[tauri::command]
pub fn html_to_text(html: String) -> String {
    yoji_render::html_to_text(&html)
}

#[derive(serde::Serialize)]
pub struct SettingsView {
    email: String,
    display_name: String,
    signature: String,
    plain: bool,
    /// The account's other sending addresses, one `Name <address>` per line.
    identities: String,
    /// How the sent folder gets its copy, once known.
    sent_copy: Option<yoji_store::SentCopy>,
}

#[tauri::command]
pub async fn account_settings(app: State<'_, App>, account: AccountId) -> R<SettingsView> {
    let a = app.store(|s| s.accounts())?.into_iter().find(|a| a.id == account).ok_or("没有这个账号")?;
    let s = app.store(|s| s.account_settings(account))?;
    let display_name = yoji_sync::sender_name(&a).unwrap_or_default();
    let identities = s
        .identities
        .iter()
        .map(|i| if i.name.trim().is_empty() { i.addr.clone() } else { format!("{} <{}>", i.name.trim(), i.addr) })
        .collect::<Vec<_>>()
        .join("\n");
    Ok(SettingsView {
        email: a.email,
        display_name,
        signature: s.signature,
        plain: s.plain,
        identities,
        sent_copy: s.sent_copy,
    })
}

/// Parses other addresses, one per line: `Name <address>` or the address
/// alone.
fn parse_identities(text: &str, own: &str) -> R<Vec<yoji_store::Identity>> {
    let mut out: Vec<yoji_store::Identity> = Vec::new();
    for (n, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let a = yoji_compose::parse_address(line.trim())
            .map_err(|_| format!("其他发件地址第 {} 行「{}」不是邮件地址", n + 1, line.trim()))?;
        if a.addr.eq_ignore_ascii_case(own) || out.iter().any(|i| i.addr.eq_ignore_ascii_case(&a.addr)) {
            continue;
        }
        out.push(yoji_store::Identity { name: a.name.unwrap_or_default(), addr: a.addr });
    }
    Ok(out)
}

#[tauri::command]
pub async fn set_account_settings(
    app: State<'_, App>,
    account: AccountId,
    display_name: String,
    signature: String,
    plain: bool,
    identities: String,
) -> R<()> {
    let email = app.store(|s| s.accounts())?.into_iter().find(|a| a.id == account).ok_or("没有这个账号")?.email;
    let mut s = app.store(|s| s.account_settings(account))?;
    s.identities = parse_identities(&identities, &email)?;
    s.signature = signature;
    s.plain = plain;
    app.store(|st| st.set_account_settings(account, &s))?;
    app.store(|st| st.set_display_name(account, display_name.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overdue_mail_waits_for_accounts() {
        let started = 1_000_000;
        assert!(!gives_up(started, 0, 0), "accounts not started yet");
        assert!(!gives_up(started + 60, 0, started), "came due while closed");
        assert!(gives_up(started + ACCOUNT_GRACE + 1, 0, started));
        let later = started + 3600;
        assert!(!gives_up(later + 60, later, started));
        assert!(gives_up(later + ACCOUNT_GRACE + 1, later, started));
    }

    #[test]
    fn parses_one_identity_per_line() {
        let got = parse_identities("李雷（工作） <work@x.com>\n\n  alias@x.com \nme@163.com\nWORK@x.com", "me@163.com")
            .unwrap();
        assert_eq!(
            got,
            [
                yoji_store::Identity { name: "李雷（工作）".into(), addr: "work@x.com".into() },
                yoji_store::Identity { name: String::new(), addr: "alias@x.com".into() },
            ],
            "the account's own address and repeats left out"
        );
        assert!(parse_identities("not an address", "me@163.com").unwrap_err().contains("第 1 行"));
    }
}
