//! The worker thread, the one place the model lives.
//!
//! Loading a model and translating both block for seconds to minutes, and
//! llama.cpp wants one owner for its context. So a single thread owns the
//! engine and works through a queue: load this model, translate that text.
//! Everything else talks to it through [`Worker`], which never blocks on the
//! model. Cancelling goes around the queue, through a token per job.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Instant;

use dolm_core::{LangPair, SecretText};
use dolm_engine::{CancelToken, Engine, Finish};
use dolm_glossary::Glossary;
use dolm_segment::{Event, Flag, Format, Options, Totals};
use serde::Serialize;

use crate::catalog::{Loader, ModelStatus};

/// A job's id, unique for the life of the app.
pub type JobId = u64;

/// What the UI hears about a job, in order: any number of `Text` and
/// `Progress` events, then exactly one of `Done` or `Failed`.
///
/// There's deliberately no `Debug`: `Text` carries the translation.
#[derive(Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum JobEvent {
    /// The next finished piece of the translation, to append.
    Text { text: String },
    /// Chunks done out of all chunks in the document.
    Progress { done: usize, total: usize },
    /// The job is over. `cancelled` says whether it stopped early; the text
    /// sent so far is everything that finished.
    Done {
        cancelled: bool,
        stats: JobStats,
        flags: Vec<FlagRecord>,
        /// Where each paragraph's translation sits, for highlighting and
        /// for a retry. Empty for a retry itself.
        units: Vec<UnitRecord>,
    },
    /// The job failed before it finished. The message never contains text.
    Failed { message: String },
}

/// What a job cost. Counts and times only.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct JobStats {
    pub units: usize,
    pub chunks: usize,
    pub retries: usize,
    pub pinned: usize,
    pub prompt_tokens: u64,
    pub generated_tokens: u64,
    pub tokens_per_second: Option<f64>,
    pub total_ms: f64,
}

/// A flag as the UI sees it: where in the source, and what.
///
/// Offsets here and in [`UnitRecord`] count UTF-16 code units, the way
/// JavaScript strings do, not bytes.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FlagRecord {
    /// Where the unit sits in the source text.
    pub start: usize,
    pub end: usize,
    /// The line the unit starts on, from 1.
    pub line: usize,
    pub issue: &'static str,
    pub whole_document: bool,
    /// The glossary entry a term flag is about.
    pub term: Option<TermRecord>,
}

/// A glossary entry, as a term flag shows it: its preferred terms. They
/// stay out of `Debug`, like the glossary's own types.
#[derive(Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TermRecord {
    pub entry: usize,
    pub source: String,
    pub target: String,
}

impl std::fmt::Debug for TermRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "TermRecord(entry {})", self.entry)
    }
}

/// A paragraph of the source and its translation, in UTF-16 code units.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UnitRecord {
    pub source_start: usize,
    pub source_end: usize,
    pub target_start: usize,
    pub target_end: usize,
}

/// What the worker is doing, for the status bar.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub model: Option<ModelStatus>,
    /// The id of a model being loaded right now.
    pub loading: Option<String>,
    /// Why the last load failed, if it did.
    pub load_error: Option<String>,
    /// The job running right now.
    pub job: Option<JobId>,
    /// The last finished job's numbers.
    pub last_job: Option<JobStats>,
}

/// One translation to do.
pub struct Job {
    pub pair: LangPair,
    pub text: SecretText,
    pub format: Format,
    pub glossary: Option<Arc<Glossary>>,
    pub pin_missed: bool,
    /// Translate only this paragraph again, instead of the whole text.
    pub retry: Option<Retry>,
}

/// A paragraph to translate again with some glossary terms pinned.
pub struct Retry {
    /// The paragraph's bytes in the source.
    pub range: Range<usize>,
    /// The glossary entries to pin.
    pub pin: Vec<usize>,
}

type Sink = Box<dyn FnMut(JobEvent) + Send>;
type LoadDone = Box<dyn FnOnce(Result<ModelStatus, String>) + Send>;

enum Message {
    Load { id: String, done: LoadDone },
    Translate { id: JobId, job: Job, sink: Sink },
}

