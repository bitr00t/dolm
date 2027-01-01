//! The models the app knows about, and loading one of them.
//!
//! The manifest is compiled into the binary, so the pins the app checks
//! against can't be edited next to it. Model files live in one directory,
//! the same layout `dolm models` uses.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use dolm_engine::{Engine, MockEngine};
use dolm_models::verify::{self, VerifyError};
use dolm_models::{Family, Manifest, ModelEntry};
use serde::Serialize;

/// The manifest from the repository root, as it was when the app was built.
pub const MANIFEST: &str = include_str!("../../../models.toml");

/// The id that stands for the mock engine. It's never in the manifest.
pub const MOCK_ID: &str = "mock";

/// One row of the model list.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ModelRow {
    pub id: String,
    pub family: String,
    pub quant: String,
    pub params: String,
    pub state: ModelState,
}

/// Whether a model can be loaded, and if not, why.
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ModelState {
    /// The file passed `dolm models import` and hasn't changed since.
    Ready,
    /// The file is there but was never checked.
    NotImported,
    /// The file changed after it was checked.
    Changed,
    /// No file in the models directory.
    Missing,
    /// The manifest has no hash for it yet.
    Unpinned,
    /// The stamp is unreadable or the file can't be read.
    Broken,
}

/// What the status bar shows about the loaded model.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ModelStatus {
    pub id: String,
    pub name: String,
    pub quant: String,
    pub gpu: Option<String>,
    pub gpu_layers: Option<u32>,
    pub layers: Option<u32>,
    pub vram_bytes: Option<u64>,
    pub load_ms: f64,
}

/// A model that loaded, and what it cost.
pub struct Loaded {
    pub engine: Box<dyn Engine>,
    pub status: ModelStatus,
}

/// How to turn a model id into an engine. The worker thread calls it, so the
/// engine gets created on the thread that owns it.
pub trait Loader: Send + 'static {
    fn load(&self, id: &str) -> Result<Loaded, String>;
}

/// Engine settings that come from the user's settings file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tuning {
    pub gpu_layers: Option<u32>,
    pub context_tokens: u32,
}

/// The real catalog: the compiled-in manifest and a models directory.
#[derive(Clone, Debug)]
pub struct Catalog {
    manifest: Arc<Manifest>,
    dir: PathBuf,
    tuning: Tuning,
    /// Offer the mock engine, for the end-to-end tests.
    mock: bool,
}

