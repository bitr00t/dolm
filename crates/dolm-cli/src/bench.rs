//! `dolm bench`: translate a test set and write down what came out and what it
//! cost.
//!
//! The input is JSON Lines, one segment per line, with an `id` and a `source`.
//! Other fields (the reference, the domain) are ignored, so the evaluation lab
//! can hand over the same file it scores against later.
//!
//! The output is a directory with two files:
//!
//! - `hypotheses.jsonl`: one line per segment with the translation, why it
//!   stopped, and its timings. Written and flushed segment by segment, so an
//!   interrupted run loses at most the segment in flight and `--resume` picks
//!   up from there.
//! - `run.json`: the model and its hash, the settings, the load cost and
//!   totals over every segment. Rewritten at the end of each run.
//!
//! By default every segment goes to the engine on its own, as one prompt.
//! `--pipeline` sends each one through the document pipeline instead, with
//! masking, chunking and the checks, and `--documents` goes further: it joins
//! the segments of each document (the `document` field) into one text, runs
//! that through the pipeline, and splits the translation back up by segment.
//! In both modes the timings of a segment are its share of the engine time.
//!
//! Scoring isn't done here. The lab's Python side reads both files.

use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use dolm_core::{Lang, LangPair, SecretText};
use dolm_engine::{CancelToken, Engine, EngineError, Finish, MockEngine, Request};
use dolm_models::verify::sha256_hex;
use dolm_segment::{Format, Issue, Options};
use serde::{Deserialize, Serialize};

use crate::pipeline::PipelineArgs;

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
    /// The test set: JSON Lines with an `id` and a `source` on every line.
    #[arg(long, short)]
    input: PathBuf,
    /// Directory for `hypotheses.jsonl` and `run.json`. Created if missing.
    #[arg(long, short)]
    out: PathBuf,
    /// Layers to put on the GPU. Leave it out to offload all of them.
    #[arg(long)]
    gpu_layers: Option<u32>,
    /// Context size in tokens, prompt and answer together.
    #[arg(long, default_value_t = 2048)]
    context: u32,
    /// Stop a segment after this many generated tokens.
    #[arg(long, default_value_t = 1024)]
    max_tokens: u32,
    /// CPU threads. Leave it out for half the logical cores.
    #[arg(long)]
    threads: Option<i32>,
    /// Only translate the first N segments of the test set. For quick checks
    /// such as finding the right number of GPU layers.
    #[arg(long)]
    limit: Option<usize>,
    /// Keep the hypotheses already in the output directory and translate only
    /// the segments that are missing.
    #[arg(long)]
    resume: bool,
    /// Pass llama.cpp's own log output through.
    #[arg(long)]
    llama_logs: bool,
    /// Send each segment through the document pipeline.
    #[arg(long)]
    pipeline: bool,
    /// Join the segments of each document and translate the documents
    /// through the pipeline. Implies `--pipeline`.
    #[arg(long)]
    documents: bool,
    /// Pipeline settings; they only apply with `--pipeline` or
    /// `--documents`.
    #[command(flatten)]
    pipeline_args: PipelineArgs,
}

/// One line of the test set. Anything besides these fields is ignored.
#[derive(Deserialize)]
struct Segment {
    id: String,
    source: String,
    /// The document the segment belongs to. Only `--documents` reads it.
    #[serde(default)]
    document: Option<String>,
}

/// One line of `hypotheses.jsonl`.
#[derive(Debug, Serialize, Deserialize)]
struct Hypothesis {
    id: String,
    hypothesis: String,
    /// `stop`, `length`, `cancelled` or `error`.
    finish: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    prompt_tokens: u32,
    generated_tokens: u32,
    context_ms: f64,
    prompt_ms: f64,
    first_token_ms: Option<f64>,
    generate_ms: f64,
    /// GPU memory dolm held while the first token came out, model and KV
    /// cache together, measured as the drop in free memory since just before
    /// the model loaded.
    #[serde(default)]
    vram_bytes: Option<u64>,
    /// Pipeline modes only: the chunks the segment's text went out in, the
    /// ones that needed a second pass, the units that ran again with
    /// glossary terms pinned, and the names of its flags.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    chunks: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retries: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pinned: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    flags: Vec<String>,
}

