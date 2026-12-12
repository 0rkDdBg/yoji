//! Self-update. yoji checks for a newer version shortly after startup, then
//! once a day, and on request. An update is downloaded, verified against the
//! built-in signing key, and installed only when the user asks. yoji then
//! restarts into it once no mail is being sent.
//!
//! A build updates itself only if it was built with the release's public key
//! (YOJI_UPDATE_PUBKEY) and has a `latest.json` to check (YOJI_UPDATE_URL, or
//! `[update] url` in view.toml).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager, State};
use url::Url;
use yoji_update::{Target, Update};

use crate::state::App;

type R<T> = Result<T, String>;

const BUILT_URL: Option<&str> = option_env!("YOJI_UPDATE_URL");
const PUBLIC_KEY: Option<&str> = option_env!("YOJI_UPDATE_PUBKEY");

/// Delay before the first check after startup.
const FIRST: Duration = Duration::from_secs(60);
const EVERY: Duration = Duration::from_secs(24 * 3600);
/// How long a restart waits for outgoing mail.
const PATIENCE: Duration = Duration::from_secs(120);

/// Newer version found by the last check, which install downloads.
static FOUND: LazyLock<Mutex<Option<Update>>> = LazyLock::new(|| Mutex::new(None));
static FETCHING: AtomicBool = AtomicBool::new(false);
/// Where the old version is kept once an update is installed and waiting for
/// a restart. Another install would keep the new version there instead.
static INSTALLED: Mutex<Option<String>> = Mutex::new(None);

fn installed() -> Option<String> {
    INSTALLED.lock().ok().and_then(|i| i.clone())
}

fn public_key() -> Option<&'static str> {
    PUBLIC_KEY.map(str::trim).filter(|k| !k.is_empty())
}

/// Returns the `[update]` settings in force: whether to check automatically,
/// and where.
fn settings(app: &App) -> (bool, Option<String>) {
    let update = crate::view::load(&app.config_dir).view.update;
    let url = Some(update.url.trim()).filter(|u| !u.is_empty()).or(BUILT_URL.map(str::trim)).filter(|u| !u.is_empty());
    (update.check, url.map(str::to_owned))
}

/// Returns where to check and the key to verify with, or the reason this
/// build does not update itself.
fn source(app: &App) -> R<(Url, &'static str)> {
    let key = public_key().ok_or("这份 yoji 编的时候没带更新用的签名公钥，不会自己更新")?;
    let url = settings(app).1.ok_or("没有更新地址：编的时候没给，view.toml 的 [update] url 也空着")?;
    let url = Url::parse(&url).map_err(|_| format!("看不懂更新地址：{url}"))?;
    Ok((url, key))
}

fn current(handle: &AppHandle) -> semver::Version {
    handle.package_info().version.clone()
}

#[derive(serde::Serialize)]
pub struct Status {
    current: String,
    platform: String,
    /// URL of the `latest.json` that is checked.
    url: Option<String>,
    /// Reason updates are unavailable.
    off: Option<String>,
    /// Whether updates are checked once a day.
    auto: bool,
    /// Newer version already found.
    found: Option<Update>,
    /// Where the old version is kept, if an update is installed and waiting
    /// for a restart.
    installed: Option<String>,
    /// Path an update replaces, or else (`stuck`) why it cannot.
    place: Option<String>,
    stuck: Option<String>,
}

#[tauri::command]
pub fn update_status(handle: AppHandle, app: State<'_, App>) -> Status {
    let (auto, url) = settings(&app);
    let (place, stuck) = match Target::running() {
        Ok(t) => (Some(t.path().display().to_string()), None),
        Err(e) => (None, Some(e.to_string())),
    };
    Status {
        current: current(&handle).to_string(),
        platform: yoji_update::platform(),
        off: source(&app).err(),
        url,
        auto,
        found: FOUND.lock().ok().and_then(|f| f.clone()),
        installed: installed(),
        place,
        stuck,
    }
}

async fn look(handle: &AppHandle) -> R<Option<Update>> {
    let (url, _) = source(&handle.state::<App>())?;
    let found = yoji_update::check(&url, &current(handle)).await.map_err(|e| e.to_string())?;
    if let Ok(mut f) = FOUND.lock() {
        f.clone_from(&found);
    }
    Ok(found)
}

#[tauri::command]
pub async fn check_update(handle: AppHandle) -> R<Option<Update>> {
    look(&handle).await
}

#[derive(Clone, serde::Serialize)]
struct Progress {
    got: u64,
    total: Option<u64>,
}

/// Downloads the newer version found and installs it in place of the running
/// one. Returns where the old version is kept. The new version runs only
/// after a restart.
#[tauri::command]
pub async fn install_update(handle: AppHandle) -> R<String> {
    if FETCHING.swap(true, Ordering::SeqCst) {
        return Err("已经在下载了".into());
    }
    let done = fetch_and_install(&handle).await;
    FETCHING.store(false, Ordering::SeqCst);
    done
}

async fn fetch_and_install(handle: &AppHandle) -> R<String> {
    if let Some(kept) = installed() {
        return Ok(kept);
    }
    let (_, key) = source(&handle.state::<App>())?;
    let update = FOUND.lock().ok().and_then(|f| f.clone()).ok_or("还没找到新版本")?;
    let target = Target::running().map_err(|e| e.to_string())?;
    let mut told = 0;
    let data = yoji_update::fetch(&update, key, |got, total| {
        if got - told >= 256 << 10 || Some(got) == total {
            told = got;
            let _ = handle.emit("yoji://update-progress", Progress { got, total });
        }
    })
    .await
    .map_err(|e| e.to_string())?;
    let kept = tauri::async_runtime::spawn_blocking(move || yoji_update::install(&data, &target))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    let kept = kept.display().to_string();
    if let Ok(mut i) = INSTALLED.lock() {
        *i = Some(kept.clone());
    }
    Ok(kept)
}

/// Restarts yoji, into the new version if one is installed. Waits until mail
/// being sent and changes on their way to a server are done.
#[tauri::command]
pub async fn restart_app(handle: AppHandle) -> R<()> {
    let app = handle.state::<App>();
    let start = std::time::Instant::now();
    while app.store(|s| s.busy())? {
        if start.elapsed() > PATIENCE {
            return Err("还有信在发、或者有改动在往服务器上传，等了两分钟还没完；过一会儿再重启".into());
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    crate::background::show_next_start(&app.data_dir);
    handle.request_restart();
    Ok(())
}

/// Checks for updates shortly after startup and then once a day, if
/// view.toml allows it. Each newer version is reported to the UI once
/// (`yoji://update`).
pub fn spawn(handle: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(FIRST).await;
        let mut told: Option<String> = None;
        loop {
            let app = handle.state::<App>();
            if settings(&app).0 && source(&app).is_ok() && installed().is_none() {
                match look(&handle).await {
                    Ok(Some(u)) if told.as_deref() != Some(u.version.as_str()) => {
                        told = Some(u.version.clone());
                        let _ = handle.emit("yoji://update", u);
                    }
                    Ok(_) => {}
                    Err(e) => eprintln!("update check: {e}"),
                }
            }
            tokio::time::sleep(EVERY).await;
        }
    });
}
