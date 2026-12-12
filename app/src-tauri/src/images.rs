//! Remote images in the reader: the proxy they are fetched through, and
//! fetching them for the UI. With a proxy, the UI fetches the images of
//! whatever it shows. Without one, it fetches only the images the user asks
//! for, directly from this machine, which reveals its address to the sender.

use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use tauri::{AppHandle, Emitter, State};
use yoji_fetch::Fetcher;
use yoji_store::MessageId;

type R<T> = Result<T, String>;

/// Maximum number of a message's images fetched at once.
const AT_ONCE: usize = 4;

/// Machine-specific settings. They live in the data directory rather than
/// the config directory, which may be shared through dotfiles, because a
/// proxy is specific to each machine.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
struct Local {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    image_proxy: Option<String>,
}

fn settings_path(data_dir: &Path) -> PathBuf {
    data_dir.join("settings.json")
}

fn load(data_dir: &Path) -> Local {
    std::fs::read(settings_path(data_dir)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn save(data_dir: &Path, local: &Local) -> R<()> {
    let path = settings_path(data_dir);
    let part = path.with_extension("json.part");
    let text = serde_json::to_vec_pretty(local).map_err(|e| e.to_string())?;
    std::fs::write(&part, text).and_then(|_| std::fs::rename(&part, &path)).map_err(|e| format!("存设置失败：{e}"))
}

pub struct Images {
    data_dir: PathBuf,
    proxy: RwLock<Option<String>>,
    fetcher: RwLock<Option<Arc<Fetcher>>>,
}

impl Images {
    pub fn new(data_dir: &Path) -> Images {
        let proxy = load(data_dir).image_proxy.and_then(|p| yoji_fetch::proxy_url(&p).ok());
        let cache = data_dir.join("images");
        let fetcher = Fetcher::new(proxy.as_deref(), cache.clone())
            .or_else(|e| {
                eprintln!("image proxy: {e}");
                Fetcher::new(None, cache)
            })
            .ok()
            .map(Arc::new);
        if let Some(f) = fetcher.clone() {
            std::thread::spawn(move || f.prune());
        }
        // A proxy that could not be used counts as none.
        let proxy = proxy.filter(|_| fetcher.as_ref().is_some_and(|f| f.proxied()));
        Images { data_dir: data_dir.to_owned(), proxy: RwLock::new(proxy), fetcher: RwLock::new(fetcher) }
    }

    fn proxy(&self) -> Option<String> {
        self.proxy.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub(crate) fn fetcher(&self) -> Option<Arc<Fetcher>> {
        self.fetcher.read().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// Returns the proxy that images are fetched through, if any.
#[tauri::command]
pub fn image_proxy(images: State<'_, Images>) -> Option<String> {
    images.proxy()
}

/// The saved proxy and the result of checking it.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ProxySet {
    proxy: Option<String>,
    /// One line for the dialog. Empty when there is no proxy.
    check: String,
    /// Images may still be fetched from this machine's own address, or the
    /// check could not tell.
    warn: bool,
}

/// Masks an address for the dialog, keeping enough to tell two apart.
fn masked(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(v4) => format!("*.*.*.{}", v4.octets()[3]),
        IpAddr::V6(v6) => format!("{:x}:{:x}:…", v6.segments()[0], v6.segments()[1]),
    }
}

/// Checks the address a domestic site sees requests come from, with and
/// without the proxy. The same address means the proxy routes such sites
/// directly (rule mode), so images hosted on them would bypass it too.
async fn check(via: &Fetcher, cache: PathBuf) -> (String, bool) {
    let direct = match Fetcher::new(None, cache) {
        Ok(f) => f,
        Err(e) => return (format!("没法核对出口：{e}"), true),
    };
    let (through, home) = tokio::join!(via.exit_ip(), direct.exit_ip());
    match (through, home) {
        (Err(e), _) => (format!("经这个代理查不到出口地址（{e}），图片可能取不到"), true),
        (Ok(t), Ok(h)) if t == h => (
            format!(
                "经这个代理访问国内网站，出口还是你自己的地址（{}），和直连一样：它多半按规则分流，国内图床的图片会直连，发件人能看到你的 IP。换成全局模式，或者在代理里开一个固定走节点的端口再填",
                masked(h)
            ),
            true,
        ),
        (Ok(t), Ok(h)) if t.is_ipv4() != h.is_ipv4() => {
            (format!("经代理的出口是 {}，直连走的是另一种 IP（v4/v6），比不出来", masked(t)), true)
        }
        (Ok(t), Ok(_)) => {
            (format!("经这个代理访问国内网站，出口是 {}，和直连不同：国内的图片也经代理", masked(t)), false)
        }
        (Ok(t), Err(_)) => (format!("经代理的出口是 {}；直连查不到地址，没法比较", masked(t)), true),
    }
}

/// Sets the proxy (empty for none) once something answers at its address,
/// and checks where its traffic exits.
#[tauri::command]
pub async fn set_image_proxy(images: State<'_, Images>, proxy: String) -> R<ProxySet> {
    let proxy = match proxy.trim() {
        "" => None,
        written => Some(yoji_fetch::proxy_url(written)?),
    };
    if let Some(p) = &proxy {
        let (host, port) = yoji_fetch::proxy_endpoint(p).ok_or("看不懂这个代理地址")?;
        match tokio::time::timeout(Duration::from_secs(3), tokio::net::TcpStream::connect((host.as_str(), port))).await
        {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => return Err(format!("连不上 {host}:{port}（{e}）：代理开着吗？")),
            Err(_) => return Err(format!("连 {host}:{port} 超时：代理开着吗？")),
        }
    }
    let fetcher = Fetcher::new(proxy.as_deref(), images.data_dir.join("images"))?;
    let (check, warn) = match proxy {
        Some(_) => check(&fetcher, images.data_dir.join("images")).await,
        None => (String::new(), false),
    };
    save(&images.data_dir, &Local { image_proxy: proxy.clone() })?;
    *images.fetcher.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(fetcher));
    *images.proxy.write().unwrap_or_else(|e| e.into_inner()) = proxy.clone();
    Ok(ProxySet { proxy, check, warn })
}

/// Result of fetching one image, sent on `yoji://image`.
#[derive(Debug, Clone, serde::Serialize)]
struct Fetched {
    message: MessageId,
    index: u32,
    data: Option<String>,
    /// Image pixels per CSS pixel.
    density: f32,
    error: Option<String>,
}

/// Fetches a message's images, given as (placeholder number, URL) pairs, and
/// sends each on `yoji://image` as it arrives. `asked` means the user asked
/// for them. Without a proxy, nothing else is fetched.
#[tauri::command]
pub fn fetch_images(
    handle: AppHandle,
    images: State<'_, Images>,
    message: MessageId,
    wanted: Vec<(u32, String)>,
    asked: bool,
) -> R<()> {
    let fetcher = images.fetcher().ok_or("取图片的功能没能启动")?;
    if !fetcher.proxied() && !asked {
        return Err("没设图片代理，不自动加载图片".into());
    }
    let gate = Arc::new(tokio::sync::Semaphore::new(AT_ONCE));
    for (index, url) in wanted {
        let (fetcher, gate, handle) = (fetcher.clone(), gate.clone(), handle.clone());
        tauri::async_runtime::spawn(async move {
            let Ok(_turn) = gate.acquire().await else { return };
            let fetched = match fetcher.get(&url).await {
                Ok(image) => {
                    Fetched { message, index, data: Some(image.data_url()), density: image.density, error: None }
                }
                Err(e) => Fetched { message, index, data: None, density: 1.0, error: Some(e.to_string()) },
            };
            let _ = handle.emit("yoji://image", fetched);
        });
    }
    Ok(())
}
