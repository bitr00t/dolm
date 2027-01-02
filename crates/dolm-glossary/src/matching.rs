//! Finding terms in text.
//!
//! The rules are simple on purpose, and `docs/GLOSSARY.md` lists what they
//! miss. A term matches as whole words, in any case unless it's an acronym,
//! and each of its words may carry an inflectional ending:
//!
//! - German: `-e`, `-n`, `-en`, `-s`, `-es`, `-er`, `-em`, `-ern`, `-ns`,
//!   `-ens`, on words of four letters or more. That covers the cases of
//!   most nouns and of adjectives in front of them: "des Mietvertrags",
//!   "den Mietern", "fristlosen Kündigung".
//! - English: `-s`, `-es` and the possessive, and `-y` to `-ies`, on words of
//!   three letters or more.
//!
//! In a translation, a German term of one word also counts at the end of a
//! longer word, since German glues nouns together: "Mietvertrag" uses
//! "Vertrag". In a source text it doesn't. A glossary entry for "Frist"
//! shouldn't fire on every "Kündigungsfrist"; an entry for the compound
//! should be there instead.

use std::ops::Range;

use dolm_core::Lang;

use crate::Glossary;

/// A term found in a text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    /// The entry's index in the glossary.
    pub entry: usize,
    /// Which of the entry's terms in that language matched.
    pub term: usize,
    /// Where, in bytes.
    pub range: Range<usize>,
}

const DE_ENDINGS: &[&str] = &["e", "n", "en", "s", "es", "er", "em", "ern", "ns", "ens"];
const EN_ENDINGS: &[&str] = &["s", "es"];

impl Glossary {
    /// Every term of `lang` in `text`, in order and without overlaps. Where
    /// two terms overlap, the longer match wins, so "fristlose Kündigung"
    /// beats "Kündigung".
    pub fn find(&self, text: &str, lang: Lang) -> Vec<Hit> {
        let prepared = Prepared::new(text);
        let patterns: Vec<(usize, usize, Pattern)> = self
            .entries
            .iter()
            .enumerate()
            .flat_map(|(e, entry)| {
                entry
                    .terms(lang)
                    .iter()
                    .enumerate()
                    .map(move |(t, term)| (e, t, Pattern::new(term)))
            })
            .filter(|(_, _, p)| !p.words.is_empty())
            .collect();
        let mut hits = Vec::new();
        for start in prepared.word_starts() {
            let first = prepared.lower[start];
            for (entry, term, pattern) in &patterns {
                if pattern.first() != first {
                    continue;
                }
                if let Some(end) = pattern.match_at(&prepared, start, lang) {
                    hits.push(Hit {
                        entry: *entry,
                        term: *term,
                        range: prepared.byte(start)..prepared.byte(end),
                    });
                }
            }
        }
        hits.sort_by(|a, b| {
            a.range
                .start
                .cmp(&b.range.start)
                .then(b.range.end.cmp(&a.range.end))
                .then(a.entry.cmp(&b.entry))
        });
        let mut out: Vec<Hit> = Vec::with_capacity(hits.len());
        for hit in hits {
            if out
                .last()
                .is_none_or(|last| hit.range.start >= last.range.end)
            {
                out.push(hit);
            }
        }
        out
    }

    /// The first place `text` uses one of entry `entry`'s terms in `lang`,
    /// for checking a translation. German terms of one word also count at
    /// the end of a compound.
    pub fn find_entry(&self, entry: usize, text: &str, lang: Lang) -> Option<Hit> {
        let terms = self.entries.get(entry)?.terms(lang);
        let prepared = Prepared::new(text);
        let patterns: Vec<Pattern> = terms.iter().map(|t| Pattern::new(t)).collect();
        let mut best: Option<Hit> = None;
        for (term, pattern) in patterns.iter().enumerate() {
            if pattern.words.is_empty() {
                continue;
            }
            let heads = lang == Lang::De && pattern.words.len() == 1 && pattern.letters() >= 4;
            let starts: Vec<usize> = if heads {
                (0..prepared.lower.len())
                    .filter(|&i| prepared.is_word(i))
                    .collect()
            } else {
                prepared.word_starts().collect()
            };
            for start in starts {
                if best
                    .as_ref()
                    .is_some_and(|b| prepared.byte(start) >= b.range.start)
                {
                    break;
                }
                let Some(end) = pattern.match_at(&prepared, start, lang) else {
                    continue;
                };
                best = Some(Hit {
                    entry,
                    term,
                    range: prepared.byte(start)..prepared.byte(end),
                });
                break;
            }
        }
        best
    }
}

