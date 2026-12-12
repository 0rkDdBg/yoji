//! Address books and calendars on CardDAV and CalDAV servers: setup from a
//! mail account, background address book sync, and adding meeting
//! invitations to a calendar.

use std::sync::LazyLock;
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager, State};
use yoji_dav::carddav::Synced;
use yoji_dav::{Client, Kind, Login};
use yoji_store::{AccountId, BookId, DavBook, DavServer, DavServerId, MessageId};

use crate::lang::{en, pick};
use crate::secrets;
use crate::state::App;

type R<T> = Result<T, String>;

/// Interval between address book syncs, in addition to the sync after a
/// local change.
const EVERY: Duration = Duration::from_secs(15 * 60);
/// Delay after a local change, so that further changes go in the same sync.
const SETTLE: Duration = Duration::from_secs(5);

/// Wakes the background sync after a local contact change.
static WAKE: LazyLock<tokio::sync::Notify> = LazyLock::new(tokio::sync::Notify::new);
/// Allows one sync at a time, whether background or user-requested.
static RUNNING: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(|| tokio::sync::Mutex::new(()));

/// Signals that a contact in a server-side address book changed locally, so
/// that the change is uploaded soon.
pub fn changed() {
    WAKE.notify_one();
}

fn account_login(app: &App, account: AccountId, user: &str) -> R<(yoji_store::Account, Option<Login>)> {
    let a = app.store(|s| s.accounts())?.into_iter().find(|a| a.id == account).ok_or("没有这个邮箱账号")?;
    let login = match app.secret(&a) {
        Some(yoji_sync::Secret::Password(password)) => Some(Login::Basic { user: user.to_owned(), password }),
        Some(yoji_sync::Secret::OAuth(_)) => None,
        None => return Err(format!("{} 还没有密码", a.email)),
    };
    Ok((a, login))
}

