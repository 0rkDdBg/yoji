//! A message in its own window. The window shows the app's page with only
//! that message's reader, for as long as the window is open.

use tauri::{Manager, State, WebviewUrl, WebviewWindowBuilder, webview::NewWindowResponse};
use yoji_store::{ListRow, LocationId};

use crate::lang::pick;
use crate::state::App;

type R<T> = Result<T, String>;

/// Label prefix of message windows: `message-<location>`.
pub const PREFIX: &str = "message-";

/// Opens the message at `location` in its own window, or brings its existing
/// window to the front. The command is async because building a window in a
/// command on the main thread deadlocks on Windows.
#[tauri::command]
pub async fn open_window(handle: tauri::AppHandle, location: LocationId) -> R<()> {
    let label = format!("{PREFIX}{location}");
    if let Some(w) = handle.get_webview_window(&label) {
        let _ = w.unminimize();
        let _ = w.set_focus();
        return Ok(());
    }
    build(&handle, location)
}

/// Builds the window for the message at `location`, or for an opened file
/// (`location` < 0, see `crate::files`).
pub fn build(handle: &tauri::AppHandle, location: LocationId) -> R<()> {
    let app = handle.state::<App>();
    let row = row_of(&app, location)?.ok_or("这封邮件已经不在这里了")?;
    let title = row
        .subject
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(pick("（没有标题）", "(no subject)"))
        .to_owned();
    WebviewWindowBuilder::new(handle, format!("{PREFIX}{location}"), WebviewUrl::default())
        .title(title)
        .inner_size(920.0, 780.0)
        .min_inner_size(480.0, 360.0)
        .initialization_script(format!("window.__YOJI_SOLO = {{ location: {location} }};"))
        .on_navigation(crate::is_app_url)
        .on_new_window(|_url, _features| NewWindowResponse::Deny)
        .build()
        .map_err(|e| format!("开不了新窗口：{e}"))?;
    Ok(())
}

fn row_of(app: &App, location: LocationId) -> R<Option<ListRow>> {
    if location < 0 {
        return Ok(crate::files::row(app, location));
    }
    app.store(|s| s.list_row(location))
}

/// Returns the current list row of the message a window shows.
#[tauri::command]
pub async fn list_row(app: State<'_, App>, location: LocationId) -> R<Option<ListRow>> {
    row_of(&app, location)
}

/// Releases the file a message window showed once the window has closed.
pub fn closed(window: &tauri::Window) {
    let id = window.label().strip_prefix(PREFIX).and_then(|l| l.parse::<i64>().ok());
    if let (Some(id), Some(app)) = (id.filter(|&id| id < 0), window.try_state::<App>()) {
        app.files.forget(id);
    }
}

/// Closes the calling message window.
#[tauri::command]
pub fn close_window(window: tauri::WebviewWindow) {
    if window.label().starts_with(PREFIX) {
        let _ = window.close();
    }
}

/// Closes all message windows once the main window has closed for good, so
/// that yoji does not keep running without it.
pub fn close_all(app: &tauri::AppHandle) {
    for (label, w) in app.webview_windows() {
        if label.starts_with(PREFIX) {
            let _ = w.close();
        }
    }
}