#[derive(Serialize)]
struct Run {
    dolm: &'static str,
    llama_cpp: Option<&'static str>,
    created_unix: u64,
    model: ModelRecord,
    pair: String,
    testset: TestsetRecord,
    config: ConfigRecord,
    load: Option<LoadRecord>,
    totals: Totals,
}

#[derive(Serialize)]
struct ModelRecord {
    id: String,
    family: Option<&'static str>,
    quant: Option<String>,
    params: Option<String>,
    file: Option<String>,
    sha256: Option<String>,
    provenance: Option<&'static str>,
}

#[derive(Serialize)]
struct TestsetRecord {
    file: String,
    sha256: String,
    segments: usize,
    limit: Option<usize>,
}

#[derive(Serialize)]
struct ConfigRecord {
    gpu_layers: Option<u32>,
    context: u32,
    max_tokens: u32,
    threads: Option<i32>,
    decoding: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pipeline: Option<PipelineRecord>,
}

#[derive(Serialize)]
struct PipelineRecord {
    documents: bool,
    chunking: String,
    context_tokens: u32,
    placeholders: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    glossary: Option<GlossaryRecord>,
    pin_missed: bool,
}

#[derive(Serialize)]
struct GlossaryRecord {
    file: String,
    sha256: String,
    entries: usize,
    /// Whether the model got the terms in its prompt, or only the check ran.
    in_prompt: bool,
}

#[derive(Serialize)]
struct LoadRecord {
    load_ms: f64,
    gpu: Option<String>,
    gpu_layers: u32,
    layers: u32,
    vram_bytes: Option<u64>,
}

#[derive(Debug, Default, PartialEq, Serialize)]
struct Totals {
    segments: usize,
    errors: usize,
    length_stops: usize,
    prompt_tokens: u64,
    generated_tokens: u64,
    /// Prompt tokens over prompt time, summed across segments.
    prompt_tokens_per_second: Option<f64>,
    /// Generated tokens over generation time, summed across segments.
    tokens_per_second: Option<f64>,
    first_token_ms_median: Option<f64>,
    first_token_ms_p90: Option<f64>,
    /// Context setup, prompt and generation, summed. Excludes the load.
    translate_ms: f64,
    /// The most GPU memory any segment saw dolm holding.
    peak_vram_bytes: Option<u64>,
}