/// A text as characters, with their byte offsets and lower-case forms.
struct Prepared {
    offsets: Vec<usize>,
    chars: Vec<char>,
    lower: Vec<char>,
    len: usize,
}

impl Prepared {
    fn new(text: &str) -> Self {
        let (offsets, chars): (Vec<usize>, Vec<char>) = text.char_indices().unzip();
        let lower = chars.iter().map(|&c| lower(c)).collect();
        Self {
            offsets,
            chars,
            lower,
            len: text.len(),
        }
    }

    fn byte(&self, i: usize) -> usize {
        self.offsets.get(i).copied().unwrap_or(self.len)
    }

    fn is_word(&self, i: usize) -> bool {
        self.chars.get(i).is_some_and(|c| c.is_alphanumeric())
    }

    fn word_starts(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.chars.len()).filter(|&i| self.is_word(i) && (i == 0 || !self.is_word(i - 1)))
    }

    /// The end of the run of word characters from `i`.
    fn word_end(&self, mut i: usize) -> usize {
        while self.is_word(i) {
            i += 1;
        }
        i
    }
}

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// A term, prepared for matching.
struct Pattern {
    words: Vec<Vec<char>>,
    /// Which words start with a lower-case letter. In German those are
    /// adjectives and the like, whose endings replace a final `-e`.
    lowercase: Vec<bool>,
    /// Acronyms and names like "GmbH" or "iOS" match only as written.
    exact: bool,
}

impl Pattern {
    fn new(term: &str) -> Self {
        let exact = term
            .split_whitespace()
            .any(|w| w.chars().skip(1).any(char::is_uppercase))
            || term.chars().next().is_some_and(char::is_lowercase)
                && term.chars().any(char::is_uppercase);
        let words = term
            .split_whitespace()
            .map(|w| {
                w.chars()
                    .map(|c| if exact { c } else { lower(c) })
                    .collect::<Vec<_>>()
            })
            .collect();
        let lowercase = term
            .split_whitespace()
            .map(|w| w.chars().next().is_some_and(char::is_lowercase))
            .collect();
        Self {
            words,
            lowercase,
            exact,
        }
    }

    fn first(&self) -> char {
        lower(self.words[0][0])
    }

    fn letters(&self) -> usize {
        self.words.iter().map(Vec::len).sum()
    }

    /// Where a match that starts at char `start` ends, if there is one.
    fn match_at(&self, text: &Prepared, start: usize, lang: Lang) -> Option<usize> {
        let mut at = start;
        for (i, word) in self.words.iter().enumerate() {
            if i > 0 {
                // Words are separated by spaces or a hyphen.
                let from = at;
                while text
                    .chars
                    .get(at)
                    .is_some_and(|&c| c.is_whitespace() || c == '-' || c == '\u{2011}')
                {
                    at += 1;
                }
                if at == from {
                    return None;
                }
            }
            at = self.match_word(text, at, word, self.lowercase[i], lang)?;
        }
        Some(at)
    }

