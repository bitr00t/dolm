use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result};
use dolm_core::{Lang, LangPair, SecretText};
use dolm_engine::{CancelToken, Engine, Finish, MockEngine, Request, Stats, Translation};

#[derive(clap::Args)]
pub struct Args {
    /// Model id from the manifest, or `mock` for the test engine.
    #[arg(long, short)]
    model: String,
    /// Source language (de, en).
    #[arg(long)]
    from: Lang,
    /// Target language (de, en).
    #[arg(long)]
    to: Lang,
    /// Read the text from this file instead of standard input.
    #[arg(long, short)]
    input: Option<PathBuf>,
    /// Layers to put on the GPU. Leave it out to offload all of them.
    #[arg(long)]
    gpu_layers: Option<u32>,
    /// Context size in tokens, prompt and answer together.
    #[arg(long, default_value_t = 4096)]
    context: u32,
    /// Stop after this many generated tokens.
    #[arg(long, default_value_t = 2048)]
    max_tokens: u32,
    /// CPU threads. Leave it out for half the logical cores.
    #[arg(long)]
    threads: Option<i32>,
    /// Print load and generation statistics to standard error.
    #[arg(long)]
    stats: bool,
    /// Pass llama.cpp's own log output through.
    #[arg(long)]
    llama_logs: bool,
}

pub fn run(manifest: &Path, models_dir: &Path, args: Args) -> Result<ExitCode> {
    let pair = LangPair::new(args.from, args.to)?;
    let text = read_input(args.input.as_deref())?;

    let mut engine = load_engine(manifest, models_dir, &args)?;
    if args.stats {
        eprintln!("engine:           {}", engine.name());
    }

    let request = Request {
        pair,
        text: &text,
        max_new_tokens: args.max_tokens,
        cancel: CancelToken::new(),
    };
    let mut stdout = std::io::stdout().lock();
    let mut write_error = None;
    let translation = engine.translate(&request, &mut |piece| {
        if write_error.is_none()
            && let Err(e) = stdout
                .write_all(piece.as_bytes())
                .and_then(|()| stdout.flush())
        {
            write_error = Some(e);
        }
    })?;
    if let Some(e) = write_error {
        return Err(e).context("writing the translation");
    }
    if !translation.text.expose().ends_with('\n') {
        writeln!(stdout)?;
    }

    if args.stats {
        print_stats(&translation);
    }
    if translation.finish == Finish::Length {
        eprintln!("warning: stopped at the token limit, the translation is probably cut off");
    }
    Ok(ExitCode::SUCCESS)
}

fn read_input(path: Option<&Path>) -> Result<SecretText> {
    let mut bytes = Vec::new();
    match path {
        Some(path) => {
            bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        }
        None => {
            std::io::stdin()
                .read_to_end(&mut bytes)
                .context("reading standard input")?;
        }
    }
    // A UTF-8 byte order mark is common in files saved on Windows.
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let text = String::from_utf8(bytes.to_vec()).context("the input isn't valid UTF-8")?;
    Ok(SecretText::new(text))
}

fn load_engine(manifest: &Path, models_dir: &Path, args: &Args) -> Result<Box<dyn Engine>> {
    if args.model == "mock" {
        return Ok(Box::new(MockEngine::new()));
    }
    load_llama(manifest, models_dir, args)
}

#[cfg(feature = "llama")]
fn load_llama(manifest: &Path, models_dir: &Path, args: &Args) -> Result<Box<dyn Engine>> {
    use dolm_engine::{EngineConfig, LlamaEngine};

    let manifest = dolm_models::Manifest::load(manifest)?;
    let entry = crate::models::entry(&manifest, &args.model)?;
    let path = models_dir.join(&entry.file);
    dolm_models::verify::check(entry, &path)
        .with_context(|| format!("model {} isn't ready", entry.id))?;

    let config = EngineConfig {
        gpu_layers: args.gpu_layers,
        context_tokens: args.context,
        threads: args.threads,
        llama_logs: args.llama_logs,
    };
    let engine = LlamaEngine::load(&path, entry.family, config)?;
    if args.stats {
        let load = engine.load_info();
        eprintln!("load:             {:.0} ms", load.load_ms);
        eprintln!(
            "gpu:              {}",
            load.gpu.as_deref().unwrap_or("none")
        );
        eprintln!("gpu layers:       {}/{}", load.gpu_layers, load.layers);
        match load.vram_bytes {
            Some(bytes) => eprintln!("vram for weights: {:.2} GiB (estimate)", gib(bytes)),
            None => eprintln!("vram for weights: n/a"),
        }
    }
    Ok(Box::new(engine))
}

#[cfg(not(feature = "llama"))]
fn load_llama(_: &Path, _: &Path, _: &Args) -> Result<Box<dyn Engine>> {
    anyhow::bail!("this build has no llama.cpp backend; only `--model mock` works")
}

fn print_stats(t: &Translation) {
    let Stats {
        prompt_tokens,
        generated_tokens,
        context_ms,
        prompt_ms,
        first_token_ms,
        generate_ms,
    } = t.stats;
    let rate = |r: Option<f64>| r.map_or_else(|| "n/a".to_owned(), |r| format!("{r:.1} tok/s"));
    eprintln!("context setup:    {context_ms:.0} ms");
    eprintln!(
        "prompt:           {prompt_tokens} tokens in {prompt_ms:.0} ms ({})",
        rate(t.stats.prompt_tokens_per_second())
    );
    if let Some(ms) = first_token_ms {
        eprintln!("first token after {ms:.0} ms");
    }
    eprintln!(
        "generated:        {generated_tokens} tokens in {generate_ms:.0} ms ({})",
        rate(t.stats.tokens_per_second())
    );
    eprintln!("finished:         {:?}", t.finish);
}

#[cfg(feature = "llama")]
fn gib(bytes: u64) -> f64 {
    bytes as f64 / f64::from(1u32 << 30)
}
