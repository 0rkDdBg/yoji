//! Handling of yoji-cli's requests. The app runs these for requests on its
//! socket, and yoji-cli runs them itself when the app is not running. A
//! [`Host`] is whichever of the two holds the store and the account tasks.

use std::collections::HashMap;
use std::future::Future;
use std::path::Path;
use std::sync::MutexGuard;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::Serialize;
use yoji_store::{
    Account, AccountId, Addr, DraftEdit, DraftId, Flags, ListRow, LocationId, Mailbox, MailboxId, MessageId, Role,
    Store, UNIFIED_INBOX, UNIFIED_SENT, UNREAD_INBOX,
};
use yoji_sync::{AccountSender, Db, SendError, Start};

use crate::lang::pick;
use crate::names::{role_rank, shown_name};
use crate::pick;
use crate::proto::{self, Outcome, Request};

/// Maximum total size of a draft's attachments, as in the composer. Base64
/// makes them a third larger, and 163 accepts about 50 MB per message.
const MAX_ATTACHMENTS: i64 = 35 * 1024 * 1024;

/// Holder of the store and the account tasks: the app, or yoji-cli on its
/// own.
pub trait Host: Send + Sync {
    /// Returns `app` or `cli`.
    fn by(&self) -> &'static str;
    fn db(&self) -> &Db;
    fn data_dir(&self) -> &Path;
    fn config_dir(&self) -> &Path;
    /// Returns the account's state and error, as in [`proto::AccountStatus`].
    fn state(&self, account: AccountId) -> (String, Option<String>);
    /// Returns the account's sync task, starting it if needed.
    fn task(&self, account: AccountId) -> impl Future<Output = Result<AccountSender, String>> + Send;
    /// Has the queued operations of these accounts carried out.
    fn queued(&self, accounts: &[AccountId]) -> impl Future<Output = ()> + Send;
    /// Checks every folder of every account now, waiting up to `patience`.
    /// Returns whether all finished.
    fn sync(&self, patience: Duration) -> impl Future<Output = bool> + Send;
    /// Opens the draft in the composer for the user to send, and waits up to
    /// `patience` for the outcome.
    fn confirm(&self, draft: DraftId, patience: Duration) -> impl Future<Output = Result<Outcome, String>> + Send;
    /// Sends the draft, after the undo delay where there is one, and waits
    /// up to `patience` for the outcome.
    fn send(&self, draft: DraftId, patience: Duration) -> impl Future<Output = Result<Outcome, String>> + Send;
    /// Waits up to `patience` for the outcome of a draft handed over before.
    fn wait(&self, draft: DraftId, patience: Duration) -> impl Future<Output = Result<Outcome, String>> + Send;
    /// Called after the draft was deleted. Its copy on the server is queued
    /// for deletion.
    fn discarded(&self, _draft: DraftId) {}
    /// Returns the message as it reads, decrypted where the host can do so.
    fn readable(&self, raw: Vec<u8>) -> Vec<u8> {
        raw
    }
}

/// Locks the store, recovering it if a holder panicked.
pub fn lock(db: &Db) -> MutexGuard<'_, Store> {
    db.lock().unwrap_or_else(|e| e.into_inner())
}

fn err(e: yoji_store::Error) -> String {
    e.to_string()
}

fn to_value<T: Serialize>(v: T) -> Result<serde_json::Value, String> {
    serde_json::to_value(v).map_err(|e| e.to_string())
}

/// Returns the local offset from UTC in seconds. yoji-cli runs on the app's
/// machine, so this is the app's offset too.
pub fn local_offset() -> i32 {
    chrono::Local::now().offset().local_minus_utc()
}

fn local_time(secs: i64, format: &str) -> Option<String> {
    let t = chrono::DateTime::from_timestamp(secs, 0)?;
    Some(t.with_timezone(&chrono::Local).format(format).to_string())
}

fn short_time(secs: Option<i64>) -> Option<String> {
    local_time(secs?, "%Y-%m-%d %H:%M")
}

fn long_time(secs: Option<i64>) -> Option<String> {
    local_time(secs?, "%Y-%m-%d %H:%M:%S %:z")
}

fn addr_text(name: Option<&str>, addr: &str) -> String {
    match name.map(str::trim) {
        Some(n) if !n.is_empty() && n != addr => format!("{n} <{addr}>"),
        _ => addr.to_owned(),
    }
}