    /// Match one word with an allowed ending, up to the end of the word in
    /// the text.
    fn match_word(
        &self,
        text: &Prepared,
        at: usize,
        word: &[char],
        lowercase: bool,
        lang: Lang,
    ) -> Option<usize> {
        if let Some(end) = self.prefix(text, at, word) {
            let word_end = text.word_end(end);
            let rest: String = text.lower[end..word_end].iter().collect();
            if rest.is_empty() || ending_ok(&rest, word.len(), lang) {
                return Some(word_end);
            }
        }
        // German "fristlose", "fristloser", "fristlosem".
        if lang == Lang::De && lowercase && word.len() >= 4 && word.last() == Some(&'e') {
            let stem = &word[..word.len() - 1];
            if let Some(end) = self.prefix(text, at, stem) {
                let word_end = text.word_end(end);
                let rest: String = text.lower[end..word_end].iter().collect();
                if ["e", "en", "er", "em", "es"].contains(&rest.as_str()) {
                    return Some(word_end);
                }
            }
        }
        // English "party" and "parties".
        if lang == Lang::En && word.len() >= 3 && word.last() == Some(&'y') {
            let stem = &word[..word.len() - 1];
            let end = self.prefix(text, at, stem)?;
            let word_end = text.word_end(end);
            let rest: String = text.lower[end..word_end].iter().collect();
            if rest == "ies" {
                return Some(word_end);
            }
        }
        None
    }

    /// The end of `word` written out from `at`, in the pattern's case rule.
    fn prefix(&self, text: &Prepared, at: usize, word: &[char]) -> Option<usize> {
        let source = if self.exact { &text.chars } else { &text.lower };
        let got = source.get(at..at + word.len())?;
        (got == word).then_some(at + word.len())
    }
}