/// Returns the login for `server`: its own password, or its mail account's
/// credentials (an access token for an OAuth account).
async fn login(app: &App, server: &DavServer) -> R<Login> {
    if server.own_secret {
        let password = secrets::load_dav(server.id).ok_or("钥匙串里没有这个服务器的密码：删掉它再添加一次")?;
        return Ok(Login::Basic { user: server.username.clone(), password });
    }
    let account = server.account.ok_or("它没有邮箱账号，也没有自己的密码")?;
    let (a, login) = account_login(app, account, &server.username)?;
    match login {
        Some(l) => Ok(l),
        None => match app.secret(&a) {
            Some(yoji_sync::Secret::OAuth(source)) => source.token().await.map(Login::Bearer).map_err(|e| match e {
                yoji_sync::TokenError::Refused(t) | yoji_sync::TokenError::Offline(t) => t,
            }),
            _ => Err(format!("{} 还没有登录", a.email)),
        },
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ServerView {
    #[serde(flatten)]
    server: DavServer,
    /// Address of the server's mail account.
    email: Option<String>,
}

fn views(app: &App) -> R<Vec<ServerView>> {
    let accounts = app.store(|s| s.accounts())?;
    Ok(app
        .store(|s| s.dav_servers())?
        .into_iter()
        .map(|server| {
            let email = accounts.iter().find(|a| Some(a.id) == server.account).map(|a| a.email.clone());
            ServerView { server, email }
        })
        .collect())
}

#[tauri::command]
pub async fn dav_servers(app: State<'_, App>) -> R<Vec<ServerView>> {
    views(&app)
}

/// Where an account's provider keeps address books and calendars, as far
/// as yoji knows, and the username to log in with.
#[derive(serde::Serialize)]
pub struct Known {
    card: Option<String>,
    cal: Option<String>,
    username: String,
    /// The account signs in with OAuth, and the server may not accept its
    /// token.
    oauth: bool,
}

#[tauri::command]
pub async fn dav_known(app: State<'_, App>, account: AccountId) -> R<Known> {
    let a = app.store(|s| s.accounts())?.into_iter().find(|a| a.id == account).ok_or("没有这个邮箱账号")?;
    Ok(Known {
        card: yoji_dav::known(&a.email, Kind::Card),
        cal: yoji_dav::known(&a.email, Kind::Cal),
        username: a.username.clone(),
        oauth: a.auth != yoji_store::Auth::Password,
    })
}

/// Discovers the address books (`kind` card) or calendars (cal) at `url` and
/// saves them. Logs in with `password`, or with the account's credentials
/// when there is none.
#[tauri::command]
pub async fn add_dav(
    handle: AppHandle,
    app: State<'_, App>,
    kind: String,
    account: Option<AccountId>,
    url: String,
    username: String,
    password: Option<String>,
) -> R<ServerView> {
    let kind = Kind::parse(&kind).ok_or("不认识的种类")?;
    let password = password.filter(|p| !p.is_empty());
    let username = username.trim().to_owned();
    if username.is_empty() {
        return Err("要填用户名".into());
    }
    let login = match (&password, account) {
        (Some(p), _) => Login::Basic { user: username.clone(), password: p.clone() },
        (None, Some(account)) => {
            let probe = DavServer {
                id: 0,
                kind: kind.as_str().into(),
                account: Some(account),
                own_secret: false,
                url: url.clone(),
                username: username.clone(),
                synced_at: None,
                error: None,
                books: Vec::new(),
            };
            login(&app, &probe).await?
        }
        (None, None) => return Err("要填密码".into()),
    };
    let client = Client::new(login).map_err(|e| e.to_string())?;
    let start = yoji_dav::start_url(&url).map_err(|e| e.to_string())?;
    let found = yoji_dav::discover(&client, &start, kind).await.map_err(|e| e.to_string())?;
    let own = password.is_some();
    let id = app.store(|s| s.add_dav_server(kind.as_str(), account, own, start.as_str(), &username))?;
    if let Some(p) = &password
        && let Err(e) = secrets::save_dav(id, p)
    {
        let _ = app.store(|s| s.delete_dav_server(id));
        return Err(e);
    }
    let books: Vec<(String, String, Option<String>)> = found.into_iter().map(|f| (f.url, f.name, f.color)).collect();
    app.store(|s| s.set_dav_books(id, &books))?;
    app.store(|s| s.set_dav_status(id, None))?;
    if kind == Kind::Card {
        changed();
    }
    let _ = handle.emit("yoji://dav", ());
    views(&app)?.into_iter().find(|v| v.server.id == id).ok_or_else(|| "刚加的不见了".into())
}

/// Removes a server. The data its address books brought in is deleted
/// locally but stays on the server.
#[tauri::command]
pub async fn remove_dav(handle: AppHandle, app: State<'_, App>, id: DavServerId) -> R<()> {
    let _running = RUNNING.lock().await;
    app.store(|s| s.delete_dav_server(id))?;
    secrets::delete_dav(id);
    contacts_changed(&handle);
    Ok(())
}

/// Makes `book` the destination for new contacts (or invitations).
#[tauri::command]
pub async fn main_book(handle: AppHandle, app: State<'_, App>, book: BookId) -> R<()> {
    app.store(|s| s.set_main_book(book))?;
    let _ = handle.emit("yoji://dav", ());
    Ok(())
}

/// Combined result of syncing every address book.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct Report {
    #[serde(flatten)]
    synced: Synced,
    /// Servers that failed, and why.
    errors: Vec<String>,
}

/// Syncs every address book now and rediscovers the available address books
/// and calendars.
#[tauri::command]
pub async fn sync_dav(handle: AppHandle) -> R<Report> {
    Ok(sync_all(&handle, true).await)
}

fn contacts_changed(handle: &AppHandle) {
    let app = handle.state::<App>();
    *app.contacts.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let _ = handle.emit("yoji://contacts", ());
    let _ = handle.emit("yoji://dav", ());
}

async fn sync_server(app: &App, server: &DavServer, look: bool) -> R<Synced> {
    let client = Client::new(login(app, server).await?).map_err(|e| e.to_string())?;
    let kind = Kind::parse(&server.kind).ok_or("不认识的种类")?;
    if look {
        let start = yoji_dav::start_url(&server.url).map_err(|e| e.to_string())?;
        let found = yoji_dav::discover(&client, &start, kind).await.map_err(|e| e.to_string())?;
        let books: Vec<(String, String, Option<String>)> =
            found.into_iter().map(|f| (f.url, f.name, f.color)).collect();
        app.store(|s| s.set_dav_books(server.id, &books))?;
    }
    let mut total = Synced::default();
    if kind != Kind::Card {
        return Ok(total);
    }
    for book in app.store(|s| s.dav_server(server.id))?.books {
        let got =
            yoji_dav::carddav::sync_book(&client, &app.db, &book).await.map_err(|e| format!("{}：{e}", book.name))?;
        total.added += got.added;
        total.updated += got.updated;
        total.removed += got.removed;
        total.sent += got.sent;
        total.deleted += got.deleted;
        total.overwritten.extend(got.overwritten);
    }
    Ok(total)
}

async fn sync_all(handle: &AppHandle, look: bool) -> Report {
    let _running = RUNNING.lock().await;
    let app = handle.state::<App>();
    let mut report = Report::default();
    let servers = app.store(|s| s.dav_servers()).unwrap_or_default();
    let accounts = app.store(|s| s.accounts()).unwrap_or_default();
    for server in servers.iter().filter(|s| look || s.kind == "card") {
        let result = sync_server(&app, server, look).await;
        let _ = app.store(|s| s.set_dav_status(server.id, result.as_ref().err().map(String::as_str)));
        match result {
            Ok(got) => {
                let r = &mut report.synced;
                r.added += got.added;
                r.updated += got.updated;
                r.removed += got.removed;
                r.sent += got.sent;
                r.deleted += got.deleted;
                r.overwritten.extend(got.overwritten);
            }
            Err(e) => {
                let who =
                    accounts.iter().find(|a| Some(a.id) == server.account).map_or(server.url.as_str(), |a| &a.email);
                let what = Kind::parse(&server.kind).map_or("", Kind::noun);
                report.errors.push(format!("{who} 的{what}：{e}"));
            }
        }
    }
    let s = &report.synced;
    if s.added + s.updated + s.removed + s.sent + s.deleted > 0 || look {
        contacts_changed(handle);
    } else {
        let _ = handle.emit("yoji://dav", ());
    }
    if !s.overwritten.is_empty() {
        let _ = handle.emit(
            "yoji://notice",
            format!("通讯录同步：{} 在这里和服务器上都改过，留下的是服务器上的", s.overwritten.join("、")),
        );
    }
    report
}

/// Syncs address books in the background: shortly after startup, every
/// [`EVERY`], and soon after a local change.
pub fn spawn(handle: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(20)).await;
        loop {
            let any =
                handle.state::<App>().store(|s| s.dav_servers()).is_ok_and(|v| v.iter().any(|s| s.kind == "card"));
            if any {
                let report = sync_all(&handle, false).await;
                for e in &report.errors {
                    eprintln!("dav sync: {e}");
                }
            }
            tokio::select! {
                _ = tokio::time::sleep(EVERY) => {}
                _ = WAKE.notified() => tokio::time::sleep(SETTLE).await,
            }
        }
    });
}

