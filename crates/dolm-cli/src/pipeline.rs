//! Options for the document pipeline, shared by `translate` and `bench`.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result};
use dolm_glossary::Glossary;
use dolm_segment::mask::Style;
use dolm_segment::pipeline::DEFAULT_CHUNK_TOKENS;
use dolm_segment::{Chunking, Flag, Format, Issue, Options};

#[derive(clap::Args, Debug, Clone)]
pub struct PipelineArgs {
    /// Pack whole sentences into chunks of at most this many tokens. The
    /// model's context window can lower the limit further.
    #[arg(long, default_value_t = DEFAULT_CHUNK_TOKENS, conflicts_with = "sentences")]
    pub chunk_tokens: u32,
    /// Translate one sentence at a time.
    #[arg(long)]
    pub sentences: bool,
    /// Show the model up to this many tokens of the text before each chunk.
    /// Only Hy-MT2 takes context; other models translate without it.
    #[arg(long, default_value_t = 0)]
    pub context_tokens: u32,
    /// How URLs, e-mail addresses, IBANs, code and control-token strings are
    /// written while the model sees them.
    #[arg(long, value_enum, default_value_t = StyleArg::DoubleBracket)]
    pub placeholders: StyleArg,
    /// A glossary, as CSV or TBX. Hy-MT2 gets the terms each chunk uses in
    /// its prompt, and every translation gets checked for them.
    #[arg(long)]
    pub glossary: Option<PathBuf>,
    /// Translate a paragraph that missed a glossary term once more, with the
    /// missed terms swapped for placeholders that come back as their
    /// translation.
    #[arg(long, requires = "glossary")]
    pub pin_missed: bool,
}

#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum StyleArg {
    DoubleBracket,
    WhiteBracket,
    Brace,
    Tag,
}

impl From<StyleArg> for Style {
    fn from(s: StyleArg) -> Self {
        match s {
            StyleArg::DoubleBracket => Style::DoubleBracket,
            StyleArg::WhiteBracket => Style::WhiteBracket,
            StyleArg::Brace => Style::Brace,
            StyleArg::Tag => Style::Tag,
        }
    }
}

#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormatArg {
    Plain,
    Markdown,
}

impl PipelineArgs {
    /// The pipeline options, with the glossary read from its file.
    pub fn options(&self, format: Format) -> Result<Options> {
        let glossary = match &self.glossary {
            Some(path) => Some(Arc::new(
                Glossary::load(path).with_context(|| format!("reading {}", path.display()))?,
            )),
            None => None,
        };
        Ok(Options {
            format,
            chunking: if self.sentences {
                Chunking::Sentences
            } else {
                Chunking::Tokens(self.chunk_tokens)
            },
            context_tokens: self.context_tokens,
            style: self.placeholders.into(),
            glossary,
            pin_missed: self.pin_missed,
        })
    }

    /// The chunking as one word for records: `sentences` or `tokens:512`.
    pub fn chunking_label(&self) -> String {
        if self.sentences {
            "sentences".into()
        } else {
            format!("tokens:{}", self.chunk_tokens)
        }
    }
}

/// A warning line for a flag. It names the place by line number and never
/// quotes the text, or the glossary: a term flag points at the entry's line
/// in the glossary file.
pub fn describe(flag: &Flag, source: &str, glossary: Option<&Glossary>) -> String {
    let entry_line = |entry: usize| {
        glossary
            .and_then(|g| g.entry(entry))
            .map_or(0, dolm_glossary::Entry::line)
    };
    let what = match &flag.issue {
        Issue::PlaceholderLost(n) => format!("{n} protected span(s) went missing"),
        Issue::PlaceholderDuplicated(n) => format!("{n} protected span(s) came out twice"),
        Issue::NumbersDiffer { missing, added } => {
            format!("numbers differ ({missing} missing, {added} new)")
        }
        Issue::TooShort => "the translation is much shorter than the source".into(),
        Issue::StructureDiffers => "the Markdown structure changed".into(),
        Issue::CutOff => "hit the token limit, probably cut off".into(),
        Issue::TermMissing { entry } => format!(
            "the glossary term from line {} of the glossary is missing",
            entry_line(*entry)
        ),
        Issue::TermInconsistent { entry } => format!(
            "uses another term for line {} of the glossary than before",
            entry_line(*entry)
        ),
    };
    if flag.whole_document(source) {
        format!("the whole document: {what}")
    } else {
        format!("line {}: {what}", flag.line(source))
    }
}
