//! Everything the commands share: the worker, the settings and the catalog.
//!
//! The commands in `commands.rs` are thin wrappers around the methods here,
//! so the tests can drive the app without a window.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use dolm_core::{LangPair, SecretText};
use dolm_glossary::Glossary;
use dolm_segment::Format;
use serde::{Deserialize, Serialize};

use crate::catalog::{Catalog, Loaded, Loader, MOCK_ID, ModelRow, ModelStatus, Tuning};
use crate::settings::Settings;
use crate::worker::{Job, JobEvent, JobId, Retry, Status, Worker, from_utf16};

/// Files bigger than this don't get opened by drag and drop. Twenty pages
/// of text are about 60 KB, so this leaves a lot of room.
pub const MAX_FILE_BYTES: u64 = 5 << 20;

/// Where the app keeps things, and whether it runs on the mock engine.
#[derive(Clone, Debug)]
pub struct Paths {
    pub settings: PathBuf,
    /// The models directory when the settings don't name one.
    pub default_models: PathBuf,
    /// A models directory that wins over the settings, from the environment.
    pub forced_models: Option<PathBuf>,
    pub mock: bool,
}

/// What the UI needs once at start.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Startup {
    pub settings: Settings,
    /// Set when the settings file didn't parse.
    pub settings_error: Option<String>,
    pub models_dir: PathBuf,
    pub models: Vec<ModelRow>,
    pub status: Status,
    /// The model the app starts loading right away, if any.
    pub loading: Option<String>,
}

/// What's in a glossary file, for the settings dialog.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GlossaryInfo {
    pub entries: usize,
    pub skipped: usize,
}

/// A text file dropped on the window.
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenedFile {
    pub text: String,
    pub markdown: bool,
}

/// The catalog behind a lock, so a change in the settings reaches the
/// worker's next load.
#[derive(Clone)]
struct SharedCatalog(Arc<Mutex<Catalog>>);

impl Loader for SharedCatalog {
    fn load(&self, id: &str) -> Result<Loaded, String> {
        let catalog = lock(&self.0).clone();
        catalog.load(id)
    }
}

pub struct AppState {
    worker: Worker,
    catalog: SharedCatalog,
    settings: Mutex<Settings>,
    settings_error: Option<String>,
    paths: Paths,
}

impl AppState {
    pub fn new(paths: Paths) -> Self {
        let (settings, settings_error) = Settings::load(&paths.settings);
        let catalog = SharedCatalog(Arc::new(Mutex::new(catalog_for(&settings, &paths))));
        Self {
            worker: Worker::start(catalog.clone()),
            catalog,
            settings: Mutex::new(settings),
            settings_error,
            paths,
        }
    }

    /// The model to load at start: the mock in mock mode, otherwise the one
    /// in the settings if its file is ready.
    pub fn start_model(&self) -> Option<String> {
        if self.paths.mock {
            return Some(MOCK_ID.into());
        }
        let wanted = lock(&self.settings).model.clone()?;
        self.models()
            .iter()
            .any(|m| m.id == wanted && m.state == crate::catalog::ModelState::Ready)
            .then_some(wanted)
    }

    pub fn startup(&self, loading: Option<String>) -> Startup {
        // One lock at a time: a guard inside the struct literal would live
        // until the end of it, and `models()` takes the same lock.
        let settings = lock(&self.settings).clone();
        let models_dir = lock(&self.catalog.0).dir().to_owned();
        Startup {
            settings,
            settings_error: self.settings_error.clone(),
            models_dir,
            models: self.models(),
            status: self.worker.status(),
            loading,
        }
    }

    pub fn models(&self) -> Vec<ModelRow> {
        lock(&self.catalog.0).rows()
    }

    pub fn status(&self) -> Status {
        self.worker.status()
    }

    /// Start loading `id`. `done` runs once the worker has it, or failed.
    pub fn load_model(
        &self,
        id: String,
        done: impl FnOnce(Result<ModelStatus, String>) + Send + 'static,
    ) {
        self.worker.load(id, done);
    }

    /// Remember `id` as the model to start with next time.
    pub fn remember_model(&self, id: &str) -> Result<(), String> {
        if id == MOCK_ID {
            return Ok(());
        }
        let mut settings = lock(&self.settings);
        settings.model = Some(id.to_owned());
        settings.save(&self.paths.settings)
    }