#[derive(Default)]
struct Shared {
    status: Mutex<Status>,
    /// Cancel tokens of the jobs that are queued or running.
    tokens: Mutex<HashMap<JobId, CancelToken>>,
    next: AtomicU64,
}

/// The handle everything outside the worker thread uses. Cheap to share.
pub struct Worker {
    tx: Mutex<mpsc::Sender<Message>>,
    shared: Arc<Shared>,
}

impl Worker {
    /// Start the thread. It runs until the `Worker` is dropped.
    pub fn start(loader: impl Loader) -> Self {
        let (tx, rx) = mpsc::channel();
        let shared = Arc::new(Shared::default());
        let thread_shared = Arc::clone(&shared);
        thread::Builder::new()
            .name("dolm-engine".into())
            .spawn(move || run(loader, rx, &thread_shared))
            .expect("the worker thread starts");
        Self {
            tx: Mutex::new(tx),
            shared,
        }
    }

    /// Queue a model load. The current model is dropped first, so only one
    /// is ever in memory. `done` runs on the worker thread.
    pub fn load(
        &self,
        id: String,
        done: impl FnOnce(Result<ModelStatus, String>) + Send + 'static,
    ) {
        self.send(Message::Load {
            id,
            done: Box::new(done),
        });
    }

    /// Queue a translation and return its id. `sink` runs on the worker
    /// thread and gets every event of the job.
    pub fn translate(&self, job: Job, sink: impl FnMut(JobEvent) + Send + 'static) -> JobId {
        let id = self.shared.next.fetch_add(1, Ordering::Relaxed) + 1;
        lock(&self.shared.tokens).insert(id, CancelToken::new());
        self.send(Message::Translate {
            id,
            job,
            sink: Box::new(sink),
        });
        id
    }

    /// Stop a job, queued or running. Returns false for a job that already
    /// finished or never existed.
    pub fn cancel(&self, id: JobId) -> bool {
        match lock(&self.shared.tokens).get(&id) {
            Some(token) => {
                token.cancel();
                true
            }
            None => false,
        }
    }

    pub fn status(&self) -> Status {
        lock(&self.shared.status).clone()
    }

