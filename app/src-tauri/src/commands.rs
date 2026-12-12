//! Commands the UI can invoke. Every UI request goes through here. The
//! reading frame cannot call any of them because its origin is opaque.
//!
//! Commands are async so they run off the main thread. Tauri runs sync
//! commands on the main thread, where waiting for the store lock would
//! freeze the window.

use std::time::Duration;

use tauri::State;
use yoji_store::{
    AccountId, Addr, Auth, Flags, ListRow, LocationId, MailboxId, MessageDetail, MessageId, NewAccount, OpKind, Role,
    Sort, ThreadRow,
};
use yoji_sync::{Command, Secret, Server};

use crate::lang::en;
use crate::state::{AccountState, App};
use crate::{autoconfig, keymap, oauth, providers, rules, secrets, view};
use yoji_ctl::names::{role_rank, shown_name};

type R<T> = Result<T, String>;

#[derive(serde::Serialize)]
pub struct AccountView {
    id: AccountId,
    email: String,
    display_name: String,
    auth: Auth,
    #[serde(flatten)]
    state: AccountState,
}

#[tauri::command]
pub async fn accounts(app: State<'_, App>) -> R<Vec<AccountView>> {
    Ok(app
        .store(|s| s.accounts())?
        .into_iter()
        .map(|a| AccountView {
            state: app.state(a.id),
            id: a.id,
            email: a.email,
            display_name: a.display_name,
            auth: a.auth,
        })
        .collect())
}

/// What the setup form shows for an address: the provider's settings, where
/// to get its password, and whether it signs in through the browser. The
/// provider is `None` for a domain yoji does not know, and the user fills in
/// the servers.
#[derive(serde::Serialize)]
pub struct ProviderView {
    provider: Option<providers::Provider>,
}

#[tauri::command]
pub fn provider(email: String) -> ProviderView {
    ProviderView { provider: providers::lookup(&email) }
}

/// Looks up the servers of a domain yoji does not know. Finding nothing is
/// not an error, and the form keeps its guesses.
#[tauri::command]
pub async fn autoconfig(handle: tauri::AppHandle, email: String) -> R<Option<autoconfig::Found>> {
    use tauri::Manager;
    let fetcher = handle.state::<crate::images::Images>().fetcher().ok_or("网络还没准备好")?;
    let get = |url: String| {
        let fetcher = fetcher.clone();
        async move { fetcher.get_text(&url, Duration::from_secs(8)).await.ok() }
    };
    Ok(autoconfig::discover(&email, get).await)
}

/// Checks the password by logging in, then saves the account. `settings` are
/// the servers shown in the form (the provider's, possibly edited). Without
/// them, the provider's settings are used.
#[tauri::command]
pub async fn add_account(
    app: State<'_, App>,
    email: String,
    password: String,
    settings: Option<providers::Settings>,
) -> R<AccountId> {
    let email = email.trim().to_owned();
    let password = password.trim().to_owned();
    let provider = providers::lookup(&email);
    if provider.as_ref().is_some_and(|p| !p.password) {
        return Err("这个邮箱不能用密码登录，要在浏览器里登录".into());
    }
    let settings = settings.or_else(|| provider.as_ref().map(|p| p.settings.clone())).ok_or("请填写服务器设置")?;
    if settings.imap_host.trim().is_empty() || settings.username.trim().is_empty() {
        return Err("请填写 IMAP 服务器和用户名".into());
    }
    if app.store(|s| s.account_by_email(&email))?.is_some() {
        return Err("这个邮箱已经添加过了".into());
    }
    let secret = provider.as_ref().map_or("密码", |p| p.secret_name);
    let server = Server::new(settings.imap_host.trim(), settings.imap_port, settings.imap_security);
    check_login(&server, settings.username.trim(), Proof::Password(&password, secret)).await?;
    secrets::save(&email, &password)?;
    let id = save_account(&app, &email, &settings, Auth::Password)?;
    let account = app.store(|s| s.accounts())?.into_iter().find(|a| a.id == id).ok_or("账号没存上")?;
    app.start(&account, Secret::Password(password));
    Ok(id)
}

fn save_account(app: &App, email: &str, settings: &providers::Settings, auth: Auth) -> R<AccountId> {
    let smtp_host = settings.smtp_host.trim();
    let new = NewAccount {
        email: email.to_owned(),
        display_name: email.split('@').next().unwrap_or(email).to_owned(),
        imap_host: settings.imap_host.trim().into(),
        imap_port: settings.imap_port,
        imap_security: settings.imap_security,
        smtp_host: (!smtp_host.is_empty()).then(|| smtp_host.to_owned()),
        smtp_port: (!smtp_host.is_empty()).then_some(settings.smtp_port),
        smtp_security: settings.smtp_security,
        username: settings.username.trim().into(),
        auth,
    };
    app.store(|s| s.add_account(&new))
}

/// Credentials a login is checked with.
enum Proof<'a> {
    /// A password, and the provider's name for it.
    Password(&'a str, &'a str),
    /// An OAuth access token.
    Token(&'a str),
}