    pub fn translate(
        &self,
        text: String,
        pair: LangPair,
        markdown: bool,
        sink: impl FnMut(JobEvent) + Send + 'static,
    ) -> Result<JobId, String> {
        let job = self.job(text, pair, markdown)?;
        Ok(self.worker.translate(job, sink))
    }

    /// Translate one paragraph of `text` again, the one at `start..end` in
    /// UTF-16 code units, with the glossary entries in `pin` pinned.
    #[allow(clippy::too_many_arguments)]
    pub fn retry_unit(
        &self,
        text: String,
        pair: LangPair,
        markdown: bool,
        start: usize,
        end: usize,
        pin: Vec<usize>,
        sink: impl FnMut(JobEvent) + Send + 'static,
    ) -> Result<JobId, String> {
        let range = match (from_utf16(&text, start), from_utf16(&text, end)) {
            (Some(s), Some(e)) if s < e => s..e,
            _ => return Err("that paragraph isn't in the text".into()),
        };
        let mut job = self.job(text, pair, markdown)?;
        if job.glossary.is_none() {
            return Err("there's no glossary to pin terms from".into());
        }
        job.retry = Some(Retry { range, pin });
        Ok(self.worker.translate(job, sink))
    }

    fn job(&self, text: String, pair: LangPair, markdown: bool) -> Result<Job, String> {
        if text.trim().is_empty() {
            return Err("there's nothing to translate".into());
        }
        let settings = self.settings();
        // Read for every job, so an edited glossary counts right away.
        let glossary = match &settings.glossary {
            Some(path) => Some(Arc::new(read_glossary(path)?)),
            None => None,
        };
        Ok(Job {
            pair,
            text: SecretText::new(text),
            format: if markdown {
                Format::Markdown
            } else {
                Format::Plain
            },
            glossary,
            pin_missed: settings.pin_missed_terms,
            retry: None,
        })
    }

    pub fn cancel(&self, job: JobId) -> bool {
        self.worker.cancel(job)
    }

    /// Check and store new settings. Engine settings apply from the next
    /// model load.
    pub fn save_settings(&self, new: Settings) -> Result<Startup, String> {
        new.validate()?;
        new.save(&self.paths.settings)?;
        *lock(&self.catalog.0) = catalog_for(&new, &self.paths);
        *lock(&self.settings) = new;
        Ok(self.startup(None))
    }

    /// A copy of the settings as they stand.
    pub fn settings(&self) -> Settings {
        lock(&self.settings).clone()
    }

    /// A copy of the catalog as it stands, for work that runs elsewhere.
    pub fn catalog(&self) -> Catalog {
        lock(&self.catalog.0).clone()
    }
}

fn catalog_for(settings: &Settings, paths: &Paths) -> Catalog {
    let dir = paths
        .forced_models
        .clone()
        .or_else(|| settings.models_dir.clone())
        .unwrap_or_else(|| paths.default_models.clone());
    let tuning = Tuning {
        gpu_layers: settings.gpu_layers,
        context_tokens: settings.context_tokens,
    };
    Catalog::new(dir, tuning, paths.mock)
}

/// Read a glossary file and count what's in it.
pub fn check_glossary(path: &Path) -> Result<GlossaryInfo, String> {
    let glossary = read_glossary(path)?;
    Ok(GlossaryInfo {
        entries: glossary.len(),
        skipped: glossary.skipped(),
    })
}

fn read_glossary(path: &Path) -> Result<Glossary, String> {
    let glossary =
        Glossary::load(path).map_err(|e| format!("the glossary {}: {e}", path.display()))?;
    if glossary.is_empty() {
        return Err(format!("the glossary {} has no entries", path.display()));
    }
    Ok(glossary)
}