pub fn run(manifest: &Path, models_dir: &Path, args: Args) -> Result<ExitCode> {
    let pair = LangPair::new(args.from, args.to)?;
    let bytes =
        std::fs::read(&args.input).with_context(|| format!("reading {}", args.input.display()))?;
    let mut segments = parse_testset(&bytes)
        .with_context(|| format!("reading the test set {}", args.input.display()))?;
    if let Some(limit) = args.limit {
        segments.truncate(limit);
    }

    std::fs::create_dir_all(&args.out)
        .with_context(|| format!("creating {}", args.out.display()))?;
    let hyp_path = args.out.join("hypotheses.jsonl");
    let done = if hyp_path.exists() {
        if !args.resume {
            bail!(
                "{} already has results; pass --resume to continue that run, or pick another \
                 directory",
                args.out.display()
            );
        }
        read_hypotheses(&hyp_path)?
            .into_iter()
            .map(|h| h.id)
            .collect()
    } else {
        HashSet::new()
    };
    let todo: Vec<&Segment> = segments.iter().filter(|s| !done.contains(&s.id)).collect();
    let pipeline = args.pipeline || args.documents;
    // The units of work: single segments, or whole documents. A document
    // with any segment left to do runs again in full, since its context
    // depends on every segment, but only the missing lines get written.
    let groups: Vec<Vec<&Segment>> = if args.documents {
        let mut groups: Vec<Vec<&Segment>> = Vec::new();
        for segment in &segments {
            match groups.last_mut() {
                Some(g) if segment.document.is_some() && g[0].document == segment.document => {
                    g.push(segment)
                }
                _ => groups.push(vec![segment]),
            }
        }
        groups.retain(|g| g.iter().any(|s| !done.contains(&s.id)));
        groups
    } else {
        todo.iter().map(|s| vec![*s]).collect()
    };

    let options = args.pipeline_args.options(Format::Plain)?;
    let glossary_bytes = match &args.pipeline_args.glossary {
        Some(path) => {
            Some(std::fs::read(path).with_context(|| format!("reading {}", path.display()))?)
        }
        None => None,
    };
    let (mut engine, model, load, vram_baseline) = load_engine(manifest, models_dir, &args)?;
    eprintln!(
        "{}: {} segments, {} already done",
        engine.name(),
        segments.len(),
        segments.len() - todo.len()
    );

    let mut out = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&hyp_path)
        .with_context(|| format!("opening {}", hyp_path.display()))?;
    let started = Instant::now();
    for (n, group) in groups.iter().enumerate() {
        let hyps = if pipeline {
            translate_group(engine.as_mut(), pair, group, &options)?
        } else {
            vec![translate(
                engine.as_mut(),
                pair,
                group[0],
                &args,
                vram_baseline,
            )?]
        };
        let last = hyps.last().expect("a group has segments");
        eprint!(
            "\r[{:>4}/{}] {:>6.1} s elapsed, last: {} tokens, {}   ",
            n + 1,
            groups.len(),
            started.elapsed().as_secs_f64(),
            last.generated_tokens,
            last.finish,
        );
        for hyp in hyps.iter().filter(|h| !done.contains(&h.id)) {
            let mut line = serde_json::to_string(hyp)?;
            line.push('\n');
            out.write_all(line.as_bytes())
                .and_then(|()| out.flush())
                .with_context(|| format!("writing {}", hyp_path.display()))?;
        }
    }
    if !todo.is_empty() {
        eprintln!();
    }

    // Totals cover the whole file, so a resumed run reports on every segment
    // and not just the ones translated this time.
    let wanted: HashSet<&str> = segments.iter().map(|s| s.id.as_str()).collect();
    let all: Vec<Hypothesis> = read_hypotheses(&hyp_path)?
        .into_iter()
        .filter(|h| wanted.contains(h.id.as_str()))
        .collect();
    let totals = totals(&all);
    let run = Run {
        dolm: env!("CARGO_PKG_VERSION"),
        llama_cpp: llama_cpp_build(&args.model),
        created_unix: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
        model,
        pair: format!("{}-{}", pair.source().code(), pair.target().code()),
        testset: TestsetRecord {
            file: args.input.display().to_string(),
            sha256: sha256_hex(&bytes),
            segments: segments.len(),
            limit: args.limit,
        },
        config: ConfigRecord {
            gpu_layers: args.gpu_layers,
            context: args.context,
            max_tokens: args.max_tokens,
            threads: args.threads,
            decoding: "greedy",
            pipeline: pipeline.then(|| PipelineRecord {
                documents: args.documents,
                chunking: args.pipeline_args.chunking_label(),
                context_tokens: args.pipeline_args.context_tokens,
                placeholders: dolm_segment::mask::Style::from(args.pipeline_args.placeholders)
                    .name(),
                glossary: options.glossary.as_ref().map(|g| GlossaryRecord {
                    file: args
                        .pipeline_args
                        .glossary
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default(),
                    sha256: glossary_bytes
                        .as_deref()
                        .map(sha256_hex)
                        .unwrap_or_default(),
                    entries: g.len(),
                    in_prompt: engine.takes_terms(),
                }),
                pin_missed: args.pipeline_args.pin_missed,
            }),
        },
        load,
        totals,
    };
    let run_path = args.out.join("run.json");
    std::fs::write(&run_path, serde_json::to_string_pretty(&run)? + "\n")
        .with_context(|| format!("writing {}", run_path.display()))?;

    let t = &run.totals;
    eprintln!(
        "done: {} segments, {} errors, {} hit the token limit, {}",
        t.segments,
        t.errors,
        t.length_stops,
        t.tokens_per_second
            .map_or_else(|| "no tokens".to_owned(), |r| format!("{r:.1} tok/s")),
    );
    Ok(ExitCode::SUCCESS)
}

fn parse_testset(bytes: &[u8]) -> Result<Vec<Segment>> {
    let text = std::str::from_utf8(bytes).context("the test set isn't valid UTF-8")?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut segments = Vec::new();
    let mut ids = HashSet::new();
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let segment: Segment =
            serde_json::from_str(line).with_context(|| format!("line {}", i + 1))?;
        if !ids.insert(segment.id.clone()) {
            bail!("line {}: id {:?} appears twice", i + 1, segment.id);
        }
        segments.push(segment);
    }
    if segments.is_empty() {
        bail!("there are no segments in it");
    }
    Ok(segments)
}

