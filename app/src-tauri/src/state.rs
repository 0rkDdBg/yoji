//! Application state while running: the store, the account tasks, the rules,
//! and the bridge from sync events to the UI and the notifications.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use tauri::{Emitter, Manager};
use tokio::sync::mpsc;
use yoji_store::{AccountId, MessageId, Store};
use yoji_sync::{
    AccountConfig, AccountHandle, AccountSender, Command, Db, Event, NeverJunk, Presence, PresenceHandle, Secret,
    Server, SyncState, Timing,
};

use crate::notify::{Notifier, Source, Trouble};
use crate::rules::{self, Rules};
use crate::{oauth, secrets};
use yoji_ctl::log::note;

/// Connection state of one account, as shown in the UI.
#[derive(Debug, Clone, serde::Serialize)]
pub struct AccountState {
    /// One of connecting, syncing, idle, offline, auth_failed, no_password.
    pub state: &'static str,
    pub error: Option<String>,
}

/// Results of a server-side search: the query, and for each mailbox its
/// UIDVALIDITY and the matching UIDs.
pub type ServerFound = (String, Vec<(yoji_store::MailboxId, u32, Vec<u32>)>);

pub struct App {
    pub db: Db,
    pub config_dir: PathBuf,
    accounts: Mutex<HashMap<AccountId, AccountHandle>>,
    states: Arc<Mutex<HashMap<AccountId, AccountState>>>,
    events: mpsc::UnboundedSender<Event>,
    pub rules: RwLock<Rules>,
    pub rules_loaded: Mutex<rules::Loaded>,
    never_junk: NeverJunk,
    pub notifier: Notifier,
    log_path: PathBuf,
    pub data_dir: PathBuf,
    focused: PresenceHandle,
    presence: Presence,
    /// Mail announced while the window was unfocused, counted on the Dock
    /// badge until it is read or leaves the inbox, in yoji or elsewhere.
    away: Mutex<HashSet<MessageId>>,
    /// SMTP settings of each running account.
    smtp: Mutex<HashMap<AccountId, yoji_sync::Smtp>>,
    /// Recipient suggestions, reloaded when older than a few minutes.
    pub contacts: Mutex<Option<(std::time::Instant, Vec<yoji_store::Contact>)>>,
    /// Wakes the sender of queued and scheduled mail when a message is added.
    pub schedule: tokio::sync::Notify,
    /// When `start_all` started the accounts (Unix seconds), or 0 before.
    pub accounts_started: std::sync::atomic::AtomicI64,
    /// Results of the last server-side search.
    pub server_found: Mutex<Option<ServerFound>>,
    handle: tauri::AppHandle,
    /// Cancels a sign-in that is waiting for the browser.
    pub cancel_sign_in: tokio::sync::Notify,
    /// .eml files opened from disk, each shown in its own window.
    pub files: crate::files::Files,
    /// Each account's sync rounds, for yoji-cli to wait on.
    pub progress: Arc<yoji_ctl::track::Progress>,
    /// Outcomes of drafts handed over for sending, for yoji-cli to wait on.
    pub outcomes: yoji_ctl::track::Outcomes,
}

/// Sync events as sent to the UI on `yoji://sync`.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Ui {
    State { account: AccountId, state: AccountState },
    Mailboxes { account: AccountId },
    Changed { account: AccountId, mailbox: i64 },
    NewMail { account: AccountId, mailbox: i64, messages: Vec<i64> },
    Rescued { account: AccountId, from: i64, messages: Vec<i64> },
    Flags { account: AccountId, messages: Vec<i64> },
    OpFailed { account: AccountId, label: String, error: String },
    Body { account: AccountId, message: i64 },
}

fn ui_state(state: &SyncState) -> AccountState {
    let (state, error) = match state {
        SyncState::Connecting => ("connecting", None),
        SyncState::Syncing => ("syncing", None),
        SyncState::Idle => ("idle", None),
        SyncState::Offline { error, retry_in } => {
            ("offline", Some(format!("{error}（{} 秒后重试）", retry_in.as_secs().max(1))))
        }
        SyncState::AuthFailed { error } => ("auth_failed", Some(error.clone())),
    };
    AccountState { state, error }
}

