#![deny(unused_must_use)]
#![feature(nonpoison_mutex)]
#![feature(sync_nonpoison)]
#![deny(clippy::all)]

use std::{
    env,
    fs::File,
    io::Write,
    panic::PanicHookInfo,
    path::Path,
    str::FromStr,
    sync::{
        atomic::{AtomicBool, Ordering},
        nonpoison::Mutex,
    },
    time::SystemTime,
};

use ::client::{
    app_state::{AppState, UmuState},
    app_status::AppStatus,
    autostart::sync_autostart_on_startup,
    compat::UMU_LAUNCHER_EXECUTABLE,
};
use ::download_manager::DownloadManagerWrapper;
use ::games::scan::scan_install_dirs;
use ::process::ProcessManagerWrapper;
use ::remote::{
    auth::{self, HandshakeRequestBody, HandshakeResponse, generate_authorization_header},
    cache::clear_cached_object,
    error::RemoteAccessError,
    fetch_object::fetch_object_wrapper,
    requests::REQUEST_TIMEOUT,
    server_proto::handle_server_proto_wrapper,
    utils::{DROP_APP_HANDLE, DROP_CLIENT_ASYNC},
};
use database::{
    DB, GameDownloadStatus, borrow_db_checked, borrow_db_mut_checked, db::DATA_ROOT_DIR,
    models::data::InstalledGameType,
};
use log::{LevelFilter, debug, info, warn};
use log4rs::{
    Config,
    append::{console::ConsoleAppender, file::FileAppender},
    config::{Appender, Root},
    encode::pattern::PatternEncoder,
};
use tauri::{
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, RunEvent, WebviewBuilder, WebviewUrl,
    WindowBuilder, WindowEvent,
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::TrayIconBuilder,
};
use tauri_plugin_deep_link::DeepLinkExt;
use tauri_plugin_dialog::DialogExt;
use url::Url;
use utils::app_emit;

mod client;
mod client_logs;
#[cfg(target_os = "linux")]
mod client_update;
#[cfg(not(target_os = "linux"))]
#[path = "client_update_stub.rs"]
mod client_update;
mod collections;
mod download_manager;
mod downloads;
mod games;
mod luna;
mod playtime;
mod process;
mod remote;
mod scheduler;
mod settings;
mod updates;
#[cfg(target_os = "linux")]
mod webkit_env;

use client::*;
use download_manager::*;
use downloads::*;
use games::*;
use process::*;
use remote::*;
use settings::*;

use crate::scheduler::scheduler_task;

async fn setup(handle: AppHandle) -> AppState {
    client_logs::keep_previous_log();
    let logfile = FileAppender::builder()
        .encoder(Box::new(PatternEncoder::new(
            "{d} | {l} | {f}:{L} - {m}{n}",
        )))
        .append(false)
        .build(DATA_ROOT_DIR.join(client_logs::DROP_LOG))
        .expect("Failed to setup logfile");

    let console = ConsoleAppender::builder()
        .encoder(Box::new(PatternEncoder::new(
            "{d} | {h({l})} | {f}:{L} - {m}{n}",
        )))
        .build();

    let log_level = env::var("RUST_LOG").unwrap_or(String::from("Info"));

    let config = Config::builder()
        .appenders(vec![
            Appender::builder().build("logfile", Box::new(logfile)),
            Appender::builder().build("console", Box::new(console)),
        ])
        .build(
            Root::builder()
                .appenders(vec!["logfile", "console"])
                .build(LevelFilter::from_str(&log_level).expect("Invalid log level")),
        )
        .expect("Failed to build config");

    log4rs::init_config(config).expect("Failed to initialise log4rs");

    #[cfg(target_os = "linux")]
    webkit_env::log_decision();

    ProcessManagerWrapper::init(handle.clone());
    DownloadManagerWrapper::init(handle.clone());
    client_logs::init(&handle);

    debug!("checking if database is set up");
    let is_set_up = DB.database_is_set_up();

    #[cfg(not(target_os = "linux"))]
    let umu_state = UmuState::NotNeeded;

    #[cfg(target_os = "linux")]
    let umu_state = match UMU_LAUNCHER_EXECUTABLE.is_some() {
        true => UmuState::Installed,
        false => UmuState::NotInstalled,
    };

    #[cfg(target_os = "linux")]
    if umu_state == UmuState::Installed {
        prefetch_winetricks_verbs();
    }

    scan_install_dirs();

    if !is_set_up {
        return AppState {
            status: AppStatus::NotConfigured,
            user: None,
            umu_state,
        };
    }

    debug!("database is set up");

    // Local only: the server is checked by `refresh_auth_state` once the
    // window is up, so a slow or unreachable server can't delay startup.
    let (app_status, user) = auth::cached_setup();

    let db_handle = borrow_db_checked();
    let mut missing_games = Vec::new();
    let statuses = db_handle.applications.game_statuses.clone();
    drop(db_handle);

    for (game_id, status) in statuses {
        match status {
            GameDownloadStatus::Remote {} => {}
            GameDownloadStatus::Installed { install_dir, .. } => {
                let install_dir_path = Path::new(&install_dir);
                if !install_dir_path.exists() {
                    missing_games.push(game_id);
                }
            }
        }
    }

    info!("detected games missing: {missing_games:?}");

    let mut db_handle = borrow_db_mut_checked();
    for game_id in missing_games {
        db_handle
            .applications
            .game_statuses
            .entry(game_id)
            .and_modify(|v| *v = GameDownloadStatus::Remote {});
    }

    drop(db_handle);

    debug!("finished setup!");

    // Sync autostart state
    if let Err(e) = sync_autostart_on_startup(&handle) {
        warn!("failed to sync autostart state: {e}");
    }

    AppState {
        status: app_status,
        user,
        umu_state,
    }
}

