//! Encryption of yoji's local data: the key in the system credential store,
//! opening the database with it, turning encryption on and off, and
//! converting the raw message files to match in the background.

use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use tauri::{AppHandle, Emitter, Manager, State};
use yoji_store::{Key, Store};

use crate::state::App;

type R<T> = Result<T, String>;

/// Marker file present while the raw files may not all match the database.
const PENDING: &str = "raw-convert-pending";

/// Allows one conversion of the raw files at a time. `STOP` asks the running
/// one to leave the rest to the next.
static CONVERTING: Mutex<()> = Mutex::new(());
static STOP: AtomicBool = AtomicBool::new(false);

fn key() -> R<Option<Key>> {
    match crate::secrets::data_key()? {
        None => Ok(None),
        Some(hex) => Key::from_hex(&hex).map(Some).ok_or_else(|| "钥匙串里的密钥不是 yoji 存的样子".into()),
    }
}

/// Opens the store in `dir`, with the key from the credential store when the
/// database is encrypted or raw files may still be.
pub fn open(dir: &Path) -> R<Store> {
    let encrypted = yoji_store::encrypted(dir);
    let key = if encrypted || dir.join(PENDING).exists() {
        match key() {
            Ok(k) => k,
            Err(e) if encrypted => return Err(format!("本地数据是加密的，但{e}")),
            Err(_) => None,
        }
    } else {
        None
    };
    if encrypted && key.is_none() {
        return Err(format!(
            "本地数据是加密的，但钥匙串里找不到它的密钥（io.github.0rkddbg.yoji 下的 data-key），没有它读不了。\n\n\
             要从头来：退出后把 {} 挪到别处，yoji 会从服务器重新同步邮件；只在本机的东西（没发出去的草稿、通讯录、回执记录这些）就没有了。",
            dir.display()
        ));
    }
    Store::open_keyed(dir, key.as_ref(), encrypted).map_err(|e| e.to_string())
}

/// Resumes, after startup, a conversion of the raw files left half done.
pub fn resume(handle: &AppHandle, dir: &Path) {
    if dir.join(PENDING).exists() {
        convert(handle.clone(), dir.to_owned());
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Encryption {
    /// Whether this build can encrypt. That needs SQLCipher, which only the
    /// macOS build has.
    available: bool,
    on: bool,
    /// Whether the raw files are being converted to match.
    converting: bool,
}

fn state(app: &App) -> R<Encryption> {
    let (available, on) = app.store(|s| Ok((s.can_encrypt(), s.is_encrypted())))?;
    Ok(Encryption { available, on, converting: app.data_dir.join(PENDING).exists() })
}

#[tauri::command]
pub async fn encryption(app: State<'_, App>) -> R<Encryption> {
    state(&app)
}

/// Encrypts the local data or decrypts it again. The database is converted at
/// once and the raw files afterwards in the background. The key is generated
/// the first time and kept in the credential store, where it stays after
/// encryption is turned off.
#[tauri::command]
pub async fn set_encryption(handle: AppHandle, on: bool) -> R<Encryption> {
    let app = handle.state::<App>();
    if on && !app.store(|s| Ok(s.can_encrypt()))? {
        return Err("这个版本的 yoji 不能加密本地数据（目前只有 macOS 版能）".into());
    }
    let key = if !on {
        None
    } else if let Some(k) = key()? {
        Some(k)
    } else {
        let k = Key::generate().map_err(|e| e.to_string())?;
        crate::secrets::save_data_key(&k.to_hex())?;
        // A key that cannot be read back would make the data unreadable.
        if key()?.as_ref() != Some(&k) {
            return Err("密钥存进钥匙串以后读不回来，没有加密".into());
        }
        Some(k)
    };
    STOP.store(true, Ordering::Relaxed);
    let db = app.db.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut store = db.lock().unwrap_or_else(|e| e.into_inner());
        store.rekey(key.as_ref())
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("没改成：{e}"))?;
    std::fs::write(app.data_dir.join(PENDING), b"").map_err(|e| e.to_string())?;
    convert(handle.clone(), app.data_dir.clone());
    state(&app)
}

/// Result of converting the raw files, sent on `yoji://vault`.
#[derive(Debug, Clone, serde::Serialize)]
struct Done {
    on: bool,
    changed: usize,
    failed: usize,
}

/// Converts the raw files to match the store, on a separate thread.
fn convert(handle: AppHandle, dir: std::path::PathBuf) {
    std::thread::spawn(move || {
        let _one = CONVERTING.lock().unwrap_or_else(|e| e.into_inner());
        STOP.store(false, Ordering::Relaxed);
        let Some(app) = handle.try_state::<App>() else { return };
        let Ok((files, on)) = app.store(|s| Ok((s.raw_files(), s.is_encrypted()))) else { return };
        match files.convert(&STOP) {
            Ok(c) if c.stopped => {}
            Ok(c) => {
                if c.failed == 0 {
                    let _ = std::fs::remove_file(dir.join(PENDING));
                }
                let _ = handle.emit("yoji://vault", Done { on, changed: c.changed, failed: c.failed });
            }
            Err(e) => {
                let _ = handle
                    .emit("yoji://notice", format!("本地邮件文件没能全部{}：{e}", if on { "加密" } else { "解密" }));
            }
        }
    });
}
