//! Long texts: segmentation, placeholders, the token budget and reassembly.
//!
//! A document goes through four steps on its way to the model and back:
//!
//! 1. It gets cut into [`Piece`]s. Text to translate (a paragraph, a heading,
//!    a table cell) alternates with text to keep as it is (blank lines,
//!    Markdown markers, code blocks). The pieces cover the source byte for
//!    byte, so putting the kept text back between the translations rebuilds
//!    the document's structure.
//! 2. Each piece to translate gets its protected spans masked: URLs, e-mail
//!    addresses, IBANs, code and strings that spell a model's control tokens.
//! 3. Pieces too long for the model's budget get split into chunks of whole
//!    sentences.
//! 4. Each chunk goes through the engine, the placeholders come back out, and
//!    every check that fails turns into a flag on the result.

mod budget;
pub mod check;
pub mod markdown;
pub mod mask;
pub mod pipeline;
mod split;

pub use budget::pack;
pub use pipeline::{
    Chunking, Document, Event, Flag, Format, Issue, Options, Totals, UnitOutput, UnitRetry,
    retry_unit, translate,
};
pub use split::{paragraphs, sentences};

use std::fmt;
use std::ops::Range;

use mask::Span;

/// One part of a document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Piece {
    /// Text that goes through the model.
    Translate(Unit),
    /// Text that stays as it is, as a byte range into the source.
    Keep(Range<usize>),
}

impl Piece {
    pub fn range(&self) -> Range<usize> {
        match self {
            Piece::Translate(unit) => unit.range.clone(),
            Piece::Keep(r) => r.clone(),
        }
    }
}

/// A piece of text to translate: a paragraph, a heading, a list item's text
/// or a table cell.
#[derive(Clone, PartialEq, Eq)]
pub struct Unit {
    /// Where the unit sits in the source.
    pub range: Range<usize>,
    /// What the model gets: the source range without the markers that start
    /// continuation lines inside a container, such as `> ` in a block quote
    /// or the indentation under a list item.
    pub text: String,
    /// The marker taken out after each line break in `text`, in order.
    pub line_prefixes: Vec<String>,
    /// Spans of `text` that the format itself says to keep, such as code
    /// spans and link targets in Markdown. The scanners in [`mask`] add their
    /// own on top.
    pub protect: Vec<Span>,
}

impl fmt::Debug for Unit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Unit")
            .field("range", &self.range)
            .field("text", &format_args!("{} bytes", self.text.len()))
            .field("line_prefixes", &self.line_prefixes.len())
            .field("protect", &self.protect)
            .finish()
    }
}

impl Unit {
    /// A unit that's exactly its source range.
    pub fn plain(source: &str, range: Range<usize>) -> Self {
        Self {
            text: source[range.clone()].to_owned(),
            range,
            line_prefixes: Vec::new(),
            protect: Vec::new(),
        }
    }

    /// Whether there's anything in the unit a model could translate. A table
    /// cell that holds only a number, or a line of punctuation, isn't worth a
    /// model call.
    pub fn has_words(&self) -> bool {
        let mut at = 0;
        for span in &self.protect {
            if self.text[at..span.range.start]
                .chars()
                .any(char::is_alphabetic)
            {
                return true;
            }
            at = span.range.end;
        }
        self.text[at..].chars().any(char::is_alphabetic)
    }

    /// Put the line prefixes back into a translation of `text`.
    ///
    /// The translation may break its lines differently. Extra line breaks get
    /// the last prefix, so a quote stays a quote; missing ones drop theirs.
    pub fn restore_lines(&self, translation: &str) -> String {
        if self.line_prefixes.is_empty() {
            return translation.to_owned();
        }
        let mut out = String::with_capacity(translation.len() + 8 * self.line_prefixes.len());
        for (i, line) in translation.split_inclusive('\n').enumerate() {
            if i > 0 {
                let prefix = self
                    .line_prefixes
                    .get(i - 1)
                    .or(self.line_prefixes.last())
                    .expect("not empty");
                out.push_str(prefix);
            }
            out.push_str(line);
        }
        out
    }
}

/// Put a document back together: kept pieces from the source, translated
/// ones from `translate`, which gets each unit and returns its text.
pub fn reassemble(
    source: &str,
    pieces: &[Piece],
    mut translate: impl FnMut(&Unit) -> String,
) -> String {
    let mut out = String::with_capacity(source.len());
    for piece in pieces {
        match piece {
            Piece::Keep(r) => out.push_str(&source[r.clone()]),
            Piece::Translate(unit) => out.push_str(&unit.restore_lines(&translate(unit))),
        }
    }
    out
}