fn addrs(list: &[Addr]) -> Vec<String> {
    list.iter().map(|a| addr_text(a.name.as_deref(), &a.addr)).collect()
}

/// Carries out a request and returns its reply.
pub async fn handle<H: Host>(host: &H, request: Request) -> Result<serde_json::Value, String> {
    match request {
        Request::Status => to_value(status(host)?),
        Request::Folders { account } => to_value(folders(host.db(), account.as_deref())?),
        Request::List { folder, account, offset, limit } => {
            to_value(list(host.db(), folder.as_deref(), account.as_deref(), offset, limit)?)
        }
        Request::Search { query, limit } => to_value(search(host.db(), &query, limit)?),
        Request::Show { message, html } => to_value(show(host, message, html).await?),
        Request::Raw { message } => {
            let raw = body(host, message).await?;
            to_value(proto::File {
                name: format!("{message}.eml"),
                content_type: "message/rfc822".into(),
                data: BASE64.encode(raw),
            })
        }
        Request::Thread { message } => to_value(thread(host.db(), message)?),
        Request::Attachment { message, index } => {
            let raw = host.readable(body(host, message).await?);
            let f = crate::files::attachment(&raw, index)?;
            to_value(proto::File { name: f.name, content_type: f.content_type, data: BASE64.encode(f.data) })
        }
        Request::Act { action, messages, folder } => to_value(act(host, &action, &messages, folder.as_deref()).await?),
        Request::Sync { timeout } => {
            let done = host.sync(Duration::from_secs(timeout)).await;
            to_value(proto::Synced { done, accounts: account_statuses(host)? })
        }
        Request::Write(w) => {
            let id = write(host, w).await?;
            to_value(draft_info(host.db(), id)?)
        }
        Request::Draft { draft } => to_value(draft_info(host.db(), draft)?),
        Request::Outbox => to_value(outbox(host.db())?),
        Request::Discard { draft } => {
            let account = {
                let mut store = lock(host.db());
                let account = store.draft(draft).map_err(|_| no_draft(draft))?.account_id;
                store.delete_draft(draft).map_err(err)?;
                account
            };
            host.discarded(draft);
            host.queued(&[account]).await;
            to_value(proto::Sending { draft, outcome: Outcome::Discarded })
        }
        Request::Send { draft, wait } => {
            let d = lock(host.db()).draft(draft).map_err(|_| no_draft(draft))?;
            if d.to.is_empty() && d.cc.is_empty() && d.bcc.is_empty() {
                return Err(pick("还没有收件人", "The draft has no recipients").into());
            }
            if matches!(d.state.as_str(), "waiting" | "scheduled" | "sending") {
                return Err(pick!(
                    "这封已经在等着发了（{}），用 wait 等结果",
                    "The draft is already being sent ({}). Use wait for the outcome",
                    d.state
                ));
            }
            let patience = Duration::from_secs(wait);
            let outcome = if crate::settings::cli(host.config_dir()).0.confirm_send {
                host.confirm(draft, patience).await?
            } else {
                host.send(draft, patience).await?
            };
            to_value(proto::Sending { draft, outcome })
        }
        Request::Wait { draft, wait } => {
            let outcome = host.wait(draft, Duration::from_secs(wait)).await?;
            to_value(proto::Sending { draft, outcome })
        }
    }
}

fn no_draft(draft: DraftId) -> String {
    pick!("没有草稿 {}（发出去或丢掉了）", "No draft {} (it was sent or discarded)", draft)
}

fn account_statuses<H: Host>(host: &H) -> Result<Vec<proto::AccountStatus>, String> {
    let store = lock(host.db());
    let mut out = Vec::new();
    for a in store.accounts().map_err(err)? {
        let inbox = store.mailbox_by_role(a.id, Role::Inbox).map_err(err)?;
        let (state, error) = host.state(a.id);
        out.push(proto::AccountStatus {
            id: a.id,
            email: a.email,
            state,
            error,
            inbox_checked: short_time(inbox.and_then(|m| m.last_new_check)),
        });
    }
    Ok(out)
}

fn status<H: Host>(host: &H) -> Result<proto::Status, String> {
    Ok(proto::Status {
        by: host.by().into(),
        data_dir: host.data_dir().display().to_string(),
        confirm_send: crate::settings::cli(host.config_dir()).0.confirm_send,
        accounts: account_statuses(host)?,
    })
}