/// Read a dropped file: plain text or Markdown, UTF-8, not too big.
pub fn open_file(path: &Path) -> Result<OpenedFile, String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    let markdown = match ext.as_deref() {
        Some("md" | "markdown") => true,
        Some("txt") => false,
        _ => return Err("only .txt and .md files can be opened".into()),
    };
    let size = std::fs::metadata(path)
        .map_err(|e| format!("can't read the file: {e}"))?
        .len();
    if size > MAX_FILE_BYTES {
        return Err(format!(
            "the file is {} MB; dolm opens files up to {} MB",
            size >> 20,
            MAX_FILE_BYTES >> 20
        ));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("can't read the file: {e}"))?;
    let text = String::from_utf8(bytes).map_err(|_| "the file isn't UTF-8 text".to_owned())?;
    // A byte order mark isn't part of the text.
    let text = text
        .strip_prefix('\u{feff}')
        .map(str::to_owned)
        .unwrap_or(text);
    Ok(OpenedFile { text, markdown })
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use dolm_core::Lang;

    use super::*;

    fn state(dir: &Path, mock: bool) -> AppState {
        AppState::new(Paths {
            settings: dir.join("settings.toml"),
            default_models: dir.join("models"),
            forced_models: None,
            mock,
        })
    }

    fn pair() -> LangPair {
        LangPair::new(Lang::En, Lang::De).unwrap()
    }

    #[test]
    fn mock_mode_starts_the_mock_and_the_normal_mode_waits_for_a_ready_file() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            state(dir.path(), true).start_model().as_deref(),
            Some(MOCK_ID)
        );
        // The default model's file isn't there, so nothing loads.
        assert_eq!(state(dir.path(), false).start_model(), None);
    }

    #[test]
    fn empty_text_isnt_a_job() {
        let dir = tempfile::tempdir().unwrap();
        let app = state(dir.path(), true);
        assert!(app.translate("  \n".into(), pair(), false, |_| {}).is_err());
    }

    #[test]
    fn a_translation_runs_end_to_end_on_the_mock() {
        let dir = tempfile::tempdir().unwrap();
        let app = state(dir.path(), true);
        let (tx, rx) = mpsc::channel();
        app.load_model(MOCK_ID.into(), move |r| tx.send(r).unwrap());
        rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();

        let (tx, rx) = mpsc::channel();
        app.translate("hello world".into(), pair(), false, move |e| {
            let _ = tx.send(e);
        })
        .unwrap();
        let mut text = String::new();
        loop {
            match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
                JobEvent::Text { text: t } => text.push_str(&t),
                JobEvent::Done { cancelled, .. } => {
                    assert!(!cancelled);
                    break;
                }
                JobEvent::Progress { .. } => {}
                JobEvent::Failed { message } => panic!("{message}"),
            }
        }
        assert_eq!(text, "[en->de] HELLO WORLD");
        assert!(app.status().last_job.is_some());
    }

    #[test]
    fn saving_settings_moves_the_models_directory() {
        let dir = tempfile::tempdir().unwrap();
        let app = state(dir.path(), false);
        let elsewhere = dir.path().join("elsewhere");
        let startup = app
            .save_settings(Settings {
                models_dir: Some(elsewhere.clone()),
                ..Settings::default()
            })
            .unwrap();
        assert_eq!(startup.models_dir, elsewhere);
        assert_eq!(
            Settings::load(&dir.path().join("settings.toml"))
                .0
                .models_dir,
            Some(elsewhere)
        );

        let bad = Settings {
            context_tokens: 1,
            ..Settings::default()
        };
        assert!(app.save_settings(bad).is_err());
    }

    #[test]
    fn the_mock_isnt_remembered_as_the_start_model() {
        let dir = tempfile::tempdir().unwrap();
        let app = state(dir.path(), true);
        app.remember_model(MOCK_ID).unwrap();
        assert!(!dir.path().join("settings.toml").exists());
        app.remember_model("hy-mt2-7b-q6_k").unwrap();
        let saved = Settings::load(&dir.path().join("settings.toml")).0;
        assert_eq!(saved.model.as_deref(), Some("hy-mt2-7b-q6_k"));
    }

    #[test]
    fn only_small_text_files_open() {
        let dir = tempfile::tempdir().unwrap();
        let md = dir.path().join("Vertrag.MD");
        std::fs::write(&md, "\u{feff}# Vertrag\n").unwrap();
        let opened = open_file(&md).unwrap();
        assert!(opened.markdown);
        assert_eq!(opened.text, "# Vertrag\n");

        let txt = dir.path().join("brief.txt");
        std::fs::write(&txt, "Hallo").unwrap();
        assert!(!open_file(&txt).unwrap().markdown);

        let docx = dir.path().join("brief.docx");
        std::fs::write(&docx, "PK").unwrap();
        assert!(open_file(&docx).is_err());

        let latin1 = dir.path().join("alt.txt");
        std::fs::write(&latin1, [0x4b, 0xfc, 0x6e]).unwrap();
        assert!(open_file(&latin1).err().unwrap().contains("UTF-8"));

        let big = dir.path().join("big.txt");
        std::fs::write(&big, vec![b'a'; (MAX_FILE_BYTES + 1) as usize]).unwrap();
        assert!(open_file(&big).err().unwrap().contains("MB"));
    }
}