async fn check_login(server: &Server, user: &str, proof: Proof<'_>) -> R<()> {
    let timeout = Duration::from_secs(20);
    let (host, port) = match server {
        Server::Tls { host, port } | Server::StartTls { host, port } => (host.as_str(), *port),
        Server::Plain(_) => return Err("不能不加密登录".into()),
    };
    let connected = match server {
        Server::StartTls { .. } => yoji_imap::connect_starttls(host, port, timeout).await,
        _ => yoji_imap::connect_tls(host, port, timeout).await,
    };
    let mut s = connected.map_err(|e| {
        if yoji_imap::is_loopback(host) {
            format!("连不上 {host}:{port}：{e}。Proton Mail Bridge 开着吗？")
        } else {
            format!("连不上 {host}：{e}")
        }
    })?;
    if s.has_capability("ID") {
        let _ = s.id(&[("name", "yoji"), ("version", env!("CARGO_PKG_VERSION"))]).await;
    }
    let logged_in = match proof {
        Proof::Password(password, _) => s.login(user, password).await,
        Proof::Token(token) => s.authenticate_xoauth2(user, token).await,
    };
    match logged_in {
        Ok(()) => {
            let _ = s.logout().await;
            Ok(())
        }
        Err(yoji_imap::Error::No { text, .. }) => Err(match proof {
            Proof::Password(_, name) => format!("登录被拒绝：{text}。请确认填的是{name}，并且已经开启了 IMAP"),
            Proof::Token(_) => format!("邮件服务器不认这次登录：{text}。登录的是不是这个邮箱？IMAP 开着吗？"),
        }),
        Err(e) => Err(format!("登录时出错：{e}")),
    }
}

/// Sets a new password for an account whose login was refused.
#[tauri::command]
pub async fn set_password(app: State<'_, App>, account: AccountId, password: String) -> R<()> {
    let password = password.trim().to_owned();
    let a = app.store(|s| s.accounts())?.into_iter().find(|a| a.id == account).ok_or("没有这个账号")?;
    let secret = providers::lookup(&a.email).map_or("密码", |p| p.secret_name);
    let server = Server::new(&a.imap_host, a.imap_port, a.imap_security);
    check_login(&server, &a.username, Proof::Password(&password, secret)).await?;
    secrets::save(&a.email, &password)?;
    restart(&app, &a, Secret::Password(password));
    Ok(())
}

/// Makes the account log in again with `secret`.
fn restart(app: &App, a: &yoji_store::Account, secret: Secret) {
    match app.sender(a.id) {
        Some(sender) => {
            app.set_smtp_secret(a.id, secret.clone());
            sender.send(Command::Retry { secret: Some(secret) });
        }
        None => app.start(a, secret),
    }
}

/// Whether each provider has an OAuth client registered for signing in.
#[derive(serde::Serialize)]
pub struct OAuthClients {
    google: bool,
    microsoft: bool,
}

#[tauri::command]
pub fn oauth_clients(app: State<'_, App>) -> R<OAuthClients> {
    let has = |auth| oauth::client(&app.config_dir, auth).map(|c| c.is_some());
    Ok(OAuthClients { google: has(Auth::Google)?, microsoft: has(Auth::Microsoft)? })
}

/// Registers the OAuth client yoji uses to sign in to `auth`.
#[tauri::command]
pub fn set_oauth_client(app: State<'_, App>, auth: Auth, id: String, secret: String) -> R<()> {
    oauth::set_client(&app.config_dir, auth, &oauth::Client { id, secret })
}

/// Signs in through the browser and checks that the mail server accepts the
/// result. Returns the refresh token and an access token.
async fn sign_in(
    handle: &tauri::AppHandle,
    app: &App,
    auth: Auth,
    email: &str,
    server: &Server,
    user: &str,
) -> R<oauth::Tokens> {
    use tauri::Manager;
    let p = oauth::provider(auth).ok_or("这个邮箱不用浏览器登录")?;
    let client = oauth::client(&app.config_dir, auth)?.ok_or_else(|| format!("先填 {} 的 client ID", p.name))?;
    let fetcher = handle.state::<crate::images::Images>().fetcher().ok_or("网络还没准备好")?;
    let open = async |url: &str| crate::web::open(handle, url).await;
    let tokens = oauth::sign_in(&fetcher, p, &client, email, open, &app.cancel_sign_in).await?;
    check_login(server, user, Proof::Token(&tokens.access)).await?;
    Ok(tokens)
}

/// Adds an account that signs in through the browser. `settings` is as for
/// `add_account`. Without it, the provider's settings are used, or Google's
/// or Microsoft's for an address on its own domain.
#[tauri::command]
pub async fn add_oauth_account(
    handle: tauri::AppHandle,
    app: State<'_, App>,
    email: String,
    auth: Auth,
    settings: Option<providers::Settings>,
) -> R<AccountId> {
    let email = email.trim().to_owned();
    if !email.contains('@') {
        return Err("请填写邮箱地址".into());
    }
    if app.store(|s| s.account_by_email(&email))?.is_some() {
        return Err("这个邮箱已经添加过了".into());
    }
    let settings = settings
        .or_else(|| providers::lookup(&email).filter(|p| p.oauth == Some(auth)).map(|p| p.settings))
        .or_else(|| providers::hosted(&email, auth))
        .ok_or("这个邮箱不用浏览器登录")?;
    let server = Server::new(settings.imap_host.trim(), settings.imap_port, settings.imap_security);
    let tokens = sign_in(&handle, &app, auth, &email, &server, settings.username.trim()).await?;
    secrets::save_token(&email, tokens.refresh.as_deref().unwrap_or_default())?;
    let id = save_account(&app, &email, &settings, auth)?;
    let account = app.store(|s| s.accounts())?.into_iter().find(|a| a.id == id).ok_or("账号没存上")?;
    app.start(&account, app.oauth_secret(&account, Some((tokens.access, tokens.until))));
    Ok(id)
}