/// Finds an account by its id, its address, or a part of the address that
/// no other account's has (`163`, `gmail`).
pub fn find_account(store: &Store, spec: &str) -> Result<Account, String> {
    let accounts = store.accounts().map_err(err)?;
    let spec = spec.trim();
    let wanted = spec.to_lowercase();
    if let Ok(id) = spec.parse::<AccountId>()
        && let Some(a) = accounts.iter().find(|a| a.id == id)
    {
        return Ok(a.clone());
    }
    if let Some(a) = accounts.iter().find(|a| a.email.to_lowercase() == wanted) {
        return Ok(a.clone());
    }
    let matching: Vec<&Account> = accounts.iter().filter(|a| a.email.to_lowercase().contains(&wanted)).collect();
    let all = accounts.iter().map(|a| a.email.as_str()).collect::<Vec<_>>().join(", ");
    match matching.as_slice() {
        [one] => Ok((*one).clone()),
        [] => Err(pick!("没有账号「{}」；有：{}", "No account matches “{}”. Accounts: {}", spec, all)),
        _ => Err(pick!("「{}」不止对上一个账号；有：{}", "“{}” matches several accounts. Accounts: {}", spec, all)),
    }
}

/// Returns the role a folder argument names: a role id, or a name the app
/// shows in either language.
fn role_named(name: &str) -> Option<Role> {
    let n = name.trim().to_lowercase();
    Role::parse(&n).or(match n.as_str() {
        "收件箱" => Some(Role::Inbox),
        "已发送" | "发件箱" => Some(Role::Sent),
        "草稿箱" | "草稿" | "draft" => Some(Role::Drafts),
        "已删除" | "deleted" => Some(Role::Trash),
        "垃圾邮件" | "垃圾箱" | "spam" => Some(Role::Junk),
        "归档" => Some(Role::Archive),
        "所有邮件" | "all mail" => Some(Role::All),
        "星标邮件" | "starred" => Some(Role::Flagged),
        _ => None,
    })
}

/// Returns every selectable mailbox with its account, of one account or of
/// all.
fn listed_mailboxes(store: &Store, account: Option<&Account>) -> Result<Vec<(Account, Mailbox)>, String> {
    let mut out = Vec::new();
    for a in store.accounts().map_err(err)? {
        if account.is_some_and(|only| only.id != a.id) {
            continue;
        }
        for m in store.mailboxes(a.id).map_err(err)? {
            if m.selectable {
                out.push((a.clone(), m));
            }
        }
    }
    Ok(out)
}

/// Returns the mailbox a folder argument names, with a description. Without
/// one it is the inbox, or the unified inbox when there are several
/// accounts.
pub fn find_folder(store: &Store, spec: Option<&str>, account: Option<&str>) -> Result<(MailboxId, String), String> {
    let account = account.map(|a| find_account(store, a)).transpose()?;
    let accounts = store.accounts().map_err(err)?;
    let several = accounts.len() > 1 && account.is_none();
    let spec = spec.map(str::trim).filter(|s| !s.is_empty());
    let in_account = |m: &Mailbox, a: &Account| format!("{} · {}", shown_name(m.role, &m.name), a.email);
    let role = match spec {
        None => Some(Role::Inbox),
        Some(s) if matches!(s.to_lowercase().as_str(), "unread" | "未读") => {
            if account.is_some() {
                return Err(pick(
                    "unread 是所有账号收件箱里的未读；单个账号用 search \"in:inbox is:unread\"",
                    "unread lists unread mail in every account's inbox. For one account, search \"in:inbox is:unread\"",
                )
                .into());
            }
            return Ok((UNREAD_INBOX, pick("所有未读", "All unread").into()));
        }
        Some(s) => role_named(s),
    };
    if let Some(role) = role {
        if several && role == Role::Inbox {
            return Ok((UNIFIED_INBOX, pick("所有收件箱", "All inboxes").into()));
        }
        if several && role == Role::Sent {
            return Ok((UNIFIED_SENT, pick("所有已发送", "All sent").into()));
        }
        let found: Vec<(Account, Mailbox)> =
            listed_mailboxes(store, account.as_ref())?.into_iter().filter(|(_, m)| m.role == Some(role)).collect();
        let name = shown_name(Some(role), "");
        return match found.as_slice() {
            [(a, m)] => Ok((m.id, in_account(m, a))),
            [] => Err(pick!("没有「{}」文件夹", "No “{}” folder", name)),
            _ => {
                let all = found.iter().map(|(a, _)| a.email.as_str()).collect::<Vec<_>>().join(", ");
                Err(pick!(
                    "几个账号都有「{}」，加上 --account（{}）",
                    "Several accounts have “{}”. Add --account ({})",
                    name,
                    all
                ))
            }
        };
    }
    let spec = spec.unwrap_or_default();
    let all = listed_mailboxes(store, account.as_ref())?;
    if let Ok(id) = spec.parse::<MailboxId>()
        && let Some((a, m)) = all.iter().find(|(_, m)| m.id == id)
    {
        return Ok((m.id, in_account(m, a)));
    }
    let wanted = spec.to_lowercase();
    let found: Vec<&(Account, Mailbox)> = all
        .iter()
        .filter(|(_, m)| m.name.to_lowercase() == wanted || shown_name(m.role, &m.name).to_lowercase() == wanted)
        .collect();
    match found.as_slice() {
        [(a, m)] => Ok((m.id, in_account(m, a))),
        [] => Err(pick!(
            "没有叫「{}」的文件夹；folders 能列出全部",
            "No folder named “{}”. The folders command lists them all",
            spec
        )),
        _ => Err(pick!("几个账号都有「{}」，加上 --account", "Several accounts have “{}”. Add --account", spec)),
    }
}