    fn send(&self, message: Message) {
        // The thread only ends when the Worker drops, so this can't fail
        // while we hold one.
        let _ = lock(&self.tx).send(message);
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn run(loader: impl Loader, rx: mpsc::Receiver<Message>, shared: &Shared) {
    let mut engine: Option<Box<dyn Engine>> = None;
    for message in rx {
        match message {
            Message::Load { id, done } => {
                // Drop the old model before the new one takes its memory.
                engine = None;
                {
                    let mut status = lock(&shared.status);
                    status.model = None;
                    status.loading = Some(id.clone());
                    status.load_error = None;
                }
                let result = loader.load(&id);
                let reply = {
                    let mut status = lock(&shared.status);
                    status.loading = None;
                    match result {
                        Ok(loaded) => {
                            engine = Some(loaded.engine);
                            status.model = Some(loaded.status.clone());
                            Ok(loaded.status)
                        }
                        Err(e) => {
                            status.load_error = Some(e.clone());
                            Err(e)
                        }
                    }
                };
                done(reply);
            }
            Message::Translate { id, job, mut sink } => {
                let cancel = lock(&shared.tokens).get(&id).cloned().unwrap_or_default();
                lock(&shared.status).job = Some(id);
                #[cfg(feature = "leak-drill")]
                let drill = crate::drill::Drill::start(job.text.expose());
                let event = match engine.as_deref_mut() {
                    Some(engine) => translate(engine, &job, &cancel, &mut sink),
                    None => JobEvent::Failed {
                        message: "no model is loaded".into(),
                    },
                };
                {
                    let mut status = lock(&shared.status);
                    status.job = None;
                    if let JobEvent::Done { stats, .. } = &event {
                        status.last_job = Some(stats.clone());
                    }
                }
                lock(&shared.tokens).remove(&id);
                #[cfg(feature = "leak-drill")]
                drill.finish(job.text.expose());
                sink(event);
            }
        }
    }
}

fn translate(
    engine: &mut dyn Engine,
    job: &Job,
    cancel: &CancelToken,
    sink: &mut Sink,
) -> JobEvent {
    if cancel.is_cancelled() {
        return JobEvent::Done {
            cancelled: true,
            stats: JobStats::default(),
            flags: Vec::new(),
            units: Vec::new(),
        };
    }
    let started = Instant::now();
    let options = Options {
        format: job.format,
        glossary: job.glossary.clone(),
        pin_missed: job.pin_missed,
        ..Options::default()
    };
    let source = job.text.expose();
    let glossary = job.glossary.as_deref();
    if let Some(retry) = &job.retry {
        let result = dolm_segment::retry_unit(
            engine,
            job.pair,
            &job.text,
            &options,
            retry.range.clone(),
            &retry.pin,
            cancel,
        );
        return match result {
            Ok(Some(unit)) => {
                let cancelled = unit.finish == Finish::Cancelled;
                if !cancelled {
                    sink(JobEvent::Text {
                        text: unit.text.expose().to_owned(),
                    });
                }
                JobEvent::Done {
                    cancelled,
                    stats: stats(&unit.totals, started),
                    flags: flag_records(&unit.flags, source, job.pair, glossary),
                    units: Vec::new(),
                }
            }
            Ok(None) => JobEvent::Failed {
                message: "that paragraph isn't in the text any more; translate it again".into(),
            },
            Err(e) => JobEvent::Failed {
                message: e.to_string(),
            },
        };
    }
    let result = dolm_segment::translate(engine, job.pair, &job.text, &options, cancel, &mut |e| {
        sink(match e {
            Event::Text(text) => JobEvent::Text {
                text: text.to_owned(),
            },
            Event::Progress { done, total } => JobEvent::Progress { done, total },
        })
    });
    match result {
        Ok(doc) => {
            let output = doc.text.expose();
            JobEvent::Done {
                cancelled: doc.finish == Finish::Cancelled,
                stats: stats(&doc.totals, started),
                flags: flag_records(&doc.flags, source, job.pair, glossary),
                units: doc
                    .units
                    .iter()
                    .map(|u| UnitRecord {
                        source_start: utf16(source, u.source.start),
                        source_end: utf16(source, u.source.end),
                        target_start: utf16(output, u.target.start),
                        target_end: utf16(output, u.target.end),
                    })
                    .collect(),
            }
        }
        Err(e) => JobEvent::Failed {
            message: e.to_string(),
        },
    }
}

fn stats(t: &Totals, started: Instant) -> JobStats {
    JobStats {
        units: t.units,
        chunks: t.chunks,
        retries: t.retries,
        pinned: t.pinned,
        prompt_tokens: t.prompt_tokens,
        generated_tokens: t.generated_tokens,
        tokens_per_second: t.tokens_per_second(),
        total_ms: started.elapsed().as_secs_f64() * 1000.0,
    }
}

fn flag_records(
    flags: &[Flag],
    source: &str,
    pair: LangPair,
    glossary: Option<&Glossary>,
) -> Vec<FlagRecord> {
    flags
        .iter()
        .map(|f| FlagRecord {
            start: utf16(source, f.range.start),
            end: utf16(source, f.range.end),
            line: f.line(source),
            issue: f.issue.name(),
            whole_document: f.whole_document(source),
            term: f.issue.entry().and_then(|entry| {
                let e = glossary?.entry(entry)?;
                Some(TermRecord {
                    entry,
                    source: e.preferred(pair.source()).to_owned(),
                    target: e.preferred(pair.target()).to_owned(),
                })
            }),
        })
        .collect()
}

/// A byte offset into `text` as a count of UTF-16 code units.
pub fn utf16(text: &str, byte: usize) -> usize {
    text.get(..byte).map_or(0, |t| t.encode_utf16().count())
}

/// A count of UTF-16 code units as a byte offset into `text`, if it falls
/// on a character boundary.
pub fn from_utf16(text: &str, units: usize) -> Option<usize> {
    let mut count = 0;
    for (byte, c) in text.char_indices() {
        if count == units {
            return Some(byte);
        }
        count += c.len_utf16();
        if count > units {
            return None;
        }
    }
    (count == units).then_some(text.len())
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;
    use std::time::Duration;

    use dolm_core::Lang;
    use dolm_engine::MockEngine;

    use super::*;
    use crate::catalog::Loaded;

    /// Loads the mock for any id but `broken`, with a delay per word so
    /// there's time to cancel.
    struct Mocks {
        delay: Duration,
    }

    impl Loader for Mocks {
        fn load(&self, id: &str) -> Result<Loaded, String> {
            if id == "broken" {
                return Err("that file doesn't match its pin".into());
            }
            Ok(Loaded {
                engine: Box::new(MockEngine::with_delay(self.delay)),
                status: ModelStatus {
                    id: id.into(),
                    ..ModelStatus::default()
                },
            })
        }
    }

    fn worker(delay_ms: u64) -> Worker {
        Worker::start(Mocks {
            delay: Duration::from_millis(delay_ms),
        })
    }

    fn load(worker: &Worker, id: &str) -> Result<ModelStatus, String> {
        let (tx, rx) = mpsc::channel();
        worker.load(id.into(), move |r| tx.send(r).unwrap());
        rx.recv_timeout(Duration::from_secs(5)).unwrap()
    }

    fn job(text: &str) -> Job {
        Job {
            pair: LangPair::new(Lang::De, Lang::En).unwrap(),
            text: SecretText::new(text),
            format: Format::Plain,
            glossary: None,
            pin_missed: false,
            retry: None,
        }
    }

    fn submit(worker: &Worker, text: &str) -> (JobId, Receiver<JobEvent>) {
        let (tx, rx) = mpsc::channel();
        let id = worker.translate(job(text), move |e| {
            let _ = tx.send(e);
        });
        (id, rx)
    }

    /// Collect a job's events up to and including the last one.
    fn finish(rx: &Receiver<JobEvent>) -> (String, Vec<JobEvent>) {
        let mut text = String::new();
        let mut events = Vec::new();
        loop {
            let event = rx
                .recv_timeout(Duration::from_secs(10))
                .expect("the job ends");
            if let JobEvent::Text { text: t } = &event {
                text.push_str(t);
            }
            let last = matches!(event, JobEvent::Done { .. } | JobEvent::Failed { .. });
            events.push(event);
            if last {
                return (text, events);
            }
        }
    }

    #[test]
    fn a_job_streams_its_text_and_ends_with_done() {
        let worker = worker(0);
        load(&worker, "m").unwrap();
        let (_, rx) = submit(&worker, "hallo welt\n\nzweiter absatz");
        let (text, events) = finish(&rx);
        assert_eq!(text, "[de->en] HALLO WELT\n\n[de->en] ZWEITER ABSATZ");
        assert!(
            events
                .iter()
                .any(|e| matches!(e, JobEvent::Progress { done: 2, total: 2 }))
        );
        let Some(JobEvent::Done {
            cancelled, stats, ..
        }) = events.last()
        else {
            panic!("the last event is Done");
        };
        assert!(!cancelled);
        assert_eq!(stats.units, 2);
        assert_eq!(worker.status().last_job.as_ref(), Some(stats));
    }

    #[test]
    fn term_flags_name_the_term_and_a_retry_pins_it() {
        let worker = worker(0);
        load(&worker, "m").unwrap();
        let glossary = Arc::new(Glossary::from_csv("de,en\nMieter,tenant\n").unwrap());
        // "Grüße" puts two-byte characters before the flagged paragraph.
        let text = "viele grüße.\n\nder mieter zahlt.";
        let (tx, rx) = mpsc::channel();
        worker.translate(
            Job {
                glossary: Some(Arc::clone(&glossary)),
                ..job(text)
            },
            move |e| {
                let _ = tx.send(e);
            },
        );
        let (output, events) = finish(&rx);
        let Some(JobEvent::Done { flags, units, .. }) = events.last() else {
            panic!("done");
        };
        let flag = &flags[0];
        assert_eq!(flag.issue, "term-missing");
        // UTF-16 offsets: "grüße" is five code units, and seven bytes.
        assert_eq!((flag.start, flag.end), (14, 31));
        assert_eq!(
            flag.term,
            Some(TermRecord {
                entry: 0,
                source: "Mieter".into(),
                target: "tenant".into(),
            })
        );
        assert_eq!(units.len(), 2);
        let utf16: Vec<u16> = output.encode_utf16().collect();
        let second = String::from_utf16(&utf16[units[1].target_start..units[1].target_end]);
        assert_eq!(second.unwrap(), "[de->en] DER MIETER ZAHLT.");

        let start = from_utf16(text, flag.start).unwrap();
        let end = from_utf16(text, flag.end).unwrap();
        assert_eq!(&text[start..end], "der mieter zahlt.");
        let (tx, rx) = mpsc::channel();
        worker.translate(
            Job {
                glossary: Some(glossary),
                retry: Some(Retry {
                    range: start..end,
                    pin: vec![0],
                }),
                ..job(text)
            },
            move |e| {
                let _ = tx.send(e);
            },
        );
        let (output, events) = finish(&rx);
        assert_eq!(output, "[de->en] DER tenant ZAHLT.");
        let Some(JobEvent::Done { flags, stats, .. }) = events.last() else {
            panic!("done");
        };
        assert!(flags.is_empty());
        assert_eq!(stats.pinned, 1);
    }

    #[test]
    fn term_records_keep_their_terms_out_of_debug() {
        let term = TermRecord {
            entry: 3,
            source: "Mieter".into(),
            target: "lessee".into(),
        };
        let shown = format!("{term:?}");
        assert!(
            !shown.contains("Mieter") && !shown.contains("lessee"),
            "{shown}"
        );
    }

    #[test]
    fn utf16_offsets_round_trip() {
        let text = "a€😀b";
        let cuts = [(0, 0), (1, 1), (4, 2), (8, 4), (9, 5)];
        for (byte, unit) in cuts {
            assert_eq!(utf16(text, byte), unit);
            assert_eq!(from_utf16(text, unit), Some(byte));
        }
        assert_eq!(from_utf16(text, 3), None, "inside the emoji");
        assert_eq!(from_utf16(text, 6), None, "past the end");
    }

    #[test]
    fn without_a_model_a_job_fails() {
        let worker = worker(0);
        let (_, rx) = submit(&worker, "hallo");
        let (_, events) = finish(&rx);
        assert!(matches!(events.last(), Some(JobEvent::Failed { .. })));
    }

    #[test]
    fn cancel_stops_a_running_job() {
        let worker = worker(20);
        load(&worker, "m").unwrap();
        let long = "wort ".repeat(400);
        let (id, rx) = submit(&worker, &long);
        // Wait until it's running.
        while worker.status().job != Some(id) {
            thread::sleep(Duration::from_millis(1));
        }
        assert!(worker.cancel(id));
        let (_, events) = finish(&rx);
        assert!(matches!(
            events.last(),
            Some(JobEvent::Done {
                cancelled: true,
                ..
            })
        ));
        assert!(!worker.cancel(id), "a finished job can't be cancelled");
    }

    #[test]
    fn cancel_reaches_a_job_still_in_the_queue() {
        let worker = worker(20);
        load(&worker, "m").unwrap();
        let (first, first_rx) = submit(&worker, &"wort ".repeat(100));
        let (second, second_rx) = submit(&worker, "hallo");
        assert!(worker.cancel(second));
        worker.cancel(first);
        finish(&first_rx);
        let (text, events) = finish(&second_rx);
        assert!(text.is_empty());
        assert!(matches!(
            events.last(),
            Some(JobEvent::Done {
                cancelled: true,
                ..
            })
        ));
    }

    #[test]
    fn a_failed_load_leaves_no_model() {
        let worker = worker(0);
        load(&worker, "m").unwrap();
        assert!(load(&worker, "broken").is_err());
        let status = worker.status();
        assert_eq!(status.model, None);
        assert!(status.load_error.unwrap().contains("pin"));
    }

    #[test]
    fn the_ui_stays_free_while_a_job_runs() {
        // A status read must not wait for the job, however long it takes.
        let worker = worker(20);
        load(&worker, "m").unwrap();
        let (id, rx) = submit(&worker, &"wort ".repeat(200));
        let started = Instant::now();
        for _ in 0..100 {
            worker.status();
        }
        assert!(started.elapsed() < Duration::from_millis(200));
        worker.cancel(id);
        finish(&rx);
    }
}