impl App {
    /// Creates the app state. `store` is the store opened in `data_dir`
    /// (crate::vault::open).
    pub fn new(app: &tauri::AppHandle, store: Store, data_dir: PathBuf, config_dir: PathBuf) -> Result<App, String> {
        // A send interrupted by a crash may or may not have gone out. It
        // stays in the outbox, marked as such.
        let _ = store.reset_sending();
        let db: Db = Arc::new(Mutex::new(store));
        let (tx, mut rx) = mpsc::unbounded_channel::<Event>();
        let states: Arc<Mutex<HashMap<AccountId, AccountState>>> = Arc::default();
        let handle = app.clone();
        let forward_states = states.clone();
        let log_path = data_dir.join("sync.log");
        let app_log_path = log_path.clone();
        let log_db = db.clone();
        let progress = Arc::new(yoji_ctl::track::Progress::default());
        let observed = progress.clone();
        tauri::async_runtime::spawn(async move {
            while let Some(event) = rx.recv().await {
                observed.observe(&event);
                if let Event::Note { account, mailbox, text } = &event {
                    let name = mailbox.and_then(|m| log_db.lock().ok()?.mailbox(m).ok()).map(|m| m.name);
                    note(&log_path, *account, name.as_deref(), text);
                    continue;
                }
                // Run the filters first. Mail they move or mark read gets
                // no notification.
                let event = match event {
                    Event::NewMail { account, mailbox, messages } => {
                        let messages = filter_new(&handle, account, mailbox, messages);
                        Event::NewMail { account, mailbox, messages }
                    }
                    event => event,
                };
                cards(&handle, &event);
                let ui = match event {
                    Event::State { account, state } => {
                        let state = ui_state(&state);
                        forward_states.lock().unwrap_or_else(|e| e.into_inner()).insert(account, state.clone());
                        Ui::State { account, state }
                    }
                    Event::MailboxesChanged { account } => Ui::Mailboxes { account },
                    Event::Changed { account, mailbox } => Ui::Changed { account, mailbox },
                    Event::NewMail { account, mailbox, messages } => Ui::NewMail { account, mailbox, messages },
                    Event::Rescued { account, from, messages } => Ui::Rescued { account, from, messages },
                    Event::FlagsChanged { account, changes } => {
                        Ui::Flags { account, messages: changes.iter().map(|c| c.message_id).collect() }
                    }
                    Event::OpFailed { account, label, error } => Ui::OpFailed { account, label, error },
                    Event::BodyReady { account, message } => Ui::Body { account, message },
                    Event::Note { .. } => continue,
                };
                let _ = handle.emit("yoji://sync", ui);
            }
        });
        let (focused, presence) = Presence::new(true);
        let (rules, loaded) = rules::load(&config_dir);
        let never_junk: NeverJunk = Arc::new(RwLock::new(rules.never_junk.clone()));
        Ok(App {
            db,
            config_dir,
            accounts: Mutex::default(),
            states,
            events: tx,
            rules: RwLock::new(rules),
            rules_loaded: Mutex::new(loaded),
            never_junk,
            notifier: Notifier::new(&data_dir),
            log_path: app_log_path,
            data_dir,
            focused,
            presence,
            away: Mutex::default(),
            smtp: Mutex::default(),
            contacts: Mutex::default(),
            schedule: tokio::sync::Notify::new(),
            accounts_started: std::sync::atomic::AtomicI64::new(0),
            server_found: Mutex::default(),
            handle: app.clone(),
            cancel_sign_in: tokio::sync::Notify::new(),
            files: Default::default(),
            progress,
            outcomes: Default::default(),
        })
    }

    /// Handles the window gaining or losing focus. Regaining focus syncs at
    /// once (each account limits how often) and clears the Dock badge. While
    /// unfocused, polling backs off.
    pub fn focus(&self, focused: bool) {
        let was = self.focused.set_focused(focused);
        if focused {
            self.away.lock().unwrap_or_else(|e| e.into_inner()).clear();
        }
        if focused && !was {
            for sender in self.senders() {
                sender.send(Command::Focused);
            }
        }
    }

