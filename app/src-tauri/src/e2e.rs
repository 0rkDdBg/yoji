//! Remote control for end-to-end tests, built only with the `e2e` feature.
//! A test can run JavaScript in a window and get the result back, and take
//! snapshots of what a window shows. The protocol is one JSON request per
//! line on 127.0.0.1:$YOJI_E2E_PORT (default 18790), and one JSON response
//! per line:
//!
//! ```text
//! {"eval": "return document.title", "window": "main"} → {"ok": true, "value": "yoji"}
//! {"snapshot": "/tmp/a.png", "window": "main"}        → {"ok": true}
//! {"windows": true}                                   → {"ok": true, "value": ["main"]}
//! {"state": "main"} / {"show": "main"} / {"close": "main"}
//! ```
//!
//! The script is the body of an async function. `return` gives the value,
//! and a throw gives `{"ok": false, "error": …}`. The page sends the result
//! back as an event, as the app's own pages do.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tauri::{AppHandle, Listener, Manager, WebviewWindow};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

const EVENT: &str = "yoji-e2e";

#[derive(Default)]
struct Waiting {
    next: AtomicU64,
    answers: Mutex<HashMap<u64, oneshot::Sender<Value>>>,
}

pub fn spawn(app: &AppHandle) {
    let waiting = Arc::new(Waiting::default());
    let w = waiting.clone();
    app.listen_any(EVENT, move |event| {
        let Ok(answer) = serde_json::from_str::<Value>(event.payload()) else { return };
        let Some(id) = answer["id"].as_u64() else { return };
        if let Some(tx) = w.answers.lock().unwrap().remove(&id) {
            let _ = tx.send(answer);
        }
    });
    let port = std::env::var("YOJI_E2E_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(18790u16);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        // After restarting into itself (an update), the previous process may
        // still be releasing the port.
        let mut tries = 0;
        let listener = loop {
            match TcpListener::bind(("127.0.0.1", port)).await {
                Ok(l) => break l,
                Err(_) if tries < 40 => {
                    tries += 1;
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
                Err(e) => return eprintln!("e2e: 127.0.0.1:{port}: {e}"),
            }
        };
        while let Ok((stream, _)) = listener.accept().await {
            let app = app.clone();
            let waiting = waiting.clone();
            tauri::async_runtime::spawn(async move {
                let (read, mut write) = stream.into_split();
                let mut lines = BufReader::new(read).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let answer = match serde_json::from_str::<Value>(&line) {
                        Ok(request) => handle(&app, &waiting, &request).await,
                        Err(e) => json!({ "ok": false, "error": e.to_string() }),
                    };
                    let mut out = answer.to_string();
                    out.push('\n');
                    if write.write_all(out.as_bytes()).await.is_err() {
                        break;
                    }
                }
            });
        }
    });
}

async fn handle(app: &AppHandle, waiting: &Waiting, request: &Value) -> Value {
    if request["windows"].as_bool() == Some(true) {
        let mut labels: Vec<String> = app.webview_windows().into_keys().collect();
        labels.sort();
        return json!({ "ok": true, "value": labels });
    }
    if let Some(label) = request["state"].as_str() {
        let Some(w) = app.get_webview_window(label) else {
            return json!({ "ok": false, "error": format!("no window {label}") });
        };
        return json!({ "ok": true, "value": {
            "visible": w.is_visible().ok(),
            "minimized": w.is_minimized().ok(),
            "focused": w.is_focused().ok(),
            "position": w.outer_position().ok().map(|p| (p.x, p.y)),
            "size": w.inner_size().ok().map(|s| (s.width, s.height)),
            "monitor": w.current_monitor().ok().flatten().map(|m| m.name().cloned()),
            "appkit": appkit_state(&w),
        }});
    }
    if let Some(label) = request["show"].as_str() {
        let Some(w) = app.get_webview_window(label) else {
            return json!({ "ok": false, "error": format!("no window {label}") });
        };
        let shown = w.unminimize().and_then(|_| w.show()).and_then(|_| w.set_focus());
        return json!({ "ok": shown.is_ok(), "error": shown.err().map(|e| e.to_string()) });
    }
    // Acts like the window's close button. The app decides what happens next.
    if let Some(label) = request["close"].as_str() {
        let Some(w) = app.get_webview_window(label) else {
            return json!({ "ok": false, "error": format!("no window {label}") });
        };
        let closed = w.close();
        return json!({ "ok": closed.is_ok(), "error": closed.err().map(|e| e.to_string()) });
    }
    let label = request["window"].as_str().unwrap_or("main");
    let Some(window) = app.get_webview_window(label) else {
        return json!({ "ok": false, "error": format!("no window {label}") });
    };
    always_visible(&window);
    if let Some(script) = request["eval"].as_str() {
        let wait = Duration::from_millis(request["timeout"].as_u64().unwrap_or(30_000));
        return eval(&window, waiting, script, wait).await;
    }
    if let Some(path) = request["snapshot"].as_str() {
        return match snapshot(&window, path).await {
            Ok(()) => json!({ "ok": true }),
            Err(e) => json!({ "ok": false, "error": e }),
        };
    }
    json!({ "ok": false, "error": "expected eval, snapshot or windows" })
}

