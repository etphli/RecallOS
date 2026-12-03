#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod browser_sign_in;
mod cache;
mod chat;
mod connection;
mod credentials;
mod edits;
mod export_import;
mod local_files;
mod pi_browser;
mod power;
mod t3_search;
mod transport;
mod watch_store;
mod watches;

#[cfg(test)]
mod test_hub;

use connection::{ConnectionInfo, Desktop, HubResponse};
use serde_json::Value;
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    webview::NewWindowResponse,
    AppHandle, Manager, State, WebviewUrl, WebviewWindowBuilder, WindowEvent,
};
use tauri_plugin_autostart::ManagerExt;
use transport::{Error, Result, Route};

#[tauri::command]
async fn connect_hub(
    desktop: State<'_, Desktop>,
    url: String,
    token: String,
) -> Result<ConnectionInfo> {
    desktop.connect(url, token).await
}

#[tauri::command]
async fn disconnect_hub(desktop: State<'_, Desktop>) -> Result<ConnectionInfo> {
    desktop.disconnect().await
}

#[tauri::command]
async fn connection_info(desktop: State<'_, Desktop>) -> Result<ConnectionInfo> {
    desktop.connection_info().await
}

#[tauri::command]
async fn hub_request(
    desktop: State<'_, Desktop>,
    method: String,
    path: String,
    body: Option<Value>,
) -> Result<HubResponse> {
    let route = Route::parse(&method, &path)?;
    desktop
        .hub()
        .await?
        .request(&desktop.client, &route, body)
        .await
}

#[tauri::command]
fn autostart_status(app: AppHandle) -> Result<bool> {
    app.autolaunch().is_enabled().map_err(|_| autostart_error())
}

#[tauri::command]
fn set_autostart(app: AppHandle, enabled: bool) -> Result<bool> {
    let launcher = app.autolaunch();
    let current = launcher.is_enabled().map_err(|_| autostart_error())?;
    if enabled != current {
        (if enabled {
            launcher.enable()
        } else {
            launcher.disable()
        })
        .map_err(|_| autostart_error())?;
    }
    launcher.is_enabled().map_err(|_| autostart_error())
}

#[tauri::command]
async fn open_source_url(url: String) -> Result<()> {
    let url = reqwest::Url::parse(&url)
        .ok()
        .filter(|url| {
            matches!(url.scheme(), "https" | "http")
                && url.has_host()
                && url.username().is_empty()
                && url.password().is_none()
        })
        .ok_or_else(|| Error::new("source_url", "This source does not have a web address."))?;
    open::that_detached(url.as_str())
        .map_err(|_| Error::new("source_url", "Could not open the source in your browser."))
}

#[tauri::command]
async fn open_pi_viewer(port: Option<std::num::NonZeroU16>) -> Result<()> {
    let port = port.map_or(16081, std::num::NonZeroU16::get);
    let url = format!("http://127.0.0.1:{port}/vnc.html");
    if !pi_browser::viewer_ready(&url).await {
        return Err(Error::new("pi_viewer_waiting", "Unlock the Pi vault in Terminal. Open the viewer when Terminal says the workspace is ready."));
    }
    open::that_detached(url).map_err(|_| {
        Error::new(
            "pi_viewer",
            "Could not open the Pi viewer in the system browser.",
        )
    })
}

fn autostart_error() -> Error {
    Error::new(
        "autostart",
        "Could not update or read the start-at-login setting.",
    )
}

