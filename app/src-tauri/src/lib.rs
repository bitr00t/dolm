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
pub mod commands;
pub mod detect;
#[cfg(feature = "leak-drill")]
mod drill;
pub mod settings;
pub mod state;
pub mod worker;

use std::path::PathBuf;

use tauri::{Emitter, Manager};

use crate::state::{AppState, Paths};

/// Emitted once the start model has loaded or failed, with the new status.
pub const MODEL_EVENT: &str = "model-changed";

pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let paths = paths(app.path())?;
            let state = AppState::new(paths);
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
        .run(tauri::generate_context!())
        .expect("the dolm window failed to start");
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
        commands::cancel,
        commands::detect_language,
        commands::save_settings,
        commands::import_model,
        commands::open_file,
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