/// Returns the calendar that invitations for `account` go to: the main (or
/// first) calendar on the account's own server, else the main calendar on
/// any server.
pub fn calendar_for(app: &App, account: AccountId) -> Option<(DavServer, DavBook)> {
    let servers = app.store(|s| s.dav_servers()).ok()?;
    let cals: Vec<&DavServer> = servers.iter().filter(|s| s.kind == "cal" && !s.books.is_empty()).collect();
    let own = cals.iter().find(|s| s.account == Some(account)).map(|s| {
        let b = s.books.iter().find(|b| b.main).unwrap_or(&s.books[0]);
        ((*s).clone(), b.clone())
    });
    own.or_else(|| cals.iter().find_map(|s| s.books.iter().find(|b| b.main).map(|b| ((*s).clone(), b.clone()))))
}

/// Adds the invitation in `calendar` (the .ics text) to the calendar for
/// `account`, with `me`'s response. Returns the calendar's name.
pub async fn put_invite(
    app: &App,
    account: AccountId,
    calendar: &str,
    me: Option<&str>,
    partstat: Option<&str>,
) -> R<String> {
    let invite = yoji_mime::ics::parse(calendar).ok_or("邀请看不懂")?;
    let (server, book) = calendar_for(app, account).ok_or("还没有设置 CalDAV 日历")?;
    let client = Client::new(login(app, &server).await?).map_err(|e| e.to_string())?;
    let ics = yoji_mime::ics::for_calendar(calendar, me, partstat);
    let known = app.store(|s| s.dav_event(book.id, &invite.uid))?;
    let (href, etag) =
        yoji_dav::caldav::put_event(&client, &book.url, &invite.uid, &ics, known).await.map_err(|e| e.to_string())?;
    app.store(|s| s.save_dav_event(book.id, &invite.uid, &href, etag.as_deref()))?;
    Ok(book.name)
}

