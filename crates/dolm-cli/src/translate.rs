use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use dolm_core::{Lang, LangPair, SecretText};
use dolm_engine::{CancelToken, Engine, MockEngine};
use dolm_segment::{Event, Format, Totals};

use crate::pipeline::{FormatArg, PipelineArgs, describe};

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
    /// How the input is written. Leave it out to go by the file name: `.md`
    /// and `.markdown` files are Markdown, everything else is plain text.
    #[arg(long, value_enum)]
    format: Option<FormatArg>,
    #[command(flatten)]
    pipeline: PipelineArgs,
    /// Layers to put on the GPU. Leave it out to offload all of them.
    #[arg(long)]
    gpu_layers: Option<u32>,
    /// Context size in tokens, prompt and answer together.
    #[arg(long, default_value_t = 4096)]
    context: u32,
    /// CPU threads. Leave it out for half the logical cores.
    #[arg(long)]
    threads: Option<i32>,
    /// Print load and generation statistics, and progress, to standard error.
    #[arg(long)]
    stats: bool,
    /// Write the statistics and the flags as JSON to this file. It holds
    /// counts and line numbers, never text.
    #[arg(long)]
    report: Option<PathBuf>,
    /// Pass llama.cpp's own log output through.
    #[arg(long)]
    llama_logs: bool,
}

pub fn run(manifest: &Path, models_dir: &Path, args: Args) -> Result<ExitCode> {
    let pair = LangPair::new(args.from, args.to)?;
    let text = read_input(args.input.as_deref())?;
    if text.expose().trim().is_empty() {
        bail!("there's nothing to translate: the text is empty or only whitespace");
    }
    let format = match args.format {
        Some(FormatArg::Plain) => Format::Plain,
        Some(FormatArg::Markdown) => Format::Markdown,
        None => format_from_name(args.input.as_deref()),
    };
    let options = args.pipeline.options(format)?;

    let mut engine = load_engine(manifest, models_dir, &args)?;
    if args.stats {
        eprintln!("engine:           {}", engine.name());
        if let Some(g) = &options.glossary {
            eprintln!(
                "glossary:         {} entries, {}",
                g.len(),
                if engine.takes_terms() {
                    "in the prompt and checked"
                } else {
                    "checked only; this model has no prompt for terms"
                }
            );
        }
    }

    let mut stdout = std::io::stdout().lock();
    let mut write_error = None;
    let mut last = '\n';
    let doc = dolm_segment::translate(
        engine.as_mut(),
        pair,
        &text,
        &options,
        &CancelToken::new(),
        &mut |event| match event {
            Event::Text(piece) => {
                if write_error.is_none()
                    && let Err(e) = stdout
                        .write_all(piece.as_bytes())
                        .and_then(|()| stdout.flush())
                {
                    write_error = Some(e);
                }
                last = piece.chars().last().unwrap_or(last);
            }
            Event::Progress { done, total } if args.stats => {
                eprint!("\r[{done}/{total} chunks]");
                if done == total {
                    eprintln!();
                }
            }
            Event::Progress { .. } => {}
        },
    )?;
    if let Some(e) = write_error {
        return Err(e).context("writing the translation");
    }
    if last != '\n' {
        writeln!(stdout)?;
    }

    if args.stats {
        print_stats(&doc.totals);
    }
    let glossary = options.glossary.as_deref();
    for flag in &doc.flags {
        eprintln!("warning: {}", describe(flag, text.expose(), glossary));
    }
    if let Some(path) = &args.report {
        let report = Report::new(&doc, text.expose(), engine.name(), glossary);
        std::fs::write(path, serde_json::to_string_pretty(&report)? + "\n")
            .with_context(|| format!("writing {}", path.display()))?;
    }
    #[cfg(feature = "leak-drill")]
    crate::drill::leak(doc.text.expose());
    Ok(ExitCode::SUCCESS)
}

