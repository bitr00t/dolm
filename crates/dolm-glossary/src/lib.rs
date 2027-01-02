//! Term bases: which word a text has to use for which.
//!
//! A [`Glossary`] is a list of entries. Each entry names one concept in both
//! languages, with one or more terms per language. The first term is the
//! one dolm asks the model for. The others are accepted too, so a glossary
//! should list only terms its owner is happy to see in a translation.
//! Every entry works in both directions.
//!
//! Glossaries come from CSV files (see [`Glossary::from_csv`]) or from a
//! subset of TBX, the XML format term bases export to (see
//! [`Glossary::from_tbx`]). dolm reads the file and never writes it.
//!
//! A term base can be as confidential as the text it's for: client names,
//! product names, the words of a deal. So [`Glossary`] and [`Entry`] keep
//! their terms out of `Debug`, and errors name a line, never its content.

mod csv;
mod matching;
mod tbx;

use std::fmt;
use std::path::Path;

use dolm_core::Lang;

pub use matching::Hit;

/// One concept, with its terms in both languages.
#[derive(Clone, PartialEq, Eq)]
pub struct Entry {
    de: Vec<String>,
    en: Vec<String>,
    line: usize,
}

impl fmt::Debug for Entry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Entry({} de, {} en)", self.de.len(), self.en.len())
    }
}

impl Entry {
    /// An entry from its terms. `None` if either language has no term left
    /// after trimming.
    pub fn new(de: Vec<String>, en: Vec<String>) -> Option<Self> {
        let clean = |terms: Vec<String>| -> Vec<String> {
            let mut out: Vec<String> = Vec::with_capacity(terms.len());
            for term in terms {
                let term = term.split_whitespace().collect::<Vec<_>>().join(" ");
                if !term.is_empty() && !out.contains(&term) {
                    out.push(term);
                }
            }
            out
        };
        let (de, en) = (clean(de), clean(en));
        (!de.is_empty() && !en.is_empty()).then_some(Self { de, en, line: 0 })
    }

    /// The line of the file the entry starts on, from 1, so a warning can
    /// point at it without quoting it. 0 for entries that didn't come from
    /// a file.
    pub fn line(&self) -> usize {
        self.line
    }

    /// Every accepted term in `lang`, the preferred one first.
    pub fn terms(&self, lang: Lang) -> &[String] {
        match lang {
            Lang::De => &self.de,
            Lang::En => &self.en,
        }
    }

    /// The term to ask the model for.
    pub fn preferred(&self, lang: Lang) -> &str {
        &self.terms(lang)[0]
    }
}

/// A term base.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Glossary {
    entries: Vec<Entry>,
    skipped: usize,
}

impl fmt::Debug for Glossary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Glossary({} entries, {} skipped)",
            self.entries.len(),
            self.skipped
        )
    }
}

#[derive(Debug, thiserror::Error)]
pub enum GlossaryError {
    #[error("can't read the glossary: {0}")]
    Io(#[from] std::io::Error),
    #[error("the glossary isn't valid UTF-8")]
    Encoding,
    #[error(
        "the glossary's first line needs a column for each language, named `de` and `en` \
         (or German and English)"
    )]
    Header,
    #[error("line {0}: a quoted field doesn't end")]
    Quote(usize),
    #[error("the TBX file isn't well-formed XML: {0}")]
    Xml(String),
    #[error("the TBX file has no termEntry or conceptEntry elements")]
    NoEntries,
    #[error("`{0}` isn't a glossary format dolm reads; use .csv, .tsv or .tbx")]
    Extension(String),
}

impl Glossary {
    /// A glossary from entries, for tests and for callers that build one
    /// themselves.
    pub fn from_entries(entries: Vec<Entry>) -> Self {
        Self {
            entries,
            skipped: 0,
        }
    }

    /// Read a glossary file, by its extension: `.csv`, `.tsv` and `.txt`
    /// are CSV, `.tbx` and `.xml` are TBX.
    pub fn load(path: &Path) -> Result<Self, GlossaryError> {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let bytes = std::fs::read(path)?;
        // A byte order mark is common in files saved on Windows.
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
        let text = std::str::from_utf8(bytes).map_err(|_| GlossaryError::Encoding)?;
        match ext.as_str() {
            "csv" | "tsv" | "txt" => Self::from_csv(text),
            "tbx" | "xml" => Self::from_tbx(text),
            _ => Err(GlossaryError::Extension(ext)),
        }
    }