/// Signs in again to an account whose sign-in was revoked or expired.
#[tauri::command]
pub async fn sign_in_again(handle: tauri::AppHandle, app: State<'_, App>, account: AccountId) -> R<()> {
    let a = app.store(|s| s.accounts())?.into_iter().find(|a| a.id == account).ok_or("没有这个账号")?;
    let server = Server::new(&a.imap_host, a.imap_port, a.imap_security);
    let tokens = sign_in(&handle, &app, a.auth, &a.email, &server, &a.username).await?;
    secrets::save_token(&a.email, tokens.refresh.as_deref().unwrap_or_default())?;
    restart(&app, &a, app.oauth_secret(&a, Some((tokens.access, tokens.until))));
    Ok(())
}

/// Cancels the sign-in that is waiting for the browser.
#[tauri::command]
pub fn cancel_sign_in(app: State<'_, App>) {
    app.cancel_sign_in.notify_waiters();
}

/// Removes an account. Its sync stops, and its mail, drafts and password are
/// deleted from this machine. Nothing changes on the server.
#[tauri::command]
pub async fn remove_account(app: State<'_, App>, account: AccountId) -> R<()> {
    let a = app.store(|s| s.accounts())?.into_iter().find(|a| a.id == account).ok_or("没有这个账号")?;
    app.stop(account).await;
    let db = app.db.clone();
    tauri::async_runtime::spawn_blocking(move || db.lock().unwrap_or_else(|e| e.into_inner()).remove_account(account))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    secrets::delete(&a.email);
    *app.contacts.lock().unwrap_or_else(|e| e.into_inner()) = None;
    Ok(())
}

#[derive(serde::Serialize)]
pub struct MailboxView {
    id: MailboxId,
    account_id: AccountId,
    name: String,
    /// Last component of the folder's path, which is what a rename changes.
    leaf: String,
    role: Option<Role>,
    /// Junk, or a folder the server files mail into on its own (163's ads).
    /// Its unread count is meaningless, and `from_inbox` is the count to show.
    junk_like: bool,
    total: u32,
    unread: u32,
    from_inbox: u32,
}

#[tauri::command]
pub async fn mailboxes(app: State<'_, App>, account: AccountId) -> R<Vec<MailboxView>> {
    let counts = app.store(|s| s.counts(account))?;
    let mut out: Vec<MailboxView> = app
        .store(|s| s.mailboxes(account))?
        .into_iter()
        .filter(|m| m.selectable)
        .map(|m| {
            let c = counts.iter().find(|c| c.mailbox_id == m.id);
            MailboxView {
                id: m.id,
                account_id: m.account_id,
                name: shown_name(m.role, &m.name),
                leaf: match m.delimiter.as_deref().filter(|d| !d.is_empty()) {
                    Some(d) => m.name.rsplit(d).next().unwrap_or(&m.name).to_owned(),
                    None => m.name.clone(),
                },
                role: m.role,
                junk_like: m.junk_like(),
                total: c.map_or(0, |c| c.total),
                unread: c.map_or(0, |c| c.unread),
                from_inbox: c.map_or(0, |c| c.from_inbox),
            }
        })
        .collect();
    out.sort_by(|a, b| role_rank(a.role).cmp(&role_rank(b.role)).then_with(|| a.name.cmp(&b.name)));
    Ok(out)
}

/// Returns the combined total and unread counts of all inboxes.
#[tauri::command]
pub async fn unified_counts(app: State<'_, App>) -> R<yoji_store::Counts> {
    app.store(|s| s.unified_counts())
}

/// Returns a page of a mailbox, of all inboxes (`yoji_store::UNIFIED_INBOX`),
/// of the unread mail in all inboxes (`yoji_store::UNREAD_INBOX`), or of all
/// sent folders (`yoji_store::UNIFIED_SENT`). The newest come first unless
/// `sort` says otherwise.
#[tauri::command]
pub async fn list(
    app: State<'_, App>,
    mailbox: MailboxId,
    offset: usize,
    limit: usize,
    sort: Option<Sort>,
) -> R<Vec<ListRow>> {
    app.store(|s| s.list_sorted(mailbox, sort.unwrap_or_default(), offset, limit.min(1000)))
}

/// Returns a page of a mailbox grouped by conversation. Each thread appears
/// once, at the position of its newest message.
#[tauri::command]
pub async fn list_threads(
    app: State<'_, App>,
    mailbox: MailboxId,
    offset: usize,
    limit: usize,
    sort: Option<Sort>,
) -> R<Vec<ThreadRow>> {
    app.store(|s| s.list_threads_sorted(mailbox, sort.unwrap_or_default(), offset, limit.min(1000)))
}

#[derive(serde::Serialize)]
pub struct SearchView {
    rows: Vec<ListRow>,
    /// Parts of the query that were not understood.
    problems: Vec<String>,
    /// Number of rows found only by a server-side search.
    from_server: usize,
}

/// Searches every folder of every account. `tz_offset` is the UI's offset in
/// minutes east of UTC, so that dates refer to the user's local days. The
/// rows include what the server-side search (`search_server`) found for the
/// same query.
#[tauri::command]
pub async fn search(app: State<'_, App>, query: String, tz_offset: i64, limit: usize) -> R<SearchView> {
    let q = yoji_search::parse(&query, yoji_store::now(), tz_offset * 60);
    let limit = limit.min(1000);
    let mut rows = app.store(|s| s.search(&q, limit))?;
    let hits = {
        let found = app.server_found.lock().unwrap_or_else(|e| e.into_inner());
        found.as_ref().filter(|(asked, _)| *asked == query.trim()).map(|(_, hits)| hits.clone())
    };
    let mut from_server = 0;
    if let Some(hits) = hits {
        let more = app.store(|s| s.search_server_hits(&q, &hits, limit))?;
        let here: std::collections::HashSet<MessageId> = rows.iter().map(|r| r.message_id).collect();
        let before = rows.len();
        rows.extend(more.into_iter().filter(|r| !here.contains(&r.message_id)));
        from_server = rows.len() - before;
        if from_server > 0 {
            rows.sort_by(|a, b| b.date.cmp(&a.date).then(b.message_id.cmp(&a.message_id)));
            rows.truncate(limit);
        }
    }
    Ok(SearchView { rows, problems: q.problems, from_server })
}

