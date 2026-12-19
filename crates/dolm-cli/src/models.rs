use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use dolm_models::verify::{self, VerifyError};
use dolm_models::{Manifest, ModelEntry, Provenance};

#[derive(Subcommand)]
pub enum Command {
    /// Show every model in the manifest and whether it's ready to load.
    List,
    /// Hash a model file in full, check it against the manifest, and stamp it.
    Import {
        /// Model id from the manifest.
        id: String,
    },
    /// Read a model file's metadata without loading its weights.
    Inspect {
        /// Model id from the manifest.
        id: String,
    },
}

/// Exit code for an unpinned model: the file is fine, the manifest needs an
/// edit before it can be used.
const NEEDS_PIN: u8 = 2;

pub fn run(manifest: &Path, models_dir: &Path, command: Command) -> Result<ExitCode> {
    let manifest = Manifest::load(manifest)?;
    match command {
        Command::List => list(&manifest, models_dir),
        Command::Import { id } => import(entry(&manifest, &id)?, models_dir),
        Command::Inspect { id } => inspect(entry(&manifest, &id)?, models_dir),
    }
}

pub fn entry<'m>(manifest: &'m Manifest, id: &str) -> Result<&'m ModelEntry> {
    match manifest.find(id) {
        Some(entry) => Ok(entry),
        None => {
            let known: Vec<&str> = manifest.models().iter().map(|m| m.id.as_str()).collect();
            bail!(
                "no model {id:?} in the manifest; known ids: {}",
                known.join(", ")
            )
        }
    }
}

fn status(entry: &ModelEntry, models_dir: &Path) -> &'static str {
    let path = models_dir.join(&entry.file);
    if !path.exists() {
        return "missing";
    }
    if entry.pin().is_none() {
        return "unpinned";
    }
    match verify::check(entry, &path) {
        Ok(_) => "ready",
        Err(VerifyError::NotImported(_)) => "not imported",
        Err(VerifyError::Stale(_)) => "changed, import again",
        Err(_) => "error",
    }
}

fn list(manifest: &Manifest, models_dir: &Path) -> Result<ExitCode> {
    println!(
        "{:<28} {:<15} {:<7} {:<12} STATUS",
        "ID", "FAMILY", "QUANT", "SOURCE"
    );
    for m in manifest.models() {
        let source = match m.provenance {
            Provenance::Upstream => "upstream",
            Provenance::LocalBuild => "local build",
        };
        println!(
            "{:<28} {:<15} {:<7} {:<12} {}",
            m.id,
            m.family.name(),
            m.quant,
            source,
            status(m, models_dir)
        );
    }
    println!("\nmodels directory: {}", models_dir.display());
    Ok(ExitCode::SUCCESS)
}

fn import(entry: &ModelEntry, models_dir: &Path) -> Result<ExitCode> {
    let path = models_dir.join(&entry.file);
    eprintln!("hashing {} ...", path.display());
    let mut shown = 0;
    let progress = |done: u64, total: u64| {
        let percent = (done * 100).checked_div(total).unwrap_or(100);
        if percent >= shown + 10 || done == total {
            shown = percent - percent % 10;
            eprint!("\r{percent:>3}%");
            let _ = std::io::stderr().flush();
        }
    };
    let result = verify::import(entry, &path, progress);
    eprintln!();
    match result {
        Ok(stamp) => {
            println!("{}: verified, sha256 {}", entry.id, stamp.sha256);
            Ok(ExitCode::SUCCESS)
        }
        Err(VerifyError::Unpinned { id, size, sha256 }) => {
            println!(
                "{id} isn't pinned yet. If you built this file yourself from the official \
                 weights, add these two lines to its entry in the manifest, commit, and run \
                 the import again:\n\nsize = {size}\nsha256 = \"{sha256}\""
            );
            Ok(ExitCode::from(NEEDS_PIN))
        }
        Err(e) => Err(e).with_context(|| format!("importing {}", entry.id)),
    }
}

#[cfg(feature = "llama")]
fn inspect(entry: &ModelEntry, models_dir: &Path) -> Result<ExitCode> {
    let path = models_dir.join(&entry.file);
    let info = dolm_engine::inspect(&path)?;
    let unknown = || "unknown".to_owned();
    println!("file:            {}", path.display());
    println!("status:          {}", status(entry, models_dir));
    println!(
        "architecture:    {}",
        info.architecture.clone().unwrap_or_else(unknown)
    );
    println!(
        "trained context: {}",
        info.context_train.map_or_else(unknown, |n| n.to_string())
    );
    println!(
        "layers:          {}",
        info.layers.map_or_else(unknown, |n| n.to_string())
    );
    println!("eos token:       {} {:?}", info.eos.0, info.eos.1);
    println!("eot token:       {} {:?}", info.eot.0, info.eot.1);

    let expected = entry.family.spec().template_sha256;
    let verdict = match (&info.template_sha256, expected) {
        (None, _) => "no template embedded",
        (Some(_), None) => "no reference hash for this family",
        (Some(got), Some(want)) if got == want => {
            "matches the template the golden prompts were rendered from"
        }
        (Some(_), Some(_)) => "DIFFERS from the template the golden prompts were rendered from",
    };
    println!(
        "chat template:   {} ({verdict})",
        info.template_sha256.as_deref().unwrap_or("-")
    );
    Ok(ExitCode::SUCCESS)
}

#[cfg(not(feature = "llama"))]
fn inspect(_: &ModelEntry, _: &Path) -> Result<ExitCode> {
    bail!("this build has no llama.cpp backend; rebuild with the `llama` feature")
}
