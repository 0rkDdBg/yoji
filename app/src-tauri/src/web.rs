//! Opening web pages in the default browser.
//!
//! On macOS yoji passes the page to the browser itself, through NSWorkspace.
//! The opener plugin runs `/usr/bin/open`, so the browser, or any app that
//! routes links by the app they come from, would see `open` as the requester
//! and could not tell a link from yoji from any other link.

use tauri::AppHandle;

/// Opens an http(s) `url` in the default browser.
pub async fn open(handle: &AppHandle, url: &str) -> Result<(), String> {
    imp::open(handle, url).await
}

#[cfg(target_os = "macos")]
mod imp {
    use std::sync::Mutex;

    use block2::RcBlock;
    use objc2_app_kit::{NSRunningApplication, NSWorkspace, NSWorkspaceOpenConfiguration};
    use objc2_foundation::{NSArray, NSError, NSString, NSURL};
    use tauri::AppHandle;
    use tokio::sync::oneshot;

    pub async fn open(_: &AppHandle, url: &str) -> Result<(), String> {
        let done = start(url)?;
        done.await.map_err(|e| format!("打不开浏览器：{e}"))?
    }

    /// Asks LaunchServices to open `url` in the app it would pick, with
    /// yoji as the sender. The result arrives on the returned receiver.
    fn start(url: &str) -> Result<oneshot::Receiver<Result<(), String>>, String> {
        let page = NSURL::URLWithString(&NSString::from_str(url)).ok_or_else(|| format!("打不开这个链接：{url}"))?;
        let workspace = NSWorkspace::sharedWorkspace();
        let browser = workspace.URLForApplicationToOpenURL(&page).ok_or("没有能打开网页的应用")?;
        let (tx, rx) = oneshot::channel();
        let tx = Mutex::new(Some(tx));
        let done = RcBlock::new(move |_: *mut NSRunningApplication, error: *mut NSError| {
            // SAFETY: AppKit passes a valid NSError or nil.
            let result = match unsafe { error.as_ref() } {
                None => Ok(()),
                Some(e) => Err(format!("打不开浏览器：{}", e.localizedDescription())),
            };
            if let Some(tx) = tx.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = tx.send(result);
            }
        });
        workspace.openURLs_withApplicationAtURL_configuration_completionHandler(
            &NSArray::from_retained_slice(&[page]),
            &browser,
            &NSWorkspaceOpenConfiguration::configuration(),
            Some(&done),
        );
        Ok(rx)
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use tauri::AppHandle;
    use tauri_plugin_opener::OpenerExt;

    pub async fn open(handle: &AppHandle, url: &str) -> Result<(), String> {
        handle.opener().open_url(url, None::<&str>).map_err(|e| format!("打不开浏览器：{e}"))
    }
}