/// Result of a server-side search.
#[derive(serde::Serialize)]
pub struct ServerSearch {
    /// Whether the query had anything for a server, i.e. text to look for in
    /// bodies.
    asked: bool,
    /// Number of messages the servers matched, whether or not the index had
    /// them.
    found: usize,
    /// Accounts whose server did not answer, and why.
    problems: Vec<String>,
}

/// Asks each account's server for the mail matching `query`. The local index
/// has every message's headers but only the bodies that were fetched (recent
/// mail and opened messages). The hits are kept so that `search` can show
/// them with its own results while the query stays the same.
#[tauri::command]
pub async fn search_server(app: State<'_, App>, query: String, tz_offset: i64) -> R<ServerSearch> {
    let q = yoji_search::parse(&query, yoji_store::now(), tz_offset * 60);
    if q.server_search().is_none() {
        return Ok(ServerSearch { asked: false, found: 0, problems: vec![] });
    }
    let mut tasks = tokio::task::JoinSet::new();
    for a in app.store(|s| s.accounts())? {
        let Some(sender) = app.sender(a.id) else { continue };
        let boxes = app.store(|s| s.server_search_mailboxes(a.id, &q))?;
        if boxes.is_empty() {
            continue;
        }
        let q = q.clone();
        tasks.spawn(
            async move { (a.email, tokio::time::timeout(Duration::from_secs(90), sender.search(boxes, &q)).await) },
        );
    }
    let asked = !tasks.is_empty();
    let mut hits = Vec::new();
    let mut problems = Vec::new();
    while let Some(done) = tasks.join_next().await {
        let Ok((email, found)) = done else { continue };
        match found {
            Ok(Ok(found)) => {
                hits.extend(found.unwrap_or_default().into_iter().map(|h| (h.mailbox, h.uidvalidity, h.uids)))
            }
            Ok(Err(e)) => problems.push(format!("{email} 的服务器没搜成：{e}")),
            Err(_) => problems.push(format!("{email} 的服务器一分半钟没有回答")),
        }
    }
    let found = hits.iter().map(|h| h.2.len()).sum();
    *app.server_found.lock().unwrap_or_else(|e| e.into_inner()) = Some((query.trim().to_owned(), hits));
    Ok(ServerSearch { asked, found, problems })
}

/// Returns which of `items` match `pattern` as pinyin. `names` accepts full
/// pinyin and initials (the palette, the folder picker, jumping). The name of
/// a double pinyin scheme (`xiaohe`, `ziranma`, …) accepts two keys per
/// character in that scheme (jumping).
#[tauri::command]
pub async fn pinyin_match(pattern: String, items: Vec<String>, mode: String) -> R<Vec<bool>> {
    use yoji_search::pinyin::{Matcher, Scheme};
    let m = match (mode.as_str(), Scheme::from_name(&mode)) {
        ("names", _) => Matcher::names(&pattern),
        (_, Some(scheme)) => Matcher::double(&pattern, scheme),
        (other, None) => return Err(format!("不认识的拼音方式 {other}")),
    };
    Ok(items.iter().map(|i| m.is_match(i)).collect())
}

#[derive(serde::Serialize)]
pub struct MessageView {
    detail: MessageDetail,
    rendered: Option<yoji_render::Rendered>,
    error: Option<String>,
    /// How to unsubscribe from the message's mailing list, if it says.
    unsubscribe: Option<Unsubscribe>,
    /// The meeting the message invites to, replies to or cancels.
    invite: Option<InviteView>,
    /// Who requests a read receipt, until the user responds.
    receipt: Option<Addr>,
    /// Whether the sender is who it claims to be, where replies go, and
    /// whether its images load automatically.
    sender: crate::trust::SenderNote,
    /// Signature and encryption status.
    security: Option<crate::crypto::SecurityNote>,
}

#[derive(serde::Serialize)]
pub struct InviteView {
    /// REQUEST, CANCEL, REPLY…
    method: String,
    summary: Option<String>,
    location: Option<String>,
    description: Option<String>,
    start: Option<WhenView>,
    end: Option<WhenView>,
    repeats: bool,
    cancelled: bool,
    organizer: Option<PersonView>,
    attendees: Vec<PersonView>,
    /// The user's address among the attendees, if it is listed.
    me: Option<String>,
    /// The response the user sent from yoji.
    answered: Option<yoji_store::InviteAnswer>,
    /// Whether this is a request to the user, not from them, and so can be
    /// answered.
    can_answer: bool,
    /// Name of the CalDAV calendar the event would go into, if there is one.
    calendar: Option<String>,
    /// Whether yoji added the event to a calendar.
    in_calendar: bool,
}

/// `kind` is `at` for an instant. `floating` and `day` are a clock time and a
/// date, to be read in UTC.
#[derive(serde::Serialize)]
pub struct WhenView {
    at: i64,
    kind: &'static str,
}

#[derive(serde::Serialize)]
pub struct PersonView {
    addr: String,
    name: Option<String>,
    partstat: Option<String>,
}

fn when_view(w: yoji_mime::ics::When) -> WhenView {
    use yoji_mime::ics::When;
    match w {
        When::At(at) => WhenView { at, kind: "at" },
        When::Floating(at) => WhenView { at, kind: "floating" },
        When::Day(at) => WhenView { at, kind: "day" },
    }
}

