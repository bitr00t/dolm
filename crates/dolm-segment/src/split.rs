//! Paragraphs and sentences.
//!
//! Both splitters return byte ranges that cover their input exactly: every
//! byte lands in one range, in order, with nothing added or dropped. That's
//! what lets the pipeline put a document back together from its translated
//! parts, and the property tests at the bottom hold every splitter to it.

use std::ops::Range;

use dolm_core::Lang;
use unicode_segmentation::UnicodeSegmentation;

use crate::{Piece, Unit};

/// Split plain text into paragraphs, the runs of text between blank lines.
///
/// Paragraphs come back as [`Piece::Translate`] without their surrounding
/// whitespace. Blank lines, indentation before a paragraph and trailing
/// whitespace after it come back as [`Piece::Keep`], so they survive the
/// translation byte for byte. A line break inside a paragraph stays inside it.
pub fn paragraphs(text: &str) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut para: Option<Range<usize>> = None;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let start = offset;
        offset += line.len();
        if line.trim().is_empty() {
            if let Some(lines) = para.take() {
                push_paragraph(&mut pieces, text, lines);
            }
        } else {
            para.get_or_insert(start..offset).end = offset;
        }
    }
    if let Some(lines) = para {
        push_paragraph(&mut pieces, text, lines);
    }
    let covered = pieces.last().map_or(0, |p| p.range().end);
    push_keep(&mut pieces, covered..text.len());
    pieces
}

/// Push the gap before a paragraph, the paragraph's text and its trailing
/// whitespace.
fn push_paragraph(pieces: &mut Vec<Piece>, text: &str, lines: Range<usize>) {
    let body = &text[lines.clone()];
    let start = lines.start + (body.len() - body.trim_start().len());
    let end = lines.end - (body.len() - body.trim_end().len());
    let gap_start = pieces.last().map_or(0, |p| p.range().end);
    push_keep(pieces, gap_start..start);
    pieces.push(Piece::Translate(Unit::plain(text, start..end)));
    push_keep(pieces, end..lines.end);
}

/// Push a `Keep` range, merging it into a `Keep` right before it. Empty
/// ranges are dropped.
pub(crate) fn push_keep(pieces: &mut Vec<Piece>, range: Range<usize>) {
    if range.is_empty() {
        return;
    }
    if let Some(Piece::Keep(last)) = pieces.last_mut()
        && last.end == range.start
    {
        last.end = range.end;
        return;
    }
    pieces.push(Piece::Keep(range));
}

/// Split one paragraph into sentences.
///
/// The Unicode sentence rules (UAX #29) do the first cut. They break after a
/// full stop that's followed by a capital letter, which is wrong after "Dr."
/// or "z." in "z. B.", and after the ordinal in German dates ("am 14. März").
/// A second pass glues those back together. Each range includes the
/// whitespace after its sentence.
pub fn sentences(text: &str, lang: Lang) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut glue_next = false;
    for (start, s) in text.split_sentence_bound_indices() {
        let range = start..start + s.len();
        match out.last_mut() {
            Some(last) if glue_next => last.end = range.end,
            _ => out.push(range),
        }
        let current = out.last().expect("just pushed").clone();
        let rest = &text[current.end..];
        glue_next = !rest.is_empty() && ends_mid_sentence(&text[current], rest, lang);
    }
    out
}

/// Whether a full stop at the end of `sentence` is part of an abbreviation
/// or a German ordinal rather than the end of a sentence, given what follows.
fn ends_mid_sentence(sentence: &str, rest: &str, lang: Lang) -> bool {
    let trimmed = sentence.trim_end();
    if !trimmed.ends_with('.') {
        return false;
    }
    // A newline after the full stop is a line the author ended on purpose.
    if sentence[trimmed.len()..].contains('\n') {
        return false;
    }
    let last = trimmed
        .rsplit(char::is_whitespace)
        .next()
        .unwrap_or(trimmed);
    // Strip opening brackets and quotes, as in "(z." or "„Dr.".
    let last = last.trim_start_matches(['(', '[', '"', '\'', '„', '“', '‚', '‘', '«', '»']);
    let next = rest.split_whitespace().next().unwrap_or("");
    let stem = &last[..last.len() - 1];

    // A single letter and a full stop: initials ("J. R. R."), and the pieces
    // of German multi-part abbreviations ("z. B.", "d. h.", "u. a.").
    if stem.chars().count() == 1 && stem.chars().all(char::is_alphabetic) {
        return true;
    }
    if abbreviations(lang).contains(&last) || SHARED.contains(&last) {
        return true;
    }
    // German ordinals: "am 14. März", "der 3. Absatz" is lowercase anyway,
    // so the rules above handle it; months need the extra check.
    if lang == Lang::De && !stem.is_empty() && stem.chars().all(|c| c.is_ascii_digit()) {
        let word = next.trim_end_matches(['.', ',', ';', ':']);
        return GERMAN_MONTHS.contains(&word);
    }
    false
}

fn abbreviations(lang: Lang) -> &'static [&'static str] {
    match lang {
        Lang::De => GERMAN,
        Lang::En => ENGLISH,
    }
}

/// Abbreviations that never end a sentence in either language. "etc." and
/// "usw." are missing on purpose: they end sentences all the time.
const SHARED: &[&str] = &[
    "Dr.", "Prof.", "Nr.", "No.", "Art.", "Fig.", "Abb.", "ca.", "vs.",
];

