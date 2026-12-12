//! Printing a message, which also covers saving it as PDF through the
//! system's print dialog.
//!
//! The reading frame cannot be printed because it is sandboxed, and printing
//! the app's window would print the app. Instead, the message is laid out
//! again as a separate page (headers, then body) in its own window, and that
//! window is printed. The page is served from the `yoji-print` scheme with a
//! Content-Security-Policy that sandboxes it: an opaque origin, nothing loaded
//! from anywhere, and no scripts of its own. The window belongs to no
//! capability, so it has no commands either.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use tauri::http::{Request, Response, StatusCode, header};
use tauri::webview::{NewWindowResponse, PageLoadEvent};
use tauri::{AppHandle, Manager, State, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use yoji_render::Rendered;
use yoji_store::{Addr, MessageDetail, MessageId};

use crate::lang::{en, pick};
use crate::state::App;

type R<T> = Result<T, String>;

pub const SCHEME: &str = "yoji-print";

/// Pages being shown, keyed by the name in their URL.
#[derive(Default)]
pub struct Sheets {
    pages: Mutex<HashMap<String, String>>,
    next: AtomicU64,
}

/// Sandbox directive for the print page. On Windows, Wry prints by running
/// `window.print()`, which a sandbox without scripts and modals would refuse.
/// `script-src 'none'` still blocks all of the page's own scripts. On other
/// platforms the system prints the view, and the page needs nothing.
const SANDBOX: &str = if cfg!(windows) { "sandbox allow-scripts allow-modals" } else { "sandbox" };

/// Serves the print window's single request.
pub fn serve(sheets: &Sheets, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
    let name = request.uri().path().trim_start_matches('/');
    let page = sheets.pages.lock().unwrap_or_else(|e| e.into_inner()).get(name).cloned();
    let (status, body) = match page {
        Some(page) => (StatusCode::OK, page),
        None => (StatusCode::NOT_FOUND, String::new()),
    };
    let csp = format!(
        "{SANDBOX}; default-src 'none'; script-src 'none'; img-src data:; font-src data:; style-src 'unsafe-inline'; \
         form-action 'none'; base-uri 'none'"
    );
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(header::CONTENT_SECURITY_POLICY, csp)
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::REFERRER_POLICY, "no-referrer")
        .body(body.into_bytes())
        .unwrap_or_else(|_| Response::new(Vec::new()))
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn people(list: &[Addr]) -> String {
    list.iter()
        .map(|a| match a.name.as_deref().filter(|n| !n.trim().is_empty()) {
            Some(n) => format!("{} &lt;{}&gt;", esc(n), esc(&a.addr)),
            None => esc(&a.addr),
        })
        .collect::<Vec<_>>()
        .join(pick("、", ", "))
}

const STYLE: &str = "
@page { margin: 16mm 14mm; }
html { color-scheme: light; }
body { margin: 0 auto; padding: 24px 28px 48px; max-width: 800px; background: #fff; color: #1c1b1a;
  font: 14px/1.6 'Segoe UI', 'Microsoft YaHei UI', 'PingFang SC', system-ui, sans-serif; overflow-wrap: break-word; }
.yoji-note { margin: 0 0 18px; padding: 6px 10px; border-radius: 6px; background: #f1f0ee; color: #75716c; font-size: 12px; }
.yoji-head { margin: 0 0 18px; padding: 0 0 14px; border-bottom: 1px solid #c9c6c1; }
.yoji-head h1 { margin: 0 0 10px; font-size: 19px; line-height: 1.35; }
.yoji-head table { border-collapse: collapse; font-size: 13px; }
.yoji-head th { padding: 1px 12px 1px 0; font-weight: 400; color: #75716c; text-align: left; vertical-align: top; white-space: nowrap; }
.yoji-head td { padding: 1px 0; }
.yoji-body img { max-width: 100%; height: auto; }
.yoji-body table { max-width: 100%; }
.yoji-body pre, .yoji-text { white-space: pre-wrap; }
.yoji-quote { color: #75716c; }
a { color: #2f6fe4; }
@media print {
  body { padding: 0; max-width: none; }
  .yoji-note { display: none; }
}
";

/// Returns the message as a page to print: its headers, attachment names and
/// body. `image` returns an already downloaded remote image as a `data:` URL.
/// Other remote images are left out, as they are in the reader.
pub fn sheet(
    detail: &MessageDetail,
    rendered: &Rendered,
    tz_offset: i32,
    image: impl Fn(&str) -> Option<String>,
) -> String {
    let subject = detail
        .subject
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(pick("（没有标题）", "(no subject)"));
    let mut rows = String::new();
    let mut row = |label: &str, value: String| {
        if !value.is_empty() {
            rows.push_str(&format!("<tr><th>{label}</th><td>{value}</td></tr>"));
        }
    };
    let from = Addr { name: detail.from_name.clone(), addr: detail.from_addr.clone().unwrap_or_default() };
    row(pick("发件人", "From"), people(std::slice::from_ref(&from)));
    row(pick("收件人", "To"), people(&detail.to));
    row(pick("抄送", "Cc"), people(&detail.cc));
    let date =
        |d| if en() { yoji_compose::english_date(d, tz_offset) } else { yoji_compose::chinese_date(d, tz_offset) };
    row(pick("时间", "Date"), detail.date.map(date).unwrap_or_default());
    let files: Vec<String> = rendered
        .attachments
        .iter()
        .filter(|a| !a.inline || rendered.from_text)
        .map(|a| esc(a.name.as_deref().unwrap_or(pick("（没有名字）", "(no name)"))))
        .collect();
    row(pick("附件", "Attachments"), files.join(pick("、", ", ")));
    // Highest number first, since "yoji-img:1" is a prefix of "yoji-img:12".
    let mut body = rendered.html.clone();
    for (n, url) in rendered.remote.iter().enumerate().rev() {
        let data = image(url).unwrap_or_default();
        body = body.replace(&format!("\"yoji-img:{n}\""), &format!("\"{}\"", esc(&data)));
    }
    let class = if rendered.from_text { "yoji-body yoji-text" } else { "yoji-body" };
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{title}</title><style>{STYLE}</style></head><body>\
         <p class=\"yoji-note\">{note}</p>\
         <div class=\"yoji-head\"><h1>{title}</h1><table>{rows}</table></div>\
         <div class=\"{class}\">{body}</div></body></html>",
        title = esc(subject),
        note = pick(
            "打印预览：打印对话框里可以选打印机，也可以存成 PDF。用完关掉这个窗口。",
            "Print preview: choose a printer in the print dialog, or save as PDF. Close this window when done."
        ),
    )
}

/// Opens the message in its own window and prints that window.
#[tauri::command]
pub async fn print_message(
    handle: AppHandle,
    app: State<'_, App>,
    images: State<'_, crate::images::Images>,
    sheets: State<'_, Sheets>,
    message: MessageId,
    prefer_text: bool,
    tz_offset: i32,
) -> R<()> {
    let detail = crate::files::detail(&app, message)?;
    let raw = crate::files::raw_here(&app, message)?.ok_or("这封邮件的正文还没取下来")?;
    let raw = crate::crypto::shown(&app, raw);
    let charset = detail.charset_override.clone();
    let fetcher = images.fetcher();
    let detail_for = detail.clone();
    let page = tauri::async_runtime::spawn_blocking(move || {
        let rendered = yoji_render::render(&raw, yoji_render::Options { prefer_text, charset: charset.as_deref() });
        sheet(&detail_for, &rendered, tz_offset, |url| fetcher.as_ref()?.cached(url))
    })
    .await
    .map_err(|e| e.to_string())?;

    let n = sheets.next.fetch_add(1, Ordering::Relaxed) + 1;
    let label = format!("print-{n}");
    sheets.pages.lock().unwrap_or_else(|e| e.into_inner()).insert(label.clone(), page);
    let address = if cfg!(any(windows, target_os = "android")) {
        format!("http://{SCHEME}.localhost/{label}")
    } else {
        format!("{SCHEME}://localhost/{label}")
    };
    let url = url::Url::parse(&address).map_err(|e| e.to_string())?;
    let here = url.clone();
    let title = detail.subject.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(pick("邮件", "Message"));
    let window = WebviewWindowBuilder::new(&handle, &label, WebviewUrl::CustomProtocol(url))
        .title(format!("{}{title}", pick("打印：", "Print: ")))
        .inner_size(860.0, 900.0)
        .min_inner_size(480.0, 360.0)
        // Links in the message do not navigate this window.
        .on_navigation(move |to| *to == here)
        .on_new_window(|_url, _features| NewWindowResponse::Deny)
        .on_page_load(|window, payload| {
            if payload.event() == PageLoadEvent::Finished
                && let Err(e) = window.print()
            {
                eprintln!("print: {e}");
            }
        })
        .build()
        .map_err(|e| format!("没能打开打印窗口：{e}"))?;
    let (handle, gone) = (handle.clone(), label);
    window.on_window_event(move |event| {
        if matches!(event, WindowEvent::Destroyed) {
            handle.state::<Sheets>().pages.lock().unwrap_or_else(|e| e.into_inner()).remove(&gone);
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use yoji_render::Attachment;
    use yoji_store::Flags;

    fn detail() -> MessageDetail {
        MessageDetail {
            message_id: 1,
            account_id: 1,
            thread_id: 1,
            msgid: None,
            date: Some(1_792_300_000),
            from_name: Some("张 <伟>".into()),
            from_addr: Some("zw@example.com".into()),
            to: vec![Addr { name: None, addr: "me@163.com".into() }],
            cc: vec![],
            subject: Some("报价 <script>".into()),
            has_attachments: true,
            body_state: 2,
            charset_override: None,
            locations: vec![(1, 1, Flags::NONE)],
        }
    }

    #[test]
    fn sheet_has_headers_files_and_cached_images() {
        let mut html = String::from("<p>正文</p>");
        for n in 0..12 {
            html.push_str(&format!("<img src=\"yoji-img:{n}\">"));
        }
        let rendered = Rendered {
            html,
            from_text: false,
            remote: (0..12).map(|n| format!("https://example.com/{n}.png")).collect(),
            trackers: 0,
            attachments: vec![
                Attachment {
                    index: 0,
                    name: Some("合同.pdf".into()),
                    content_type: "application/pdf".into(),
                    size: 9,
                    inline: false,
                },
                Attachment {
                    index: 1,
                    name: Some("logo.png".into()),
                    content_type: "image/png".into(),
                    size: 9,
                    inline: true,
                },
            ],
        };
        let page = sheet(&detail(), &rendered, 480, |url| {
            url.ends_with("/1.png").then(|| "data:image/png;base64,AA==".into())
        });
        assert!(page.contains("<h1>报价 &lt;script&gt;</h1>"), "{page}");
        assert!(page.contains("<th>发件人</th><td>张 &lt;伟&gt; &lt;zw@example.com&gt;</td>"));
        assert!(page.contains("<th>收件人</th><td>me@163.com</td>"));
        assert!(!page.contains("抄送"), "no line for what the message has none of");
        assert!(page.contains("<th>附件</th><td>合同.pdf</td>"), "images shown in place are not listed");
        assert!(page.contains("年") && page.contains("<th>时间</th>"));
        assert_eq!(page.matches("data:image/png;base64,AA==").count(), 1, "image 1, not 10 and 11");
        assert!(!page.contains("yoji-img:"), "what is not here leaves no placeholder");
        assert!(page.contains("<p>正文</p>"));
    }

    #[test]
    fn serves_sandboxed_page() {
        let sheets = Sheets::default();
        sheets.pages.lock().unwrap().insert("print-1".into(), "<p>hi</p>".into());
        let get = |path: &str| serve(&sheets, &Request::builder().uri(path).body(Vec::new()).unwrap());
        let found = get("yoji-print://localhost/print-1");
        assert_eq!(found.status(), StatusCode::OK);
        assert_eq!(found.body(), b"<p>hi</p>");
        let csp = found.headers()[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
        assert!(csp.starts_with("sandbox") && csp.contains("default-src 'none'") && csp.contains("script-src 'none'"));
        assert_eq!(get("yoji-print://localhost/print-2").status(), StatusCode::NOT_FOUND);
    }
}