    /// Handles a user-requested refresh. Every folder syncs now, and the
    /// polling back-off starts over.
    pub fn sync_now(&self) {
        self.focused.refreshed();
        for sender in self.senders() {
            sender.send(Command::SyncNow);
        }
    }

    /// Writes a line from the UI's diagnostics (key events) to the sync log.
    pub fn ui_note(&self, text: &str) {
        note(&self.log_path, 0, Some("界面"), text);
    }

    /// Checks whether each account's server reports new mail on NOOP
    /// (yoji_sync::probe_noop) and writes the report to sync.log.
    pub fn probe_noop(handle: &tauri::AppHandle) {
        let handle = handle.clone();
        tauri::async_runtime::spawn(async move {
            let app = handle.state::<App>();
            let Ok(accounts) = app.store(|s| s.accounts()) else { return };
            for a in accounts {
                let Some(secret) = app.secret(&a) else { continue };
                let _ = handle.emit("yoji://notice", format!("正在测 {} 的 NOOP，约一分钟…", a.email));
                let server = Server::new(&a.imap_host, a.imap_port, a.imap_security);
                let report = yoji_sync::probe_noop(server, a.username.clone(), secret).await;
                for line in &report {
                    note(&app.log_path, a.id, Some("NOOP 测试"), line);
                }
                if let Some(last) = report.last() {
                    let _ = handle.emit("yoji://notice", format!("{}：{last}（详情在 sync.log）", a.email));
                }
            }
        });
    }

    /// Reloads the rules file. The accounts pick up the new never-junk list
    /// at their next check.
    pub fn reload_rules(&self) -> rules::Loaded {
        let (rules, loaded) = rules::load(&self.config_dir);
        *self.never_junk.write().unwrap_or_else(|e| e.into_inner()) = rules.never_junk.clone();
        *self.rules.write().unwrap_or_else(|e| e.into_inner()) = rules;
        *self.rules_loaded.lock().unwrap_or_else(|e| e.into_inner()) = loaded.clone();
        loaded
    }