const GERMAN: &[&str] = &[
    "Abs.", "bzw.", "evtl.", "ggf.", "inkl.", "zzgl.", "vgl.", "sog.", "Str.", "Tel.", "Hr.",
    "Fr.", "Dipl.", "Ing.", "Mio.", "Mrd.", "Std.", "Min.", "max.", "min.", "gem.", "lt.", "St.",
    "Jh.", "Bd.", "Aufl.", "Hrsg.", "S.", "Kap.", "Ziff.", "Anl.", "Jan.", "Feb.", "Mär.", "Apr.",
    "Jun.", "Jul.", "Aug.", "Sep.", "Sept.", "Okt.", "Nov.", "Dez.",
];

const ENGLISH: &[&str] = &[
    "e.g.", "i.e.", "Mr.", "Mrs.", "Ms.", "Jr.", "Sr.", "St.", "Inc.", "Ltd.", "Co.", "Corp.",
    "approx.", "Sec.", "Ch.", "Vol.", "pp.", "p.", "cf.", "Jan.", "Feb.", "Mar.", "Apr.", "Jun.",
    "Jul.", "Aug.", "Sep.", "Sept.", "Oct.", "Nov.", "Dec.", "U.S.", "U.K.",
];

const GERMAN_MONTHS: &[&str] = &[
    "Januar",
    "Jänner",
    "Februar",
    "März",
    "April",
    "Mai",
    "Juni",
    "Juli",
    "August",
    "September",
    "Oktober",
    "November",
    "Dezember",
    "Jan",
    "Feb",
    "Mär",
    "Apr",
    "Jun",
    "Jul",
    "Aug",
    "Sep",
    "Sept",
    "Okt",
    "Nov",
    "Dez",
];

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn texts(text: &str, ranges: &[Range<usize>]) -> Vec<String> {
        ranges.iter().map(|r| text[r.clone()].to_string()).collect()
    }

    fn translate_parts(text: &str) -> Vec<&str> {
        paragraphs(text)
            .into_iter()
            .filter_map(|p| match p {
                Piece::Translate(u) => Some(&text[u.range]),
                Piece::Keep(_) => None,
            })
            .collect()
    }

    #[test]
    fn paragraphs_split_on_blank_lines() {
        let text = "  First line\nsecond line.  \n\n\n\tSecond paragraph.\n";
        assert_eq!(
            translate_parts(text),
            ["First line\nsecond line.", "Second paragraph."]
        );
        let pieces = paragraphs(text);
        assert_eq!(pieces.first(), Some(&Piece::Keep(0..2)));
        assert!(matches!(pieces.last(), Some(Piece::Keep(_))));
    }

    #[test]
    fn whitespace_only_text_is_all_kept() {
        assert_eq!(paragraphs(" \n\n \t"), [Piece::Keep(0..5)]);
        assert!(paragraphs("").is_empty());
    }

    #[test]
    fn keeps_never_sit_next_to_each_other() {
        let pieces = paragraphs("a\n\n\nb\n \n c \n");
        for pair in pieces.windows(2) {
            assert!(
                !matches!(pair, [Piece::Keep(_), Piece::Keep(_)]),
                "{pieces:?}"
            );
        }
    }

    #[test]
    fn english_sentences() {
        let text =
            "Dr. Smith arrived at 9 a.m. on Monday. He brought e.g. the files. Mr. Jones didn't!";
        assert_eq!(
            texts(text, &sentences(text, Lang::En)),
            [
                "Dr. Smith arrived at 9 a.m. on Monday. ",
                "He brought e.g. the files. ",
                "Mr. Jones didn't!"
            ]
        );
    }

    #[test]
    fn german_sentences() {
        let text = "Die Frist endet am 14. März 2027. Das gilt z. B. für Abs. 3 und Nr. 5. \
                    Vgl. dazu Art. 12. Herr J. R. Müller stimmt zu.";
        assert_eq!(
            texts(text, &sentences(text, Lang::De)),
            [
                "Die Frist endet am 14. März 2027. ",
                "Das gilt z. B. für Abs. 3 und Nr. 5. ",
                "Vgl. dazu Art. 12. ",
                "Herr J. R. Müller stimmt zu."
            ]
        );
    }

    #[test]
    fn a_line_break_after_a_full_stop_ends_the_sentence() {
        let text = "Siehe Abs.\nNeuer Gedanke.";
        assert_eq!(texts(text, &sentences(text, Lang::De)).len(), 2);
    }

    #[test]
    fn etc_can_end_a_sentence() {
        let text = "Bring paper, pens etc. The meeting starts at ten.";
        assert_eq!(texts(text, &sentences(text, Lang::En)).len(), 2);
    }

    fn assert_tiles(text: &str, ranges: impl IntoIterator<Item = Range<usize>>) {
        let mut at = 0;
        for r in ranges {
            assert_eq!(r.start, at, "gap or overlap in {text:?}");
            assert!(r.end >= r.start);
            at = r.end;
        }
        assert_eq!(at, text.len(), "not covered to the end: {text:?}");
    }

    proptest! {
        #[test]
        fn paragraphs_cover_the_text(text in "([a-zA-Zäöü .,!?]{0,12}[\n \t]{0,3}){0,12}") {
            let pieces = paragraphs(&text);
            assert_tiles(&text, pieces.iter().map(|p| p.range()));
            for p in &pieces {
                if let Piece::Translate(u) = p {
                    let part = &text[u.range.clone()];
                    prop_assert_eq!(part, u.text.as_str());
                    prop_assert!(!part.is_empty());
                    prop_assert_eq!(part, part.trim());
                    prop_assert!(!part.contains("\n\n"));
                }
            }
        }

        #[test]
        fn sentences_cover_the_text(
            text in "([A-Za-zÄÖÜäöü]{1,8}|[0-9]{1,4}|z\\.|B\\.|Dr\\.|Abs\\.|März|[.!?,;] ?| |\n){0,40}",
            de in any::<bool>(),
        ) {
            let lang = if de { Lang::De } else { Lang::En };
            assert_tiles(&text, sentences(&text, lang));
        }
    }
}
