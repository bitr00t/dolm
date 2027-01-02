//! The dolm desktop app.
//!
//! A Tauri window around the same engine and pipeline the CLI uses. The
//! model lives on one worker thread ([`worker`]); the UI calls the commands
//! in [`commands`] and gets the translation back over a channel, unit by
//! unit. Nothing here opens a socket or writes text to disk. The settings
//! file holds choices and paths, never text ([`settings`]).
//!
//! Three environment variables exist for the tests and for development:
//!
//! - `DOLM_ENGINE=mock` offers the mock engine and loads it at start.
//! - `DOLM_MODELS_DIR` names the models directory, over the settings.
//! - `DOLM_CONFIG_DIR` puts the settings file somewhere else, so a test run
//!   doesn't touch the real one.

pub mod catalog;
pub mod clipboard;
pub mod commands;
pub mod detect;
#[cfg(feature = "leak-drill")]
mod drill;
pub mod settings;
pub mod state;
pub mod worker;

use std::path::PathBuf;

use tauri::{Emitter, Manager};

use crate::settings::Settings;
use crate::state::{AppState, Paths};

/// Emitted once the start model has loaded or failed, with the new status.
pub const MODEL_EVENT: &str = "model-changed";

pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let paths = paths(app.path())?;
            let state = AppState::new(paths);
            if let Some(window) = app.get_webview_window("main") {
                protect(&window, &state.settings());
            }
            let start = state.start_model();
            app.manage(state);
            if let Some(id) = start {
                let handle = app.handle().clone();
                app.state::<AppState>().load_model(id, move |_| {
                    let status = handle.state::<AppState>().status();
                    let _ = handle.emit(MODEL_EVENT, status);
                });
            }
            Ok(())
        })
        .invoke_handler(handlers())
        .build(tauri::generate_context!())
        .expect("the dolm window failed to start")
        .run(|_, event| {
            if let tauri::RunEvent::Exit = event {
                clipboard::clear_pending();
            }
        });
}

/// Keep the window out of screenshots and screen sharing, unless the
/// settings allow it. Windows and macOS honour this; Linux has no such
/// thing, and there it does nothing.
pub(crate) fn protect<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>, settings: &Settings) {
    if let Err(e) = window.set_content_protected(!settings.screen_capture) {
        eprintln!("dolm: couldn't set the window's capture protection: {e}");
    }
}

/// The commands the window may call. The IPC tests use the same list.
pub fn handlers<R: tauri::Runtime>()
-> impl Fn(tauri::ipc::Invoke<R>) -> bool + Send + Sync + 'static {
    tauri::generate_handler![
        commands::startup,
        commands::models,
        commands::status,
        commands::load_model,
        commands::translate,
        commands::retry_unit,
        commands::cancel,
        commands::detect_language,
        commands::save_settings,
        commands::copy_text,
        commands::import_model,
        commands::open_file,
        commands::check_glossary,
    ]
}

fn paths<R: tauri::Runtime>(resolver: &tauri::path::PathResolver<R>) -> tauri::Result<Paths> {
    let env = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let config = match env("DOLM_CONFIG_DIR") {
        Some(dir) => dir,
        None => resolver.app_config_dir()?,
    };
    Ok(Paths {
        settings: config.join("settings.toml"),
        default_models: resolver.app_data_dir()?.join("models"),
        forced_models: env("DOLM_MODELS_DIR"),
        mock: std::env::var("DOLM_ENGINE").is_ok_and(|v| v == "mock"),
    })
}