fn folders(db: &Db, account: Option<&str>) -> Result<Vec<proto::Folder>, String> {
    let store = lock(db);
    let account = account.map(|a| find_account(&store, a)).transpose()?;
    let mut counts = HashMap::new();
    let mut out = Vec::new();
    for (a, m) in listed_mailboxes(&store, account.as_ref())? {
        if let std::collections::hash_map::Entry::Vacant(e) = counts.entry(a.id) {
            e.insert(store.counts(a.id).map_err(err)?);
        }
        let c = counts[&a.id].iter().find(|c| c.mailbox_id == m.id);
        out.push((
            a.id,
            role_rank(m.role),
            proto::Folder {
                id: m.id,
                account: a.email.clone(),
                name: shown_name(m.role, &m.name),
                path: m.name.clone(),
                role: m.role.map(|r| r.as_str().to_owned()),
                total: c.map_or(0, |c| c.total),
                unread: c.map_or(0, |c| c.unread),
                junk_like: m.junk_like(),
                from_inbox: c.map_or(0, |c| c.from_inbox),
            },
        ));
    }
    out.sort_by(|x, y| (x.0, x.1, &x.2.name).cmp(&(y.0, y.1, &y.2.name)));
    Ok(out.into_iter().map(|(_, _, f)| f).collect())
}

/// Converts list rows, naming each one's account and folder.
fn rows(store: &Store, rows: Vec<ListRow>) -> Result<Vec<proto::Row>, String> {
    let mut names: HashMap<MailboxId, (String, String)> = HashMap::new();
    for (a, m) in listed_mailboxes(store, None)? {
        names.insert(m.id, (shown_name(m.role, &m.name), a.email));
    }
    Ok(rows
        .into_iter()
        .map(|r| {
            let (folder, account) = names.get(&r.mailbox_id).cloned().unwrap_or_default();
            proto::Row {
                id: r.message_id,
                thread: r.thread_id,
                account,
                folder,
                date: short_time(r.date),
                from: addr_text(r.from_name.as_deref(), r.from_addr.as_deref().unwrap_or("")),
                subject: r.subject.unwrap_or_default(),
                snippet: r.snippet.filter(|s| !s.is_empty()),
                unread: !r.flags.contains(Flags::SEEN),
                flagged: r.flags.contains(Flags::FLAGGED),
                answered: r.flags.contains(Flags::ANSWERED),
                attachments: r.has_attachments,
                pending: r.pending,
            }
        })
        .collect())
}

fn list(
    db: &Db,
    folder: Option<&str>,
    account: Option<&str>,
    offset: usize,
    limit: usize,
) -> Result<proto::Listing, String> {
    let store = lock(db);
    let (mailbox, what) = find_folder(&store, folder, account)?;
    let found = store.list(mailbox, offset, limit.min(1000)).map_err(err)?;
    Ok(proto::Listing { what, rows: rows(&store, found)?, problems: vec![] })
}

