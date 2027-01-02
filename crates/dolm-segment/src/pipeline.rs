//! A whole document through the engine.
//!
//! [`translate`] cuts the document into units, masks what each unit must
//! keep, packs its sentences into chunks that fit the model, and sends the
//! chunks through the engine one by one. Every chunk's translation gets its
//! placeholders checked. When one went missing or came back twice, the chunk
//! goes through a second time with the protected spans written out, control
//! tokens excepted. Whatever still looks wrong after that becomes a [`Flag`]
//! on the result; the pipeline never fails a document over it.
//!
//! The sink sees the document in order, one finished unit at a time, with
//! everything kept between units. Cancelling stops the chunk in flight after
//! its current token, and the result then holds what was finished.

use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::sync::Arc;
use std::time::Instant;

use dolm_core::{LangPair, SecretText};
use dolm_engine::{CancelToken, Engine, EngineError, Finish, Request, Term};
use dolm_glossary::Glossary;

use crate::mask::{self, Kind, Masked, Pin, Style};
use crate::{Piece, Unit, budget, check, markdown, paragraphs, sentences};

/// How the source is written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Format {
    /// Paragraphs separated by blank lines. Nothing else has meaning.
    #[default]
    Plain,
    /// CommonMark with GitHub's tables, strikethrough and task lists.
    Markdown,
}

/// How to cut units into chunks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chunking {
    /// Pack whole sentences into chunks of at most this many source tokens.
    /// The model's window can lower the limit further.
    Tokens(u32),
    /// One sentence per chunk.
    Sentences,
}

impl Default for Chunking {
    fn default() -> Self {
        Chunking::Tokens(DEFAULT_CHUNK_TOKENS)
    }
}

/// A placeholder until the Phase 2 lab run picks the chunk size.
pub const DEFAULT_CHUNK_TOKENS: u32 = 512;

#[derive(Clone, Debug, Default)]
pub struct Options {
    pub format: Format,
    pub chunking: Chunking,
    /// Give the model up to this many tokens of the source before each chunk
    /// as context, where the engine takes context. Zero turns it off.
    pub context_tokens: u32,
    pub style: Style,
    /// A glossary. Its terms go into the prompt where the engine takes
    /// them, and every unit's translation gets checked against it.
    pub glossary: Option<Arc<Glossary>>,
    /// Translate a unit that missed a glossary term once more, with the
    /// terms it missed pinned to their translation.
    pub pin_missed: bool,
}

/// Something about one unit, or the whole document, that needs a look.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Flag {
    /// The unit's bytes in the source; the whole source for document-wide
    /// flags.
    pub range: Range<usize>,
    pub issue: Issue,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Issue {
    /// Protected spans the translation lost, even after the retry. They're
    /// missing from the output.
    PlaceholderLost(usize),
    /// Protected spans the translation repeated.
    PlaceholderDuplicated(usize),
    /// Numbers in the source missing from the translation, or new in it.
    NumbersDiffer { missing: usize, added: usize },
    /// The translation is under half as long as the source.
    TooShort,
    /// Markdown structure, such as emphasis or a link, came out different.
    StructureDiffers,
    /// The model hit the token limit; the translation is probably cut off.
    CutOff,
    /// The source uses a term from glossary entry `entry`, and the
    /// translation uses none of the entry's terms.
    TermMissing { entry: usize },
    /// The translation uses a different one of entry `entry`'s accepted
    /// terms than an earlier unit did.
    TermInconsistent { entry: usize },
}

impl Issue {
    /// A short name for records and for the app: `numbers-differ` and so on.
    pub fn name(&self) -> &'static str {
        match self {
            Self::PlaceholderLost(_) => "placeholder-lost",
            Self::PlaceholderDuplicated(_) => "placeholder-duplicated",
            Self::NumbersDiffer { .. } => "numbers-differ",
            Self::TooShort => "too-short",
            Self::StructureDiffers => "structure-differs",
            Self::CutOff => "cut-off",
            Self::TermMissing { .. } => "term-missing",
            Self::TermInconsistent { .. } => "term-inconsistent",
        }
    }

    /// The glossary entry a term flag is about.
    pub fn entry(&self) -> Option<usize> {
        match self {
            Self::TermMissing { entry } | Self::TermInconsistent { entry } => Some(*entry),
            _ => None,
        }
    }
}

