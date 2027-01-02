//! The commands the UI can call. Each one is a thin wrapper around
//! [`AppState`]; the work and the tests are there.

use std::path::PathBuf;
use std::time::Duration;

use dolm_core::{Lang, LangPair};
use tauri::ipc::Channel;
use tauri::{Runtime, State, WebviewWindow};
use zeroize::Zeroize;

use crate::catalog::{ModelRow, ModelStatus};
use crate::settings::Settings;
use crate::state::{AppState, GlossaryInfo, OpenedFile, Startup};
use crate::worker::{JobEvent, JobId, Status};

/// Everything the window needs to draw itself, once at start.
#[tauri::command]
pub fn startup(state: State<'_, AppState>) -> Startup {
    let loading = state.status().loading;
    state.startup(loading)
}

#[tauri::command]
pub fn models(state: State<'_, AppState>) -> Vec<ModelRow> {
    state.models()
}

#[tauri::command]
pub fn status(state: State<'_, AppState>) -> Status {
    state.status()
}

/// Load a model, dropping the current one first. Resolves once it's loaded.
#[tauri::command]
pub async fn load_model(state: State<'_, AppState>, id: String) -> Result<ModelStatus, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    state.load_model(id.clone(), move |r| {
        let _ = tx.send(r);
    });
    let loaded = tauri::async_runtime::spawn_blocking(move || rx.recv())
        .await
        .map_err(|e| e.to_string())?
        .map_err(|_| "the engine thread stopped".to_owned())??;
    state.remember_model(&id)?;
    Ok(loaded)
}

/// Start a translation. Its text and progress arrive on `on_event`; the
/// returned id is for [`cancel`].
#[tauri::command]
pub fn translate(
    state: State<'_, AppState>,
    text: String,
    from: String,
    to: String,
    markdown: bool,
    on_event: Channel<JobEvent>,
) -> Result<JobId, String> {
    let pair = pair(&from, &to)?;
    state.translate(text, pair, markdown, move |event| {
        // A closed window can't take events any more, and there's nobody
        // left to tell.
        let _ = on_event.send(event);
    })
}

/// Translate one paragraph again with glossary terms pinned. `start` and
/// `end` are the paragraph's place in `text` in UTF-16 code units, as a
/// flag gave them. Its new translation arrives on `on_event` like a job's.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub fn retry_unit(
    state: State<'_, AppState>,
    text: String,
    from: String,
    to: String,
    markdown: bool,
    start: usize,
    end: usize,
    pin: Vec<usize>,
    on_event: Channel<JobEvent>,
) -> Result<JobId, String> {
    let pair = pair(&from, &to)?;
    state.retry_unit(text, pair, markdown, start, end, pin, move |event| {
        let _ = on_event.send(event);
    })
}

/// Read a glossary file and say how many entries it has.
#[tauri::command]
pub fn check_glossary(path: PathBuf) -> Result<GlossaryInfo, String> {
    crate::state::check_glossary(&path)
}

#[tauri::command]
pub fn cancel(state: State<'_, AppState>, job: JobId) -> bool {
    state.cancel(job)
}

/// `de`, `en`, or nothing if the text doesn't say clearly.
#[tauri::command]
pub fn detect_language(text: String) -> Option<&'static str> {
    crate::detect::language(&text).map(Lang::code)
}

#[tauri::command]
pub fn save_settings<R: Runtime>(
    window: WebviewWindow<R>,
    state: State<'_, AppState>,
    settings: Settings,
) -> Result<Startup, String> {
    let startup = state.save_settings(settings)?;
    crate::protect(&window, &startup.settings);
    Ok(startup)
}

/// Copy a translation to the clipboard, where this platform lets the app do
/// it privately. `false` means the UI has to copy it itself.
#[tauri::command]
pub fn copy_text(state: State<'_, AppState>, mut text: String) -> Result<bool, String> {
    let clear_after = Duration::from_secs(state.settings().clipboard_clear_seconds.into());
    let copied = crate::clipboard::copy(&text, clear_after);
    text.zeroize();
    copied
}

/// Hash a model file and stamp it. `on_progress` gets the fraction done.
/// Hashing several gigabytes takes a while, so it runs off the async threads.
#[tauri::command]
pub async fn import_model(
    state: State<'_, AppState>,
    id: String,
    on_progress: Channel<f64>,
) -> Result<Vec<ModelRow>, String> {
    let catalog = state.catalog();
    tauri::async_runtime::spawn_blocking(move || {
        let mut last = -1.0;
        catalog.import(&id, |done, total| {
            let fraction = if total == 0 {
                1.0
            } else {
                done as f64 / total as f64
            };
            if fraction - last >= 0.01 || done == total {
                last = fraction;
                let _ = on_progress.send(fraction);
            }
        })
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(state.models())
}

/// Read a `.txt` or `.md` file that was dropped on the window.
#[tauri::command]
pub fn open_file(path: PathBuf) -> Result<OpenedFile, String> {
    crate::state::open_file(&path)
}

fn pair(from: &str, to: &str) -> Result<LangPair, String> {
    let from: Lang = from
        .parse()
        .map_err(|e: dolm_core::ParseLangError| e.to_string())?;
    let to: Lang = to
        .parse()
        .map_err(|e: dolm_core::ParseLangError| e.to_string())?;
    LangPair::new(from, to).map_err(|e| e.to_string())
}