impl Catalog {
    pub fn new(dir: PathBuf, tuning: Tuning, mock: bool) -> Self {
        let manifest = Manifest::parse(MANIFEST).expect("the compiled-in manifest parses");
        Self {
            manifest: Arc::new(manifest),
            dir,
            tuning,
            mock,
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Every translation model in the manifest, with its state. Gemma 3 is
    /// only the control for the evaluation, so it's left out.
    pub fn rows(&self) -> Vec<ModelRow> {
        let mut rows: Vec<ModelRow> = self
            .manifest
            .models()
            .iter()
            .filter(|m| m.family != Family::Gemma3)
            .map(|m| ModelRow {
                id: m.id.clone(),
                family: m.family.name().to_owned(),
                quant: m.quant.clone(),
                params: m.params.clone(),
                state: state(m, &self.dir.join(&m.file)),
            })
            .collect();
        if self.mock {
            rows.insert(0, mock_row());
        }
        rows
    }

    /// Hash a model file in full and stamp it, the way `dolm models import`
    /// does. Takes a while for a file of several gigabytes.
    pub fn import(&self, id: &str, progress: impl FnMut(u64, u64)) -> Result<(), String> {
        let entry = self.entry(id)?;
        verify::import(entry, &self.dir.join(&entry.file), progress)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn entry(&self, id: &str) -> Result<&ModelEntry, String> {
        self.manifest
            .find(id)
            .ok_or_else(|| format!("no model {id:?} in the manifest"))
    }
}

impl Loader for Catalog {
    fn load(&self, id: &str) -> Result<Loaded, String> {
        if id == MOCK_ID && self.mock {
            return Ok(mock());
        }
        let entry = self.entry(id)?;
        let path = self.dir.join(&entry.file);
        verify::check(entry, &path).map_err(|e| e.to_string())?;
        load_llama(entry, &path, self.tuning)
    }
}

#[cfg(feature = "llama")]
fn load_llama(entry: &ModelEntry, path: &Path, tuning: Tuning) -> Result<Loaded, String> {
    use dolm_engine::{EngineConfig, LlamaEngine};

    let config = EngineConfig {
        gpu_layers: tuning.gpu_layers,
        context_tokens: tuning.context_tokens,
        ..EngineConfig::default()
    };
    let engine = LlamaEngine::load(path, entry.family, config).map_err(|e| e.to_string())?;
    let info = engine.load_info().clone();
    Ok(Loaded {
        status: ModelStatus {
            id: entry.id.clone(),
            name: format!("{} {}", entry.family.name(), entry.params),
            quant: entry.quant.clone(),
            gpu: info.gpu,
            gpu_layers: Some(info.gpu_layers),
            layers: Some(info.layers),
            vram_bytes: info.vram_bytes,
            load_ms: info.load_ms,
        },
        engine: Box::new(engine),
    })
}

#[cfg(not(feature = "llama"))]
fn load_llama(entry: &ModelEntry, _: &Path, _: Tuning) -> Result<Loaded, String> {
    Err(format!(
        "this build has no llama.cpp backend, so {} can't load",
        entry.id
    ))
}

fn state(entry: &ModelEntry, path: &Path) -> ModelState {
    if !path.exists() {
        return ModelState::Missing;
    }
    if entry.pin().is_none() {
        return ModelState::Unpinned;
    }
    match verify::check(entry, path) {
        Ok(_) => ModelState::Ready,
        Err(VerifyError::NotImported(_)) => ModelState::NotImported,
        Err(VerifyError::Stale(_)) => ModelState::Changed,
        Err(_) => ModelState::Broken,
    }
}

fn mock_row() -> ModelRow {
    ModelRow {
        id: MOCK_ID.into(),
        family: "mock".into(),
        quant: "none".into(),
        params: "0".into(),
        state: ModelState::Ready,
    }
}

/// The mock engine, slowed down to a few hundred words a second so a cancel
/// has something to stop.
pub fn mock() -> Loaded {
    Loaded {
        engine: Box::new(MockEngine::with_delay(std::time::Duration::from_millis(5))),
        status: ModelStatus {
            id: MOCK_ID.into(),
            name: "mock engine".into(),
            quant: "none".into(),
            ..ModelStatus::default()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tuning() -> Tuning {
        Tuning {
            gpu_layers: None,
            context_tokens: 4096,
        }
    }

    #[test]
    fn the_compiled_in_manifest_lists_the_translators() {
        let dir = tempfile::tempdir().unwrap();
        let rows = Catalog::new(dir.path().into(), tuning(), false).rows();
        assert!(rows.iter().any(|r| r.id == "hy-mt2-7b-q4_k_m"));
        assert!(rows.iter().all(|r| r.family != "gemma3"));
        assert!(rows.iter().all(|r| r.state == ModelState::Missing));
    }

    #[test]
    fn the_mock_only_shows_up_when_asked_for() {
        let dir = tempfile::tempdir().unwrap();
        let without = Catalog::new(dir.path().into(), tuning(), false);
        assert!(without.rows().iter().all(|r| r.id != MOCK_ID));
        assert!(without.load(MOCK_ID).is_err());

        let with = Catalog::new(dir.path().into(), tuning(), true);
        assert_eq!(with.rows()[0].id, MOCK_ID);
        assert_eq!(with.load(MOCK_ID).unwrap().status.id, MOCK_ID);
    }

    #[test]
    fn a_file_that_was_never_imported_doesnt_load() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = Catalog::new(dir.path().into(), tuning(), false);
        let entry = catalog.entry("hy-mt2-7b-q4_k_m").unwrap().clone();
        std::fs::write(dir.path().join(&entry.file), b"not a model").unwrap();
        let row = catalog
            .rows()
            .into_iter()
            .find(|r| r.id == entry.id)
            .unwrap();
        assert_eq!(row.state, ModelState::NotImported);
        let err = catalog.load(&entry.id).err().unwrap();
        assert!(err.contains("imported"), "{err}");
    }
}
