mod apps;
mod backup;
mod child_job;
mod clip_privacy;
mod clipboard;
mod command_palette;
mod commands;
mod db;
mod ffmpeg;
mod hotkeys;
mod klipy;
#[cfg(target_os = "linux")]
mod linux;
mod math;
mod ocr;
mod password;
mod paste;
mod raw_mkv;
mod recorder_bar;
mod recording;
mod replay;
mod replay_toast;
mod scratch;
mod screen_capture;
mod screenshot_files;
mod screenshot_popup;
mod snip;
mod status;
mod system_audio;
mod themes;
mod transform;
mod translate;
mod vault;
mod video_edit;
mod video_editor_window;

use db::Database;
use hotkeys::HotkeyState;
use std::sync::Arc;
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    Emitter, Manager, RunEvent,
};

/// Show a message the user can read even though no window exists yet, then quit.
fn fatal(message: &str) -> ! {
    eprintln!("{message}");
    #[cfg(windows)]
    {
        use windows::core::{w, HSTRING};
        use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
        // SAFETY: both strings outlive the call and there is no owner window.
        unsafe { MessageBoxW(None, &HSTRING::from(message), w!("SnipClip"), MB_OK | MB_ICONERROR) };
    }
    std::process::exit(1)
}

/// Only one process may use the library. The wait covers a copy that is still shutting down,
/// for example after "Restart now" or an update.
fn claim_library(app_data: &std::path::Path) -> backup::LibraryLock {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        match backup::lock_library(app_data) {
            Ok(Some(lock)) => return lock,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Ok(None) => fatal("SnipClip is already running. Close the other copy and try again."),
            Err(e) => fatal(&format!("SnipClip could not open its data folder.\n\n{e}")),
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // Must stay the first plugin: a second launch shows the running app and quits.
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            commands::run_action(app, commands::Action::from_args(&args));
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_process::init())
        .invoke_handler(tauri::generate_handler![
            commands::list_items,
            commands::search_clipboard,
            commands::item_thumbnail,
            commands::palette_copy_item,
            commands::paste_item,
            commands::paste_target_info,
            commands::paste_items,
            commands::paste_file,
            commands::paste_text,
            commands::klipy_gifs,
            commands::prepare_gif,
            commands::transform_options,
            commands::transform_preview,
            commands::hide_command_palette,
            commands::show_command_palette,
            commands::get_item,
            commands::toggle_pin,
            commands::delete_item,
            commands::clear_history,
            commands::copy_item,
            commands::open_url,
            commands::update_clipboard_item,
            commands::capture_screen,
            commands::capture_screen_region,
            commands::capture_region_ocr,
            commands::save_snip,
            commands::copy_image,
            commands::save_snip_to_vault,
            commands::update_vault_image,
            commands::toggle_main_window,
            commands::show_main_window,
            commands::hide_main_window,
            commands::begin_snip,
            commands::delayed_snip,
            commands::hide_snipper,
            commands::close_snipper,
            commands::get_settings,
            commands::update_settings,
            commands::update_hotkeys,
            commands::get_clipboard_paused,
            commands::set_clipboard_paused,
            commands::toggle_clipboard_paused,
            commands::get_running_apps,
            commands::category_counts,
            commands::export_vault,
            commands::prepare_vault_import,
            commands::confirm_vault_import,
            commands::cancel_vault_import,
            commands::take_startup_notice,
            commands::set_vault_password,
            commands::unlock_vault,
            commands::vault_status,
            commands::copy_text_from_image,
            commands::extract_text_from_image,
            commands::run_ocr,
            commands::copy_text,
            commands::is_ocr_available,
            commands::finalize_screenshot,
            commands::close_screenshot_popup,
            commands::start_region_recording,
            commands::ffmpeg_status,
            commands::install_ffmpeg,
            commands::cancel_ffmpeg_download,
            commands::stop_region_recording,
            commands::replay_status,
            status::app_status,
            commands::delete_item_file,
            commands::save_replay_clip,
            commands::pause_region_recording,
            commands::video_editor_source,
            commands::process_video_clip,
            commands::save_processed_recording,
            commands::discard_recording,
            commands::open_video_editor,
            commands::video_editor_ready,
            commands::close_video_editor,
            commands::show_recorder_bar,
            commands::hide_recorder_bar,
            commands::recorder_bar_ready,
            commands::list_theme_packs,
            commands::save_theme_pack,
            commands::delete_theme_pack,
            commands::export_theme_pack,
            commands::import_theme_pack,
            commands::read_image_as_data_url,
            themes::export_theme_file,
            themes::import_theme_file,
        ])
        .setup(|app| {
            #[cfg(desktop)]
            app.handle()
                .plugin(tauri_plugin_updater::Builder::new().build())?;

            #[cfg(desktop)]
            {
                use tauri_plugin_autostart::MacosLauncher;
                app.handle().plugin(tauri_plugin_autostart::init(
                    MacosLauncher::LaunchAgent,
                    // Login launch stays in tray until a hotkey / tray click
                    Some(vec!["--minimized".into()]),
                ))?;
            }

            let app_data = app
                .path()
                .app_data_dir()
                .expect("failed to resolve app data dir");
            app.manage(claim_library(&app_data));

            if let Ok(dir) = app.path().app_local_data_dir() {
                ffmpeg::set_tools_dir(dir.join("tools"));
            }

            let backup::OpenedLibrary { db, locked: at_rest_locked, notice } =
                match backup::open_library(&app_data) {
                    Ok(opened) => opened,
                    Err(e) => fatal(&format!("SnipClip could not open your library.\n\n{e}")),
                };
            let database = Arc::new(db);
            app.manage(parking_lot::Mutex::new(notice));
            app.manage(database.clone());

            // The vault window is built here instead of from config: it then only exists once the
            // DB is managed (its first IPC can't race setup), and transparency — needed for
            // Mica / Acrylic — stays Windows-only. WebKitGTK can draw a blank transparent window.
            if let Some(mut main_config) = app
                .config()
                .app
                .windows
                .iter()
                .find(|w| w.label == "main")
                .cloned()
            {
                main_config.transparent = cfg!(windows);
                tauri::WebviewWindowBuilder::from_config(app.handle(), &main_config)?.build()?;
            }

            if at_rest_locked {
                let _ = app.emit(
                    "vault-lock-changed",
                    &serde_json::json!({ "locked": true }),
                );
            }

            let db_for_clear = database.clone();
            let app_for_recovery = app.handle().clone();
            std::thread::spawn(move || {
                if let Err(e) = db_for_clear.check_and_run_auto_clear() {
                    eprintln!("auto-clear skipped: {e}");
                }
                // a locked library does this once it is unlocked
                if !at_rest_locked {
                    commands::recover_recordings(&app_for_recovery);
                }
            });

            #[cfg(desktop)]
            {
                let settings = database.get_settings().unwrap_or_default();
                themes::sync_window_backgrounds(app.handle(), &settings);
                if settings.replay_enabled {
                    let replay_settings = settings.clone();
                    std::thread::spawn(move || replay::apply_settings(&replay_settings));
                } else {
                    std::thread::spawn(replay::clear_leftovers);
                }
                app.manage(Arc::new(HotkeyState::from_settings(&settings)));
                // Plugin install + register_all off the blocking path so a hotkey failure cannot kill startup
                if let Err(e) = hotkeys::bootstrap_nonblocking(app.handle(), &settings) {
                    eprintln!("hotkey plugin setup skipped: {e}");
                    // Surface the conflict to the UI so users know why their hotkey is dead
                    // instead of blaming SnipClip — usually Win+V, Snipping Tool, or Game Bar took it.
                    let _ = app.emit(
                        "hotkey-conflict",
                        &serde_json::json!({ "message": e }),
                    );
                }
            }

            clipboard::start_monitor(app.handle().clone());
            paste::start_foreground_tracker(app.handle().clone());

            // Keep snipper webview warm and hidden so the first hotkey is instant
            if let Some(snipper) = app.get_webview_window("snipper") {
                let _ = snipper.hide();
                let _ = snipper.set_always_on_top(true);
            }

            if let Some(popup) = app.get_webview_window("screenshot_popup") {
                let _ = popup.hide();
            }
            if let Some(editor) = app.get_webview_window("video_editor") {
                let _ = editor.hide();
            }
            // Autostart / --minimized: sit in tray only (hotkeys still work)
            let start_minimized =
                std::env::args().any(|a| a == "--minimized" || a == "--autostart");
            // A locked library saves nothing, so ask for the password instead of hiding.
            if start_minimized && !at_rest_locked {
                if let Some(main) = app.get_webview_window("main") {
                    let _ = main.hide();
                }
                clipboard::set_main_ui_visible(false);
            }

            let show_i = MenuItem::with_id(app, "show", "Show SnipClip", true, None::<&str>)?;
            let snip_i = MenuItem::with_id(app, "snip", "Take Screenshot", true, None::<&str>)?;
            let quit_i = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show_i, &snip_i, &quit_i])?;

            let tray_icon = app
                .default_window_icon()
                .cloned()
                .or_else(|| {
                    // Fallback: embed generated PNG so tray never falls back to Tauri default
                    tauri::image::Image::from_bytes(include_bytes!("../icons/128x128.png")).ok()
                })
                .expect("SnipClip tray icon missing — run `npx tauri icon icon-2.png`");

            let _tray = TrayIconBuilder::new()
                .icon(tray_icon)
                .menu(&menu)
                .tooltip("SnipClip")
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "show" => {
                        let _ = commands::show_main_window(app.clone());
                    }
                    "snip" => {
                        let _ = commands::begin_snip(app.clone(), None);
                    }
                    "quit" => {
                        clipboard::stop_monitor();
                        app.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        let app = tray.app_handle();
                        let _ = commands::toggle_main_window(app.clone());
                    }
                })
                .build(app)?;

            Ok(())
        })
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                let _ = window.hide();
                if window.label() == "main" {
                    clipboard::set_main_ui_visible(false);
                }
                if window.label() == "screenshot_popup" {
                    let _ = window.hide();
                }
                if window.label() == "video_editor" {
                    let _ = window.hide();
                }
            }
            tauri::WindowEvent::Focused(_)
            | tauri::WindowEvent::Resized(_)
            | tauri::WindowEvent::ScaleFactorChanged { .. } => {
                if window.label() == "main" {
                    let visible = window.is_visible().unwrap_or(false)
                        && !window.is_minimized().unwrap_or(false);
                    clipboard::set_main_ui_visible(visible);
                }
            }
            // Windows light/dark switch — re-resolve "system" mode and its Mica variant live
            tauri::WindowEvent::ThemeChanged(_) => {
                if window.label() == "main" {
                    let app = window.app_handle();
                    if let Some(db) = app.try_state::<Arc<Database>>() {
                        if let Ok(settings) = db.get_settings() {
                            themes::sync_window_backgrounds(app, &settings);
                        }
                    }
                }
            }
            _ => {}
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| {
            if let RunEvent::Exit = event {
                if recording::is_active() {
                    let saved = recording::stop_region_recording()
                        .and_then(|done| commands::add_recording(app, &done.path));
                    if let Err(e) = saved {
                        eprintln!("recording not finished on exit: {e}");
                    }
                }
                replay::stop();
            }
        });
}