fn read_hypotheses(path: &Path) -> Result<Vec<Hypothesis>> {
    let file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut out = Vec::new();
    for (i, line) in BufReader::new(file).lines().enumerate() {
        let line = line.with_context(|| format!("reading {}", path.display()))?;
        if line.trim().is_empty() {
            continue;
        }
        out.push(
            serde_json::from_str(&line)
                .with_context(|| format!("{} line {}", path.display(), i + 1))?,
        );
    }
    Ok(out)
}

fn translate(
    engine: &mut dyn Engine,
    pair: LangPair,
    segment: &Segment,
    args: &Args,
    vram_baseline: Option<u64>,
) -> Result<Hypothesis> {
    let text = SecretText::new(segment.source.clone());
    let request = Request {
        pair,
        text: &text,
        context: None,
        terms: &[],
        max_new_tokens: args.max_tokens,
        cancel: CancelToken::new(),
    };
    // Sample GPU memory once per segment, while the context (and with it the
    // KV cache) is alive.
    let mut vram_bytes = None;
    let mut first = true;
    let result = engine.translate(&request, &mut |_| {
        if first {
            first = false;
            vram_bytes = vram_baseline
                .zip(gpu_free_bytes())
                .map(|(b, f)| b.saturating_sub(f));
        }
    });
    let translation = match result {
        Ok(t) => t,
        // Input problems belong to the segment, not the run. Record them and
        // go on; the scores will show them as empty translations.
        Err(e @ (EngineError::TooLong { .. } | EngineError::Prompt(_))) => {
            return Ok(Hypothesis {
                id: segment.id.clone(),
                hypothesis: String::new(),
                finish: "error".into(),
                error: Some(e.to_string()),
                prompt_tokens: 0,
                generated_tokens: 0,
                context_ms: 0.0,
                prompt_ms: 0.0,
                first_token_ms: None,
                generate_ms: 0.0,
                vram_bytes: None,
                chunks: None,
                retries: None,
                pinned: None,
                flags: Vec::new(),
            });
        }
        Err(e) => return Err(e).with_context(|| format!("segment {}", segment.id)),
    };
    let s = translation.stats;
    Ok(Hypothesis {
        id: segment.id.clone(),
        hypothesis: translation.text.into_exposed(),
        finish: match translation.finish {
            Finish::Stop => "stop",
            Finish::Length => "length",
            Finish::Cancelled => "cancelled",
        }
        .into(),
        error: None,
        prompt_tokens: s.prompt_tokens,
        generated_tokens: s.generated_tokens,
        context_ms: s.context_ms,
        prompt_ms: s.prompt_ms,
        first_token_ms: s.first_token_ms,
        generate_ms: s.generate_ms,
        vram_bytes,
        chunks: None,
        retries: None,
        pinned: None,
        flags: Vec::new(),
    })
}