fn show_main(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn background_launch() -> bool {
    std::env::args_os().any(|arg| arg == "--background")
}

fn desktop_context() -> tauri::Context<tauri::Wry> {
    tauri::generate_context!()
}

fn main() {
    let autostart = tauri_plugin_autostart::Builder::new().args(["--background"]);
    #[cfg(target_os = "macos")]
    let autostart = autostart.macos_launcher(tauri_plugin_autostart::MacosLauncher::LaunchAgent);

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            if !args.iter().any(|arg| arg == "--background") {
                show_main(app);
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(autostart.build())
        .manage(local_files::DialogGate::new(()))
        .manage(export_import::ImportGate::default())
        .manage(edits::Edits::default())
        .manage(chat::Streams::default())
        .invoke_handler(tauri::generate_handler![
            connect_hub,
            disconnect_hub,
            connection_info,
            hub_request,
            watches::start_file_watch,
            watches::sync_standard_folders,
            watches::list_file_watches,
            t3_search::search_t3_threads,
            t3_search::list_t3_projects,
            watches::stop_file_watch,
            watches::update_file_watch,
            watches::reveal_watched_file,
            autostart_status,
            set_autostart,
            edits::pick_edit_file,
            edits::preview_file_edit,
            edits::chat_auto_apply,
            edits::apply_file_edit,
            edits::undo_file_edit,
            export_import::import_provider_export,
            chat::get_chat_models,
            chat::stream_chat,
            chat::cancel_chat,
            open_pi_viewer,
            pi_browser::start_pi_browser,
            pi_browser::pi_browser_sign_ins,
            browser_sign_in::connect_google,
            browser_sign_in::google_client_setup,
            browser_sign_in::connect_notion,
            open_source_url,
        ])
        .setup(|app| {
            let data_dir = app.path().app_local_data_dir()?;
            std::fs::create_dir_all(&data_dir)?;
            app.manage(Desktop::new(
                transport::client()?,
                app.config().identifier.clone(),
                data_dir,
            ));
            tauri::async_runtime::spawn(watches::restore(app.handle().clone()));
            let dev_url = app
                .config()
                .build
                .dev_url
                .clone()
                .filter(|_| tauri::is_dev());
            WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("RecallOS")
                .inner_size(1360.0, 900.0)
                .min_inner_size(820.0, 600.0)
                .visible(!background_launch())
                .disable_drag_drop_handler()
                .on_navigation(move |url| {
                    if let Some(dev) = &dev_url {
                        return url.origin() == dev.origin();
                    }
                    let expected = if cfg!(windows) {
                        ("http", "tauri.localhost")
                    } else {
                        ("tauri", "localhost")
                    };
                    (url.scheme(), url.host_str()) == (expected.0, Some(expected.1))
                        && url.port().is_none()
                })
                .on_new_window(|_, _| NewWindowResponse::Deny)
                .build()?;

            let show = MenuItem::with_id(app, "show", "Show RecallOS", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit RecallOS", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show, &quit])?;
            let mut tray = TrayIconBuilder::with_id("recallos")
                .tooltip("RecallOS")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "show" => show_main(app),
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if matches!(
                        event,
                        TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        }
                    ) {
                        show_main(tray.app_handle());
                    }
                });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(app)?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .build(desktop_context())
        .expect("could not start RecallOS")
        .run(|_app, _event| {
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = _event {
                show_main(_app);
            }
        });
}

#[test]
fn bundled_main_webview_can_run_local_connector_commands() {
    use tauri::ipc::Origin;

    let mut context = desktop_context();
    let acl = context.runtime_authority_mut();
    for command in [
        "sync_standard_folders",
        "start_file_watch",
        "update_file_watch",
        "reveal_watched_file",
        "chat_auto_apply",
        "search_t3_threads",
        "list_t3_projects",
        "import_provider_export",
        "start_pi_browser",
        "pi_browser_sign_ins",
        "connect_google",
        "google_client_setup",
        "connect_notion",
    ] {
        assert!(
            acl.resolve_access(command, "main", "main", &Origin::Local)
                .is_some(),
            "missing main webview permission for {command}"
        );
        assert!(acl
            .resolve_access(command, "other", "other", &Origin::Local)
            .is_none());
        let remote = Origin::Remote {
            url: "https://example.org/".parse().unwrap(),
        };
        assert!(acl
            .resolve_access(command, "main", "main", &remote)
            .is_none());
    }
}