fn ending_ok(rest: &str, word_len: usize, lang: Lang) -> bool {
    match lang {
        Lang::De => word_len >= 4 && DE_ENDINGS.contains(&rest),
        Lang::En => word_len >= 3 && EN_ENDINGS.contains(&rest),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Entry;

    fn glossary(rows: &[(&str, &str)]) -> Glossary {
        Glossary::from_entries(
            rows.iter()
                .map(|(de, en)| {
                    Entry::new(
                        de.split('|').map(str::to_owned).collect(),
                        en.split('|').map(str::to_owned).collect(),
                    )
                    .unwrap()
                })
                .collect(),
        )
    }

    fn found<'t>(g: &Glossary, text: &'t str, lang: Lang) -> Vec<&'t str> {
        g.find(text, lang)
            .into_iter()
            .map(|h| &text[h.range])
            .collect()
    }

    fn uses(g: &Glossary, text: &str, lang: Lang) -> bool {
        g.find_entry(0, text, lang).is_some()
    }

    #[test]
    fn german_nouns_in_their_cases() {
        let g = glossary(&[("Mietvertrag", "lease"), ("Mieter", "tenant")]);
        assert_eq!(
            found(
                &g,
                "Die Kündigung des Mietvertrags durch den Mietern ist den Mieter recht.",
                Lang::De
            ),
            ["Mietvertrags", "Mietern", "Mieter"]
        );
        assert_eq!(found(&g, "Mietverträge", Lang::De), Vec::<&str>::new());
        // Nouns don't lose their final -e: "Miete" isn't "Mieter".
        let g = glossary(&[("Miete", "rent")]);
        assert_eq!(
            found(&g, "Die Mieter zahlen die Mieten.", Lang::De),
            ["Mieten"]
        );
    }

    #[test]
    fn german_adjectives_in_front_of_a_noun() {
        let g = glossary(&[("fristlose Kündigung", "termination without notice")]);
        for text in [
            "Eine fristlose Kündigung ist möglich.",
            "Nach der fristlosen Kündigung zog er aus.",
            "wegen fristloser Kündigungen",
        ] {
            assert_eq!(g.find(text, Lang::De).len(), 1, "{text}");
        }
    }

    #[test]
    fn the_longer_term_wins() {
        let g = glossary(&[
            ("Kündigung", "termination"),
            ("fristlose Kündigung", "termination without notice"),
        ]);
        let hits = g.find("Die fristlose Kündigung und die Kündigung.", Lang::De);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].entry, 1);
        assert_eq!(hits[1].entry, 0);
    }

    #[test]
    fn whole_words_only_in_the_source() {
        let g = glossary(&[("Frist", "deadline"), ("Rat", "council")]);
        assert!(found(&g, "Die Kündigungsfrist beträgt drei Monate.", Lang::De).is_empty());
        // Short words take no endings: "Raten" are instalments.
        assert!(found(&g, "Zahlbar in Raten.", Lang::De).is_empty());
        assert_eq!(found(&g, "Der Rat tagt.", Lang::De), ["Rat"]);
    }

    // docs/GLOSSARY.md promises these.
    #[test]
    fn the_examples_in_the_docs_hold() {
        let uses = |de: &str, en: &str, text: &str, lang| uses(&glossary(&[(de, en)]), text, lang);
        assert!(uses(
            "Mahnung",
            "payment reminder",
            "Trotz zweier Mahnungen",
            Lang::De
        ));
        assert!(uses(
            "Kaution",
            "security deposit",
            "die Mietkaution",
            Lang::De
        ));
        assert!(!uses(
            "Kaution",
            "security deposit",
            "die Kautionsrückzahlung",
            Lang::De
        ));
        let officer = "our data-protection officer";
        assert!(uses(
            "Beauftragte",
            "data protection officer",
            officer,
            Lang::En
        ));
        assert!(uses("Partei", "party", "both parties' rights", Lang::En));
        assert!(uses("Partei", "party", "the party's rights", Lang::En));
    }

    #[test]
    fn german_compounds_count_in_a_translation() {
        let g = glossary(&[("Vertrag", "contract")]);
        assert!(uses(&g, "Der Mietvertrag endet.", Lang::De));
        assert!(uses(&g, "wegen des Arbeitsvertrages", Lang::De));
        // A plural with an umlaut is a known miss.
        assert!(!uses(&g, "Die Mietverträge enden.", Lang::De));
        // Only as the last part of a compound, not the first.
        assert!(!uses(&g, "Das Vertragsende naht.", Lang::De));
    }

    #[test]
    fn english_plurals_and_possessives() {
        let g = glossary(&[("Partei", "party"), ("Mieter", "tenant"), ("Steuer", "tax")]);
        assert_eq!(
            found(
                &g,
                "Both parties agree. The tenant's deposit, the tenants' keys, all taxes.",
                Lang::En
            ),
            ["parties", "tenant", "tenants", "taxes"]
        );
    }

    #[test]
    fn case_is_ignored_except_in_acronyms() {
        let g = glossary(&[("GmbH", "limited company"), ("EU", "EU")]);
        assert_eq!(found(&g, "Die GmbH zahlt.", Lang::De), ["GmbH"]);
        assert!(found(&g, "Die gmbh zahlt.", Lang::De).is_empty());
        assert!(
            found(&g, "Das neue Produkt.", Lang::De).is_empty(),
            "eu in neue"
        );
        assert_eq!(found(&g, "Die EU und die eu.", Lang::De), ["EU"]);
        let g = glossary(&[("Kündigungsfrist", "notice period")]);
        assert_eq!(
            found(&g, "The Notice Period ends.", Lang::En),
            ["Notice Period"]
        );
    }

    #[test]
    fn multi_word_terms_allow_a_hyphen_or_a_line_break() {
        let g = glossary(&[("Kündigungsfrist", "notice period")]);
        assert_eq!(g.find("a notice-period of", Lang::En).len(), 1);
        assert_eq!(g.find("the notice\n  period", Lang::En).len(), 1);
        assert_eq!(g.find("the noticeperiod", Lang::En).len(), 0);
    }

    #[test]
    fn find_entry_reports_the_variant_used() {
        let g = glossary(&[("Mieter", "tenant|lessee")]);
        let hit = g
            .find_entry(0, "The lessee and later the tenant.", Lang::En)
            .unwrap();
        assert_eq!(hit.term, 1);
        assert_eq!(hit.range, 4..10);
        assert!(g.find_entry(0, "The renter.", Lang::En).is_none());
        assert!(g.find_entry(7, "The tenant.", Lang::En).is_none());
    }

    #[test]
    fn offsets_are_bytes() {
        let g = glossary(&[("Gebühr", "fee")]);
        let text = "Für Gebühren: keine.";
        let hits = g.find(text, Lang::De);
        assert_eq!(&text[hits[0].range.clone()], "Gebühren");
    }
}