/// Whether a message part is a calendar, judged by the renderer's attachment
/// list.
fn is_calendar(a: &yoji_render::Attachment) -> bool {
    matches!(a.content_type.as_str(), "text/calendar" | "application/ics")
        || a.name.as_deref().is_some_and(|n| n.to_ascii_lowercase().ends_with(".ics"))
}

/// Returns the user's address the invitation is for: whichever of the
/// account's addresses is among the attendees.
pub(crate) fn invited_as(app: &App, account: AccountId, invite: &yoji_mime::ics::Invite) -> R<Option<String>> {
    let a = app.store(|s| s.accounts())?.into_iter().find(|a| a.id == account).ok_or("没有这个账号")?;
    let mut mine = vec![a.email.to_lowercase()];
    mine.extend(
        app.store(|s| s.account_settings(account))?.identities.into_iter().map(|i| i.addr.trim().to_lowercase()),
    );
    Ok(invite.attendees.iter().map(|p| p.addr.to_lowercase()).find(|addr| mine.contains(addr)))
}

fn invite_of(app: &App, account: AccountId, calendar: &str) -> Option<InviteView> {
    let invite = yoji_mime::ics::parse(calendar)?;
    let own = app.store(|s| s.own_addresses()).unwrap_or_default();
    let from_me = invite.organizer.as_ref().is_some_and(|o| own.contains(&o.addr.to_lowercase()));
    let person = |p: &yoji_mime::ics::Person| PersonView {
        addr: p.addr.clone(),
        name: p.name.clone(),
        partstat: p.partstat.clone(),
    };
    Some(InviteView {
        can_answer: invite.method == "REQUEST" && !invite.cancelled && invite.organizer.is_some() && !from_me,
        calendar: crate::dav::calendar_for(app, account).map(|(_, b)| b.name),
        in_calendar: app.store(|s| s.event_books(&invite.uid)).is_ok_and(|b| !b.is_empty()),
        me: invited_as(app, account, &invite).ok().flatten(),
        answered: app.store(|s| s.invite_answer(account, &invite.uid)).ok().flatten(),
        method: invite.method.clone(),
        summary: invite.summary.clone(),
        location: invite.location.clone(),
        description: invite.description.as_ref().map(|d| d.chars().take(2000).collect()),
        start: invite.start.map(when_view),
        end: invite.end.map(when_view),
        repeats: invite.repeats,
        cancelled: invite.cancelled,
        organizer: invite.organizer.as_ref().map(person),
        attendees: invite.attendees.iter().map(person).collect(),
    })
}

#[derive(serde::Serialize)]
pub struct Unsubscribe {
    one_click: Option<String>,
    web: Option<String>,
    mailto: Option<String>,
}

impl From<yoji_mime::Unsubscribe> for Unsubscribe {
    fn from(u: yoji_mime::Unsubscribe) -> Self {
        Unsubscribe { one_click: u.one_click, web: u.web, mailto: u.mailto }
    }
}

/// Returns how to unsubscribe from a message's mailing list, read from the
/// stored headers, or from the whole message when headers were not stored.
fn unsubscribe_of(app: &App, message: MessageId) -> R<Option<yoji_mime::Unsubscribe>> {
    let headers = app.store(|s| s.raw_headers(message))?;
    if !headers.is_empty() {
        return Ok(yoji_mime::unsubscribe(&headers));
    }
    Ok(app.store(|s| s.raw(message))?.and_then(|raw| yoji_mime::unsubscribe(&raw)))
}

/// Returns a message with its body, fetching it from the server first if
/// needed. With `fetch` false (preloading the next messages), a body that is
/// not stored yet is not fetched, and the view comes back without a body or
/// an error.
#[tauri::command]
pub async fn message(
    app: State<'_, App>,
    message: MessageId,
    prefer_text: bool,
    fetch: Option<bool>,
) -> R<MessageView> {
    let detail = crate::files::detail(&app, message)?;
    // An .eml file opened from disk is read-only: no unsubscribing, no read
    // receipt, no invitation response (crate::files).
    let file = message < 0;
    let unsubscribe = || (!file).then(|| unsubscribe_of(&app, message).ok().flatten().map(Unsubscribe::from)).flatten();
    let receipt = if file { None } else { crate::resend::asked(&app, &detail) };
    if fetch == Some(false) && crate::files::raw_here(&app, message)?.is_none() {
        let sender = crate::trust::note(&app, &detail);
        let (unsubscribe, error, security) = (unsubscribe(), None, None);
        return Ok(MessageView { detail, rendered: None, error, unsubscribe, invite: None, receipt, sender, security });
    }
    let raw = match raw_of(&app, &detail).await {
        Ok(raw) => raw,
        Err(e) => {
            let (unsubscribe, sender) = (unsubscribe(), crate::trust::note(&app, &detail));
            let (error, invite, security) = (Some(e), None, None);
            return Ok(MessageView { detail, rendered: None, error, unsubscribe, invite, receipt, sender, security });
        }
    };
    let charset = detail.charset_override.clone();
    let keys = crate::crypto::keys_for(&app, &raw);
    let head = yoji_crypto::entity::split(&raw).0.to_vec();
    let (rendered, calendar, opened) = tauri::async_runtime::spawn_blocking(move || {
        // Decrypted here and never stored.
        let (raw, opened) = crate::crypto::open_with(raw, keys);
        let rendered = yoji_render::render(&raw, yoji_render::Options { prefer_text, charset: charset.as_deref() });
        let calendar = if rendered.attachments.iter().any(is_calendar) { yoji_mime::calendar(&raw) } else { None };
        (rendered, calendar, opened)
    })
    .await
    .map_err(|e| e.to_string())?;
    let mut invite = calendar.and_then(|c| invite_of(&app, detail.account_id, &c));
    if let Some(i) = invite.as_mut().filter(|_| file) {
        i.can_answer = false;
    }
    let sender = crate::trust::note(&app, &detail);
    let security = crate::crypto::note(&app, &detail, &head, opened, sender.unverified());
    let unsubscribe = unsubscribe();
    Ok(MessageView { detail, rendered: Some(rendered), error: None, unsubscribe, invite, receipt, sender, security })
}