/// Translate a group of segments as one plain-text document and split the
/// result back up.
///
/// The segments get joined with blank lines, so each one starts a new
/// paragraph and the pipeline never puts two of them in one chunk. A
/// segment's translation runs from its first unit's output to its last
/// one's. A segment with nothing to translate keeps the error a single
/// segment would get, and one with no words (a bare number) comes back as
/// it is.
fn translate_group(
    engine: &mut dyn Engine,
    pair: LangPair,
    group: &[&Segment],
    options: &Options,
) -> Result<Vec<Hypothesis>> {
    let mut joined = String::new();
    let mut ranges = Vec::with_capacity(group.len());
    for (i, segment) in group.iter().enumerate() {
        if i > 0 {
            joined.push_str("\n\n");
        }
        let start = joined.len();
        joined.push_str(&segment.source);
        ranges.push(start..joined.len());
    }
    let source = SecretText::new(joined);
    let doc = dolm_segment::translate(
        engine,
        pair,
        &source,
        options,
        &CancelToken::new(),
        &mut |_| {},
    )
    .with_context(|| format!("segment {}", group[0].id))?;
    let output = doc.text.expose();

    let mut hyps = Vec::with_capacity(group.len());
    for (segment, range) in group.iter().zip(ranges) {
        let inside = |r: &std::ops::Range<usize>| r.start >= range.start && r.end <= range.end;
        let units: Vec<_> = doc.units.iter().filter(|u| inside(&u.source)).collect();
        let flags: Vec<&Issue> = doc
            .flags
            .iter()
            .filter(|f| f.range.start < range.end && range.start < f.range.end)
            .map(|f| &f.issue)
            .collect();
        let empty = segment.source.trim().is_empty();
        let hypothesis = match (units.first(), units.last()) {
            (Some(first), Some(last)) => output[first.target.start..last.target.end].to_owned(),
            _ if empty => String::new(),
            _ => segment.source.clone(),
        };
        let cut_off = flags.iter().any(|i| matches!(i, Issue::CutOff));
        hyps.push(Hypothesis {
            id: segment.id.clone(),
            hypothesis,
            finish: if empty {
                "error"
            } else if cut_off {
                "length"
            } else {
                "stop"
            }
            .into(),
            error: empty.then(|| dolm_models::PromptError::Empty.to_string()),
            prompt_tokens: units.iter().map(|u| u.prompt_tokens as u32).sum(),
            generated_tokens: units.iter().map(|u| u.generated_tokens as u32).sum(),
            context_ms: 0.0,
            prompt_ms: units.iter().map(|u| u.prompt_ms).sum(),
            first_token_ms: None,
            generate_ms: units.iter().map(|u| u.generate_ms).sum(),
            vram_bytes: None,
            chunks: Some(units.iter().map(|u| u.chunks).sum()),
            retries: Some(units.iter().map(|u| u.retries).sum()),
            pinned: Some(units.iter().filter(|u| u.pinned).count()),
            flags: flags.iter().map(|i| i.name().to_owned()).collect(),
        });
    }
    Ok(hyps)
}

fn totals(hyps: &[Hypothesis]) -> Totals {
    let mut t = Totals {
        segments: hyps.len(),
        ..Totals::default()
    };
    let (mut prompt_ms, mut generate_ms) = (0.0, 0.0);
    let mut first = Vec::new();
    for h in hyps {
        match h.finish.as_str() {
            "error" => t.errors += 1,
            "length" => t.length_stops += 1,
            _ => {}
        }
        t.prompt_tokens += u64::from(h.prompt_tokens);
        t.generated_tokens += u64::from(h.generated_tokens);
        prompt_ms += h.prompt_ms;
        generate_ms += h.generate_ms;
        t.translate_ms += h.context_ms + h.prompt_ms + h.generate_ms;
        first.extend(h.first_token_ms);
        t.peak_vram_bytes = t.peak_vram_bytes.max(h.vram_bytes);
    }
    let rate =
        |tokens: u64, ms: f64| (tokens > 0 && ms > 0.0).then_some(tokens as f64 * 1000.0 / ms);
    t.prompt_tokens_per_second = rate(t.prompt_tokens, prompt_ms);
    t.tokens_per_second = rate(t.generated_tokens, generate_ms);
    first.sort_by(f64::total_cmp);
    t.first_token_ms_median = percentile(&first, 50);
    t.first_token_ms_p90 = percentile(&first, 90);
    t
}

/// Nearest-rank percentile of sorted values.
fn percentile(sorted: &[f64], p: usize) -> Option<f64> {
    if sorted.is_empty() {
        return None;
    }
    let rank = (p * sorted.len()).div_ceil(100).max(1);
    Some(sorted[rank - 1])
}

type Loaded = (
    Box<dyn Engine>,
    ModelRecord,
    Option<LoadRecord>,
    Option<u64>,
);

fn load_engine(manifest: &Path, models_dir: &Path, args: &Args) -> Result<Loaded> {
    if args.model == "mock" {
        let model = ModelRecord {
            id: "mock".into(),
            family: None,
            quant: None,
            params: None,
            file: None,
            sha256: None,
            provenance: None,
        };
        return Ok((Box::new(MockEngine::new()), model, None, None));
    }
    load_llama(manifest, models_dir, args)
}

