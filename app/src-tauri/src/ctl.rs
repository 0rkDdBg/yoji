//! The app's side of yoji-cli. Requests on the local socket are carried out
//! with the running accounts. Mail an agent sends opens in the composer for
//! the user to send, unless `[cli] confirm_send` is off.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tauri::{Emitter, Manager};
use yoji_ctl::pick;
use yoji_ctl::proto::{Outcome, Reply, Request};
use yoji_ctl::service::{self, Host};
use yoji_store::{AccountId, DraftId};
use yoji_sync::{AccountSender, Command, Db};

use crate::lang::pick;
use crate::state::App;

/// The running app, as a [`Host`].
pub struct Gui(tauri::AppHandle);

impl Gui {
    fn app(&self) -> &App {
        self.0.state::<App>().inner()
    }
}

/// Answers requests on the socket for as long as the app runs.
pub fn serve(handle: tauri::AppHandle, data_dir: std::path::PathBuf) {
    let gui = Arc::new(Gui(handle));
    tauri::async_runtime::spawn(async move {
        let answer = move |request: Request| {
            let gui = gui.clone();
            async move {
                match service::handle(gui.as_ref(), request).await {
                    Ok(value) => Reply::Ok(value),
                    Err(e) => Reply::Error(e),
                }
            }
        };
        if let Err(e) = yoji_ctl::ipc::serve(&data_dir, answer).await {
            eprintln!("yoji-cli socket: {e}");
        }
    });
}

impl Host for Gui {
    fn by(&self) -> &'static str {
        "app"
    }

    fn db(&self) -> &Db {
        &self.app().db
    }

    fn data_dir(&self) -> &Path {
        &self.app().data_dir
    }

    fn config_dir(&self) -> &Path {
        &self.app().config_dir
    }

    fn state(&self, account: AccountId) -> (String, Option<String>) {
        let s = self.app().state(account);
        (s.state.to_owned(), s.error)
    }

    async fn task(&self, account: AccountId) -> Result<AccountSender, String> {
        self.app().sender(account).ok_or_else(|| {
            pick(
                "这个账号没有在同步（没有密码，或者登录被拒）",
                "The account is not syncing (no password, or the login was refused)",
            )
            .into()
        })
    }

    async fn queued(&self, accounts: &[AccountId]) {
        for &a in accounts {
            if let Some(sender) = self.app().sender(a) {
                sender.send(Command::OpsQueued);
            }
        }
        App::review_cards(&self.0);
    }

    async fn sync(&self, patience: Duration) -> bool {
        let app = self.app();
        let accounts: Vec<AccountId> = app
            .store(|s| s.accounts())
            .unwrap_or_default()
            .into_iter()
            .map(|a| a.id)
            .filter(|&a| app.sender(a).is_some() && app.state(a).state != "auth_failed")
            .collect();
        let since = app.progress.snapshot();
        app.sync_now();
        app.progress.settled(&accounts, &since, patience).await
    }

    async fn confirm(&self, draft: DraftId, patience: Duration) -> Result<Outcome, String> {
        let app = self.app();
        app.outcomes.forget(draft);
        crate::background::show(&self.0);
        if let Some(w) = self.0.get_webview_window("main") {
            let _ = w.request_user_attention(Some(tauri::UserAttentionType::Informational));
        }
        self.0.emit("yoji://open", format!("yoji://draft/{draft}?confirm")).map_err(|e| e.to_string())?;
        let waiting =
            pick("在 yoji 的写信窗口里等你看过、按发送", "Waiting in yoji's composer for the user to send it");
        Ok(app.outcomes.wait(draft, patience).await.unwrap_or_else(|| Outcome::Pending { why: waiting.into() }))
    }

    async fn send(&self, draft: DraftId, patience: Duration) -> Result<Outcome, String> {
        let app = self.app();
        app.outcomes.forget(draft);
        let d = app.store(|s| s.draft(draft))?;
        if app.smtp(d.account_id).is_none() {
            return Err(pick(
                "这个账号没有发信服务器，或还没登录",
                "The account has no outgoing server, or is not signed in",
            )
            .into());
        }
        let tz = service::local_offset() / 60;
        if let Some(at) = crate::compose::send_soon(&self.0, app, draft, tz)?.at {
            let wait = (at - yoji_store::now()).max(1);
            let notice = pick!(
                "agent 发的「{}」{} 秒后发出；发件箱（g o）里可以撤回",
                "“{}” from an agent goes out in {} seconds. It can be taken back in the outbox (g o)",
                d.subject,
                wait
            );
            let _ = self.0.emit("yoji://notice", notice);
        }
        let sending = pick("还没发完，过一会儿再用 wait 看结果", "Not sent yet. Use wait for the outcome");
        Ok(app.outcomes.wait(draft, patience).await.unwrap_or_else(|| Outcome::Pending { why: sending.into() }))
    }

    async fn wait(&self, draft: DraftId, patience: Duration) -> Result<Outcome, String> {
        let app = self.app();
        Ok(app.outcomes.wait(draft, patience).await.unwrap_or_else(|| service::draft_now(&app.db, draft)))
    }

    fn discarded(&self, draft: DraftId) {
        self.app().outcomes.record(draft, Outcome::Discarded);
    }

    fn readable(&self, raw: Vec<u8>) -> Vec<u8> {
        crate::crypto::shown(self.app(), raw)
    }
}
