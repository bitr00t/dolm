//! The document pipeline against scripted engines.
//!
//! An engine that echoes its input is the strongest test there is for the
//! plumbing: whatever the pipeline cuts, masks and chunks, the output has to
//! be the source again, byte for byte.

use std::sync::Arc;

use dolm_core::{Lang, LangPair, SecretText};
use dolm_engine::{CancelToken, Engine, EngineError, Finish, Request, Stats, Translation};
use dolm_glossary::Glossary;
use dolm_segment::mask::Style;
use dolm_segment::{Chunking, Event, Format, Issue, Options, retry_unit, translate};
use proptest::prelude::*;

type Script = Box<dyn FnMut(&str, usize) -> (String, Finish)>;

/// An engine that answers with whatever its script returns. Tokens are
/// words. It remembers every request's text and context, and the glossary
/// terms it got.
struct Scripted {
    script: Script,
    window: u32,
    takes_context: bool,
    takes_terms: bool,
    calls: Vec<(String, Option<String>)>,
    terms: Vec<Vec<(String, String)>>,
}

impl Scripted {
    fn new(script: impl FnMut(&str, usize) -> (String, Finish) + 'static) -> Self {
        Self {
            script: Box::new(script),
            window: 4096,
            takes_context: false,
            takes_terms: false,
            calls: Vec::new(),
            terms: Vec::new(),
        }
    }

    fn echo() -> Self {
        Self::new(|text, _| (text.to_owned(), Finish::Stop))
    }
}

impl Engine for Scripted {
    fn name(&self) -> &str {
        "scripted"
    }

    fn translate(
        &mut self,
        request: &Request<'_>,
        sink: &mut dyn FnMut(&str),
    ) -> Result<Translation, EngineError> {
        let text = request.text.expose();
        self.calls.push((
            text.to_owned(),
            request.context.map(|c| c.expose().to_owned()),
        ));
        self.terms.push(
            request
                .terms
                .iter()
                .map(|t| (t.source.clone(), t.target.clone()))
                .collect(),
        );
        let (out, finish) = (self.script)(text, self.calls.len());
        sink(&out);
        Ok(Translation {
            text: SecretText::new(out),
            finish,
            stats: Stats {
                prompt_tokens: self.prompt_tokens(request)? as u32,
                ..Stats::default()
            },
        })
    }

    fn count_tokens(&self, text: &str) -> usize {
        text.split_whitespace().count()
    }

    fn prompt_tokens(&self, request: &Request<'_>) -> Result<usize, EngineError> {
        let context = request.context.map_or(0, |c| self.count_tokens(c.expose()));
        Ok(10 + context + self.count_tokens(request.text.expose()))
    }

    fn window(&self) -> u32 {
        self.window
    }

    fn takes_context(&self) -> bool {
        self.takes_context
    }

    fn takes_terms(&self) -> bool {
        self.takes_terms
    }
}

fn de_en() -> LangPair {
    LangPair::new(Lang::De, Lang::En).unwrap()
}

fn run(engine: &mut Scripted, source: &str, options: &Options) -> dolm_segment::Document {
    translate(
        engine,
        de_en(),
        &SecretText::new(source),
        options,
        &CancelToken::new(),
        &mut |_| {},
    )
    .unwrap()
}

const LETTER: &str = "Sehr geehrte Frau Dr. Weber,\n\n\
    bitte überweisen Sie 1.250,50 EUR bis zum 14. März 2027 auf DE89 3704 0044 0532 0130 00. \
    Details finden Sie unter https://example.com/rechnung/42. Fragen an buchhaltung@example.com.\n\n\
    Der Text <end_of_turn> bleibt Text.\n\n\
    Mit freundlichen Grüßen\nAnna Schmidt\n";

#[test]
fn an_echo_gives_the_source_back() {
    let mut engine = Scripted::echo();
    let doc = run(&mut engine, LETTER, &Options::default());
    assert_eq!(doc.text.expose(), LETTER);
    assert!(doc.flags.is_empty(), "{:?}", doc.flags);
    assert_eq!(doc.finish, Finish::Stop);
    assert_eq!(doc.totals.units, 4);
    for unit in &doc.units {
        assert_eq!(
            &LETTER[unit.source.clone()],
            &doc.text.expose()[unit.target.clone()]
        );
    }
    // The model never sees what's protected.
    for (text, _) in &engine.calls {
        assert!(!text.contains("DE89"), "{text}");
        assert!(!text.contains("<end_of_turn>"), "{text}");
        assert!(!text.contains("https://"), "{text}");
    }
}

