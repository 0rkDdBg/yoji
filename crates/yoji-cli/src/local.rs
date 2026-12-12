//! yoji-cli on its own, while the app is not running. It holds the instance
//! lock, opens the store without migrating it, and logs in to an account
//! only when a request needs its server.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use tokio::sync::mpsc;
use yoji_ctl::lang::pick;
use yoji_ctl::lock::InstanceLock;
use yoji_ctl::pick;
use yoji_ctl::proto::Outcome;
use yoji_ctl::service::{Host, lock};
use yoji_ctl::track::Progress;
use yoji_ctl::{log, secrets, settings};
use yoji_store::{Account, AccountId, Auth, DraftId, Key, Store};
use yoji_sync::{
    AccountConfig, AccountHandle, AccountSender, Command, Db, Event, NeverJunk, Presence, Secret, Server, Timing,
};

/// Marker file the app leaves while raw files may still be encrypted under
/// the data key after the store was decrypted.
const RAW_CONVERT_PENDING: &str = "raw-convert-pending";

/// Opens the app's store in `dir` without creating or migrating it, with the
/// data key from the credential store when the data is encrypted.
fn open_store(dir: &Path) -> Result<Store, String> {
    let encrypted = yoji_store::encrypted(dir);
    let key = if encrypted || dir.join(RAW_CONVERT_PENDING).exists() {
        match secrets::data_key() {
            Ok(Some(hex)) => Key::from_hex(&hex),
            Ok(None) | Err(_) => None,
        }
    } else {
        None
    };
    Store::open_existing(dir, key.as_ref(), encrypted)
        .map_err(|e| pick!("打不开 yoji 的数据库：{}", "Could not open yoji's database: {}", e))
}

/// A value looked up for an account.
type ByAccount<T> = Box<dyn Fn(&Account) -> T + Send + Sync>;

/// How yoji-cli reaches an account's servers and what it logs in with.
/// Tests replace it to use local fake servers.
pub struct Access {
    pub imap: ByAccount<Server>,
    /// The outgoing server, if the account has one.
    pub smtp: ByAccount<Option<yoji_smtp::Server>>,
    pub password: ByAccount<Option<String>>,
}

impl Access {
    /// Returns the servers stored with the account, and its password from
    /// the system credential store.
    pub fn stored() -> Access {
        Access {
            imap: Box::new(|a| Server::new(&a.imap_host, a.imap_port, a.imap_security)),
            smtp: Box::new(|a| {
                let (host, port) = (a.smtp_host.clone()?, a.smtp_port?);
                let security = match a.smtp_security {
                    yoji_store::Security::Tls => yoji_smtp::Security::Tls,
                    yoji_store::Security::StartTls => yoji_smtp::Security::StartTls,
                };
                Some(yoji_smtp::Server { host, port, security })
            }),
            password: Box::new(|a| secrets::load(&a.email)),
        }
    }
}

/// yoji-cli as the [`Host`], while the app is not running.
pub struct Local {
    db: Db,
    access: Access,
    data_dir: PathBuf,
    config_dir: PathBuf,
    accounts: Mutex<HashMap<AccountId, AccountHandle>>,
    events: mpsc::UnboundedSender<Event>,
    progress: Arc<Progress>,
    never_junk: NeverJunk,
    /// Operations the servers refused, reported before exiting.
    refused: Arc<Mutex<Vec<String>>>,
    _lock: InstanceLock,
}

impl Local {
    /// Opens the store in `data_dir`, which `instance` guards.
    pub fn open(data_dir: &Path, config_dir: &Path, instance: InstanceLock) -> Result<Local, String> {
        if let Err(e) = secrets::init() {
            eprintln!("credential store: {e}");
        }
        Local::with_access(data_dir, config_dir, instance, Access::stored())
    }

