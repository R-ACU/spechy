//! Spechy: voice dictation for Windows. Entry point of the library crate.

mod snake;
mod vosk;
pub mod audio;
pub mod autostart;
pub mod chain;
pub mod cloudflare;
pub mod close_hint;
pub mod commands;
pub mod db;
pub mod ducking;
pub mod economy;
pub mod failed;
pub mod hardware;
pub mod hotkey;
pub mod leaderboard;
pub mod local_models;
pub mod local_server;
pub mod mictest;
pub mod model;
pub mod notice;
pub mod paste;
pub mod pill;
pub mod pipeline;
pub mod screen_context;
pub mod polish;
pub mod settings;
pub mod sound;
pub mod star_ask;
pub mod stt;
pub mod tray;
pub mod winutil;
pub mod updates;

use tauri::{Manager, WindowEvent};

pub fn run() {
    init_logging();

    let settings = settings::load();
    // An update since the last start asks for a GitHub star on Home (release builds only).
    let settings = star_ask::apply_startup(settings);
    if let Err(e) = db::init() {
        log::error!("the database could not be opened: {e}");
    }
    let start_minimized = std::env::args().any(|a| a == "--minimized");

    tauri::Builder::default()
        // Without this, keyboard hooks die while a Spechy window has focus: tao registers
        // for raw input as long as one of its windows is focused, and Windows then stops
        // calling this process's low-level keyboard hook and every hook behind it in the
        // chain (our own chords, SnipDrop's Win+Shift+S). Spechy uses no device events.
        .device_event_filter(tauri::DeviceEventFilter::Always)
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            tray::show_main_window(app);
        }))
        .invoke_handler(tauri::generate_handler![
            snake::snake_start,
            snake::snake_stop,
            commands::get_settings,
            commands::pill_styles,
            commands::pill_preview,
            commands::pill_offset_range,
            commands::list_dictionary_suggestions,
            commands::accept_dictionary_suggestion,
            commands::dismiss_dictionary_suggestion,
            notice::notice_disable_return,
            notice::notice_close,
            notice::notice_dev_show,
            close_hint::close_hint_offer,
            close_hint::close_hint_end,
            close_hint::close_hint_dev_memory,
            star_ask::star_ask_answer,
            commands::suspend_hotkeys,
            commands::set_settings,
            commands::list_microphones,
            commands::test_provider,
            commands::list_models,
            commands::test_cloudflare,
            commands::local_hardware,
            commands::list_local_models,
            commands::download_local_model,
            commands::remove_local_model,
            commands::open_models_dir,
            commands::start_mic_test,
            commands::stop_mic_test,
            commands::chain_status,
            commands::local_server_status,
            commands::install_local_server,
            commands::start_local_server,
            commands::stop_local_server,
            commands::probe_server,
            commands::get_app_version,
            commands::check_for_updates,
            commands::download_update,
            commands::update_download_status,
            commands::install_update,
            commands::get_state,
            commands::start_dictation,
            commands::stop_dictation,
            commands::cancel_dictation,
            commands::list_history,
            commands::delete_history,
            commands::set_history_flag,
            commands::update_history_text,
            commands::repolish_history,
            commands::clear_history,
            commands::list_failed_dictations,
            commands::retry_failed_dictation,
            commands::discard_failed_dictation,
            commands::list_dictionary,
            commands::add_dictionary,
            commands::update_dictionary,
            commands::delete_dictionary,
            commands::list_snippets,
            commands::add_snippet,
            commands::update_snippet,
            commands::delete_snippet,
            commands::list_transforms,
            commands::add_transform,
            commands::update_transform,
            commands::delete_transform,
            commands::apply_transform,
            commands::get_scratchpad,
            commands::set_scratchpad,
            commands::get_stats,
            commands::export_data,
            commands::get_data_dir,
            commands::open_data_dir,
            commands::copy_to_clipboard,
            commands::open_url,
            commands::window_minimize,
            commands::window_toggle_maximize,
            commands::window_close,
            economy::economy_state,
            economy::economy_mark_rank_seen,
            economy::economy_award_game,
            economy::economy_buy,
            economy::economy_open_box,
            economy::economy_equip,
            economy::economy_dev_set_unlimited,
            economy::economy_dev_add_coins,
            economy::economy_dev_rank_up,
            economy::economy_dev_grant_keys,
            economy::economy_dev_reset,
            leaderboard::leaderboard_status,
            leaderboard::leaderboard_join,
            leaderboard::leaderboard_leave,
            leaderboard::leaderboard_board,
            leaderboard::leaderboard_avatar,
            leaderboard::leaderboard_update_me,
            leaderboard::leaderboard_report,
            leaderboard::leaderboard_sync,
            leaderboard::leaderboard_avatar_save,
            leaderboard::leaderboard_my_avatar,
            leaderboard::leaderboard_avatar_remove,
            leaderboard::leaderboard_claim_payout,
        ])
        .setup(move |app| {
            pipeline::init(app.handle().clone());
            screen_context::set_enabled(settings.use_screen_context);
            leaderboard::init();
            if let Err(e) = tray::init(app.handle()) {
                log::error!("{e}");
            }
            if let Err(e) = autostart::set_enabled(settings.launch_at_login) {
                log::warn!("autostart could not be synced: {e}");
            }
            if start_minimized {
                if let Some(window) = app.get_webview_window("main") {
                    // Destroy instead of hide: a living WebView2 costs hundreds of megabytes.
                    let _ = window.destroy();
                }
            } else {
                tray::reveal_fallback(app.handle());
            }
            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                let _ = window.destroy();
            }
            // A window closed while a shortcut was being recorded never sends
            // the "resume" call: the hotkeys must not stay paused behind it.
            // The Voice Snake listener belongs to the window's Games view: no window, no mic.
            // Only the main window counts; the notice window comes and goes on its own.
            WindowEvent::Destroyed if window.label() == "main" => {
                hotkey::set_suspended(false);
                snake::stop_all();
                // The settings preview of the pill ends with the window.
                pill::preview_end();
            }
            _ => {}
        })
        .build(tauri::generate_context!())
        .expect("Spechy could not start")
        .run(|_app, event| {
            match event {
                // Closing the last webview must leave dictation and the tray running.
                // Explicit exits (Quit and the updater) carry a code and remain allowed.
                tauri::RunEvent::ExitRequested { code: None, api, .. } => api.prevent_exit(),
                // Never leave the local whisper.cpp server running behind the app.
                tauri::RunEvent::Exit => {
                    crate::local_server::stop();
                    crate::snake::stop_all();
                    crate::ducking::restore_blocking();
                }
                _ => {}
            }
        });
}

/// Log to `spechy.log` in the data folder. A release build has no console, so
/// without the file every hotkey and dictation error vanished unseen. The file
/// holds events and errors only, never dictated text, and starts over past 1 MB.
fn init_logging() {
    let mut builder = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"));
    builder.format_timestamp_millis();
    let path = settings::data_dir().join("spechy.log");
    if std::fs::metadata(&path).map(|m| m.len() > 1_000_000).unwrap_or(false) {
        let _ = std::fs::rename(&path, settings::data_dir().join("spechy.old.log"));
    }
    if let Ok(file) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        builder.target(env_logger::Target::Pipe(Box::new(file)));
    }
    let _ = builder.try_init();
}