async fn eval(window: &WebviewWindow, waiting: &Waiting, script: &str, wait: Duration) -> Value {
    let id = waiting.next.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = oneshot::channel();
    waiting.answers.lock().unwrap().insert(id, tx);
    let wrapped = format!(
        "(async () => {{
          const send = (answer) => window.__TAURI_INTERNALS__.invoke('plugin:event|emit', {{ event: '{EVENT}', payload: answer }})
          try {{
            const value = await (async () => {{\n{script}\n}})()
            await send({{ id: {id}, ok: true, value: value === undefined ? null : value }})
          }} catch (e) {{
            await send({{ id: {id}, ok: false, error: e && e.stack ? `${{e}}\n${{e.stack}}` : String(e) }})
          }}
        }})()"
    );
    if let Err(e) = window.eval(&wrapped) {
        waiting.answers.lock().unwrap().remove(&id);
        return json!({ "ok": false, "error": e.to_string() });
    }
    match tokio::time::timeout(wait, rx).await {
        Ok(Ok(mut answer)) => {
            if let Some(o) = answer.as_object_mut() {
                o.remove("id");
            }
            answer
        }
        _ => {
            waiting.answers.lock().unwrap().remove(&id);
            json!({ "ok": false, "error": format!("no answer in {} ms", wait.as_millis()) })
        }
    }
}

/// Makes a window that is behind others, or on a screen nobody watches,
/// still count as visible. WebKit throttles a hidden page's timers almost to
/// a stop, and nobody watches a test machine's screen.
#[cfg(target_os = "macos")]
fn always_visible(window: &WebviewWindow) {
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{msg_send, sel};

    let _ = window.with_webview(|webview| {
        let webview = webview.inner() as *mut AnyObject;
        unsafe {
            let known: Bool = msg_send![webview, respondsToSelector: sel!(_setWindowOcclusionDetectionEnabled:)];
            let enabled: Bool = msg_send![webview, _windowOcclusionDetectionEnabled];
            if known.as_bool() && enabled.as_bool() {
                let _: () = msg_send![webview, _setWindowOcclusionDetectionEnabled: Bool::NO];
                // WebKit re-checks visibility only when something changes.
                let _: () = msg_send![webview, setHidden: Bool::YES];
                let _: () = msg_send![webview, setHidden: Bool::NO];
            }
        }
    });
}

#[cfg(not(target_os = "macos"))]
fn always_visible(_window: &WebviewWindow) {}