    /// Withdraws notifications whose mail has been read, and removes that
    /// mail from the badge. Runs off the async threads because it waits on
    /// the store and the system.
    pub fn review_cards(handle: &tauri::AppHandle) {
        let handle = handle.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let app = handle.state::<App>();
            app.notifier.review(&app.db);
            app.review_away(&handle);
        });
    }

    fn review_away(&self, handle: &tauri::AppHandle) {
        let mut away = self.away.lock().unwrap_or_else(|e| e.into_inner());
        if away.is_empty() {
            return;
        }
        let messages: Vec<MessageId> = away.iter().copied().collect();
        let Ok(left) = self.store(|s| s.unread_in_inbox(&messages)) else { return };
        if left.len() == away.len() {
            return;
        }
        *away = left.into_iter().collect();
        let none = away.is_empty();
        drop(away);
        App::badge(handle);
        // All of it was read on another machine, so the taskbar button
        // need not stay orange.
        if none
            && cfg!(windows)
            && let Some(w) = handle.get_webview_window("main")
        {
            let _ = w.request_user_attention(None);
        }
    }

    /// Shows the count of mail that arrived while the window was unfocused on
    /// the Dock icon, or the launcher icon on Linux. Windows has no count
    /// there. The count is cleared once the window regains focus.
    pub fn badge(handle: &tauri::AppHandle) {
        let (Some(window), Some(app)) = (handle.get_webview_window("main"), handle.try_state::<App>()) else { return };
        let away = app.away.lock().unwrap_or_else(|e| e.into_inner()).len();
        let _ = window.set_badge_count((away > 0).then(|| i64::try_from(away).unwrap_or(i64::MAX)));
        crate::background::tray_count(handle, away);
    }

    pub fn store<T>(&self, f: impl FnOnce(&mut Store) -> yoji_store::Result<T>) -> Result<T, String> {
        let mut store = self.db.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut store).map_err(|e| e.to_string())
    }

    pub fn state(&self, account: AccountId) -> AccountState {
        self.states
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&account)
            .cloned()
            .unwrap_or(AccountState { state: "connecting", error: None })
    }

    pub fn sender(&self, account: AccountId) -> Option<AccountSender> {
        self.accounts.lock().unwrap_or_else(|e| e.into_inner()).get(&account).map(AccountHandle::sender)
    }

    pub fn senders(&self) -> Vec<AccountSender> {
        self.accounts.lock().unwrap_or_else(|e| e.into_inner()).values().map(AccountHandle::sender).collect()
    }

    /// Updates the credentials used for sending after the password was fixed
    /// or the user signed in again.
    pub fn set_smtp_secret(&self, account: AccountId, secret: Secret) {
        if let Some(smtp) = self.smtp.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&account) {
            smtp.secret = secret;
        }
    }

    /// Returns what `account` logs in with, built from what is saved: its
    /// password, or access tokens from its refresh token. `first` is a token
    /// already obtained.
    pub fn oauth_secret(&self, account: &yoji_store::Account, first: Option<(String, std::time::Instant)>) -> Secret {
        let (handle, dir, email) = (self.handle.clone(), self.config_dir.clone(), account.email.clone());
        Secret::OAuth(oauth::source(handle, dir, email, account.auth, first))
    }

    /// Returns what `account` logs in with, if anything is saved for it.
    pub fn secret(&self, account: &yoji_store::Account) -> Option<Secret> {
        match account.auth {
            yoji_store::Auth::Password => secrets::load(&account.email).map(Secret::Password),
            _ => secrets::load_token(&account.email).map(|_| self.oauth_secret(account, None)),
        }
    }

    pub fn smtp(&self, account: AccountId) -> Option<yoji_sync::Smtp> {
        self.smtp.lock().unwrap_or_else(|e| e.into_inner()).get(&account).cloned()
    }

    /// Starts the account's sync task, logging in with `secret`.
    pub fn start(&self, account: &yoji_store::Account, secret: Secret) {
        if let (Some(host), Some(port)) = (&account.smtp_host, account.smtp_port) {
            let security = match account.smtp_security {
                yoji_store::Security::Tls => yoji_smtp::Security::Tls,
                yoji_store::Security::StartTls => yoji_smtp::Security::StartTls,
            };
            let smtp = yoji_sync::Smtp {
                server: yoji_smtp::Server { host: host.clone(), port, security },
                user: account.username.clone(),
                secret: secret.clone(),
                timeout: std::time::Duration::from_secs(30),
            };
            self.smtp.lock().unwrap_or_else(|e| e.into_inner()).insert(account.id, smtp);
        }
        let config = AccountConfig {
            account: account.id,
            server: Server::new(&account.imap_host, account.imap_port, account.imap_security),
            username: account.username.clone(),
            secret,
            timing: Timing::default(),
            never_junk: self.never_junk.clone(),
            presence: self.presence.clone(),
        };
        let handle = yoji_sync::spawn_account(self.db.clone(), config, self.events.clone());
        self.accounts.lock().unwrap_or_else(|e| e.into_inner()).insert(account.id, handle);
    }

    /// Stops an account's sync and drops its SMTP settings before the
    /// account is removed.
    pub async fn stop(&self, account: AccountId) {
        let handle = self.accounts.lock().unwrap_or_else(|e| e.into_inner()).remove(&account);
        if let Some(h) = handle {
            h.shutdown().await;
        }
        self.smtp.lock().unwrap_or_else(|e| e.into_inner()).remove(&account);
        self.states.lock().unwrap_or_else(|e| e.into_inner()).remove(&account);
    }

    /// Starts every account whose password or sign-in is in the
    /// credential store.
    pub fn start_all(&self) -> Result<(), String> {
        for account in self.store(|s| s.accounts())? {
            match self.secret(&account) {
                Some(secret) => self.start(&account, secret),
                None => {
                    let error = match account.auth {
                        yoji_store::Auth::Password => "没有保存的密码",
                        _ => "没有保存的登录凭据",
                    };
                    self.states
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(account.id, AccountState { state: "no_password", error: Some(error.into()) });
                }
            }
        }
        // Mail that came due while yoji was closed can go out now.
        self.accounts_started.store(yoji_store::now(), std::sync::atomic::Ordering::Relaxed);
        self.schedule.notify_one();
        Ok(())
    }
}