#[cfg(feature = "llama")]
fn load_llama(manifest: &Path, models_dir: &Path, args: &Args) -> Result<Loaded> {
    use dolm_engine::EngineConfig;
    use dolm_models::Provenance;

    let config = EngineConfig {
        gpu_layers: args.gpu_layers,
        context_tokens: args.context,
        threads: args.threads,
        llama_logs: args.llama_logs,
    };
    let v = crate::load::verified(manifest, models_dir, &args.model, config)?;
    let info = v.engine.load_info().clone();
    eprintln!(
        "loaded in {:.0} ms, {}/{} layers on {}{}",
        info.load_ms,
        info.gpu_layers,
        info.layers,
        info.gpu.as_deref().unwrap_or("no GPU"),
        info.vram_bytes
            .map_or_else(String::new, |b| format!(", {:.2} GiB", crate::load::gib(b))),
    );
    let model = ModelRecord {
        id: v.entry.id.clone(),
        family: Some(v.entry.family.name()),
        quant: Some(v.entry.quant.clone()),
        params: Some(v.entry.params.clone()),
        file: Some(v.entry.file.clone()),
        sha256: Some(v.stamp.sha256.clone()),
        provenance: Some(match v.entry.provenance {
            Provenance::Upstream => "upstream",
            Provenance::LocalBuild => "local-build",
        }),
    };
    let load = LoadRecord {
        load_ms: info.load_ms,
        gpu: info.gpu,
        gpu_layers: info.gpu_layers,
        layers: info.layers,
        vram_bytes: info.vram_bytes,
    };
    Ok((Box::new(v.engine), model, Some(load), info.vram_free_before))
}

#[cfg(not(feature = "llama"))]
fn load_llama(_: &Path, _: &Path, _: &Args) -> Result<Loaded> {
    bail!("this build has no llama.cpp backend; only `--model mock` works")
}

#[cfg(feature = "llama")]
fn gpu_free_bytes() -> Option<u64> {
    dolm_engine::gpu_free_bytes()
}

#[cfg(not(feature = "llama"))]
fn gpu_free_bytes() -> Option<u64> {
    None
}

fn llama_cpp_build(model: &str) -> Option<&'static str> {
    if model == "mock" {
        return None;
    }
    #[cfg(feature = "llama")]
    return Some(dolm_engine::LLAMA_CPP_BUILD);
    #[cfg(not(feature = "llama"))]
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hyp(finish: &str, generated: u32, generate_ms: f64, first: Option<f64>) -> Hypothesis {
        Hypothesis {
            id: String::new(),
            hypothesis: String::new(),
            finish: finish.into(),
            error: None,
            prompt_tokens: 10,
            generated_tokens: generated,
            context_ms: 1.0,
            prompt_ms: 10.0,
            first_token_ms: first,
            generate_ms,
            vram_bytes: None,
            chunks: None,
            retries: None,
            pinned: None,
            flags: Vec::new(),
        }
    }

    #[test]
    fn percentiles_use_the_nearest_rank() {
        let v: Vec<f64> = (1..=10).map(f64::from).collect();
        assert_eq!(percentile(&v, 50), Some(5.0));
        assert_eq!(percentile(&v, 90), Some(9.0));
        assert_eq!(percentile(&[7.0], 90), Some(7.0));
        assert_eq!(percentile(&[], 50), None);
    }

    #[test]
    fn rates_are_summed_over_segments_not_averaged() {
        let t = totals(&[
            hyp("stop", 10, 1000.0, Some(100.0)),
            hyp("length", 90, 1000.0, Some(300.0)),
            hyp("error", 0, 0.0, None),
        ]);
        assert_eq!(t.segments, 3);
        assert_eq!(t.errors, 1);
        assert_eq!(t.length_stops, 1);
        // 100 tokens in 2 s, not the mean of 10 and 90 tok/s.
        assert_eq!(t.tokens_per_second, Some(50.0));
        assert_eq!(t.prompt_tokens_per_second, Some(1000.0));
        assert_eq!(t.first_token_ms_median, Some(100.0));
        assert_eq!(t.translate_ms, 2033.0);
    }

    #[test]
    fn a_test_set_needs_unique_ids() {
        let ok = parse_testset(b"{\"id\":\"a\",\"source\":\"x\",\"reference\":\"y\"}\n\n").unwrap();
        assert_eq!(ok.len(), 1);
        let dup = b"{\"id\":\"a\",\"source\":\"x\"}\n{\"id\":\"a\",\"source\":\"y\"}\n";
        // Segment has no Debug on purpose, so no unwrap_err here.
        let err = parse_testset(dup).err().expect("duplicate ids are refused");
        assert!(err.to_string().contains("twice"));
        assert!(parse_testset(b"\n").is_err());
        assert!(parse_testset(b"{\"id\":1,\"source\":\"x\"}").is_err());
    }
}