/// Returns AppKit's view of the window: whether it is occluded, and whether
/// WebKit can be told to ignore that.
#[cfg(target_os = "macos")]
fn appkit_state(window: &WebviewWindow) -> Value {
    use objc2::msg_send;
    use objc2::runtime::{AnyObject, Bool};

    let Ok(ns) = window.ns_window() else { return Value::Null };
    let ns = ns as *mut AnyObject;
    unsafe {
        let occlusion: usize = msg_send![ns, occlusionState];
        let on_screen: Bool = msg_send![ns, isOnActiveSpace];
        let key: Bool = msg_send![ns, isKeyWindow];
        let app: *mut AnyObject = msg_send![objc2::class!(NSApplication), sharedApplication];
        let active: Bool = msg_send![app, isActive];
        let hidden: Bool = msg_send![app, isHidden];
        json!({
            "occlusion_visible": occlusion & 2 != 0,
            "on_active_space": on_screen.as_bool(),
            "key": key.as_bool(),
            "app_active": active.as_bool(),
            "app_hidden": hidden.as_bool(),
            "can_ignore_occlusion": known_selector(window),
        })
    }
}

#[cfg(target_os = "macos")]
fn known_selector(window: &WebviewWindow) -> bool {
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{msg_send, sel};
    let (tx, rx) = std::sync::mpsc::channel();
    let _ = window.with_webview(move |webview| {
        let webview = webview.inner() as *mut AnyObject;
        let known: Bool = unsafe { msg_send![webview, respondsToSelector: sel!(_setWindowOcclusionDetectionEnabled:)] };
        let _ = tx.send(known.as_bool());
    });
    rx.recv_timeout(Duration::from_secs(2)).unwrap_or(false)
}

#[cfg(not(target_os = "macos"))]
fn appkit_state(_window: &WebviewWindow) -> Value {
    Value::Null
}

/// Saves a snapshot of the page as WebKit renders it. Unlike a screenshot of
/// the screen, it needs no screen recording permission.
#[cfg(target_os = "macos")]
async fn snapshot(window: &WebviewWindow, path: &str) -> Result<(), String> {
    use block2::RcBlock;
    use objc2::msg_send;
    use objc2::runtime::AnyObject;

    let (tx, rx) = oneshot::channel::<Result<Vec<u8>, String>>();
    let tx = Mutex::new(Some(tx));
    window
        .with_webview(move |webview| {
            let webview = webview.inner() as *mut AnyObject;
            let done = RcBlock::new(move |image: *mut AnyObject, _error: *mut AnyObject| {
                let png =
                    if image.is_null() { Err("WebKit made no picture".to_owned()) } else { unsafe { png(image) } };
                if let Some(tx) = tx.lock().unwrap().take() {
                    let _ = tx.send(png);
                }
            });
            let configuration: *mut AnyObject = std::ptr::null_mut();
            unsafe {
                let _: () = msg_send![webview, takeSnapshotWithConfiguration: configuration, completionHandler: &*done];
            }
        })
        .map_err(|e| e.to_string())?;
    let png = tokio::time::timeout(Duration::from_secs(10), rx)
        .await
        .map_err(|_| "no picture in 10 s".to_owned())?
        .map_err(|_| "the picture was dropped".to_owned())??;
    std::fs::write(path, png).map_err(|e| format!("{path}: {e}"))
}

/// Converts an NSImage to PNG bytes.
#[cfg(target_os = "macos")]
unsafe fn png(image: *mut objc2::runtime::AnyObject) -> Result<Vec<u8>, String> {
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};

    const PNG: usize = 4; // NSBitmapImageFileTypePNG
    unsafe {
        let tiff: *mut AnyObject = msg_send![image, TIFFRepresentation];
        let rep: *mut AnyObject = msg_send![class!(NSBitmapImageRep), imageRepWithData: tiff];
        if rep.is_null() {
            return Err("no bitmap in the picture".to_owned());
        }
        let properties: *mut AnyObject = msg_send![class!(NSDictionary), dictionary];
        let data: *mut AnyObject = msg_send![rep, representationUsingType: PNG, properties: properties];
        if data.is_null() {
            return Err("the picture didn't become a PNG".to_owned());
        }
        let bytes: *const u8 = msg_send![data, bytes];
        let length: usize = msg_send![data, length];
        Ok(std::slice::from_raw_parts(bytes, length).to_vec())
    }
}

#[cfg(not(target_os = "macos"))]
async fn snapshot(_window: &WebviewWindow, _path: &str) -> Result<(), String> {
    Err("pictures are only taken on macOS".to_owned())
}
