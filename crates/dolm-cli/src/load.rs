//! Loading a model from the manifest, shared by `translate` and `bench`.

use std::path::Path;

use anyhow::{Context, Result};
use dolm_engine::{EngineConfig, LlamaEngine};
use dolm_models::ModelEntry;
use dolm_models::verify::{self, Stamp};

/// A model that passed the manifest check and loaded.
pub struct Verified {
    pub entry: ModelEntry,
    pub stamp: Stamp,
    pub engine: LlamaEngine,
}

/// Look `id` up in the manifest, check the file against its stamp, and load
/// it. A file that hasn't been imported, or changed since, doesn't load.
pub fn verified(
    manifest: &Path,
    models_dir: &Path,
    id: &str,
    config: EngineConfig,
) -> Result<Verified> {
    let manifest = dolm_models::Manifest::load(manifest)?;
    let entry = crate::models::entry(&manifest, id)?.clone();
    let path = models_dir.join(&entry.file);
    let stamp =
        verify::check(&entry, &path).with_context(|| format!("model {} isn't ready", entry.id))?;
    let engine = LlamaEngine::load(&path, entry.family, config)?;
    Ok(Verified {
        entry,
        stamp,
        engine,
    })
}

pub fn gib(bytes: u64) -> f64 {
    bytes as f64 / f64::from(1u32 << 30)
}
