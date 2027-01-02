//! `dolm`, the command line.
//!
//! It translates a text with a verified model, manages the models directory,
//! and benchmarks a model on a test set for the evaluation lab. The desktop
//! app arrives in Phase 3 and uses the same crates underneath.

mod bench;
#[cfg(feature = "leak-drill")]
mod drill;
#[cfg(feature = "llama")]
mod load;
mod models;
mod pipeline;
mod translate;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "dolm",
    version,
    about = "Local translation for confidential text"
)]
struct Cli {
    /// The model manifest.
    #[arg(
        long,
        global = true,
        env = "DOLM_MANIFEST",
        default_value = "models.toml"
    )]
    manifest: PathBuf,

    /// Directory that holds the model files.
    #[arg(long, global = true, env = "DOLM_MODELS_DIR", default_value = "models")]
    models_dir: PathBuf,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Translate text from a file or standard input.
    Translate(translate::Args),
    /// List, import and inspect models.
    #[command(subcommand)]
    Models(models::Command),
    /// Translate a test set and record the output and the timings.
    Bench(bench::Args),
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Translate(args) => translate::run(&cli.manifest, &cli.models_dir, args),
        Command::Models(cmd) => models::run(&cli.manifest, &cli.models_dir, cmd),
        Command::Bench(args) => bench::run(&cli.manifest, &cli.models_dir, args),
    };
    match result {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}