/// Unsubscribes from a message's mailing list with one click (RFC 8058).
/// yoji posts the request, through the image proxy when one is set. The UI
/// asks for confirmation first. Opening the list's web page or composing an
/// unsubscribe mail is up to the UI, and the user sends that mail. Returns
/// the HTTP status the list responded with.
#[tauri::command]
pub async fn unsubscribe(app: State<'_, App>, images: State<'_, crate::images::Images>, message: MessageId) -> R<u16> {
    let url = unsubscribe_of(&app, message)?.and_then(|u| u.one_click).ok_or("这封邮件不支持一键退订")?;
    let fetcher = images.fetcher().ok_or("联网的功能没能启动")?;
    fetcher.one_click(&url).await.map_err(|e| format!("退订没成功：{e}"))
}

/// Returns the raw message, fetching it from the server first if it is not
/// stored locally.
pub(crate) async fn raw_of(app: &App, detail: &MessageDetail) -> R<Vec<u8>> {
    let message = detail.message_id;
    if let Some(raw) = crate::files::raw_here(app, message)? {
        return Ok(raw);
    }
    let sender = app.sender(detail.account_id).ok_or("这个账号没有在同步")?;
    sender.fetch_body(message).await.map_err(|e| format!("取正文失败：{e}"))?;
    app.store(|s| s.raw(message))?.ok_or_else(|| "服务器没有返回正文".into())
}

/// Copies a message to the clipboard, either as text with the headers first
/// (`text`) or as its raw source (`source`). This runs here rather than in
/// the page because WebKit lets a page write to the clipboard only while it
/// handles a key press, and keys pressed in the reading frame arrive as
/// messages. Returns the number of bytes copied.
#[tauri::command]
pub async fn copy_message(app: State<'_, App>, message: MessageId, what: String, tz_offset: i32) -> R<usize> {
    let detail = crate::files::detail(&app, message)?;
    if what == "link" {
        let link = message_link(&detail);
        let len = link.len();
        arboard::Clipboard::new().and_then(|mut c| c.set_text(link)).map_err(|e| format!("写不进剪贴板：{e}"))?;
        return Ok(len);
    }
    let raw = raw_of(&app, &detail).await?;
    let raw = if what == "text" { crate::crypto::shown(&app, raw) } else { raw };
    let charset = detail.charset_override.clone();
    let text = tauri::async_runtime::spawn_blocking(move || match what.as_str() {
        "text" => yoji_sync::message_text(&raw, tz_offset, charset.as_deref()),
        "source" => Ok(match String::from_utf8(raw) {
            Ok(s) => s,
            // 8-bit headers or a body in a legacy charset.
            Err(e) => yoji_mime::charset::decode_unlabeled(e.as_bytes(), None, Some(b"cn")),
        }),
        other => Err(format!("不认识的复制方式 {other}")),
    })
    .await
    .map_err(|e| e.to_string())??;
    let len = text.len();
    arboard::Clipboard::new().and_then(|mut c| c.set_text(text)).map_err(|e| format!("写不进剪贴板：{e}"))?;
    Ok(len)
}

/// Returns the text on the system clipboard, or `None` when it holds no
/// text. The composer's Vim keys read it for `p`. WebKit asks the user before
/// a page may read the clipboard, so the read happens here.
#[tauri::command]
pub fn clipboard_text() -> Option<String> {
    arboard::Clipboard::new().and_then(|mut c| c.get_text()).ok()
}

/// Puts `text` on the system clipboard, as the composer's Vim keys do for
/// `y` and `d`.
#[tauri::command]
pub fn set_clipboard_text(text: String) -> R<()> {
    arboard::Clipboard::new().and_then(|mut c| c.set_text(text)).map_err(|e| format!("写不进剪贴板：{e}"))
}

/// Returns a link that opens the message in yoji from other apps. The link
/// uses the Message-ID, which survives a re-sync of the account, or the
/// local message number when there is no Message-ID.
fn message_link(detail: &yoji_store::MessageDetail) -> String {
    match detail.msgid.as_deref().map(str::trim).filter(|m| !m.is_empty()) {
        Some(m) => {
            let m: String = url::form_urlencoded::byte_serialize(m.as_bytes()).collect();
            format!("yoji://mid/{}", m.replace('+', "%20"))
        }
        None => format!("yoji://msg/{}", detail.message_id),
    }
}

/// Decodes a message again in the charset the user picked, or in its
/// declared charset when `None`. A message that declares the wrong charset,
/// or none, shows as garbage. The text, subject, names, snippet and search
/// index all follow the new charset, and so does the quote in a reply.
#[tauri::command]
pub async fn set_charset(app: State<'_, App>, message: MessageId, charset: Option<String>) -> R<()> {
    let charset = charset.map(|c| c.trim().to_owned()).filter(|c| !c.is_empty());
    if let Some(c) = &charset
        && yoji_mime::charset::resolve(c).is_none()
    {
        return Err(format!("不认识的编码 {c}"));
    }
    if message < 0 {
        return app.files.set_charset(message, charset);
    }
    let detail = app.store(|s| s.message(message))?;
    let raw = raw_of(&app, &detail).await?;
    let label = charset.clone();
    let decoded = tauri::async_runtime::spawn_blocking(move || yoji_sync::redecoded(&raw, label.as_deref()))
        .await
        .map_err(|e| e.to_string())?;
    app.store(|s| s.set_charset_override(message, charset.as_deref(), decoded.as_ref()))
}