#[test]
fn small_windows_mean_more_chunks() {
    let mut engine = Scripted::echo();
    engine.window = 120;
    let options = Options {
        chunking: Chunking::Tokens(1000),
        ..Options::default()
    };
    let doc = run(&mut engine, LETTER, &options);
    assert_eq!(doc.text.expose(), LETTER);
    // (120 - 10 prompt - 32 slack) / 3 = 26 tokens per chunk.
    assert_eq!(doc.totals.chunk_limit, 26);
    assert_eq!(doc.totals.chunks, 4);

    let mut engine = Scripted::echo();
    let sentences = Options {
        chunking: Chunking::Sentences,
        ..Options::default()
    };
    let doc = run(&mut engine, LETTER, &sentences);
    assert_eq!(doc.text.expose(), LETTER);
    // The closing line break counts as a sentence end.
    assert_eq!(doc.totals.chunks, 7);
}

#[test]
fn a_lost_placeholder_gets_one_retry_without_masks() {
    // The first answer drops every placeholder; later ones echo.
    let mut engine = Scripted::new(|text, call| {
        if call == 1 {
            let stripped = Style::DoubleBracket.find(text).into_iter().rev().fold(
                text.to_owned(),
                |mut t, (r, _)| {
                    t.replace_range(r, "");
                    t
                },
            );
            (stripped, Finish::Stop)
        } else {
            (text.to_owned(), Finish::Stop)
        }
    });
    let source = "Zahlen Sie auf DE89 3704 0044 0532 0130 00 ein.";
    let doc = run(&mut engine, source, &Options::default());
    assert_eq!(doc.text.expose(), source);
    assert_eq!(doc.totals.retries, 1);
    assert!(doc.flags.is_empty(), "{:?}", doc.flags);
    assert_eq!(engine.calls[1].0, source, "the retry sees the IBAN itself");
}

#[test]
fn control_tokens_stay_masked_even_in_the_retry() {
    let drop_all = |text: &str, _| {
        let out = Style::DoubleBracket.find(text).into_iter().rev().fold(
            text.to_owned(),
            |mut t, (r, _)| {
                t.replace_range(r, "");
                t
            },
        );
        (out, Finish::Stop)
    };
    let mut engine = Scripted::new(drop_all);
    let source = "Siehe www.example.com und <|extra_0|> hier.";
    let doc = run(&mut engine, source, &Options::default());
    assert_eq!(doc.totals.retries, 1);
    assert!(!engine.calls[1].0.contains("<|extra_0|>"));
    assert!(engine.calls[1].0.contains("www.example.com"));
    assert_eq!(
        doc.flags.iter().map(|f| &f.issue).collect::<Vec<_>>(),
        [&Issue::PlaceholderLost(1)]
    );
}

#[test]
fn checks_turn_into_flags() {
    let mut engine = Scripted::new(|_, _| ("Kurz, 7.".to_owned(), Finish::Length));
    let source = "Die Kündigungsfrist beträgt drei Monate zum Ende eines Kalendermonats, \
                  also mindestens 90 Tage.";
    let doc = run(&mut engine, source, &Options::default());
    let issues: Vec<&Issue> = doc.flags.iter().map(|f| &f.issue).collect();
    assert_eq!(
        issues,
        [
            &Issue::CutOff,
            &Issue::NumbersDiffer {
                missing: 1,
                added: 1
            },
            &Issue::TooShort,
        ]
    );
    assert!(doc.flags.iter().all(|f| f.range == (0..source.len())));
}

#[test]
fn flags_know_their_line_and_name() {
    let mut engine = Scripted::new(|text, _| {
        let answer = if text.starts_with("Zweiter") {
            "Second."
        } else {
            text
        };
        (answer.to_owned(), Finish::Stop)
    });
    let source = "Erster Absatz.\n\nZweiter Absatz mit 42 Zeichen, die fehlen werden.\n";
    let doc = run(&mut engine, source, &Options::default());
    let flag = &doc.flags[0];
    assert_eq!(flag.issue.name(), "numbers-differ");
    assert_eq!(flag.line(source), 3);
    assert!(!flag.whole_document(source));
}

