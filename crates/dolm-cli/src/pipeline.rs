//! Options for the document pipeline, shared by `translate` and `bench`.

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
    pub fn options(&self, format: Format) -> Options {
        Options {
            format,
            chunking: if self.sentences {
                Chunking::Sentences
            } else {
                Chunking::Tokens(self.chunk_tokens)
            },
            context_tokens: self.context_tokens,
            style: self.placeholders.into(),
        }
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

/// A short name for an issue, for records and warnings.
pub fn issue_name(issue: &Issue) -> &'static str {
    match issue {
        Issue::PlaceholderLost(_) => "placeholder-lost",
        Issue::PlaceholderDuplicated(_) => "placeholder-duplicated",
        Issue::NumbersDiffer { .. } => "numbers-differ",
        Issue::TooShort => "too-short",
        Issue::StructureDiffers => "structure-differs",
        Issue::CutOff => "cut-off",
    }
}

/// A warning line for a flag. It names the place by line number and never
/// quotes the text.
pub fn describe(flag: &Flag, source: &str) -> String {
    let line = 1 + source[..flag.range.start].matches('\n').count();
    let what = match &flag.issue {
        Issue::PlaceholderLost(n) => format!("{n} protected span(s) went missing"),
        Issue::PlaceholderDuplicated(n) => format!("{n} protected span(s) came out twice"),
        Issue::NumbersDiffer { missing, added } => {
            format!("numbers differ ({missing} missing, {added} new)")
        }
        Issue::TooShort => "the translation is much shorter than the source".into(),
        Issue::StructureDiffers => "the Markdown structure changed".into(),
        Issue::CutOff => "hit the token limit, probably cut off".into(),
    };
    if flag.range.start == 0 && flag.range.end == source.len() {
        format!("the whole document: {what}")
    } else {
        format!("line {line}: {what}")
    }
}