/// Returns the messages in a message's thread, oldest first. `mailbox` is the
/// list it was opened from, and copies in that mailbox come first.
#[tauri::command]
pub async fn thread(app: State<'_, App>, message: MessageId, mailbox: MailboxId) -> R<Vec<ListRow>> {
    if message < 0 {
        return Ok(vec![]);
    }
    app.store(|s| s.thread(message, mailbox))
}

/// Performs a user action on a set of locations. The action is queued, shown
/// at once, and sent to the server by the account's task. Locations can span
/// several mailboxes and accounts (the unified inbox, search results). Each
/// goes to its own account's trash, archive or inbox, and undo reverts it all
/// as one step.
/// `quiet` marks an action yoji took rather than the user (marking an opened
/// message as read). Undo skips it.
#[tauri::command]
pub async fn act(
    handle: tauri::AppHandle,
    app: State<'_, App>,
    action: String,
    locations: Vec<LocationId>,
    dest: Option<MailboxId>,
    quiet: Option<bool>,
) -> R<Option<i64>> {
    if locations.is_empty() {
        return Ok(None);
    }
    let yoji_ctl::actions::Planned { label, parts, accounts } = {
        let store = app.db.lock().unwrap_or_else(|e| e.into_inner());
        yoji_ctl::actions::plan(&store, &action, &locations, dest)?
    };
    let action =
        app.store(
            |s| {
                if quiet == Some(true) { s.enqueue_quiet(&label, &parts) } else { s.enqueue_many(&label, &parts) }
            },
        )?;
    for account in accounts {
        if let Some(sender) = app.sender(account) {
            sender.send(Command::OpsQueued);
        }
    }
    // Messages read, deleted or moved here no longer need notification cards.
    App::review_cards(&handle);
    Ok(action)
}

/// Runs the filter rules over the messages a folder's list shows (unified
/// lists included) as one undoable action. Returns how many messages the
/// rules acted on and which folders they could not find.
#[tauri::command]
pub async fn run_filters(handle: tauri::AppHandle, mailbox: MailboxId) -> R<(usize, Vec<String>)> {
    use tauri::Manager;
    let filters = handle.state::<App>().rules.read().unwrap_or_else(|e| e.into_inner()).filter.clone();
    if filters.is_empty() {
        return Err("规则文件里还没有过滤规则（[[filter]]）".into());
    }
    let h = handle.clone();
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        h.state::<App>().store(|s| {
            let targets = crate::filters::listed_in(s, mailbox)?;
            crate::filters::run(s, &filters, &targets, false)
        })
    })
    .await
    .map_err(|e| e.to_string())??;
    let app = handle.state::<App>();
    for account in &outcome.accounts {
        if let Some(sender) = app.sender(*account) {
            sender.send(Command::OpsQueued);
        }
    }
    App::review_cards(&handle);
    Ok((outcome.count, outcome.problems.into_iter().collect()))
}

/// Marks all unread mail in a folder, or in one of the unified lists, as
/// read. The action can be undone. Returns the number of messages marked.
#[tauri::command]
pub async fn mark_all_read(handle: tauri::AppHandle, app: State<'_, App>, mailbox: MailboxId) -> R<usize> {
    let unread = app.store(|s| s.unread_locations(mailbox))?;
    if unread.is_empty() {
        return Ok(0);
    }
    let kind = OpKind::Flags { add: Flags::SEEN, remove: Flags::NONE };
    let label = match en() {
        false => format!("全部标为已读（{} 封）", unread.len()),
        true => format!("Mark all as read ({} messages)", unread.len()),
    };
    app.store(|s| s.enqueue(&label, kind, &unread))?;
    for sender in app.senders() {
        sender.send(Command::OpsQueued);
    }
    App::review_cards(&handle);
    Ok(unread.len())
}

/// A change to an account's folders, as requested by the UI.
#[derive(serde::Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum FolderRequest {
    Create { account: AccountId, name: String, parent: Option<MailboxId> },
    Rename { mailbox: MailboxId, name: String },
    Delete { mailbox: MailboxId },
    Empty { mailbox: MailboxId },
}

/// Creates, renames, deletes or empties a folder on the server immediately.
/// These changes are not queued and cannot be undone. Returns the new
/// folder's id when one is created.
#[tauri::command]
pub async fn folder(app: State<'_, App>, change: FolderRequest) -> R<Option<MailboxId>> {
    use yoji_sync::FolderChange;
    let of = |mailbox: MailboxId| app.store(|s| s.mailbox(mailbox)).map(|m| m.account_id);
    let (account, change) = match change {
        FolderRequest::Create { account, name, parent } => (account, FolderChange::Create { name, parent }),
        FolderRequest::Rename { mailbox, name } => (of(mailbox)?, FolderChange::Rename { mailbox, name }),
        FolderRequest::Delete { mailbox } => (of(mailbox)?, FolderChange::Delete { mailbox }),
        FolderRequest::Empty { mailbox } => (of(mailbox)?, FolderChange::Empty { mailbox }),
    };
    let sender = app.sender(account).ok_or("这个账号没有在运行")?;
    // Emptying years of trash takes the server a while.
    match tokio::time::timeout(std::time::Duration::from_secs(180), sender.folder(change)).await {
        Ok(done) => done,
        Err(_) => Err("服务器一直没有答复，过一会儿同步完再看".into()),
    }
}