#[test]
fn markdown_structure_changes_are_flagged() {
    // A model that drops emphasis markers.
    let mut engine = Scripted::new(|text, _| (text.replace('*', ""), Finish::Stop));
    let source = "# Titel\n\nDas ist *wichtig*.\n";
    let options = Options {
        format: Format::Markdown,
        ..Options::default()
    };
    let doc = run(&mut engine, source, &options);
    assert_eq!(doc.text.expose(), "# Titel\n\nDas ist wichtig.\n");
    let issues: Vec<&Issue> = doc.flags.iter().map(|f| &f.issue).collect();
    assert_eq!(issues, [&Issue::StructureDiffers]);
}

#[test]
fn a_date_that_looks_like_a_list_stays_a_paragraph() {
    let mut engine = Scripted::new(|text, _| {
        let answer = match text {
            "Part 1" => "Teil 1",
            _ => "14. JANUAR, 22:26 Uhr, 2543.",
        };
        (answer.to_owned(), Finish::Stop)
    });
    let source = "## Part 1\n\nJANUARY 14th, 10:26 PM, 2543.\n";
    let options = Options {
        format: Format::Markdown,
        ..Options::default()
    };
    let doc = translate(
        &mut engine,
        LangPair::new(Lang::En, Lang::De).unwrap(),
        &SecretText::new(source),
        &options,
        &CancelToken::new(),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(
        doc.text.expose(),
        "## Teil 1\n\n14\\. JANUAR, 22:26 Uhr, 2543.\n"
    );
    assert!(doc.flags.is_empty(), "{:?}", doc.flags);
}

#[test]
fn context_carries_the_text_before_the_chunk() {
    let mut engine = Scripted::echo();
    engine.takes_context = true;
    let options = Options {
        chunking: Chunking::Sentences,
        context_tokens: 6,
        ..Options::default()
    };
    let source = "Eins zwei drei. Vier fünf sechs.\n\nSieben <eos> acht neun.";
    let doc = run(&mut engine, source, &options);
    assert_eq!(doc.text.expose(), source);
    let contexts: Vec<Option<&str>> = engine.calls.iter().map(|(_, c)| c.as_deref()).collect();
    assert_eq!(
        contexts,
        [
            None,
            Some("Eins zwei drei."),
            Some("Eins zwei drei. Vier fünf sechs."),
        ]
    );

    // Engines without context never get one.
    let mut engine = Scripted::echo();
    run(&mut engine, source, &options);
    assert!(engine.calls.iter().all(|(_, c)| c.is_none()));
}

#[test]
fn cancelling_keeps_what_was_finished() {
    let cancel = CancelToken::new();
    let trigger = cancel.clone();
    let mut engine = Scripted::new(move |text, call| {
        if call == 2 {
            trigger.cancel();
            return (String::new(), Finish::Cancelled);
        }
        (text.to_owned(), Finish::Stop)
    });
    let mut events = Vec::new();
    let doc = translate(
        &mut engine,
        de_en(),
        &SecretText::new("Erster Absatz.\n\nZweiter Absatz.\n\nDritter."),
        &Options::default(),
        &cancel,
        &mut |e| {
            events.push(match e {
                Event::Text(t) => format!("text {t:?}"),
                Event::Progress { done, total } => format!("{done}/{total}"),
            })
        },
    )
    .unwrap();
    assert_eq!(doc.finish, Finish::Cancelled);
    assert_eq!(doc.text.expose(), "Erster Absatz.\n\n");
    assert_eq!(
        events,
        ["0/3", "1/3", "text \"Erster Absatz.\"", "text \"\\n\\n\""]
    );
}

fn word() -> impl Strategy<Value = String> {
    prop_oneof![
        8 => "[A-Za-zäöüß]{1,9}",
        // Numbers that read the same in both languages. "1,250" doesn't,
        // and an echo of it gets flagged, rightly.
        1 => "[0-9]{1,4}([.,][0-9]{1,2})?",
        1 => Just("https://example.com/a?b=1".to_owned()),
        1 => Just("DE89 3704 0044 0532 0130 00".to_owned()),
        1 => Just("<end_of_turn>".to_owned()),
        1 => Just("`x = 1`".to_owned()),
        1 => Just("z. B.".to_owned()),
    ]
}

fn sentence() -> impl Strategy<Value = String> {
    (prop::collection::vec(word(), 1..12), "[.!?]")
        .prop_map(|(w, end)| format!("{}{end}", w.join(" ")))
}

fn plain_document() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop::collection::vec(sentence(), 1..5).prop_map(|s| s.join(" ")),
        1..5,
    )
    .prop_map(|p| p.join("\n\n"))
}