    /// Read a glossary in CSV.
    ///
    /// The first line names the columns. The one called `de` (or `German`,
    /// `Deutsch`) holds the German terms, the one called `en` (or `English`,
    /// `Englisch`) the English ones, in any order and any case. Other columns,
    /// such as a note, are ignored. The separator is whichever of comma,
    /// semicolon and tab the first line uses, so a file Excel saved with
    /// German settings works too. Quotes work as in RFC 4180.
    ///
    /// A cell can hold several terms separated by `|`. The first is the
    /// preferred one. Blank lines and lines that start with `#` are skipped,
    /// before the header too. A line with no term in one of the languages is
    /// skipped and counted in [`Glossary::skipped`].
    pub fn from_csv(text: &str) -> Result<Self, GlossaryError> {
        csv::parse(text)
    }

    /// Read the subset of TBX that term bases export.
    ///
    /// Each `termEntry` (TBX 2) or `conceptEntry` (TBX 3) becomes an entry.
    /// Inside it, the `langSet` or `langSec` elements say the language with
    /// `xml:lang` (`de`, `de-AT`, `en-GB` and so on), and each `tig`, `ntig`
    /// or `termSec` holds one term. A term whose administrative status is
    /// deprecated or superseded is left out, and a preferred one moves to
    /// the front. Everything else in the file is ignored. An entry without a
    /// term in one of the two languages is skipped and counted.
    pub fn from_tbx(text: &str) -> Result<Self, GlossaryError> {
        tbx::parse(text)
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn entry(&self, index: usize) -> Option<&Entry> {
        self.entries.get(index)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Rows or entries the file had that didn't name a term in both
    /// languages.
    pub fn skipped(&self) -> usize {
        self.skipped
    }
}

/// `de`, `de-AT`, `German` and so on, as a language dolm knows.
fn lang_of(name: &str) -> Option<Lang> {
    let name = name.trim().to_ascii_lowercase();
    let primary = name.split(['-', '_']).next().unwrap_or("");
    match primary {
        "de" | "deu" | "ger" | "german" | "deutsch" => Some(Lang::De),
        "en" | "eng" | "english" | "englisch" => Some(Lang::En),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_tidy_their_terms() {
        let e = Entry::new(
            vec![
                " Kündigungs\tfrist ".into(),
                String::new(),
                "Kündigungsfrist".into(),
            ],
            vec!["notice  period".into()],
        )
        .unwrap();
        assert_eq!(e.terms(Lang::De), ["Kündigungs frist", "Kündigungsfrist"]);
        assert_eq!(e.preferred(Lang::En), "notice period");
        assert!(Entry::new(vec!["Miete".into()], vec![" ".into()]).is_none());
    }

    #[test]
    fn debug_hides_the_terms() {
        let g = Glossary::from_entries(vec![
            Entry::new(vec!["Geheimprojekt".into()], vec!["secret project".into()]).unwrap(),
        ]);
        let shown = format!("{g:?} {:?}", g.entries()[0]);
        assert!(!shown.contains("Geheim"), "{shown}");
        assert!(!shown.contains("secret"), "{shown}");
    }

    #[test]
    fn languages_by_code_or_name() {
        assert_eq!(lang_of("DE"), Some(Lang::De));
        assert_eq!(lang_of("de-AT"), Some(Lang::De));
        assert_eq!(lang_of("en_GB"), Some(Lang::En));
        assert_eq!(lang_of(" English "), Some(Lang::En));
        assert_eq!(lang_of("fr"), None);
    }

    #[test]
    fn files_load_by_extension() {
        let dir = tempfile::tempdir().unwrap();
        let csv = dir.path().join("terms.CSV");
        std::fs::write(&csv, "\u{feff}de;en\nMiete;rent\n").unwrap();
        assert_eq!(Glossary::load(&csv).unwrap().len(), 1);
        let other = dir.path().join("terms.xlsx");
        std::fs::write(&other, "x").unwrap();
        assert!(matches!(
            Glossary::load(&other),
            Err(GlossaryError::Extension(e)) if e == "xlsx"
        ));
        let latin1 = dir.path().join("terms.csv");
        std::fs::write(&latin1, b"de,en\nK\xfcndigung,termination\n").unwrap();
        assert!(matches!(
            Glossary::load(&latin1),
            Err(GlossaryError::Encoding)
        ));
    }
}
