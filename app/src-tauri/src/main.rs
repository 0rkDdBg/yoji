//! yoji desktop shell: the window, the commands the UI calls, and the
//! bridge from the sync engine to the UI.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod attachments;
mod autoconfig;
mod background;
mod commands;
mod compose;
mod contacts;
mod crypto;
mod ctl;
mod dav;
mod default_app;
#[cfg(feature = "e2e")]
mod e2e;
mod files;
mod filters;
mod images;
mod keymap;
mod lang;
mod notify;
mod oauth;
mod prefs;
mod print;
mod providers;
mod resend;
mod rules;
mod solo;
mod state;
mod templates;
mod trust;
mod update;
mod vault;
mod view;
mod watch;
mod web;

use tauri::{Emitter, Manager, WebviewUrl, WebviewWindowBuilder, webview::NewWindowResponse};
use tauri_plugin_dialog::DialogExt;
use yoji_ctl::{config, secrets};

/// Returns the `mailto:` or `yoji://` link among the startup arguments, which
/// is how Windows and Linux pass them. A click on a Windows notification
/// arrives this way too.
pub(crate) fn open_arg(args: &[String]) -> Option<String> {
    let link = |a: &&String| {
        ["mailto:", "yoji://"].iter().any(|s| a.get(..s.len()).is_some_and(|p| p.eq_ignore_ascii_case(s)))
    };
    args.iter().skip(1).find(link).cloned()
}

/// Links yoji was asked to open. A link is held until the page asks for it at
/// startup, and sent to the page directly after that.
#[derive(Default)]
pub(crate) struct Opens(std::sync::Mutex<(bool, Option<String>)>);

impl Opens {
    fn open(app: &tauri::AppHandle, target: String) {
        let opens = app.state::<Opens>();
        let mut o = opens.0.lock().unwrap_or_else(|e| e.into_inner());
        if o.0 {
            drop(o);
            let _ = app.emit("yoji://open", target);
        } else {
            o.1 = Some(target);
        }
    }

    /// Marks the page as listening and returns the link that arrived before.
    pub(crate) fn listening(&self) -> Option<String> {
        let mut o = self.0.lock().unwrap_or_else(|e| e.into_inner());
        o.0 = true;
        o.1.take()
    }
}

/// Returns whether `url` is one of yoji's own pages: the bundled frontend
/// (tauri://localhost on macOS, http://tauri.localhost on Windows), the dev
/// server, srcdoc frames, and the frame that previews PDF attachments.
pub(crate) fn is_app_url(url: &tauri::Url) -> bool {
    match url.scheme() {
        "tauri" | "about" | attachments::SCHEME => true,
        "http" | "https" => {
            matches!(url.host_str(), Some("tauri.localhost" | "yoji-preview.localhost"))
                || (cfg!(debug_assertions) && url.host_str() == Some("localhost") && url.port() == Some(18765))
        }
        _ => false,
    }
}

/// Opens the .eml files yoji was asked to open, each in its own window.
/// Errors are shown in the main window.
fn open_files(app: &tauri::AppHandle, paths: Vec<std::path::PathBuf>) {
    for path in paths {
        if let Err(e) = files::open_path(app, &path) {
            background::show(app);
            let _ = app.emit("yoji://notice", e);
        }
    }
}