/// Checks the startup state `setup` took from the cache against the server,
/// in the background, and tells the frontend (`update_state`) the outcome:
/// still signed in, offline, or signed out server-side (needs re-auth).
async fn refresh_auth_state(handle: AppHandle) {
    let provisional = handle.state::<Mutex<AppState>>().lock().status;
    if matches!(provisional, AppStatus::NotConfigured | AppStatus::SignedOut) {
        return;
    }

    let (app_status, user) = auth::setup().await;
    debug!("background auth check finished: {app_status:?}");

    {
        let state = handle.state::<Mutex<AppState>>();
        let mut state_lock = state.lock();
        state_lock.status = app_status;
        // Offline keeps whichever cached user it started with
        if user.is_some() || app_status != AppStatus::Offline {
            state_lock.user = user;
        }
        app_emit!(&handle, "update_state", &*state_lock);
    }

    if app_status == AppStatus::SignedIn {
        client_logs::send_crash_reports(handle).await;
    }
}

pub fn custom_panic_handler(e: &PanicHookInfo) -> Option<()> {
    let crash_file = DATA_ROOT_DIR.join(format!(
        "crash-{}.log",
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .ok()?
            .as_secs()
    ));
    let mut file = File::create_new(crash_file).ok()?;
    file.write_all(format!("Drop crashed with the following panic:\n{e}").as_bytes())
        .ok()?;
    drop(file);

    Some(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(target_os = "linux")]
    webkit_env::apply();

    // let global_span = span!(Level::TRACE, "global_span");
    // let _enter = global_span.enter();
    std::panic::set_hook(Box::new(|e| {
        let _ = custom_panic_handler(e);
        println!("{e}");
    }));

    let mut builder = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_os::init())
        .plugin(tauri_plugin_dialog::init());

    #[cfg(desktop)]
    #[allow(unused_variables)]
    {
        builder = builder.plugin(tauri_plugin_single_instance::init(|_app, argv, _cwd| {
            // when defining deep link schemes at runtime, you must also check `argv` here
        }));
    }

    let app = builder
        .plugin(tauri_plugin_deep_link::init())
        .invoke_handler(tauri::generate_handler![
            // Core utils
            fetch_state,
            quit,
            fetch_system_data,
            is_gamescope,
            client_logs::send_client_logs,
            open_fs,
            log_frontend,
            // User utils
            update_settings,
            fetch_referenced_emulators,
            fetch_flatpak_apps,
            fetch_settings,
            // Auth
            auth_initiate,
            auth_initiate_code,
            retry_connect,
            manual_recieve_handshake,
            sign_out,
            // Remote
            use_remote,
            gen_drop_url,
            fetch_drop_object,
            check_online,
            // Library
            fetch_library,
            fetch_game,
            add_download_dir,
            delete_download_dir,
            fetch_download_dir_stats,
            fetch_game_status,
            fetch_game_version_options,
            update_game_configuration,
            fetch_game_library_art,
            #[cfg(target_os = "linux")]
            add_to_steam,
            // Downloads
            download_game,
            resume_download,
            move_download_in_queue,
            pause_downloads,
            resume_downloads,
            cancel_game,
            fetch_file_conflicts,
            resolve_file_conflicts,
            uninstall_game,
            fetch_uninstall_choices,
            resolve_uninstall_choices,
            cancel_uninstall,
            // Processes
            launch_game,
            kill_game,
            fetch_game_playtime,
            toggle_autostart,
            get_autostart_enabled,
            open_process_logs,
            open_game_install_dir,
            #[cfg(target_os = "linux")]
            open_game_wine_prefix,
            #[cfg(target_os = "linux")]
            install_winetricks_verbs,
            #[cfg(target_os = "linux")]
            fetch_installed_winetricks,
            #[cfg(target_os = "linux")]
            list_winetricks_verbs,
            #[cfg(target_os = "linux")]
            fetch_winetricks_jobs,
            #[cfg(target_os = "linux")]
            cancel_winetricks,
            #[cfg(target_os = "linux")]
            dismiss_winetricks,
            #[cfg(target_os = "linux")]
            open_winetricks_log,
            #[cfg(target_os = "linux")]
            run_winecfg,
            get_launch_options,
            get_process_handlers,
            list_system_locales,
            #[cfg(target_os = "linux")]
            ::process::compat::fetch_proton_paths,
            #[cfg(target_os = "linux")]
            ::process::compat::add_proton_layer,
            #[cfg(target_os = "linux")]
            ::process::compat::remove_proton_layer,
            #[cfg(target_os = "linux")]
            ::process::compat::set_default,
            #[cfg(target_os = "linux")]
            ::process::compat::match_proton_name,
            luna::fetch_luna_status,
            luna::extract_luna_bridge,
            // Client self-update
            client_update::fetch_client_update_status,
            client_update::check_client_update,
            client_update::install_client_update,
            client_update::cancel_client_update,
            client_update::restart_after_client_update
        ])
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--minimize"]),
        ));

    // Tells someone who closed Drop to the tray that winetricks finished
    #[cfg(target_os = "linux")]
    let app = app.plugin(tauri_plugin_notification::init());

    let app = app
        .setup(|app| {
            let handle = app.handle().clone();

            tauri::async_runtime::block_on(async move {
                let state = setup(handle.clone()).await;
                info!("initialized drop client");
                app.manage(Mutex::new(state));

                let global_app_handle = handle;
                {
                    let mut app_handle_lock = DROP_APP_HANDLE.lock().await;
                    app_handle_lock.replace(global_app_handle);
                };

                {
                    use tauri_plugin_deep_link::DeepLinkExt;
                    let _ = app.deep_link().register_all();
                    debug!("registered all pre-defined deep links");
                }

                let handle = app.handle().clone();

                // Under gamescope (e.g. a Steam Deck's game mode) there's no
                // desktop to size a window against: it shows one surface at
                // a time, so fill the screen there and open a normal-sized
                // window everywhere else.
                let mut main_window_builder = WindowBuilder::new(&handle, "main")
                    .title("Drop Desktop App")
                    .min_inner_size(1000.0, 500.0)
                    .decorations(false)
                    .shadow(false)
                    .visible(false);

                main_window_builder = if settings::is_gamescope() {
                    main_window_builder.fullscreen(true)
                } else {
                    main_window_builder.inner_size(MAIN_WINDOW_WIDTH, MAIN_WINDOW_HEIGHT)
                };

                main_window_builder
                    .build()
                    .expect("failed to build main window");

                let _ = ::process::process_manager::SHOW_MAIN_WINDOW_HOOK.set(show_main_window);

                // On Linux/Windows, `on_open_url` only fires when a *second*
                // instance is forwarded to this already-running one (via the
                // single-instance plugin) -- it is NOT emitted for the
                // initial launch itself (e.g. Steam launching Drop fresh
                // with `drop://launch/<id>` as a plain CLI argument, when
                // Drop wasn't already running). That initial URL has to be
                // read separately via `get_current()`.
                //
                // The window is built hidden and only shown here for a
                // normal launch -- if Steam cold-started Drop purely to run
                // a game via its shortcut, the user just wants the game, not
                // Drop's own window popping up too. Its webview isn't even
                // built then (see `show_main_window`), so no second full copy
                // of the app loads, unseen, alongside the launch picker.
                let startup_urls = app
                    .deep_link()
                    .get_current()
                    .ok()
                    .flatten()
                    .unwrap_or_default();
                let launched_to_run_a_game = startup_urls
                    .iter()
                    .any(|url| url.host_str() == Some("launch"));

                // Before handling the URLs: a handshake one reports its
                // progress to the main window's frontend.
                if !launched_to_run_a_game {
                    show_main_window(&handle);
                }

                for url in &startup_urls {
                    handle_deep_link_url(url, &handle);
                }

                app.deep_link().on_open_url(move |event| {
                    debug!("handling drop:// url");
                    for url in event.urls() {
                        handle_deep_link_url(&url, &handle);
                    }
                });
                let open_menu_item = MenuItem::with_id(app, "open", "Open", true, None::<&str>)
                    .expect("Failed to generate open menu item");

                let sep = PredefinedMenuItem::separator(app)
                    .expect("Failed to generate menu separator item");

                let quit_menu_item = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)
                    .expect("Failed to generate quit menu item");

                let menu = Menu::with_items(
                    app,
                    &[
                        &open_menu_item,
                        &sep,
                        /*
                        &MenuItem::with_id(app, "show_library", "Library", true, None::<&str>)?,
                        &MenuItem::with_id(app, "show_settings", "Settings", true, None::<&str>)?,
                        &PredefinedMenuItem::separator(app)?,
                         */
                        &quit_menu_item,
                    ],
                )
                .expect("Failed to generate menu");

                if env::var("NO_TRAY_ICON").is_ok_and(|value| value.to_lowercase() == "true") {
                    TRAY_DISABLED.store(true, Ordering::Relaxed);
                } else if !tray_icon_supported() {
                    warn!(
                        "appindicator library not available at runtime, disabling system tray icon"
                    );
                    TRAY_DISABLED.store(true, Ordering::Relaxed);
                }

                run_on_tray(|| {
                    let tray = TrayIconBuilder::new()
                        .icon(
                            app.default_window_icon()
                                .expect("Failed to get default window icon")
                                .clone(),
                        )
                        .menu(&menu)
                        .on_menu_event(|app, event| match event.id.as_ref() {
                            "open" => {
                                #[cfg(target_os = "linux")]
                                {
                                    // Resume webview rendering after showing
                                    app_emit!(app, "window_visibility_change", ());
                                }

                                show_main_window(app);
                            }
                            "quit" => {
                                app.exit(0);
                            }

                            _ => {
                                warn!("menu event not handled: {:?}", event.id);
                            }
                        })
                        .build(app);

                    if let Err(e) = tray {
                        warn!("failed to set up system tray icon, disabling tray: {e}");
                        TRAY_DISABLED.store(true, Ordering::Relaxed);
                    }
                });

                {
                    let mut db_handle = borrow_db_mut_checked();
                    if let Some(original) = db_handle.prev_database.take() {
                        let canonicalised = match original.canonicalize() {
                            Ok(o) => o,
                            Err(_) => original,
                        };
                        warn!(
                            "Database corrupted. Original file at {}",
                            canonicalised.display()
                        );
                        app.dialog()
                            .message(format!(
                                "Database corrupted. A copy has been saved at: {}",
                                canonicalised.display()
                            ))
                            .title("Database corrupted")
                            .show(|_| {});
                    }
                }

                tokio::spawn(async move { scheduler_task().await });

                tauri::async_runtime::spawn(refresh_auth_state(app.handle().clone()));
            });

            Ok(())
        })
        .register_asynchronous_uri_scheme_protocol("object", move |_ctx, request, responder| {
            tauri::async_runtime::spawn(async move {
                fetch_object_wrapper(request, responder).await;
            });
        })
        .register_asynchronous_uri_scheme_protocol("server", |_ctx, request, responder| {
            tauri::async_runtime::spawn(async move {
                handle_server_proto_wrapper(request, responder).await;
            });
        })
        .on_window_event(|window, event| {
            // Only the main window goes to the tray. Others (the launch
            // picker) really close: hidden, one would come back with its
            // old game or error the next time a link reopened it.
            if let WindowEvent::CloseRequested { api, .. } = event
                && window.label() == "main"
            {
                let quit_on_close = borrow_db_checked().settings.quit_on_close;
                if !quit_on_close {
                    run_on_tray(|| {
                        // Pause webview rendering before hiding to prevent idle CPU usage
                        #[cfg(target_os = "linux")]
                        {
                            let _ = window.app_handle().emit("window_visibility_change", ());
                        }

                        window.hide().expect("Failed to hide window in tray");
                        api.prevent_close();
                    });
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("error while running tauri application");

    app.run(|_app_handle, event| {
        if let RunEvent::ExitRequested { code, api, .. } = event {
            let quit_on_close = borrow_db_checked().settings.quit_on_close;
            if !quit_on_close {
                run_on_tray(|| {
                    if code.is_none() {
                        api.prevent_exit();
                    }
                });
            }
        }
    });
}

const MAIN_WINDOW_WIDTH: f64 = 1536.0;
const MAIN_WINDOW_HEIGHT: f64 = 864.0;

/// Shows the main window, first giving it its webview ("frontend") if it has
/// none yet. That is built here, on first show, rather than with the window:
/// a cold start from a game's Steam shortcut keeps the window hidden, and
/// loading the whole app into it then only slowed down the launch picker
/// (or the game) the user actually asked for.
fn show_main_window(app: &AppHandle) {
    let Some(window) = app.get_window("main") else {
        warn!("no main window to show");
        return;
    };

    if app.get_webview("frontend").is_none() {
        // Fullscreen windows (under gamescope) don't have the default size,
        // so read back whatever size was actually applied (the monitor's)
        // for the webview's initial size -- `auto_resize` keeps it in sync
        // with any resizes after that.
        let (width, height) = if settings::is_gamescope() {
            match window.inner_size() {
                Ok(size) => {
                    let scale = window.scale_factor().unwrap_or(1.0);
                    (size.width as f64 / scale, size.height as f64 / scale)
                }
                Err(_) => (MAIN_WINDOW_WIDTH, MAIN_WINDOW_HEIGHT),
            }
        } else {
            (MAIN_WINDOW_WIDTH, MAIN_WINDOW_HEIGHT)
        };

        if let Err(e) = window.add_child(
            WebviewBuilder::new("frontend", WebviewUrl::App("main".into())).auto_resize(),
            LogicalPosition::new(0., 0.),
            LogicalSize::new(width, height),
        ) {
            warn!("failed to create frontend webview: {e}");
        }
    }

    if let Err(e) = window.show() {
        warn!("failed to show main window: {e}");
    }
}

static TRAY_DISABLED: AtomicBool = AtomicBool::new(false);

#[cfg(target_os = "linux")]
fn tray_icon_supported() -> bool {
    [
        "libayatana-appindicator3.so.1",
        "libappindicator3.so.1",
        "libayatana-appindicator3.so",
        "libappindicator3.so",
    ]
    .iter()
    .any(|name| unsafe { libloading::Library::new(name) }.is_ok())
}

#[cfg(not(target_os = "linux"))]
fn tray_icon_supported() -> bool {
    true
}

fn run_on_tray<T: FnOnce()>(f: T) {
    if TRAY_DISABLED.load(Ordering::Relaxed) {
        return;
    }
    (f)();
}

fn handle_deep_link_url(url: &Url, handle: &AppHandle) {
    if let Some("handshake") = url.host_str() {
        tauri::async_runtime::spawn(recieve_handshake(
            handle.clone(),
            url.path().to_string(),
        ));
    } else if let Some("launch") = url.host_str() {
        // Used by the "Add to Steam" non-Steam shortcut:
        // Steam launches Drop with this as an argument (handed off to us
        // here as a deep link). If the game only has one configured launch
        // option (or needs first-time setup, which ignores the index
        // entirely -- see ProcessManager::launch_process), start it
        // directly; otherwise open a small picker window so the user gets
        // the same choice they'd have launching from Drop's own UI.
        let game_id = url.path().trim_start_matches('/').to_string();
        if game_id.is_empty() {
            warn!("drop://launch/ deep link missing a game id");
            return;
        }

        info!("launching game {game_id} via deep link");

        let needs_setup = {
            let db_lock = borrow_db_checked();
            let status = db_lock.applications.game_statuses.get(&game_id);
            // What decides between the picker and a direct launch, for
            // when a link launch goes wrong
            info!(
                "deep link game status: {status:?}, installed version: {:?}",
                db_lock.applications.installed_game_version.get(&game_id)
            );
            !matches!(
                status,
                Some(GameDownloadStatus::Installed {
                    install_type: InstalledGameType::Installed,
                    ..
                })
            )
        };

        let launch_options = if needs_setup {
            Vec::new()
        } else {
            ::process::process_manager::ProcessManager::get_launch_options(game_id.clone())
                .unwrap_or_else(|e| {
                    warn!("couldn't read launch options for {game_id}: {e}");
                    Vec::new()
                })
        };
        info!(
            "deep link: {} launch option(s), needs setup: {needs_setup}",
            launch_options.len()
        );

        if launch_options.len() > 1 {
            open_launch_picker_window(handle, &game_id, None);
        } else {
            let result = ::process::PROCESS_MANAGER
                .lock()
                .launch_process(game_id.clone(), 0);
            if let Err(e) = result {
                warn!("Failed to launch game via deep link: {e}");
                client_logs::report_launch_error(&game_id, &e);
                // Drop's own window is hidden on a launch-only start, so
                // without this the failure shows nowhere and the user is
                // left waiting on a game that will never start.
                open_launch_picker_window(handle, &game_id, Some(&e.to_string()));
            }
        }
    } else {
        warn!("unhandled drop:// url: {url}");
    }
}

/// The launch picker, or with `error`, the same window reporting why a
/// launch from a link failed.
fn open_launch_picker_window(handle: &AppHandle, game_id: &str, error: Option<&str>) {
    if let Some(window) = handle.get_window("launch-picker") {
        let _ = window.show();
        let _ = window.set_focus();
        return;
    }

    // Fullscreen under gamescope, like the main window; a small centred
    // window on a regular desktop.
    let windowed = !settings::is_gamescope();
    let ui_scale = borrow_db_checked().settings.ui_scale;

    // Mirrors the dampened scale applied in app.vue's applyUiScale (only half
    // of any increase above 100% carries over to the picker's own content) -
    // sizing the window off the full, undampened ui_scale here would leave it
    // bigger than what's actually rendered inside it.
    let dampened_ui_scale = 1.0 + (ui_scale - 1.0) * 0.5;

    // The windowed picker is a fixed, non-resizable window (unlike the main
    // window, which the user can just resize if its rem-scaled content grows).
    // Without this, turning up the UI Scale setting makes the content outgrow
    // this window instead of the window growing to match.
    let width = 420.0 * dampened_ui_scale;
    let height = 480.0 * dampened_ui_scale;

    let mut builder = WindowBuilder::new(handle, "launch-picker")
        .title("Choose how to launch")
        .decorations(false)
        .shadow(false);

    builder = if windowed {
        builder
            .inner_size(width, height)
            .resizable(false)
            .maximizable(false)
            .minimizable(false)
            .center()
    } else {
        builder.fullscreen(true)
    };

    let window = match builder.build() {
        Ok(window) => window,
        Err(e) => {
            warn!("failed to build launch picker window: {e}");
            return;
        }
    };

    // Fullscreen windows don't resolve to `width`/`height` above, so read
    // back whatever size was actually applied (monitor resolution) for the
    // child webview's initial size -- `auto_resize` keeps it in sync with
    // any resizes after that.
    let (child_width, child_height) = if windowed {
        (width, height)
    } else {
        match window.inner_size() {
            Ok(size) => {
                let scale = window.scale_factor().unwrap_or(1.0);
                (size.width as f64 / scale, size.height as f64 / scale)
            }
            Err(_) => (width, height),
        }
    };

    let mut url = format!("main/launch-picker?id={}", urlencoding::encode(game_id));
    if let Some(error) = error {
        url.push_str(&format!("&error={}", urlencoding::encode(error)));
    }
    let webview_url = WebviewUrl::App(url.into());

    if let Err(e) = window.add_child(
        WebviewBuilder::new("launch-picker", webview_url).auto_resize(),
        LogicalPosition::new(0., 0.),
        LogicalSize::new(child_width, child_height),
    ) {
        warn!("failed to create launch picker webview: {e}");
    }
}

// Guards against two handshake attempts running concurrently - e.g. the
// browser's automatic `drop://handshake/...` redirect and a manually pasted
// token both arriving for the same login (the manual-entry fallback is
// shown a couple seconds into every attempt regardless of whether the
// automatic redirect is about to land). Submitting the same client/token
// pair to the server twice at once races its finalization step and comes
// back as an opaque 500, which surfaced client-side as a generic
// "invalid response" authentication failure.
static HANDSHAKE_IN_PROGRESS: AtomicBool = AtomicBool::new(false);

struct HandshakeGuard;
impl Drop for HandshakeGuard {
    fn drop(&mut self) {
        HANDSHAKE_IN_PROGRESS.store(false, Ordering::SeqCst);
    }
}

// TODO: Refactor
pub async fn recieve_handshake(app: AppHandle, path: String) {
    if HANDSHAKE_IN_PROGRESS
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        warn!("ignoring handshake request - one is already in progress");
        return;
    }
    let _guard = HandshakeGuard;

    // Tell the app we're processing
    app_emit!(&app, "auth/processing", ());

    let handshake_result = recieve_handshake_logic(&app, path).await;
    if let Err(e) = handshake_result {
        warn!("error with authentication: {e}");
        app_emit!(&app, "auth/failed", e.to_string());
        return;
    }

    let app_state = app.state::<Mutex<AppState>>();

    debug!("calling auth::setup to fetch user");
    let (app_status, user) = auth::setup().await;
    debug!("auth::setup returned, status = {app_status:?}");

    let mut state_lock = app_state.lock();

    state_lock.status = app_status;
    state_lock.user = user;

    let _ = clear_cached_object("collections");
    let _ = clear_cached_object("library");

    drop(state_lock);

    debug!("emitting auth/finished");
    app_emit!(&app, "auth/finished", ());
    debug!("auth/finished emitted");
}

// TODO: Refactor
async fn recieve_handshake_logic(app: &AppHandle, path: String) -> Result<(), RemoteAccessError> {
    let path_chunks: Vec<&str> = path.split('/').collect();
    if path_chunks.len() != 3 {
        app_emit!(app, "auth/failed", ());
        return Err(RemoteAccessError::HandshakeFailed(
            "failed to parse token".to_string(),
        ));
    }

    let base_url = {
        let handle = borrow_db_checked();
        Url::parse(handle.base_url.as_str())?
    };

    let client_id = path_chunks
        .get(1)
        .expect("Failed to get client id from path chunks");
    let token = path_chunks
        .get(2)
        .expect("Failed to get token from path chunks");
    let body = HandshakeRequestBody::new((client_id).to_string(), (token).to_string());

    let endpoint = base_url.join("/api/v1/client/auth/handshake")?;
    let client = DROP_CLIENT_ASYNC.clone();
    let response = client
        .post(endpoint)
        .json(&body)
        .timeout(REQUEST_TIMEOUT)
        .send()
        .await?;
    debug!("handshake responsded with {}", response.status().as_u16());
    if !response.status().is_success() {
        return Err(RemoteAccessError::InvalidResponse(response.json().await?));
    }
    let response_struct: HandshakeResponse = response.json().await?;

    {
        let mut handle = borrow_db_mut_checked();
        handle.auth = Some(response_struct.into());
    }

    let web_token = {
        let header = generate_authorization_header()?;
        debug!("requesting web token");
        let token = client
            .post(base_url.join("/api/v1/client/user/webtoken")?)
            .header("Authorization", header)
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await?;
        debug!("web token request responded with {}", token.status().as_u16());

        token.text().await?
    };
    debug!("web token received, fetching user");
    let mut handle = borrow_db_mut_checked();
    handle.auth.as_mut().unwrap().web_token = Some(web_token);
    drop(handle);

    Ok(())
}