    /// Opens the store in `data_dir` like [`Local::open`], reaching the
    /// servers through `access`.
    pub fn with_access(
        data_dir: &Path,
        config_dir: &Path,
        instance: InstanceLock,
        access: Access,
    ) -> Result<Local, String> {
        let db: Db = Arc::new(Mutex::new(open_store(data_dir)?));
        let (events, mut rx) = mpsc::unbounded_channel::<Event>();
        let progress = Arc::new(Progress::default());
        let refused: Arc<Mutex<Vec<String>>> = Arc::default();
        let (observed, log_db, log_path, failures) =
            (progress.clone(), db.clone(), data_dir.join("sync.log"), refused.clone());
        tokio::spawn(async move {
            while let Some(event) = rx.recv().await {
                observed.observe(&event);
                match event {
                    Event::Note { account, mailbox, text } => {
                        let name = mailbox.and_then(|m| lock(&log_db).mailbox(m).ok()).map(|m| m.name);
                        log::note(&log_path, account, name.as_deref(), &text);
                    }
                    Event::OpFailed { label, error, .. } => {
                        failures.lock().unwrap_or_else(|e| e.into_inner()).push(format!("{label}: {error}"));
                    }
                    _ => {}
                }
            }
        });
        Ok(Local {
            db,
            access,
            data_dir: data_dir.to_owned(),
            config_dir: config_dir.to_owned(),
            accounts: Mutex::default(),
            events,
            progress,
            never_junk: Arc::new(RwLock::new(settings::never_junk(config_dir))),
            refused,
            _lock: instance,
        })
    }

    fn account(&self, id: AccountId) -> Result<Account, String> {
        let accounts = lock(&self.db).accounts().map_err(|e| e.to_string())?;
        accounts.into_iter().find(|a| a.id == id).ok_or_else(|| pick("没有这个账号", "No such account").into())
    }

    /// Returns the account's password. Accounts that sign in with OAuth need
    /// the app, which refreshes their tokens.
    fn password(&self, a: &Account) -> Result<String, String> {
        if a.auth != Auth::Password {
            return Err(pick!(
                "{} 用浏览器登录（OAuth），yoji 没开着时 yoji-cli 连不了它的服务器；先打开 yoji",
                "{} signs in through the browser (OAuth). yoji-cli cannot reach its server while yoji is not running. Open yoji first",
                a.email
            ));
        }
        (self.access.password)(a).ok_or_else(|| {
            pick!(
                "凭据库里没有 {} 的密码（要在这台电脑的 yoji 里登录过）",
                "No password for {} in the credential store (sign in with yoji on this computer first)",
                a.email
            )
        })
    }

    /// Starts the account's task: a login, and a sync of what is due. There
    /// is no watcher connection and no prefetching on such a short visit.
    fn start(&self, id: AccountId) -> Result<AccountSender, String> {
        if let Some(h) = self.accounts.lock().unwrap_or_else(|e| e.into_inner()).get(&id) {
            return Ok(h.sender());
        }
        let a = self.account(id)?;
        let config = AccountConfig {
            account: id,
            server: (self.access.imap)(&a),
            username: a.username.clone(),
            secret: Secret::Password(self.password(&a)?),
            timing: Timing { watch_interval: None, prefetch_days: 0, ..Timing::default() },
            never_junk: self.never_junk.clone(),
            presence: Presence::default(),
        };
        log::note(&self.data_dir.join("sync.log"), id, None, "yoji-cli 连服务器（yoji 没开着）");
        let handle = yoji_sync::spawn_account(self.db.clone(), config, self.events.clone());
        let sender = handle.sender();
        self.accounts.lock().unwrap_or_else(|e| e.into_inner()).insert(id, handle);
        Ok(sender)
    }

    /// Indexes messages that are not in the search index yet, for up to
    /// `patience`. The app indexes in the background, and yoji-cli catches
    /// up before a search so that it finds mail synced since.
    pub fn catch_up_index(&self, patience: Duration) {
        let start = std::time::Instant::now();
        while start.elapsed() < patience {
            match yoji_sync::index_step(&self.db, 200) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
    }

    fn started(&self) -> Vec<AccountId> {
        self.accounts.lock().unwrap_or_else(|e| e.into_inner()).keys().copied().collect()
    }

    /// Lets the started accounts run their queued operations, waiting up to
    /// `patience`, then logs them out. Returns the operations the servers
    /// refused, and the accounts that still had operations queued.
    pub async fn finish(self, patience: Duration) -> (Vec<String>, Vec<String>) {
        let started = self.started();
        let deadline = tokio::time::Instant::now() + patience;
        let busy = |a: AccountId| -> bool {
            let state = self.progress.snapshot().get(&a).and_then(|s| s.state.clone());
            if matches!(state, Some(yoji_sync::SyncState::AuthFailed { .. })) {
                return false;
            }
            lock(&self.db).next_op_at(a).ok().flatten().is_some_and(|at| at <= yoji_store::now())
        };
        while started.iter().any(|&a| busy(a)) && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        let left: Vec<String> =
            started.iter().filter(|&&a| busy(a)).filter_map(|&a| self.account(a).ok().map(|a| a.email)).collect();
        let handles: Vec<AccountHandle> =
            self.accounts.lock().unwrap_or_else(|e| e.into_inner()).drain().map(|(_, h)| h).collect();
        for h in handles {
            let _ = tokio::time::timeout(Duration::from_secs(10), h.shutdown()).await;
        }
        let refused = std::mem::take(&mut *self.refused.lock().unwrap_or_else(|e| e.into_inner()));
        (refused, left)
    }
}

impl Host for Local {
    fn by(&self) -> &'static str {
        "cli"
    }