/// Reports that the local data cannot be opened, and exits once the user
/// closes the message. Nothing can be shown without the data.
fn fail(app: &tauri::App, message: String) {
    let handle = app.handle().clone();
    app.dialog()
        .message(message)
        .title("yoji 打不开本地数据")
        .kind(tauri_plugin_dialog::MessageDialogKind::Error)
        .show(move |_| handle.exit(1));
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            // A diagnostic run from a shell. The window stays as it is.
            if args.iter().any(|a| a == "--probe-noop") {
                state::App::probe_noop(app);
                return;
            }
            background::show(app);
            if let Some(target) = open_arg(&args) {
                Opens::open(app, target);
            }
            open_files(app, files::args(&args));
        }))
        .manage(Opens::default())
        .register_uri_scheme_protocol(print::SCHEME, |ctx, request| {
            print::serve(ctx.app_handle().state::<print::Sheets>().inner(), &request)
        })
        .register_asynchronous_uri_scheme_protocol(attachments::SCHEME, |ctx, request, responder| {
            let handle = ctx.app_handle().clone();
            std::thread::spawn(move || {
                let response = match handle.try_state::<state::App>() {
                    Some(app) => attachments::serve(&app, &request),
                    None => tauri::http::Response::builder().status(503).body(Vec::new()).unwrap_or_default(),
                };
                responder.respond(response);
            });
        })
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .on_window_event(|window, event| match event {
            // Closing only hides the window, unless view.toml says to quit.
            tauri::WindowEvent::CloseRequested { api, .. } => {
                if background::closing(window) {
                    api.prevent_close();
                } else if window.label() == "main" {
                    solo::close_all(window.app_handle());
                }
            }
            tauri::WindowEvent::Destroyed => solo::closed(window),
            tauri::WindowEvent::Focused(focused) => {
                if let Some(app) = window.try_state::<state::App>() {
                    app.focus(*focused);
                    if *focused {
                        state::App::badge(window.app_handle());
                    }
                }
            }
            // Files dropped on the window. The composer attaches them, or
            // inserts images dropped on the text at that point. The position
            // is in CSS pixels, as the page measures. Every window receives
            // the event, and the one they were dropped on handles it.
            tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, position }) => {
                let paths: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
                let at = position.to_logical::<f64>(window.scale_factor().unwrap_or(1.0));
                let _ = window.emit(
                    "yoji://drop",
                    serde_json::json!({ "paths": paths, "x": at.x, "y": at.y, "window": window.label() }),
                );
            }
            _ => {}
        })
        .setup(|app| {
            let paths = app.path();
            let data_dir = paths.app_local_data_dir()?;
            let config_dir = paths.app_config_dir()?;
            std::fs::create_dir_all(&config_dir)?;
            std::fs::create_dir_all(&data_dir)?;
            // yoji-cli uses the store while the app is not running, and
            // releases it within a couple of minutes.
            let patience = std::time::Duration::from_secs(150);
            let lock = match yoji_ctl::lock::InstanceLock::acquire(&data_dir, patience) {
                Ok(Some(lock)) => lock,
                Ok(None) => {
                    let e = lang::pick(
                        "yoji-cli 正在用 yoji 的数据，等了两分半还没用完。等它结束再打开 yoji。",
                        "yoji-cli has been using yoji's data for over two minutes. Open yoji again once it is done.",
                    );
                    fail(app, e.to_owned());
                    return Ok(());
                }
                Err(e) => {
                    fail(app, e.to_string());
                    return Ok(());
                }
            };
            app.manage(lock);
            attachments::clear_opened(&data_dir);
            if let Err(e) = secrets::init() {
                eprintln!("credential store: {e}");
            }
            notify::init(app.handle());
            let store = match vault::open(&data_dir) {
                Ok(store) => store,
                Err(e) => {
                    fail(app, e);
                    return Ok(());
                }
            };
            let images = images::Images::new(&data_dir);
            let state = state::App::new(app.handle(), store, data_dir.clone(), config_dir.clone())?;
            crypto::init(&state);
            yoji_sync::spawn_indexer(state.db.clone());
            app.manage(state);
            app.manage(images);
            app.manage(print::Sheets::default());
            compose::spawn_scheduler(app.handle().clone());
            ctl::serve(app.handle().clone(), data_dir.clone());
            dav::spawn(app.handle().clone());
            update::spawn(app.handle().clone());
            vault::resume(app.handle(), &data_dir);
            #[cfg(feature = "e2e")]
            e2e::spawn(app.handle());
            keymap::watch(app.handle().clone(), config_dir.clone());
            view::watch(app.handle().clone(), config_dir.clone());
            let handle = app.handle().clone();
            watch::file(rules::path(&config_dir), move || {
                let loaded = handle.state::<state::App>().reload_rules();
                let _ = handle.emit("yoji://rules", loaded);
            });
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                if let Err(e) = handle.state::<state::App>().start_all() {
                    eprintln!("starting accounts: {e}");
                }
            });
            WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
                .title("yoji")
                .inner_size(1280.0, 820.0)
                .min_inner_size(720.0, 480.0)
                .visible(!background::started_hidden(&data_dir))
                // Links never navigate the app. The frame reports clicks and
                // open_link decides what to do.
                .on_navigation(is_app_url)
                .on_new_window(|_url, _features| NewWindowResponse::Deny)
                .build()?;
            if let Err(e) = background::tray(app.handle()) {
                eprintln!("tray icon: {e}");
            }
            open_files(app.handle(), files::args(&std::env::args().collect::<Vec<_>>()));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::accounts,
            commands::provider,
            commands::autoconfig,
            commands::add_account,
            commands::remove_account,
            commands::unified_counts,
            commands::set_password,
            commands::oauth_clients,
            commands::set_oauth_client,
            commands::add_oauth_account,
            commands::sign_in_again,
            commands::cancel_sign_in,
            commands::mailboxes,
            commands::list,
            commands::list_threads,
            solo::open_window,
            solo::list_row,
            solo::close_window,
            trust::allow_images,
            trust::image_senders,
            vault::encryption,
            vault::set_encryption,
            crypto::crypto_keys,
            crypto::import_keys,
            crypto::generate_key,
            crypto::export_key,
            crypto::delete_key,
            crypto::crypto_readiness,
            files::open_eml,
            files::export_messages,
            files::export_mailbox,
            files::import_messages,
            commands::search,
            commands::search_server,
            commands::pinyin_match,
            commands::message,
            commands::copy_message,
            commands::clipboard_text,
            commands::set_clipboard_text,
            commands::set_charset,
            commands::thread,
            commands::act,
            commands::undo,
            commands::mark_all_read,
            print::print_message,
            attachments::save_attachments,
            attachments::preview_attachment,
            attachments::drag_attachment,
            compose::forward_attached,
            resend::redirect_message,
            resend::answer_receipt,
            commands::unsubscribe,
            compose::answer_invite,
            compose::open_invite,
            commands::folder,
            commands::sync_now,
            commands::open_link,
            commands::keymap,
            commands::rules,
            commands::run_filters,
            commands::view,
            commands::test_card,
            commands::startup_open,
            commands::find_message,
            commands::default_mail_app,
            commands::set_default_mail_app,
            commands::ui_note,
            commands::autostart,
            commands::set_autostart,
            commands::quit,
            images::image_proxy,
            images::set_image_proxy,
            images::fetch_images,
            compose::compose,
            compose::open_draft,
            compose::set_draft_from,
            compose::senders,
            compose::draft,
            compose::save_draft,
            compose::discard_draft,
            compose::composer_closed,
            compose::send_draft,
            compose::unsend,
            compose::send_test,
            compose::outbox,
            compose::attach_files,
            compose::attach_paths,
            compose::pick_images,
            compose::image_paths,
            compose::remove_attachment,
            compose::contacts,
            contacts::address_book,
            contacts::contact_for,
            contacts::save_contact,
            contacts::delete_contacts,
            contacts::change_group,
            contacts::import_contacts,
            contacts::export_contacts,
            dav::dav_servers,
            dav::dav_known,
            dav::add_dav,
            dav::remove_dav,
            dav::main_book,
            dav::sync_dav,
            dav::calendar_invite,
            update::update_status,
            update::check_update,
            update::install_update,
            update::restart_app,
            lang::set_lang,
            prefs::set_view,
            prefs::set_rules,
            prefs::open_config,
            compose::save_attachment,
            compose::open_attachment,
            compose::account_settings,
            compose::set_account_settings,
            compose::html_to_text,
            templates::templates,
            templates::save_template,
            templates::delete_template,
        ])
        .build(tauri::generate_context!())
        .expect("error while running yoji")
        .run(|_app, _event| {
            // A click on the Dock icon while the window is hidden.
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { has_visible_windows: false, .. } = _event {
                background::show(_app);
            }
            // A mailto: or yoji:// link clicked in another app. macOS passes
            // it this way rather than on the command line.
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Opened { urls } = &_event {
                for url in urls.iter().filter(|u| matches!(u.scheme(), "mailto" | "yoji")) {
                    background::show(_app);
                    Opens::open(_app, url.to_string());
                }
                // An .eml file opened with yoji in the Finder.
                open_files(_app, urls.iter().filter_map(|u| u.to_file_path().ok()).collect());
            }
        });
}