/// Runs the filter rules over new mail in an inbox and returns the messages
/// that still need a notification.
fn filter_new(handle: &tauri::AppHandle, account: AccountId, mailbox: i64, messages: Vec<MessageId>) -> Vec<MessageId> {
    let Some(app) = handle.try_state::<App>() else { return messages };
    let filters = app.rules.read().unwrap_or_else(|e| e.into_inner()).filter.clone();
    if filters.is_empty() {
        return messages;
    }
    let outcome = app.store(|s| {
        let targets = crate::filters::new_in(s, mailbox, &messages);
        crate::filters::run(s, &filters, &targets, true)
    });
    match outcome {
        Ok(outcome) => {
            for problem in &outcome.problems {
                note(&app.log_path, account, None, &format!("过滤规则：{problem}"));
                let _ = handle.emit("yoji://notice", format!("过滤规则：{problem}"));
            }
            if outcome.count > 0
                && let Some(sender) = app.sender(account)
            {
                sender.send(Command::OpsQueued);
            }
            messages.into_iter().filter(|m| !outcome.handled.contains(m)).collect()
        }
        Err(e) => {
            note(&app.log_path, account, None, &format!("过滤规则没能运行：{e}"));
            messages
        }
    }
}

/// Updates the notifications for a sync event. New mail gets one, and mail
/// that is read or moved elsewhere loses it.
fn cards(handle: &tauri::AppHandle, event: &Event) {
    let (account, messages, from) = match event {
        Event::NewMail { messages, .. } if messages.is_empty() => return,
        Event::NewMail { account, messages, .. } => (*account, messages.clone(), None),
        Event::Rescued { account, from, messages } => (*account, messages.clone(), Some(*from)),
        Event::FlagsChanged { .. } | Event::Changed { .. } => return App::review_cards(handle),
        _ => return,
    };
    let handle = handle.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let app = handle.state::<App>();
        let window = handle.get_webview_window("main");
        let attention = || {
            if let Some(w) = &window {
                let _ = w.request_user_attention(Some(tauri::UserAttentionType::Informational));
            }
        };
        let (new, sent) = announce(&app, account, &messages, from);
        // Mail that arrives while the window is unfocused is counted on the
        // Dock badge until the window regains focus or the mail is read
        // elsewhere. On Windows the taskbar button flashes and stays orange
        // for as long.
        if !new.is_empty() && !window.as_ref().is_some_and(|w| w.is_focused().unwrap_or(false)) {
            app.away.lock().unwrap_or_else(|e| e.into_inner()).extend(new);
            App::badge(&handle);
            if cfg!(windows) {
                attention();
            }
        }
        if let Err(trouble) = sent {
            // Without a notification, the window asks for attention instead.
            attention();
            let text = match trouble {
                Trouble::Denied => "系统设置没有允许 yoji 发通知，新邮件只能在窗口里提示".to_owned(),
                Trouble::Failed(e) => format!("新邮件通知没发出去：{e}"),
            };
            let _ = handle.emit("yoji://notify-trouble", text);
        }
    });
}

fn announce(
    app: &App,
    account: AccountId,
    messages: &[MessageId],
    from: Option<i64>,
) -> (Vec<MessageId>, Result<(), Trouble>) {
    let rules = app.rules.read().unwrap_or_else(|e| e.into_inner()).clone();
    let (label, folder) = {
        let store = app.db.lock().unwrap_or_else(|e| e.into_inner());
        let accounts = match store.accounts() {
            Ok(accounts) => accounts,
            Err(e) => return (Vec::new(), Err(Trouble::Failed(e.to_string()))),
        };
        // Show the account on the notification only when there are several.
        let label =
            if accounts.len() > 1 { accounts.iter().find(|a| a.id == account).map(|a| a.email.clone()) } else { None };
        (label, from.and_then(|m| store.mailbox(m).ok()).map(|m| m.name))
    };
    let source = match &folder {
        Some(name) => Source::Rescued(name),
        None => Source::Inbox,
    };
    app.notifier.announce(&app.db, &rules, account, label.as_deref(), messages, source)
}