fn search(db: &Db, query: &str, limit: usize) -> Result<proto::Listing, String> {
    let q = yoji_search::parse(query, yoji_store::now(), i64::from(local_offset()));
    let store = lock(db);
    let found = store.search(&q, limit.min(1000)).map_err(err)?;
    let what = pick!("搜索「{}」", "Search “{}”", query);
    Ok(proto::Listing { what, rows: rows(&store, found)?, problems: q.problems })
}

/// Returns the raw message, fetching it from the server first if it is not
/// stored yet.
async fn body<H: Host>(host: &H, message: MessageId) -> Result<Vec<u8>, String> {
    let (account, raw) = {
        let store = lock(host.db());
        let account = store.message(message).map_err(|_| no_message(message))?.account_id;
        (account, store.raw(message).map_err(err)?)
    };
    if let Some(raw) = raw {
        return Ok(raw);
    }
    let task = host.task(account).await?;
    task.fetch_body(message).await.map_err(|e| pick!("取正文失败：{}", "Failed to fetch the body: {}", e))?;
    let raw = lock(host.db()).raw(message).map_err(err)?;
    raw.ok_or_else(|| pick("服务器没有返回正文", "The server returned no body").into())
}

fn no_message(message: MessageId) -> String {
    pick!("没有邮件 {}", "No message {}", message)
}

async fn show<H: Host>(host: &H, message: MessageId, html: bool) -> Result<proto::Message, String> {
    let (detail, account, folders) = {
        let store = lock(host.db());
        let detail = store.message(message).map_err(|_| no_message(message))?;
        let account = store
            .accounts()
            .map_err(err)?
            .into_iter()
            .find(|a| a.id == detail.account_id)
            .map(|a| a.email)
            .unwrap_or_default();
        let mut folders = Vec::new();
        for &(_, mailbox, _) in &detail.locations {
            if let Ok(m) = store.mailbox(mailbox) {
                let name = shown_name(m.role, &m.name);
                if !folders.contains(&name) {
                    folders.push(name);
                }
            }
        }
        (detail, account, folders)
    };
    let flags = detail.locations.iter().fold(Flags::NONE, |f, l| f.union(l.2));
    let mut out = proto::Message {
        id: detail.message_id,
        thread: detail.thread_id,
        account,
        msgid: detail.msgid.clone(),
        date: long_time(detail.date),
        from: detail.from_addr.as_deref().map(|a| addr_text(detail.from_name.as_deref(), a)),
        reply_to: vec![],
        to: addrs(&detail.to),
        cc: addrs(&detail.cc),
        subject: detail.subject.clone(),
        folders,
        unread: !flags.contains(Flags::SEEN),
        flagged: flags.contains(Flags::FLAGGED),
        answered: flags.contains(Flags::ANSWERED),
        attachments: vec![],
        body: None,
        html,
        error: None,
    };
    let raw = match body(host, message).await {
        Ok(raw) => host.readable(raw),
        Err(e) => {
            out.error = Some(e);
            return Ok(out);
        }
    };
    let charset = detail.charset_override.as_deref();
    let parsed = match yoji_mime::parse(&raw, yoji_mime::Hints::cn(charset)) {
        Ok(p) => p,
        Err(e) => {
            out.error = Some(pick!("解析不了这封邮件：{}", "Could not parse the message: {}", e));
            return Ok(out);
        }
    };
    out.reply_to = parsed.headers.reply_to.iter().map(|a| addr_text(a.name.as_deref(), &a.addr)).collect();
    out.attachments = parsed
        .attachments
        .iter()
        .enumerate()
        .map(|(index, a)| proto::Attachment {
            index,
            name: a.name.clone(),
            content_type: a.content_type.clone(),
            size: a.size,
            inline: a.inline,
        })
        .collect();
    out.body = Some(match (&parsed.html, html) {
        (Some(h), true) => yoji_render::sanitize(h, &Default::default()),
        // Write links out. Where a message points is often what an agent
        // needs from it.
        (Some(h), false) => yoji_render::html_to_text(h),
        (None, true) => {
            out.html = false;
            parsed.text.clone().unwrap_or_default()
        }
        (None, false) => parsed.text.clone().unwrap_or_default(),
    });
    Ok(out)
}

