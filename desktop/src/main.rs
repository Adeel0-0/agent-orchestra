//! A prototype of the desktop window (`docs/UI-FEATURES.md`, D1): the same server and page
//! as `orchestra ui`, in a window with a tray icon and the system's folder dialog.
//!
//! The dialog plugin replaces the page's `confirm` and `alert` with ones that need such
//! access and don't work here, so the page must not use them.
//!
//! The page gets no access to Tauri: there are no commands and no capabilities, so it can
//! do what it can do in a browser and nothing more.

mod address;

use std::env::VarError;
use std::error::Error;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use orchestra::app::Web;
use orchestra::app::launcher::{LaunchConfig, open_browser, start_runtime};
use orchestra::app::server::Running;
use orchestra::cli::launch::dependencies;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::webview::{NewWindowResponse, PageLoadEvent};
use tauri::{
    AppHandle, Manager as _, RunEvent, Url, WebviewUrl, WebviewWindowBuilder, WindowEvent,
};
use tauri_plugin_dialog::{DialogExt as _, MessageDialogKind};

const WINDOW: &str = "main";

/// The server, until the program ends.
struct Server(Mutex<Option<Running>>);

fn main() {
    // First, before any thread or child, as in `orchestra`.
    if let Err(err) = orchestra_platform::process::stop_inheriting_std_handles() {
        eprintln!("orchestra-desktop: programs it starts may hold its output open: {err}");
    }
    let app = tauri::Builder::default()
        // First, so a second start only shows the window that is already there.
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show(app)))
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            if let Err(err) = open(app.handle()) {
                // Most often: `orchestra ui` runs already and has the data folder.
                app.dialog()
                    .message(format!("Orchestra could not start.\n\n{err}"))
                    .kind(MessageDialogKind::Error)
                    .title("Orchestra")
                    .show({
                        let app = app.handle().clone();
                        move |_| app.exit(2)
                    });
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            // Agents go on working; Quit in the tray ends them.
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .build(tauri::generate_context!());
    match app {
        Ok(app) => app.run(|app, event| {
            if matches!(event, RunEvent::Exit) {
                stop(app);
            }
        }),
        Err(err) => eprintln!("orchestra-desktop: {err}"),
    }
}

/// Starts the server and opens the window and the tray icon.
fn open(app: &AppHandle) -> Result<(), Box<dyn Error>> {
    // For trying it out beside a normal Orchestra, which locks its own data folder. A name
    // that can't be used is an error: the normal folder would be a surprise.
    let data_dir = match std::env::var("ORCHESTRA_DESKTOP_DATA") {
        Err(VarError::NotPresent) => String::new(),
        given => given?,
    };
    let dialogs = app.clone();
    let running = start_runtime(LaunchConfig {
        folder_picker: Some(Arc::new(move || {
            let picked = dialogs.dialog().file().blocking_pick_folder();
            Ok(match picked {
                Some(folder) => folder
                    .into_path()?
                    .into_os_string()
                    .into_string()
                    .map_err(|_| "The folder's name is not valid Unicode")?,
                None => String::new(),
            })
        })),
        ..dependencies(&data_dir, Some(Web::embedded()))
    })?;
    let origin = running.origin();
    let first = Url::parse(&address::fresh(&running.bootstrap_url()?, 0))?;
    app.manage(Server(Mutex::new(Some(running))));

    let own = origin.clone();
    let reloads = AtomicU64::new(0);
    WebviewWindowBuilder::new(app, WINDOW, WebviewUrl::External(first))
        .title("Orchestra")
        .inner_size(1360.0, 860.0)
        .min_inner_size(720.0, 520.0)
        .center()
        .zoom_hotkeys_enabled(true)
        .on_navigation(move |url| address::is_own(url, &own))
        // Tauri's own handler would keep dropped images from the page.
        .disable_drag_drop_handler()
        // The page offers no downloads, and links in replies are a model's.
        .on_download(|_, _| false)
        .on_new_window(|url, _| {
            if address::is_web(&url) {
                let _ = open_browser(url.as_str());
            }
            NewWindowResponse::Deny
        })
        .on_page_load(move |window, page| {
            if matches!(page.event(), PageLoadEvent::Started)
                && address::is_own(page.url(), &origin)
                && address::needs_code(page.url())
            {
                let count = reloads.fetch_add(1, Ordering::Relaxed) + 1;
                if let Some(url) = next_address(window.app_handle(), count) {
                    let _ = window.navigate(url);
                }
            }
        })
        .build()?;
    tray(app)?;
    Ok(())
}

fn next_address(app: &AppHandle, count: u64) -> Option<Url> {
    let server = app.try_state::<Server>()?;
    let running = server.0.lock().unwrap_or_else(PoisonError::into_inner);
    let bootstrap = running.as_ref()?.bootstrap_url().ok()?;
    Url::parse(&address::fresh(&bootstrap, count)).ok()
}

fn tray(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open Orchestra", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit and stop agents", true, None::<&str>)?;
    let mut tray = TrayIconBuilder::new()
        .tooltip("Orchestra")
        .menu(&Menu::with_items(app, &[&open, &quit])?)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" => show(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(WINDOW) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Stops the server: running turns are cancelled and their programs ended first.
fn stop(app: &AppHandle) {
    let Some(server) = app.try_state::<Server>() else {
        return;
    };
    let running = server
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    if let Some(Err(err)) = running.map(Running::stop) {
        eprintln!("orchestra-desktop: {err}");
    }
}