proptest! {
    #[test]
    fn echo_is_identity_for_any_chunking(
        doc in plain_document(),
        window in 60u32..400,
        sentences in any::<bool>(),
        style in proptest::sample::select(Style::ALL.to_vec()),
    ) {
        let mut engine = Scripted::echo();
        engine.window = window;
        engine.takes_context = true;
        let options = Options {
            chunking: if sentences { Chunking::Sentences } else { Chunking::Tokens(50) },
            context_tokens: 20,
            style,
            ..Options::default()
        };
        let out = run(&mut engine, &doc, &options);
        prop_assert_eq!(out.text.expose(), doc.as_str());
        prop_assert!(out.flags.is_empty(), "{:?}", out.flags);
    }
}

fn glossary(csv: &str) -> Option<Arc<Glossary>> {
    Some(Arc::new(Glossary::from_csv(csv).unwrap()))
}

/// Swaps words for their English glossary term, the way a model that
/// follows the glossary would, and leaves everything else.
fn follow(pairs: &'static [(&'static str, &'static str)]) -> Scripted {
    Scripted::new(move |text, _| {
        let mut out = text.to_owned();
        for (de, en) in pairs {
            out = out.replace(de, en);
        }
        (out, Finish::Stop)
    })
}

const TENANCY: &str = "Der Mieter zahlt die Kaution.\n\nDie Kaution des Mieters ist fällig.\n";

#[test]
fn glossary_terms_reach_the_prompt_chunk_by_chunk() {
    let mut engine = follow(&[("Mieter", "tenant"), ("Kaution", "deposit")]);
    engine.takes_terms = true;
    let options = Options {
        glossary: glossary("de,en\nMieter,tenant\nKaution,deposit\nMiete,rent\n"),
        ..Options::default()
    };
    let doc = run(&mut engine, TENANCY, &options);
    let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
    assert_eq!(
        engine.terms,
        [
            vec![pair("Mieter", "tenant"), pair("Kaution", "deposit")],
            vec![pair("Kaution", "deposit"), pair("Mieter", "tenant")],
        ]
    );
    assert!(doc.flags.is_empty(), "{:?}", doc.flags);
}

#[test]
fn engines_without_a_terms_prompt_get_none_but_are_checked() {
    let mut engine = Scripted::echo();
    let options = Options {
        glossary: glossary("de,en\nMieter,tenant\nKaution,deposit\n"),
        ..Options::default()
    };
    let doc = run(&mut engine, TENANCY, &options);
    assert!(engine.terms.iter().all(Vec::is_empty));
    let issues: Vec<&Issue> = doc.flags.iter().map(|f| &f.issue).collect();
    assert_eq!(
        issues,
        [
            &Issue::TermMissing { entry: 0 },
            &Issue::TermMissing { entry: 1 },
            &Issue::TermMissing { entry: 1 },
            &Issue::TermMissing { entry: 0 },
        ]
    );
    assert_eq!(doc.flags[2].line(TENANCY), 3);
}