fn thread(db: &Db, message: MessageId) -> Result<proto::Listing, String> {
    let store = lock(db);
    let detail = store.message(message).map_err(|_| no_message(message))?;
    let inbox = detail.locations.iter().find(|l| store.mailbox(l.1).is_ok_and(|m| m.role == Some(Role::Inbox)));
    let Some(&(_, mailbox, _)) = inbox.or(detail.locations.first()) else {
        return Err(pick("这封邮件已经不在任何文件夹里了", "The message is no longer in any folder").into());
    };
    let found = store.thread(message, mailbox).map_err(err)?;
    let what = pick!("会话 {}", "Conversation {}", detail.thread_id);
    Ok(proto::Listing { what, rows: rows(&store, found)?, problems: vec![] })
}

/// Returns the location of a message that an action moving it should use:
/// the one in the inbox, else one outside the folders that only mirror
/// others (Gmail's All Mail, starred).
fn movable(store: &Store, locations: &[(LocationId, MailboxId, Flags)]) -> Option<LocationId> {
    let role = |m: MailboxId| store.mailbox(m).ok().and_then(|m| m.role);
    locations
        .iter()
        .find(|l| role(l.1) == Some(Role::Inbox))
        .or_else(|| locations.iter().find(|l| !matches!(role(l.1), Some(Role::All | Role::Flagged))))
        .or(locations.first())
        .map(|l| l.0)
}

async fn act<H: Host>(
    host: &H,
    action: &str,
    messages: &[MessageId],
    folder: Option<&str>,
) -> Result<proto::Acted, String> {
    if !crate::actions::ACTIONS.contains(&action) {
        let all = crate::actions::ACTIONS.join(", ");
        return Err(pick!("不认识的操作 {}；可以是 {}", "Unknown action {}. Actions: {}", action, all));
    }
    if messages.is_empty() {
        return Err(pick("没有给邮件", "No messages given").into());
    }
    let (accounts, label) = {
        let mut store = lock(host.db());
        let mut locations = Vec::new();
        let mut first_account = None;
        for &m in messages {
            let d = store.message(m).map_err(|_| no_message(m))?;
            first_account.get_or_insert(d.account_id);
            if crate::actions::flags_only(action) {
                locations.extend(d.locations.iter().map(|l| l.0));
            } else if let Some(l) = movable(&store, &d.locations) {
                locations.push(l);
            }
        }
        let dest = match folder {
            None if crate::actions::needs_folder(action) => {
                return Err(pick!("{} 要用 --to 给目标文件夹", "{} needs a folder with --to", action));
            }
            Some(f) if crate::actions::needs_folder(action) => {
                let account = first_account.map(|a| a.to_string());
                Some(find_folder(&store, Some(f), account.as_deref())?.0)
            }
            _ => None,
        };
        let planned = crate::actions::plan(&store, action, &locations, dest)?;
        let label = pick!("agent：{}", "Agent: {}", planned.label);
        store.enqueue_many(&label, &planned.parts).map_err(err)?;
        (planned.accounts, label)
    };
    host.queued(&accounts).await;
    Ok(proto::Acted { label, messages: messages.len() })
}

/// Returns the account that sends from `addr`, and the identity when `addr`
/// is one of the account's other addresses.
fn sender_of(store: &Store, addr: &str) -> Result<(AccountId, Option<yoji_store::Identity>), String> {
    let wanted = yoji_compose::parse_address(addr.trim()).map(|a| a.addr).unwrap_or_else(|_| addr.trim().to_owned());
    for a in store.accounts().map_err(err)? {
        if a.email.eq_ignore_ascii_case(&wanted) {
            return Ok((a.id, None));
        }
        let settings = store.account_settings(a.id).map_err(err)?;
        if let Some(i) = settings.identities.into_iter().find(|i| i.addr.trim().eq_ignore_ascii_case(&wanted)) {
            return Ok((a.id, Some(i)));
        }
    }
    Err(pick!(
        "{} 不是哪个账号的发件地址（账号设置里的「其他发件地址」也算）",
        "{} is not an address of any account (other addresses in the account settings count too)",
        wanted
    ))
}

fn parse_list(list: &[String]) -> Result<Vec<Addr>, String> {
    let mut out = Vec::new();
    for item in list {
        let parsed = yoji_compose::parse_addresses(item).map_err(|e| format!("“{item}”: {e}"))?;
        out.extend(parsed.into_iter().map(|a| Addr { name: a.name, addr: a.addr }));
    }
    Ok(out)
}