/// Removes the event `uid` from the calendars yoji added it to. Returns how
/// many.
pub async fn remove_invite(app: &App, uid: &str) -> R<usize> {
    let mut n = 0;
    for book in app.store(|s| s.event_books(uid))? {
        let Some((href, etag)) = app.store(|s| s.dav_event(book, uid))? else { continue };
        let b = app.store(|s| s.dav_book(book))?;
        let server = app.store(|s| s.dav_server(b.server))?;
        let client = Client::new(login(app, &server).await?).map_err(|e| e.to_string())?;
        yoji_dav::caldav::delete_event(&client, &b.url, &href, etag.as_deref()).await.map_err(|e| e.to_string())?;
        app.store(|s| s.drop_dav_event(book, uid))?;
        n += 1;
    }
    Ok(n)
}

/// Updates the calendar, if there is one, after the user responds to an
/// invitation. An accepted (or tentative) invitation is added and a declined
/// one is removed. Runs in the background and reports any error as a notice.
pub fn answered(handle: &AppHandle, account: AccountId, calendar: String, me: String, partstat: &'static str) {
    let handle = handle.clone();
    tauri::async_runtime::spawn(async move {
        let app = handle.state::<App>();
        let Some(uid) = yoji_mime::ics::parse(&calendar).map(|i| i.uid) else { return };
        let done = if partstat == "DECLINED" {
            remove_invite(&app, &uid).await.map(|n| (n > 0).then(|| "从日历里去掉了".to_owned()))
        } else if calendar_for(&app, account).is_some() {
            put_invite(&app, account, &calendar, Some(&me), Some(partstat))
                .await
                .map(|name| Some(format!("加到了「{name}」")))
        } else {
            Ok(None)
        };
        match done {
            Ok(Some(text)) => {
                let _ = handle.emit("yoji://notice", format!("会议{text}"));
            }
            Ok(None) => {}
            Err(e) => {
                let _ = handle.emit("yoji://notice", format!("会议没能放进日历：{e}"));
            }
        }
    });
}

/// Adds the invitation in `message` to the calendar, or removes it with
/// `remove`. Returns a description of what was done, for the user.
#[tauri::command]
pub async fn calendar_invite(handle: AppHandle, message: MessageId, remove: bool) -> R<String> {
    let app = handle.state::<App>();
    let detail = crate::files::detail(&app, message)?;
    let raw = crate::crypto::shown(&app, crate::commands::raw_of(&app, &detail).await?);
    let calendar = yoji_mime::calendar(&raw).ok_or("这封邮件里没有日历")?;
    let invite = yoji_mime::ics::parse(&calendar).ok_or("邀请看不懂")?;
    if remove || invite.cancelled {
        let n = remove_invite(&app, &invite.uid).await?;
        let done = if n > 0 {
            pick("从日历里去掉了", "removed from the calendar")
        } else {
            pick("日历里本来就没有它", "was not in the calendar")
        };
        return Ok(done.into());
    }
    let account = detail.account_id;
    let me = crate::commands::invited_as(&app, account, &invite)?;
    let partstat = app.store(|s| s.invite_answer(account, &invite.uid))?.map(|a| a.partstat);
    let name = put_invite(&app, account, &calendar, me.as_deref(), partstat.as_deref()).await?;
    Ok(if en() { format!("added to “{name}”") } else { format!("加到了「{name}」") })
}
