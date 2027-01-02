//! `dolm glossary`: look at a glossary file before a translation uses it.

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result};
use dolm_core::Lang;
use dolm_glossary::Glossary;

#[derive(clap::Subcommand)]
pub enum Command {
    /// Read a glossary and count what's in it. Prints no terms.
    Check {
        /// The glossary, as CSV (.csv, .tsv, .txt) or TBX (.tbx, .xml).
        path: PathBuf,
    },
}

pub fn run(cmd: Command) -> Result<ExitCode> {
    match cmd {
        Command::Check { path } => {
            let glossary =
                Glossary::load(&path).with_context(|| format!("reading {}", path.display()))?;
            println!("entries:  {}", glossary.len());
            println!(
                "skipped:  {} (no term in one of the languages)",
                glossary.skipped()
            );
            for lang in Lang::ALL {
                let terms: usize = glossary.entries().iter().map(|e| e.terms(lang).len()).sum();
                let variants = glossary
                    .entries()
                    .iter()
                    .filter(|e| e.terms(lang).len() > 1)
                    .count();
                println!(
                    "{}:       {terms} terms, {variants} entries with more than one",
                    lang.code()
                );
            }
            Ok(if glossary.is_empty() {
                eprintln!("error: the glossary has no entries");
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            })
        }
    }
}