/// What `--report` writes.
#[derive(serde::Serialize)]
struct Report<'a> {
    engine: &'a str,
    source_bytes: usize,
    source_chars: usize,
    output_chars: usize,
    finish: &'static str,
    units: usize,
    chunks: usize,
    retries: usize,
    pinned: usize,
    chunk_limit: usize,
    prompt_tokens: u64,
    generated_tokens: u64,
    context_ms: f64,
    prompt_ms: f64,
    generate_ms: f64,
    total_ms: f64,
    tokens_per_second: Option<f64>,
    flags: Vec<FlagRecord>,
}

#[derive(serde::Serialize)]
struct FlagRecord {
    line: usize,
    issue: &'static str,
    /// For a term flag, the entry's line in the glossary file.
    #[serde(skip_serializing_if = "Option::is_none")]
    glossary_line: Option<usize>,
}

impl<'a> Report<'a> {
    fn new(
        doc: &dolm_segment::Document,
        source: &str,
        engine: &'a str,
        glossary: Option<&dolm_glossary::Glossary>,
    ) -> Self {
        let t = &doc.totals;
        Self {
            engine,
            source_bytes: source.len(),
            source_chars: source.chars().count(),
            output_chars: doc.text.expose().chars().count(),
            finish: match doc.finish {
                dolm_engine::Finish::Cancelled => "cancelled",
                _ => "done",
            },
            units: t.units,
            chunks: t.chunks,
            retries: t.retries,
            pinned: t.pinned,
            chunk_limit: t.chunk_limit,
            prompt_tokens: t.prompt_tokens,
            generated_tokens: t.generated_tokens,
            context_ms: t.context_ms,
            prompt_ms: t.prompt_ms,
            generate_ms: t.generate_ms,
            total_ms: t.total_ms,
            tokens_per_second: t.tokens_per_second(),
            flags: doc
                .flags
                .iter()
                .map(|f| FlagRecord {
                    line: f.line(source),
                    issue: f.issue.name(),
                    glossary_line: f
                        .issue
                        .entry()
                        .and_then(|e| glossary?.entry(e))
                        .map(dolm_glossary::Entry::line),
                })
                .collect(),
        }
    }
}

fn format_from_name(path: Option<&Path>) -> Format {
    let markdown = path
        .and_then(Path::extension)
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"));
    if markdown {
        Format::Markdown
    } else {
        Format::Plain
    }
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
    use crate::load::gib;
    use dolm_engine::EngineConfig;

    let config = EngineConfig {
        gpu_layers: args.gpu_layers,
        context_tokens: args.context,
        threads: args.threads,
        llama_logs: args.llama_logs,
    };
    let engine = crate::load::verified(manifest, models_dir, &args.model, config)?.engine;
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

fn print_stats(t: &Totals) {
    let rate = |r: Option<f64>| r.map_or_else(|| "n/a".to_owned(), |r| format!("{r:.1} tok/s"));
    let prompt_rate = (t.prompt_tokens > 0 && t.prompt_ms > 0.0)
        .then_some(t.prompt_tokens as f64 * 1000.0 / t.prompt_ms);
    eprintln!(
        "units:            {} in {} chunks, {} retried, at most {} tokens a chunk",
        t.units, t.chunks, t.retries, t.chunk_limit
    );
    if t.pinned > 0 {
        eprintln!(
            "pinned:           {} {} again with glossary terms pinned",
            t.pinned,
            if t.pinned == 1 {
                "unit ran"
            } else {
                "units ran"
            }
        );
    }
    eprintln!("context setup:    {:.0} ms", t.context_ms);
    eprintln!(
        "prompt:           {} tokens in {:.0} ms ({})",
        t.prompt_tokens,
        t.prompt_ms,
        rate(prompt_rate)
    );
    eprintln!(
        "generated:        {} tokens in {:.0} ms ({})",
        t.generated_tokens,
        t.generate_ms,
        rate(t.tokens_per_second())
    );
    eprintln!("total:            {:.1} s", t.total_ms / 1000.0);
}