impl Flag {
    /// The line in `source` where the flagged unit starts, counting from 1.
    pub fn line(&self, source: &str) -> usize {
        1 + source[..self.range.start].matches('\n').count()
    }

    /// Whether the flag is about the whole document rather than one unit.
    pub fn whole_document(&self, source: &str) -> bool {
        self.range.start == 0 && self.range.end == source.len()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Totals {
    pub units: usize,
    pub chunks: usize,
    /// Chunks that needed a second pass without placeholders.
    pub retries: usize,
    /// Units translated again with glossary terms pinned.
    pub pinned: usize,
    /// The chunk limit in tokens after the window was taken into account.
    pub chunk_limit: usize,
    pub prompt_tokens: u64,
    pub generated_tokens: u64,
    /// Engine time in milliseconds, split the way [`dolm_engine::Stats`]
    /// splits it and summed over every engine call, retries included.
    pub context_ms: f64,
    pub prompt_ms: f64,
    pub generate_ms: f64,
    /// Time for the whole document, in milliseconds.
    pub total_ms: f64,
}

impl Totals {
    /// Generated tokens per second of generation time.
    pub fn tokens_per_second(&self) -> Option<f64> {
        (self.generated_tokens > 0 && self.generate_ms > 0.0)
            .then_some(self.generated_tokens as f64 * 1000.0 / self.generate_ms)
    }
}

/// Where a unit ended up, and what it cost.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UnitOutput {
    /// The unit's bytes in the source.
    pub source: Range<usize>,
    /// Its translation's bytes in the output.
    pub target: Range<usize>,
    pub chunks: usize,
    pub retries: usize,
    /// Whether it ran again with glossary terms pinned.
    pub pinned: bool,
    pub prompt_tokens: u64,
    pub generated_tokens: u64,
    pub prompt_ms: f64,
    pub generate_ms: f64,
}

#[derive(Debug)]
pub struct Document {
    pub text: SecretText,
    /// Every finished unit, in order. Lines a source paragraph up with its
    /// translation.
    pub units: Vec<UnitOutput>,
    pub flags: Vec<Flag>,
    pub totals: Totals,
    /// `Cancelled` if the caller stopped it, `Stop` otherwise. A chunk that
    /// hit its token limit shows up as a [`Issue::CutOff`] flag instead.
    pub finish: Finish,
}

/// What the sink gets while the document is translated.
#[derive(Debug)]
pub enum Event<'a> {
    /// The next part of the output, in document order.
    Text(&'a str),
    /// `done` of `total` chunks are finished.
    Progress { done: usize, total: usize },
}

/// Room for the answer beyond twice the source, so short chunks can't run
/// out. Also stops a model that's stuck repeating itself.
const ANSWER_SLACK: usize = 32;

struct Plan {
    unit: usize,
    masked: Masked,
    /// Chunks as byte ranges into the masked text.
    chunks: Vec<Range<usize>>,
}

pub fn translate(
    engine: &mut dyn Engine,
    pair: LangPair,
    source: &SecretText,
    options: &Options,
    cancel: &CancelToken,
    sink: &mut dyn FnMut(Event<'_>),
) -> Result<Document, EngineError> {
    let started = Instant::now();
    let text = source.expose();
    let pieces = pieces_of(text, options.format);
    let use_context = options.context_tokens > 0 && engine.takes_context();
    let limit = chunk_limit(engine, pair, options, use_context)?;

    let mut plans = Vec::new();
    for (i, piece) in pieces.iter().enumerate() {
        let Piece::Translate(unit) = piece else {
            continue;
        };
        let (masked, chunks) = prepare(&*engine, pair, unit, &[], options, limit);
        plans.push(Plan {
            unit: i,
            masked,
            chunks,
        });
    }

    let total = plans.iter().map(|p| p.chunks.len()).sum();
    let mut totals = Totals {
        units: plans.len(),
        chunks: total,
        chunk_limit: limit,
        ..Totals::default()
    };
    let mut out = SecretText::default();
    let mut flags = Vec::new();
    let mut units = Vec::new();
    let mut history = History::new(if use_context {
        options.context_tokens as usize
    } else {
        0
    });
    // The glossary variant each entry got first, for the consistency check.
    let mut variants: HashMap<usize, usize> = HashMap::new();
    let mut done = 0;
    let mut finish = Finish::Stop;
    let mut next_piece = 0;
    sink(Event::Progress { done, total });

    for plan in &plans {
        // Everything kept between the previous unit and this one.
        for piece in &pieces[next_piece..plan.unit] {
            emit(&mut out, sink, &text[piece.range()]);
        }
        next_piece = plan.unit + 1;
        let Piece::Translate(unit) = &pieces[plan.unit] else {
            unreachable!("plans only point at units");
        };

        let before = totals.clone();
        let mut pass = unit_pass(
            engine,
            pair,
            unit,
            &plan.masked,
            &plan.chunks,
            options,
            Some(&mut history),
            cancel,
            &mut totals,
            &mut || {
                done += 1;
                sink(Event::Progress { done, total });
            },
        )?;
        let missed = missed_terms(&pass.issues);
        if options.pin_missed && pass.finish == Finish::Stop && !missed.is_empty() {
            let (masked, chunks) = prepare(&*engine, pair, unit, &missed, options, limit);
            pass = unit_pass(
                engine,
                pair,
                unit,
                &masked,
                &chunks,
                options,
                None,
                cancel,
                &mut totals,
                &mut || {},
            )?;
            totals.pinned += 1;
        }
        if pass.finish == Finish::Cancelled {
            finish = Finish::Cancelled;
            break;
        }

        let range = unit.range.clone();
        flags.extend(pass.issues.into_iter().map(|issue| Flag {
            range: range.clone(),
            issue,
        }));
        for (entry, variant) in pass.used {
            let first = *variants.entry(entry).or_insert(variant);
            if first != variant {
                flags.push(Flag {
                    range: range.clone(),
                    issue: Issue::TermInconsistent { entry },
                });
            }
        }
        let start = out.len();
        emit(&mut out, sink, &unit.restore_lines(&pass.text));
        units.push(UnitOutput {
            source: range,
            target: start..out.len(),
            chunks: plan.chunks.len(),
            retries: totals.retries - before.retries,
            pinned: totals.pinned > before.pinned,
            prompt_tokens: totals.prompt_tokens - before.prompt_tokens,
            generated_tokens: totals.generated_tokens - before.generated_tokens,
            prompt_ms: totals.prompt_ms - before.prompt_ms,
            generate_ms: totals.generate_ms - before.generate_ms,
        });
    }
    if finish == Finish::Stop {
        for piece in &pieces[next_piece..] {
            emit(&mut out, sink, &text[piece.range()]);
        }
        let structure_flagged = flags.iter().any(|f| f.issue == Issue::StructureDiffers);
        if options.format == Format::Markdown
            && !structure_flagged
            && markdown::structure(text) != markdown::structure(out.expose())
        {
            flags.push(Flag {
                range: 0..text.len(),
                issue: Issue::StructureDiffers,
            });
        }
    }
    totals.total_ms = started.elapsed().as_secs_f64() * 1000.0;
    Ok(Document {
        text: out,
        units,
        flags,
        totals,
        finish,
    })
}

/// One unit translated again, on its own, with some glossary terms pinned.
#[derive(Debug)]
pub struct UnitRetry {
    /// The unit's new translation, with its line prefixes back in place, so
    /// it replaces the old one byte for byte.
    pub text: SecretText,
    /// The flags for the new translation. Their ranges are the unit's.
    pub flags: Vec<Flag>,
    pub totals: Totals,
    pub finish: Finish,
}

/// Translate the unit at `range` of `source` again, with the glossary
/// entries in `pin` pinned to their preferred translation.
///
/// This is the targeted retry for a unit that missed a term. `range` is the
/// unit's range from a [`Flag`] or a [`UnitOutput`] of the same source and
/// format; anything else returns `None`. The unit goes through the pipeline
/// alone, so it gets no context, and the consistency check, which needs the
/// whole document, doesn't run.
pub fn retry_unit(
    engine: &mut dyn Engine,
    pair: LangPair,
    source: &SecretText,
    options: &Options,
    range: Range<usize>,
    pin: &[usize],
    cancel: &CancelToken,
) -> Result<Option<UnitRetry>, EngineError> {
    let started = Instant::now();
    let pieces = pieces_of(source.expose(), options.format);
    let Some(unit) = pieces.iter().find_map(|p| match p {
        Piece::Translate(unit) if unit.range == range => Some(unit),
        _ => None,
    }) else {
        return Ok(None);
    };
    let limit = chunk_limit(engine, pair, options, false)?;
    let (masked, chunks) = prepare(&*engine, pair, unit, pin, options, limit);
    let mut totals = Totals {
        units: 1,
        chunks: chunks.len(),
        chunk_limit: limit,
        pinned: usize::from(!pin.is_empty()),
        ..Totals::default()
    };
    let pass = unit_pass(
        engine,
        pair,
        unit,
        &masked,
        &chunks,
        options,
        None,
        cancel,
        &mut totals,
        &mut || {},
    )?;
    totals.total_ms = started.elapsed().as_secs_f64() * 1000.0;
    Ok(Some(UnitRetry {
        text: SecretText::new(unit.restore_lines(&pass.text)),
        flags: pass
            .issues
            .into_iter()
            .map(|issue| Flag {
                range: unit.range.clone(),
                issue,
            })
            .collect(),
        totals,
        finish: pass.finish,
    }))
}

fn emit(out: &mut SecretText, sink: &mut dyn FnMut(Event<'_>), text: &str) {
    if !text.is_empty() {
        out.push_str(text);
        sink(Event::Text(text));
    }
}

fn pieces_of(text: &str, format: Format) -> Vec<Piece> {
    match format {
        Format::Plain => paragraphs(text),
        Format::Markdown => markdown::pieces(text),
    }
}

/// Mask a unit, with the glossary entries in `pin` pinned, and cut it into
/// chunks.
fn prepare(
    engine: &dyn Engine,
    pair: LangPair,
    unit: &Unit,
    pin: &[usize],
    options: &Options,
    limit: usize,
) -> (Masked, Vec<Range<usize>>) {
    let spans = mask::normalize(
        unit.protect
            .iter()
            .cloned()
            .chain(mask::protected_spans(&unit.text))
            .collect(),
    );
    let pins: Vec<Pin> = match &options.glossary {
        Some(glossary) if !pin.is_empty() => glossary
            .find(&unit.text, pair.source())
            .into_iter()
            .filter(|hit| pin.contains(&hit.entry))
            .filter_map(|hit| {
                Some(Pin {
                    range: hit.range,
                    target: glossary
                        .entry(hit.entry)?
                        .preferred(pair.target())
                        .to_owned(),
                })
            })
            .collect(),
        _ => Vec::new(),
    };
    let masked = Masked::with_pins(&unit.text, &spans, &pins, options.style);
    let sents = sentences(masked.text(), pair.source());
    let chunks = match options.chunking {
        Chunking::Sentences => sents
            .iter()
            .flat_map(|s| {
                budget::pack(masked.text(), std::slice::from_ref(s), limit, &|t| {
                    engine.count_tokens(t)
                })
            })
            .collect(),
        Chunking::Tokens(_) => {
            budget::pack(masked.text(), &sents, limit, &|t| engine.count_tokens(t))
        }
    };
    (masked, chunks)
}

/// A unit's translation and what the checks found.
struct Pass {
    text: String,
    issues: Vec<Issue>,
    /// Each glossary entry the unit's source uses, with the variant its
    /// translation has.
    used: Vec<(usize, usize)>,
    finish: Finish,
}

/// Send a unit's chunks through the engine and check the result.
#[allow(clippy::too_many_arguments)]
fn unit_pass(
    engine: &mut dyn Engine,
    pair: LangPair,
    unit: &Unit,
    masked: &Masked,
    chunks: &[Range<usize>],
    options: &Options,
    mut history: Option<&mut History>,
    cancel: &CancelToken,
    totals: &mut Totals,
    progress: &mut dyn FnMut(),
) -> Result<Pass, EngineError> {
    let mut translated = String::new();
    let mut issues = Vec::new();
    let cancelled = || Pass {
        text: String::new(),
        issues: Vec::new(),
        used: Vec::new(),
        finish: Finish::Cancelled,
    };
    for chunk in chunks {
        if cancel.is_cancelled() {
            return Ok(cancelled());
        }
        let part = &masked.text()[chunk.clone()];
        let core = part.trim();
        let lead = &part[..part.len() - part.trim_start().len()];
        let trail = &part[lead.len() + core.len()..];
        let terms = chunk_terms(&*engine, pair, options, core);
        // Hy-MT2 has a prompt for terms and one for context, not one for
        // both. The terms matter more.
        let context = match &history {
            Some(h) if terms.is_empty() => Some(h.text()).filter(|c| !c.is_empty()),
            _ => None,
        };
        let result = translate_chunk(
            engine,
            pair,
            masked,
            core,
            context.as_deref(),
            &terms,
            cancel,
            totals,
        )?;
        if result.finish == Finish::Cancelled {
            return Ok(cancelled());
        }
        if result.finish == Finish::Length {
            issues.push(Issue::CutOff);
        }
        if result.lost > 0 {
            issues.push(Issue::PlaceholderLost(result.lost));
        }
        if result.duplicated > 0 {
            issues.push(Issue::PlaceholderDuplicated(result.duplicated));
        }
        translated.push_str(lead);
        translated.push_str(&result.text);
        translated.push_str(trail);
        if let Some(h) = history.as_deref_mut() {
            h.push(&context_text(masked, part), &|t| engine.count_tokens(t));
        }
        progress();
    }
    if let Some(h) = history {
        h.end_paragraph();
    }
    if options.format == Format::Markdown {
        translated = markdown::escape_line_starts(&unit.text, &translated);
    }
    let (checks, used) = check_unit(unit, &translated, pair, options);
    issues.extend(checks);
    Ok(Pass {
        text: translated,
        issues,
        used,
        finish: Finish::Stop,
    })
}

/// The glossary entries a unit's translation missed.
fn missed_terms(issues: &[Issue]) -> Vec<usize> {
    issues
        .iter()
        .filter_map(|issue| match issue {
            Issue::TermMissing { entry } => Some(*entry),
            _ => None,
        })
        .collect()
}

/// The most terms one prompt carries. A chunk with more than this is rare,
/// and the check still covers the rest.
const MAX_TERMS: usize = 32;

/// The glossary terms in a chunk, for an engine that takes them: each entry
/// once, in the order the chunk uses them.
fn chunk_terms(engine: &dyn Engine, pair: LangPair, options: &Options, chunk: &str) -> Vec<Term> {
    let Some(glossary) = options.glossary.as_deref() else {
        return Vec::new();
    };
    if !engine.takes_terms() {
        return Vec::new();
    }
    let mut seen = Vec::new();
    let mut terms = Vec::new();
    for hit in glossary.find(chunk, pair.source()) {
        if seen.contains(&hit.entry) || terms.len() == MAX_TERMS {
            continue;
        }
        let Some(entry) = glossary.entry(hit.entry) else {
            continue;
        };
        seen.push(hit.entry);
        terms.push(Term {
            source: entry.terms(pair.source())[hit.term].clone(),
            target: entry.preferred(pair.target()).to_owned(),
        });
    }
    terms
}

/// The most source tokens one chunk may have.
///
/// A job needs room for the prompt, the context, the chunk and its answer.
/// The answer gets twice the chunk plus some slack, since German runs longer
/// than English in tokens and the slack keeps a short chunk from running
/// out, so the chunk gets a third of what's left after prompt and context.
fn chunk_limit(
    engine: &dyn Engine,
    pair: LangPair,
    options: &Options,
    use_context: bool,
) -> Result<usize, EngineError> {
    let probe = SecretText::new("x");
    let probe_tokens = engine.count_tokens(probe.expose());
    let request = Request {
        pair,
        text: &probe,
        context: use_context.then_some(&probe),
        terms: &[],
        max_new_tokens: 0,
        cancel: CancelToken::new(),
    };
    let overhead = engine.prompt_tokens(&request)?.saturating_sub(probe_tokens);
    let context = if use_context {
        options.context_tokens as usize
    } else {
        0
    };
    let room = (engine.window() as usize).saturating_sub(overhead + context + ANSWER_SLACK);
    let from_window = (room / 3).max(16);
    Ok(match options.chunking {
        Chunking::Tokens(max) => from_window.min(max.max(1) as usize),
        Chunking::Sentences => from_window,
    })
}

struct ChunkResult {
    text: String,
    finish: Finish,
    lost: usize,
    duplicated: usize,
}

#[allow(clippy::too_many_arguments)]
fn translate_chunk(
    engine: &mut dyn Engine,
    pair: LangPair,
    masked: &Masked,
    core: &str,
    context: Option<&str>,
    terms: &[Term],
    cancel: &CancelToken,
    totals: &mut Totals,
) -> Result<ChunkResult, EngineError> {
    let expected = masked.slots_in(core);
    // A chunk with no words, such as a lone URL, needs no model.
    let mut words = core.to_owned();
    for (range, _) in masked.style().find(core).into_iter().rev() {
        words.replace_range(range, " ");
    }
    if !words.chars().any(char::is_alphabetic) {
        let restored = masked.restore(core, &expected);
        return Ok(ChunkResult {
            text: restored.text,
            finish: Finish::Stop,
            lost: 0,
            duplicated: 0,
        });
    }

    let context = context.map(SecretText::new);
    let (output, finish) = run(engine, pair, core, context.as_ref(), terms, cancel, totals)?;
    let restored = masked.restore(&output, &expected);
    if restored.is_clean() || finish == Finish::Cancelled {
        return Ok(ChunkResult {
            text: restored.text,
            finish,
            lost: restored.missing.len(),
            duplicated: restored.duplicated.len(),
        });
    }

    // Second pass: write the protected spans out, except control tokens,
    // which must never reach the model as text it might copy.
    let control: Vec<usize> = expected
        .iter()
        .copied()
        .filter(|&n| masked.kind(n) == Some(Kind::ControlToken))
        .collect();
    if control.len() == expected.len() {
        // Nothing to write out; a second pass would see the same input.
        return Ok(ChunkResult {
            text: restored.text,
            finish,
            lost: restored.missing.len(),
            duplicated: restored.duplicated.len(),
        });
    }
    totals.retries += 1;
    let plain = masked.unmask_except(core, |kind| kind == Kind::ControlToken);
    let (output, finish) = run(
        engine,
        pair,
        &plain,
        context.as_ref(),
        terms,
        cancel,
        totals,
    )?;
    let restored = masked.restore(&output, &control);
    Ok(ChunkResult {
        text: restored.text,
        finish,
        lost: restored.missing.len(),
        duplicated: restored.duplicated.len(),
    })
}

fn run(
    engine: &mut dyn Engine,
    pair: LangPair,
    text: &str,
    context: Option<&SecretText>,
    terms: &[Term],
    cancel: &CancelToken,
    totals: &mut Totals,
) -> Result<(String, Finish), EngineError> {
    let text = SecretText::new(text);
    let mut request = Request {
        pair,
        text: &text,
        context,
        terms,
        max_new_tokens: 0,
        cancel: cancel.clone(),
    };
    let prompt = engine.prompt_tokens(&request)?;
    let source = engine.count_tokens(text.expose());
    let room = (engine.window() as usize).saturating_sub(prompt);
    request.max_new_tokens =
        u32::try_from((2 * source + ANSWER_SLACK).min(room)).unwrap_or(u32::MAX);
    let t = engine.translate(&request, &mut |_| {})?;
    let s = &t.stats;
    totals.prompt_tokens += u64::from(s.prompt_tokens);
    totals.generated_tokens += u64::from(s.generated_tokens);
    totals.context_ms += s.context_ms;
    totals.prompt_ms += s.prompt_ms;
    totals.generate_ms += s.generate_ms;
    // Models like to end with a newline the source didn't have.
    let output = t.text.into_exposed();
    Ok((output.trim_end().to_owned(), t.finish))
}

/// The source of a chunk as context for the next one: protected spans
/// written out, control tokens left out.
fn context_text(masked: &Masked, part: &str) -> String {
    let mut out = String::with_capacity(part.len());
    let mut at = 0;
    for (range, n) in masked.style().find(part) {
        out.push_str(&part[at..range.start]);
        if masked.kind(n) != Some(Kind::ControlToken) {
            out.push_str(&masked.unmask_except(&part[range.clone()], |_| false));
        }
        at = range.end;
    }
    out.push_str(&part[at..]);
    out
}

/// The source text before the current chunk, trimmed from the front to a
/// token budget.
struct History {
    budget: usize,
    parts: VecDeque<(String, usize)>,
    used: usize,
}

impl History {
    fn new(budget: usize) -> Self {
        Self {
            budget,
            parts: VecDeque::new(),
            used: 0,
        }
    }

    fn push(&mut self, text: &str, count: &dyn Fn(&str) -> usize) {
        if self.budget == 0 {
            return;
        }
        let tokens = count(text);
        self.parts.push_back((text.to_owned(), tokens));
        self.used += tokens;
        while self.used > self.budget {
            let Some((_, t)) = self.parts.pop_front() else {
                break;
            };
            self.used -= t;
        }
    }

    fn end_paragraph(&mut self) {
        if let Some((last, _)) = self.parts.back_mut() {
            let trimmed = last.trim_end().len();
            last.truncate(trimmed);
            last.push_str("\n\n");
        }
    }

    fn text(&self) -> String {
        let mut out: String = self.parts.iter().map(|(t, _)| t.as_str()).collect();
        let trimmed = out.trim_end().len();
        out.truncate(trimmed);
        out
    }
}

/// The checks that look at a whole unit once all its chunks are back, and
/// the glossary variant the translation used for each entry it needed.
fn check_unit(
    unit: &Unit,
    translated: &str,
    pair: LangPair,
    options: &Options,
) -> (Vec<Issue>, Vec<(usize, usize)>) {
    let mut issues = Vec::new();
    let mut used = Vec::new();
    let source = without_spans(
        &unit.text,
        &mask::normalize(
            unit.protect
                .iter()
                .cloned()
                .chain(mask::protected_spans(&unit.text))
                .collect(),
        ),
    );
    let target = without_spans(translated, &mask::protected_spans(translated));
    let diff = check::numbers(&source, pair.source(), &target, pair.target());
    if !diff.is_empty() {
        issues.push(Issue::NumbersDiffer {
            missing: diff.missing,
            added: diff.added,
        });
    }
    if check::too_short(&source, &target) {
        issues.push(Issue::TooShort);
    }
    if options.format == Format::Markdown
        && markdown::inline_structure(&unit.text) != markdown::inline_structure(translated)
    {
        issues.push(Issue::StructureDiffers);
    }
    if let Some(glossary) = options.glossary.as_deref() {
        let mut entries: Vec<usize> = Vec::new();
        for hit in glossary.find(&source, pair.source()) {
            if !entries.contains(&hit.entry) {
                entries.push(hit.entry);
            }
        }
        for entry in entries {
            match glossary.find_entry(entry, &target, pair.target()) {
                Some(hit) => used.push((entry, hit.term)),
                None => issues.push(Issue::TermMissing { entry }),
            }
        }
    }
    (issues, used)
}

fn without_spans(text: &str, spans: &[mask::Span]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for span in spans {
        out.push_str(&text[at..span.range.start]);
        out.push(' ');
        at = span.range.end;
    }
    out.push_str(&text[at..]);
    out
}