/// Creates the draft an agent wrote. Returns its id.
async fn write<H: Host>(host: &H, w: proto::Write) -> Result<DraftId, String> {
    let tz = local_offset() / 60;
    let db = host.db();
    let from = w.from.as_deref().map(|f| sender_of(&lock(db), f)).transpose()?;
    let (start, account) = match w.kind.as_str() {
        "new" => {
            let account = match &from {
                Some((a, _)) => *a,
                None => {
                    let first = lock(db).accounts().map_err(err)?.first().map(|a| a.id);
                    first.ok_or_else(|| pick("还没有添加账号", "No account has been added yet").to_owned())?
                }
            };
            (Start::New { mailto: None }, account)
        }
        "reply" | "reply_all" | "forward" => {
            let m = w.message.ok_or_else(|| pick("回复和转发要给邮件 id", "Replies and forwards need a message id"))?;
            body(host, m).await?;
            let account = lock(db).message(m).map_err(|_| no_message(m))?.account_id;
            let start = match w.kind.as_str() {
                "forward" => Start::Forward { message: m },
                k => Start::Reply { message: m, all: k == "reply_all", only: None },
            };
            (start, account)
        }
        other => {
            return Err(pick!(
                "不认识的写法 {}：可以是 new、reply、reply_all、forward",
                "Unknown kind {}. Kinds: new, reply, reply_all, forward",
                other
            ));
        }
    };
    let id = yoji_sync::new_draft(db, account, start, tz)?;
    let written = (|| {
        if let Some((from_account, identity)) = &from {
            if *from_account != account {
                yoji_sync::change_account(db, id, *from_account)?;
            }
            let name = identity.as_ref().map(|i| i.name.trim().to_owned()).filter(|n| !n.is_empty());
            let addr = identity.as_ref().map(|i| i.addr.trim().to_owned());
            lock(db).set_draft_identity(id, name.as_deref(), addr.as_deref()).map_err(err)?;
            yoji_sync::match_message_id(db, id)?;
        }
        let mut store = lock(db);
        let d = store.draft(id).map_err(err)?;
        let plain = w.plain.unwrap_or(d.plain);
        if w.html && plain {
            return Err(pick("纯文本的信不能用 HTML 正文", "A plain text message cannot have an HTML body").to_owned());
        }
        let signature = store.account_settings(d.account_id).map_err(err)?.signature;
        let text = if plain || w.html { w.body.clone() } else { crate::markdown::to_html(&w.body) };
        let edit = DraftEdit {
            to: match &w.to {
                Some(to) => parse_list(to)?,
                None => d.to.clone(),
            },
            cc: match &w.cc {
                Some(cc) => parse_list(cc)?,
                None => d.cc.clone(),
            },
            bcc: match &w.bcc {
                Some(bcc) => parse_list(bcc)?,
                None => d.bcc.clone(),
            },
            subject: w.subject.clone().unwrap_or(d.subject.clone()),
            body: yoji_sync::signed(&signature, plain, &text),
            plain,
            include_quote: w.quote,
            receipt: d.receipt,
            priority: d.priority,
            crypto: d.crypto.clone(),
            sign: d.sign,
            encrypt: d.encrypt,
        };
        store.edit_draft(id, &edit).map_err(err)?;
        let mut total: i64 = d.attachments.iter().map(|a| a.size).sum();
        for f in &w.attachments {
            let data = BASE64.decode(&f.data).map_err(|e| format!("“{}”: {e}", f.name))?;
            total += data.len() as i64;
            if total > MAX_ATTACHMENTS {
                return Err(pick!(
                    "加上附件「{}」就超过 35 MB 了，服务器可能拒收",
                    "With “{}” the attachments exceed 35 MB, which servers may refuse",
                    f.name
                ));
            }
            let name = crate::files::file_name(Some(&f.name));
            store.add_draft_attachment(id, &name, yoji_compose::content_type(&name), &data).map_err(err)?;
        }
        Ok(store.draft(id).map_err(err)?.account_id)
    })();
    let account = match written {
        Ok(a) => a,
        Err(e) => {
            let _ = lock(db).delete_draft(id);
            return Err(e);
        }
    };
    if w.upload && yoji_sync::save_copy(db, id, tz)? {
        host.queued(&[account]).await;
    }
    Ok(id)
}