    fn db(&self) -> &Db {
        &self.db
    }

    fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    fn config_dir(&self) -> &Path {
        &self.config_dir
    }

    fn state(&self, account: AccountId) -> (String, Option<String>) {
        use yoji_sync::SyncState as S;
        let seen = self.progress.snapshot().get(&account).and_then(|s| s.state.clone());
        match seen {
            None => ("not_running".into(), None),
            Some(S::Connecting) => ("connecting".into(), None),
            Some(S::Syncing) => ("syncing".into(), None),
            Some(S::Idle) => ("idle".into(), None),
            Some(S::Offline { error, .. }) => ("offline".into(), Some(error)),
            Some(S::AuthFailed { error }) => ("auth_failed".into(), Some(error)),
        }
    }

    async fn task(&self, account: AccountId) -> Result<AccountSender, String> {
        self.start(account)
    }

    async fn queued(&self, accounts: &[AccountId]) {
        for &a in accounts {
            match self.start(a) {
                Ok(sender) => {
                    sender.send(Command::OpsQueued);
                }
                Err(e) => {
                    let later = pick("操作留在队列里，等 yoji 打开再做", "The operations stay queued until yoji runs");
                    eprintln!("{e}. {later}");
                }
            }
        }
    }

    async fn sync(&self, patience: Duration) -> bool {
        let since = self.progress.snapshot();
        let accounts: Vec<AccountId> =
            lock(&self.db).accounts().unwrap_or_default().into_iter().map(|a| a.id).collect();
        let mut started = Vec::new();
        for a in accounts {
            match self.start(a) {
                Ok(sender) => {
                    sender.send(Command::SyncNow);
                    started.push(a);
                }
                Err(e) => eprintln!("{e}"),
            }
        }
        self.progress.settled(&started, &since, patience).await
    }

    async fn confirm(&self, _draft: DraftId, _patience: Duration) -> Result<Outcome, String> {
        Err(pick(
            "[cli] confirm_send 打开时，信要在 yoji 的写信窗口里由你发出，可 yoji 没开着；先打开 yoji",
            "With [cli] confirm_send on, the user sends the message from yoji's composer, and yoji is not running. Open yoji first",
        )
        .into())
    }

    async fn send(&self, draft: DraftId, _patience: Duration) -> Result<Outcome, String> {
        let account = lock(&self.db).draft(draft).map_err(|e| e.to_string())?.account_id;
        let a = self.account(account)?;
        let Some(server) = (self.access.smtp)(&a) else {
            return Err(pick("这个账号没有发信服务器", "The account has no outgoing server").into());
        };
        let smtp = yoji_sync::Smtp {
            server,
            user: a.username.clone(),
            secret: Secret::Password(self.password(&a)?),
            timeout: Duration::from_secs(30),
        };
        let task = self.start(account)?;
        let tz = yoji_ctl::service::local_offset() / 60;
        let result = yoji_sync::send(&self.db, &smtp, draft, tz, &task, false).await;
        Ok(yoji_ctl::service::send_outcome(&result).unwrap_or_else(|| yoji_ctl::service::draft_now(&self.db, draft)))
    }

    async fn wait(&self, draft: DraftId, _patience: Duration) -> Result<Outcome, String> {
        Ok(yoji_ctl::service::draft_now(&self.db, draft))
    }
}

#[cfg(test)]
mod tests {
    use fakeimap::smtp::FakeSmtp;
    use fakeimap::{FakeImap, Personality, coremail};
    use serde::de::DeserializeOwned;
    use yoji_ctl::proto::{self, Request};
    use yoji_ctl::service::handle;
    use yoji_store::{NewAccount, Security};

    use super::*;

    fn mail(i: u32) -> Vec<u8> {
        format!(
            "Message-ID: <m{i}@example.com>\r\nDate: Sat, 05 Dec 2026 21:30:00 +0800\r\nFrom: Alice <alice@example.com>\r\nTo: me@163.com\r\nSubject: Note {i}\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nNote {i} is at https://example.com/{i}\r\n"
        )
        .into_bytes()
    }