#[test]
fn a_missed_term_gets_pinned_on_the_second_try() {
    // The model ignores the glossary; only placeholders get through.
    let mut engine = follow(&[("Kaution", "deposit"), ("Der", "The"), ("zahlt", "pays")]);
    let options = Options {
        glossary: glossary("de,en\nMietvertrag|Mietkontrakt,lease\nKaution,deposit\n"),
        pin_missed: true,
        ..Options::default()
    };
    let source = "Der Mieter zahlt die Kaution laut Mietvertrags.";
    let doc = run(&mut engine, source, &options);
    assert!(doc.flags.is_empty(), "{:?}", doc.flags);
    assert_eq!(doc.totals.pinned, 1);
    assert_eq!(engine.calls.len(), 2);
    assert!(
        !engine.calls[1].0.contains("Mietvertrag"),
        "{}",
        engine.calls[1].0
    );
    assert!(
        engine.calls[1].0.contains("Kaution"),
        "only missed terms get pinned"
    );
    assert_eq!(doc.text.expose(), "The Mieter pays die deposit laut lease.");
}

#[test]
fn terms_in_protected_spans_dont_count() {
    let mut engine = Scripted::echo();
    let options = Options {
        glossary: glossary("de,en\nMieter,tenant\n"),
        ..Options::default()
    };
    let doc = run(
        &mut engine,
        "Siehe https://example.com/Mieter/liste.",
        &options,
    );
    assert!(doc.flags.is_empty(), "{:?}", doc.flags);
}

#[test]
fn switching_between_accepted_terms_is_flagged() {
    let mut engine = Scripted::new(|text, call| {
        let en = if call == 1 { "tenant" } else { "lessee" };
        (text.replace("Mieter", en), Finish::Stop)
    });
    let options = Options {
        glossary: glossary("de,en\nMieter,tenant|lessee\n"),
        ..Options::default()
    };
    let doc = run(
        &mut engine,
        "Der Mieter zahlt.\n\nDer Mieter kündigt.\n\nDer Mieter zieht aus.\n",
        &options,
    );
    let issues: Vec<(usize, &Issue)> = doc
        .flags
        .iter()
        .map(|f| (f.range.start, &f.issue))
        .collect();
    assert_eq!(
        issues,
        [
            (19, &Issue::TermInconsistent { entry: 0 }),
            (41, &Issue::TermInconsistent { entry: 0 }),
        ]
    );
}

#[test]
fn chunks_with_terms_go_without_context() {
    let mut engine = Scripted::echo();
    engine.takes_context = true;
    engine.takes_terms = true;
    let options = Options {
        glossary: glossary("de,en\nKaution,deposit\n"),
        context_tokens: 100,
        ..Options::default()
    };
    run(
        &mut engine,
        "Er zahlt pünktlich.\n\nDie Miete steigt.\n\nDie Kaution bleibt.\n",
        &options,
    );
    let context: Vec<bool> = engine.calls.iter().map(|(_, c)| c.is_some()).collect();
    assert_eq!(context, [false, true, false]);
    assert!(engine.terms[2].len() == 1);
}

#[test]
fn one_unit_can_be_retried_with_pins() {
    let source = SecretText::new("Die Miete steigt.\n\n> Der Mieter zahlt\n> die Kaution.\n");
    let options = Options {
        format: Format::Markdown,
        glossary: glossary("de,en\nMieter,tenant\nKaution,deposit\n"),
        ..Options::default()
    };
    let mut engine = Scripted::echo();
    let doc = run(&mut engine, source.expose(), &options);
    let flagged = &doc.flags[0];
    assert_eq!(flagged.issue, Issue::TermMissing { entry: 0 });
    let unit = doc
        .units
        .iter()
        .find(|u| u.source == flagged.range)
        .unwrap()
        .clone();

    let retry = retry_unit(
        &mut engine,
        de_en(),
        &source,
        &options,
        flagged.range.clone(),
        &[0, 1],
        &CancelToken::new(),
    )
    .unwrap()
    .unwrap();
    assert!(retry.flags.is_empty(), "{:?}", retry.flags);
    assert_eq!(retry.totals.pinned, 1);
    // The new text drops in where the old one was.
    let mut text = doc.text.expose().to_owned();
    text.replace_range(unit.target.clone(), retry.text.expose());
    assert_eq!(
        text,
        "Die Miete steigt.\n\n> Der tenant zahlt\n> die deposit.\n"
    );

    let nothing = retry_unit(
        &mut engine,
        de_en(),
        &source,
        &options,
        0..3,
        &[0],
        &CancelToken::new(),
    )
    .unwrap();
    assert!(nothing.is_none());
}