/// Returns a draft as yoji-cli shows it.
pub fn draft_info(db: &Db, id: DraftId) -> Result<proto::DraftInfo, String> {
    let store = lock(db);
    let d = store.draft(id).map_err(|_| no_draft(id))?;
    let account = store.accounts().map_err(err)?.into_iter().find(|a| a.id == d.account_id);
    let account = account.ok_or_else(|| pick("这个草稿的账号没了", "The draft's account was removed"))?;
    let name = d.from_name.clone().filter(|n| !n.trim().is_empty()).or_else(|| yoji_sync::sender_name(&account));
    let addr = d.from_addr.clone().unwrap_or_else(|| account.email.clone());
    let kind = match d.kind {
        yoji_store::DraftKind::New => "new",
        yoji_store::DraftKind::Reply => "reply",
        yoji_store::DraftKind::ReplyAll => "reply_all",
        yoji_store::DraftKind::Forward => "forward",
    };
    Ok(proto::DraftInfo {
        id: d.id,
        account: account.email.clone(),
        from: addr_text(name.as_deref(), &addr),
        kind: kind.into(),
        to: addrs(&d.to),
        cc: addrs(&d.cc),
        bcc: addrs(&d.bcc),
        subject: d.subject.clone(),
        plain: d.plain,
        body: if d.plain { d.body.clone() } else { yoji_render::html_to_text(&d.body) },
        quote: d.include_quote && d.quote_html.is_some(),
        attachments: d.attachments.iter().map(|a| proto::DraftFile { name: a.name.clone(), size: a.size }).collect(),
        state: d.state.clone(),
        error: d.error.clone(),
        send_at: short_time(d.send_at),
    })
}

fn outbox(db: &Db) -> Result<Vec<proto::DraftInfo>, String> {
    let ids: Vec<DraftId> = lock(db).outbox().map_err(err)?.into_iter().map(|r| r.id).collect();
    ids.into_iter().map(|id| draft_info(db, id)).collect()
}

/// Returns why a send failed, as the user is told.
pub fn send_error_text(e: &SendError) -> String {
    use yoji_smtp::Error as E;
    match e {
        SendError::Draft(e) if e == "no recipients" => "没有收件人".into(),
        SendError::Draft(e) => format!("没发出去：{e}"),
        SendError::TakenBack => "已撤回".into(),
        SendError::Smtp(E::Auth(e)) => {
            format!("发信服务器拒绝登录：{e}。请确认授权码，并在网页版设置里开启 SMTP 服务")
        }
        SendError::Smtp(E::Recipient { addr, error }) => format!("收件人 {addr} 被拒收，没发出去：{error}"),
        SendError::Smtp(E::NotSent(e)) => format!("没发出去：{e}"),
        SendError::Smtp(E::Later(e)) => format!("试了几次都没发出去：{e}"),
        SendError::Again { error, .. } => error.to_string(),
        SendError::Smtp(E::Unsure(e)) => {
            format!("不确定发出去没有（{e}）。先去「已发送」看看或问问收件人，再决定要不要重发")
        }
    }
}

/// Returns the outcome of a finished send attempt. `None` for a draft taken
/// back, which has no outcome yet.
pub fn send_outcome(result: &Result<(), SendError>) -> Option<Outcome> {
    Some(match result {
        Ok(()) => Outcome::Sent,
        Err(SendError::TakenBack) => return None,
        Err(e @ SendError::Again { at, .. }) => {
            Outcome::Retry { at: short_time(Some(*at)).unwrap_or_default(), error: send_error_text(e) }
        }
        Err(e) => Outcome::Failed {
            error: send_error_text(e),
            unsure: matches!(e, SendError::Smtp(yoji_smtp::Error::Unsure(_))),
        },
    })
}

/// Returns the state of a draft when no outcome was recorded for it.
pub fn draft_now(db: &Db, draft: DraftId) -> Outcome {
    match lock(db).draft(draft) {
        Ok(d) => match d.state.as_str() {
            "failed" => Outcome::Failed { error: d.error.unwrap_or_default(), unsure: d.unsure },
            "scheduled" => Outcome::Scheduled { at: short_time(d.send_at).unwrap_or_default() },
            state => Outcome::Pending { why: pick!("草稿还在（{}）", "The draft is still there ({})", state) },
        },
        Err(_) => Outcome::Pending {
            why: pick(
                "草稿已经不在了：发出去了或被丢掉了，看「已发送」",
                "The draft is gone: it was sent or discarded. Check the sent folder",
            )
            .into(),
        },
    }
}