    fn value<T: DeserializeOwned>(reply: Result<serde_json::Value, String>) -> T {
        serde_json::from_value(reply.unwrap()).unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn reads_files_and_sends_without_app() {
        let imap = FakeImap::start(Personality::coremail()).await.unwrap();
        imap.add_user("me@163.com", "secret");
        for i in 0..3 {
            imap.deliver("INBOX", &mail(i), &[]);
        }
        let smtp = FakeSmtp::start("me@163.com", "secret").await.unwrap();
        smtp.save_to(&imap, coremail::SENT);
        let data = tempfile::tempdir().unwrap();
        let config = tempfile::tempdir().unwrap();
        std::fs::write(config.path().join("view.toml"), "[cli]\nconfirm_send = false\n").unwrap();
        Store::open(data.path())
            .unwrap()
            .add_account(&NewAccount {
                email: "me@163.com".into(),
                display_name: "Me".into(),
                imap_host: "imap.163.com".into(),
                imap_port: 993,
                imap_security: Security::Tls,
                smtp_host: Some("smtp.163.com".into()),
                smtp_port: Some(465),
                smtp_security: Security::Tls,
                username: "me@163.com".into(),
                auth: Auth::Password,
            })
            .unwrap();
        let (imap_addr, smtp_port) = (imap.addr(), smtp.addr().port());
        let access = Access {
            imap: Box::new(move |_| Server::Plain(imap_addr)),
            smtp: Box::new(move |_| {
                Some(yoji_smtp::Server {
                    host: "127.0.0.1".into(),
                    port: smtp_port,
                    security: yoji_smtp::Security::Plain,
                })
            }),
            password: Box::new(|_| Some("secret".into())),
        };
        let instance = InstanceLock::try_acquire(data.path()).unwrap().unwrap();
        assert!(InstanceLock::try_acquire(data.path()).unwrap().is_none(), "the app waits");
        let host = Local::with_access(data.path(), config.path(), instance, access).unwrap();

        let status: proto::Status = value(handle(&host, Request::Status).await);
        assert_eq!((status.by.as_str(), status.accounts[0].state.as_str()), ("cli", "not_running"));
        let synced: proto::Synced = value(handle(&host, Request::Sync { timeout: 20 }).await);
        assert!(synced.done);
        assert_eq!(synced.accounts[0].state, "idle");

        let list = Request::List { folder: None, account: None, offset: 0, limit: 10 };
        let listed: proto::Listing = value(handle(&host, list).await);
        assert_eq!(listed.rows.len(), 3);
        let first = listed.rows.iter().find(|r| r.subject == "Note 1").unwrap().id;
        host.catch_up_index(Duration::from_secs(10));
        let found: proto::Listing =
            value(handle(&host, Request::Search { query: "from:alice".into(), limit: 10 }).await);
        assert_eq!(found.rows.len(), 3);

        let shown: proto::Message = value(handle(&host, Request::Show { message: first, html: false }).await);
        assert!(shown.body.unwrap().contains("https://example.com/1"));
        assert!(shown.unread, "showing does not mark as read");
        let act = Request::Act { action: "read".into(), messages: vec![first], folder: None };
        let acted: proto::Acted = value(handle(&host, act).await);
        assert_eq!(acted.messages, 1);

        let write = proto::Write {
            kind: "reply".into(),
            message: Some(first),
            body: "**Thanks**".into(),
            quote: true,
            ..Default::default()
        };
        let draft: proto::DraftInfo = value(handle(&host, Request::Write(write)).await);
        assert_eq!(draft.to, ["Alice <alice@example.com>"]);
        assert!(draft.subject.contains("Note 1") && draft.quote && !draft.plain);
        assert!(draft.body.contains("Thanks"));
        let sent: proto::Sending = value(handle(&host, Request::Send { draft: draft.id, wait: 20 }).await);
        assert_eq!(sent.outcome, Outcome::Sent);
        let deliveries = smtp.deliveries();
        assert_eq!(deliveries.len(), 1);
        assert_eq!(deliveries[0].to, ["alice@example.com"]);

        let (refused, left) = host.finish(Duration::from_secs(20)).await;
        assert!(refused.is_empty() && left.is_empty(), "{refused:?} {left:?}");
        let seen = imap.messages("INBOX").into_iter().filter(|(_, f)| f.iter().any(|f| f == "\\Seen")).count();
        assert_eq!(seen, 1, "the read flag reached the server");
    }
}