#[tauri::command]
pub async fn undo(handle: tauri::AppHandle, app: State<'_, App>) -> R<Option<yoji_store::Undone>> {
    let undone = app.store(|s| s.undo_last())?;
    for sender in app.senders() {
        sender.send(Command::OpsQueued);
    }
    App::review_cards(&handle);
    Ok(undone)
}

#[tauri::command]
pub async fn sync_now(app: State<'_, App>) -> R<()> {
    app.sync_now();
    Ok(())
}

/// Opens a link outside the app, the only path out of it to a link. The http
/// and https schemes go to the default browser. Every other scheme is
/// refused, with no fallback that would bypass the allowlist.
#[tauri::command]
pub async fn open_link(handle: tauri::AppHandle, href: String) -> R<()> {
    let url = url::Url::parse(href.trim()).map_err(|_| format!("打不开这个链接：{href}"))?;
    match url.scheme() {
        "http" | "https" => crate::web::open(&handle, url.as_str()).await,
        // The UI opens the compose window itself. Only a stray link gets here.
        "mailto" => Err("mailto 链接由写信窗口打开".into()),
        other => Err(format!("不允许打开 {other}: 链接")),
    }
}

#[tauri::command]
pub fn keymap(app: State<'_, App>) -> keymap::Keymap {
    keymap::load(&app.config_dir)
}

/// Shows a new-mail notification for `message` to check that notifications
/// work.
#[tauri::command]
pub async fn test_card(handle: tauri::AppHandle, message: MessageId) -> R<()> {
    tauri::async_runtime::spawn_blocking(move || {
        use tauri::Manager;
        let app = handle.state::<App>();
        let rules = app.rules.read().unwrap_or_else(|e| e.into_inner()).clone();
        app.notifier.test(&app.db, &rules, message).map_err(|t| match t {
            crate::notify::Trouble::Denied => "系统设置没有允许 yoji 发通知".to_owned(),
            crate::notify::Trouble::Failed(e) => e,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Returns the rules file's path and any errors in it.
#[tauri::command]
pub fn rules(app: State<'_, App>) -> rules::Loaded {
    app.rules_loaded.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Returns the view settings, the file's path and any errors in it.
#[tauri::command]
pub fn view(app: State<'_, App>) -> view::Loaded {
    view::load(&app.config_dir)
}

/// Writes key events the UI records for diagnostics to the sync log. The UI
/// omits the typed characters.
#[tauri::command]
pub fn ui_note(app: State<'_, App>, lines: Vec<String>) {
    for line in lines.iter().take(200) {
        app.ui_note(line);
    }
}

/// Returns the link yoji was started with: a `yoji://…` target, as from a
/// click on a notification, or a `mailto:` link.
#[tauri::command]
pub fn startup_open(opens: State<'_, crate::Opens>) -> Option<String> {
    let before = opens.listening();
    crate::open_arg(&std::env::args().collect::<Vec<_>>()).or(before)
}

/// Returns the message a `yoji://mid/<Message-ID>` link refers to.
#[tauri::command]
pub async fn find_message(app: State<'_, App>, msgid: String) -> R<Option<MessageId>> {
    app.store(|s| s.message_by_msgid(&msgid))
}

/// Returns whether `mailto:` links open in yoji.
#[tauri::command]
pub async fn default_mail_app(handle: tauri::AppHandle) -> R<bool> {
    crate::default_app::is_default(&handle.config().identifier)
}

/// Makes yoji the default mail app. Returns a message for the user.
#[tauri::command]
pub async fn set_default_mail_app(handle: tauri::AppHandle) -> R<String> {
    crate::default_app::make_default(&handle, &handle.config().identifier)
}

/// Returns whether the system starts yoji at login.
#[tauri::command]
pub async fn autostart() -> bool {
    crate::background::autostart()
}

#[tauri::command]
pub async fn set_autostart(on: bool) -> R<()> {
    crate::background::set_autostart(on)
}

/// Quits the app. Closing the window only hides it.
#[tauri::command]
pub fn quit(handle: tauri::AppHandle) {
    handle.exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_link_uses_message_id() {
        let mut d = yoji_store::MessageDetail {
            message_id: 42,
            account_id: 1,
            thread_id: 0,
            msgid: Some("a b+c/d@mail.example.com".into()),
            date: None,
            from_name: None,
            from_addr: None,
            to: vec![],
            cc: vec![],
            subject: None,
            has_attachments: false,
            body_state: 0,
            charset_override: None,
            locations: vec![],
        };
        assert_eq!(message_link(&d), "yoji://mid/a%20b%2Bc%2Fd%40mail.example.com");
        d.msgid = Some(" ".into());
        assert_eq!(message_link(&d), "yoji://msg/42");
    }

    #[test]
    fn reads_links_from_command_line() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(crate::open_arg(&args(&["yoji", "--hidden", "yoji://msg/3"])), Some("yoji://msg/3".into()));
        assert_eq!(crate::open_arg(&args(&["yoji", "MAILTO:a@b.com"])), Some("MAILTO:a@b.com".into()));
        assert_eq!(crate::open_arg(&args(&["yoji", "yoji://mid/x%40y"])), Some("yoji://mid/x%40y".into()));
        assert_eq!(crate::open_arg(&args(&["yoji://msg/1", "--hidden"])), None, "not the program's own name");
    }
}
