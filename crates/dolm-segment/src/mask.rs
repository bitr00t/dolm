//! Protected spans and the placeholders that stand in for them.
//!
//! Some parts of a text must come out of the translation exactly as they went
//! in: a URL, an e-mail address, an IBAN, a piece of code. A model that sees
//! them may still "fix" them, so the pipeline swaps each one for a numbered
//! placeholder before the text reaches the model and swaps it back afterwards.
//!
//! Strings that spell a model's control tokens get the same treatment for a
//! different reason. The engine already feeds them to the model as plain text,
//! so they can't end a turn. But a model asked to translate `<end_of_turn>`
//! tends to copy it, and when it copies it as the real token, generation
//! stops and the rest of the text is gone. Phase 1 saw TranslateGemma do just
//! that on one in-house segment.
//!
//! Numbers and dates are not masked, unlike what the roadmap first planned. A
//! translation has to localise them: "13.2 g/dL" becomes "13,2 g/dL" in
//! German. The checks in [`crate::check`] compare them after the fact instead.

use std::fmt;
use std::ops::Range;

/// What a protected span holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Url,
    Email,
    Iban,
    /// A code span in backticks, or inline HTML in Markdown.
    Code,
    /// A Markdown link target or reference label.
    LinkTarget,
    /// A string that spells a model's control token.
    ControlToken,
    /// Text that already looks like a placeholder. Masking it keeps it from
    /// being mistaken for one of ours on the way back.
    Literal,
    /// A glossary term pinned to its translation. Its placeholder comes back
    /// as the target term, not as the source.
    Term,
}

/// A protected byte range in a text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub range: Range<usize>,
    pub kind: Kind,
}

/// A glossary term in the source that comes back as its translation.
///
/// Pinning is the last resort when a model ignores a term: the term never
/// reaches the model, only a placeholder does, and the placeholder turns
/// into the target term on the way back. The model can't get the word
/// wrong, but it can't inflect it either. A German noun comes back in the
/// form the glossary lists, whatever its case in the sentence.
#[derive(Clone, PartialEq, Eq)]
pub struct Pin {
    pub range: Range<usize>,
    pub target: String,
}

impl fmt::Debug for Pin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Pin({:?} -> {} bytes)", self.range, self.target.len())
    }
}

/// How placeholders are spelled. Which spelling a model leaves alone most
/// reliably is a question for the lab, so there's more than one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Style {
    /// `[[1]]`
    #[default]
    DoubleBracket,
    /// `⟦1⟧`, mathematical white square brackets.
    WhiteBracket,
    /// `{1}`
    Brace,
    /// `<x1/>`, an empty XML element.
    Tag,
}

impl Style {
    pub const ALL: [Style; 4] = [
        Style::DoubleBracket,
        Style::WhiteBracket,
        Style::Brace,
        Style::Tag,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Style::DoubleBracket => "double-bracket",
            Style::WhiteBracket => "white-bracket",
            Style::Brace => "brace",
            Style::Tag => "tag",
        }
    }

    fn delimiters(self) -> (&'static str, &'static str) {
        match self {
            Style::DoubleBracket => ("[[", "]]"),
            Style::WhiteBracket => ("⟦", "⟧"),
            Style::Brace => ("{", "}"),
            Style::Tag => ("<x", "/>"),
        }
    }

    /// The placeholder for slot `n`, counted from 1.
    pub fn placeholder(self, n: usize) -> String {
        let (open, close) = self.delimiters();
        format!("{open}{n}{close}")
    }

    /// Find every placeholder in `text`, as byte range and slot number.
    ///
    /// Models add spaces now and then, so `[[ 3 ]]` counts as `[[3]]`, and
    /// they sometimes change case, so `<X3/>` counts as `<x3/>`. Slot
    /// numbers start at 1; a zero or a number with a leading zero isn't a
    /// placeholder.
    pub fn find(self, text: &str) -> Vec<(Range<usize>, usize)> {
        self.scan(text, true)
    }

    fn scan(self, text: &str, strict: bool) -> Vec<(Range<usize>, usize)> {
        let (open, close) = self.delimiters();
        // Lowercasing ASCII keeps every byte offset where it was.
        let lowered;
        let haystack = if self == Style::Tag {
            lowered = text.to_ascii_lowercase();
            lowered.as_str()
        } else {
            text
        };
        let mut found = Vec::new();
        let mut at = 0;
        while let Some(i) = haystack[at..].find(open) {
            let start = at + i;
            let inner = &haystack[start + open.len()..];
            let digits_at = inner.len() - inner.trim_start_matches(' ').len();
            let digits = inner[digits_at..]
                .bytes()
                .take_while(u8::is_ascii_digit)
                .count();
            let after = &inner[digits_at + digits..];
            let spaces = after.len() - after.trim_start_matches(' ').len();
            let number = &inner[digits_at..digits_at + digits];
            let valid = digits > 0 && digits <= 4 && (!strict || !number.starts_with('0'));
            if valid && after[spaces..].starts_with(close) {
                let end = start + open.len() + digits_at + digits + spaces + close.len();
                found.push((start..end, number.parse().expect("ascii digits")));
                at = end;
            } else {
                at = start + open.len();
            }
        }
        found
    }
}

/// Every protected span in `text`, sorted and without overlaps.
///
/// Text that already looks like a placeholder, in any style, gets protected
/// too. `style` is unused for now and stays in the signature so callers
/// don't have to change if a style ever needs its own rules.
pub fn protected_spans(text: &str) -> Vec<Span> {
    let mut spans = Vec::new();
    spans.extend(control_tokens(text));
    spans.extend(code_spans(text));
    spans.extend(urls(text));
    spans.extend(emails(text));
    spans.extend(ibans(text));
    // Text in any placeholder style, ours or not, so `{0}` and `<x1/>` from
    // a translation file come back as they were whatever style is in use.
    for other in Style::ALL {
        spans.extend(other.scan(text, false).into_iter().map(|(range, _)| Span {
            range,
            kind: Kind::Literal,
        }));
    }
    normalize(spans)
}

/// Sort spans and drop the ones that overlap an earlier, longer span.
pub fn normalize(mut spans: Vec<Span>) -> Vec<Span> {
    spans.sort_by(|a, b| {
        a.range
            .start
            .cmp(&b.range.start)
            .then(b.range.end.cmp(&a.range.end))
    });
    let mut out: Vec<Span> = Vec::with_capacity(spans.len());
    for span in spans {
        if span.range.is_empty() {
            continue;
        }
        match out.last() {
            Some(last) if span.range.start < last.range.end => {}
            _ => out.push(span),
        }
    }
    out
}

/// A text with its protected spans swapped for placeholders.
#[derive(Clone, PartialEq, Eq)]
pub struct Masked {
    text: String,
    slots: Vec<Slot>,
    style: Style,
}

#[derive(Clone, PartialEq, Eq)]
struct Slot {
    original: String,
    kind: Kind,
    /// What the placeholder turns into in a translation, if not `original`.
    target: Option<String>,
}

impl fmt::Debug for Masked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Masked({} bytes, {} slots, {})",
            self.text.len(),
            self.slots.len(),
            self.style.name()
        )
    }
}

/// What came back when the placeholders went out again.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Restored {
    pub text: String,
    /// Slots whose placeholder the translation lost.
    pub missing: Vec<usize>,
    /// Slots whose placeholder showed up more than once. Each copy gets the
    /// original back, so the text is right but the model said it twice.
    pub duplicated: Vec<usize>,
    /// Placeholders with a slot number that was never handed out. They stay
    /// in the text as they are.
    pub unknown: usize,
}

impl Restored {
    pub fn is_clean(&self) -> bool {
        self.missing.is_empty() && self.duplicated.is_empty() && self.unknown == 0
    }
}

impl Masked {
    /// Replace `spans` in `text` with placeholders. The spans must be sorted
    /// and must not overlap, as [`protected_spans`] and [`normalize`] return
    /// them.
    pub fn new(text: &str, spans: &[Span], style: Style) -> Self {
        Self::with_pins(text, spans, &[], style)
    }

    /// Like [`Masked::new`], and pin glossary terms as well. A pin that
    /// overlaps a protected span is dropped: the span wins.
    pub fn with_pins(text: &str, spans: &[Span], pins: &[Pin], style: Style) -> Self {
        let mut all: Vec<(Range<usize>, Kind, Option<&str>)> = spans
            .iter()
            .map(|s| (s.range.clone(), s.kind, None))
            .collect();
        for pin in pins {
            let clear = spans
                .iter()
                .all(|s| s.range.end <= pin.range.start || pin.range.end <= s.range.start);
            if clear && !pin.range.is_empty() {
                all.push((pin.range.clone(), Kind::Term, Some(pin.target.as_str())));
            }
        }
        all.sort_by_key(|(range, _, _)| range.start);
        let mut out = String::with_capacity(text.len());
        let mut slots = Vec::with_capacity(all.len());
        let mut at = 0;
        for (range, kind, target) in all {
            if range.start < at {
                continue;
            }
            out.push_str(&text[at..range.start]);
            slots.push(Slot {
                original: text[range.clone()].to_owned(),
                kind,
                target: target.map(str::to_owned),
            });
            out.push_str(&style.placeholder(slots.len()));
            at = range.end;
        }
        out.push_str(&text[at..]);
        Self {
            text: out,
            slots,
            style,
        }
    }

    /// The text the model gets.
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn style(&self) -> Style {
        self.style
    }

    pub fn slot_count(&self) -> usize {
        self.slots.len()
    }

    pub fn kind(&self, slot: usize) -> Option<Kind> {
        self.slots.get(slot.checked_sub(1)?).map(|s| s.kind)
    }

    /// The slots whose placeholder appears in `part`, a piece of the masked
    /// text such as one chunk. Each slot appears once.
    pub fn slots_in(&self, part: &str) -> Vec<usize> {
        self.style
            .find(part)
            .into_iter()
            .map(|(_, n)| n)
            .filter(|&n| n <= self.slots.len())
            .collect()
    }

    /// Put the originals back into `part`, a piece of masked text, keeping
    /// placeholders whose slot `keep` returns true for.
    pub fn unmask_except(&self, part: &str, keep: impl Fn(Kind) -> bool) -> String {
        let mut out = String::with_capacity(part.len());
        let mut at = 0;
        for (range, n) in self.style.find(part) {
            let Some(slot) = n.checked_sub(1).and_then(|i| self.slots.get(i)) else {
                continue;
            };
            if keep(slot.kind) {
                continue;
            }
            out.push_str(&part[at..range.start]);
            out.push_str(&slot.original);
            at = range.end;
        }
        out.push_str(&part[at..]);
        out
    }

    /// Put the originals back into `translation`, checking it against the
    /// slots in `expected`.
    pub fn restore(&self, translation: &str, expected: &[usize]) -> Restored {
        let mut restored = Restored::default();
        let mut seen = vec![0usize; self.slots.len() + 1];
        let mut at = 0;
        let mut text = String::with_capacity(translation.len());
        for (range, n) in self.style.find(translation) {
            let Some(slot) = n.checked_sub(1).and_then(|i| self.slots.get(i)) else {
                restored.unknown += 1;
                continue;
            };
            seen[n] += 1;
            text.push_str(&translation[at..range.start]);
            text.push_str(slot.target.as_deref().unwrap_or(&slot.original));
            at = range.end;
        }
        text.push_str(&translation[at..]);
        restored.text = text;
        for &n in expected {
            match seen.get(n).copied().unwrap_or(0) {
                0 => restored.missing.push(n),
                1 => {}
                _ => restored.duplicated.push(n),
            }
        }
        // A slot the chunk didn't have, showing up anyway, is a copy from
        // somewhere else: the context, most likely.
        for (n, &count) in seen.iter().enumerate().skip(1) {
            if count > 0 && !expected.contains(&n) {
                restored.duplicated.push(n);
            }
        }
        restored
    }
}

/// Strings that spell control tokens: Hy-MT2's `<|...|>` family and the
/// Gemma tokens. Matching is exact; `<End_Of_Turn>` is just text to every
/// tokenizer dolm uses.
fn control_tokens(text: &str) -> Vec<Span> {
    const GEMMA: &[&str] = &[
        "<start_of_turn>",
        "<end_of_turn>",
        "<bos>",
        "<eos>",
        "<pad>",
        "<unk>",
        "<mask>",
        "<start_of_image>",
        "<end_of_image>",
        "<image_soft_token>",
    ];
    let mut spans = Vec::new();
    for (i, _) in text.match_indices('<') {
        let rest = &text[i..];
        let len = if let Some(inner) = rest.strip_prefix("<|") {
            inner
                .find("|>")
                .filter(|&end| {
                    end > 0
                        && end <= 40
                        && inner[..end]
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                })
                .map(|end| end + 4)
        } else {
            GEMMA
                .iter()
                .find(|t| rest.starts_with(**t))
                .map(|t| t.len())
        };
        if let Some(len) = len {
            spans.push(Span {
                range: i..i + len,
                kind: Kind::ControlToken,
            });
        }
    }
    spans
}

/// Code spans: a run of backticks, some text on the same line, and a run of
/// the same length. The backticks belong to the span.
fn code_spans(text: &str) -> Vec<Span> {
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'`' {
            i += 1;
            continue;
        }
        let run = bytes[i..].iter().take_while(|&&b| b == b'`').count();
        let body = i + run;
        let mut j = body;
        let mut end = None;
        while j < bytes.len() && bytes[j] != b'\n' {
            if bytes[j] == b'`' {
                let close = bytes[j..].iter().take_while(|&&b| b == b'`').count();
                if close == run {
                    end = Some(j + close);
                    break;
                }
                j += close;
            } else {
                j += 1;
            }
        }
        match end {
            Some(end) if end > body + run => {
                spans.push(Span {
                    range: i..end,
                    kind: Kind::Code,
                });
                i = end;
            }
            _ => i = body,
        }
    }
    spans
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

fn starts_word(text: &str, i: usize) -> bool {
    i == 0 || !is_word_byte(text.as_bytes()[i - 1])
}

/// URLs starting with a scheme or with `www.`. A URL runs until whitespace or
/// a character that can't appear in one unescaped. Trailing punctuation goes
/// back to the sentence, except a closing bracket that closes one inside the
/// URL, as in Wikipedia links.
fn urls(text: &str) -> Vec<Span> {
    const STARTS: &[&str] = &["https://", "http://", "ftp://", "www."];
    let lower = text.to_ascii_lowercase();
    let mut spans = Vec::new();
    let mut i = 0;
    while i < text.len() {
        let Some(start) = STARTS
            .iter()
            .filter_map(|s| lower[i..].find(s).map(|p| i + p))
            .min()
        else {
            break;
        };
        if !starts_word(text, start) {
            i = start + 1;
            continue;
        }
        let rest = &text[start..];
        let mut end = start
            + rest
                .find(|c: char| c.is_whitespace() || "<>\"`|\\^{}".contains(c) || !c.is_ascii())
                .unwrap_or(rest.len());
        loop {
            let url = &text[start..end];
            let Some(last) = url.chars().last() else {
                break;
            };
            let trim = match last {
                '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*' | '_' => true,
                ')' => url.matches('(').count() < url.matches(')').count(),
                ']' => url.matches('[').count() < url.matches(']').count(),
                _ => false,
            };
            if !trim {
                break;
            }
            end -= last.len_utf8();
        }
        let prefix = STARTS
            .iter()
            .find(|s| lower[start..].starts_with(**s))
            .map_or(0, |s| s.len());
        if end > start + prefix {
            spans.push(Span {
                range: start..end,
                kind: Kind::Url,
            });
        }
        i = end.max(start + 1);
    }
    spans
}

/// E-mail addresses: a local part, an `@` and a domain with at least one dot
/// and a top-level domain of two letters or more.
fn emails(text: &str) -> Vec<Span> {
    let bytes = text.as_bytes();
    let local = |b: u8| b.is_ascii_alphanumeric() || b".!#$%&'*+/=?^_`{|}~-".contains(&b);
    let domain = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'.';
    let mut spans = Vec::new();
    let mut taken = 0;
    for (at, _) in text.match_indices('@') {
        if at < taken {
            continue;
        }
        let mut start = at;
        while start > taken && local(bytes[start - 1]) {
            start -= 1;
        }
        // Dots can't start the local part, and the characters that make up
        // quotes or brackets around an address aren't part of it.
        while start < at && matches!(bytes[start], b'.' | b'\'' | b'`' | b'{' | b'|') {
            start += 1;
        }
        let mut end = at + 1;
        while end < bytes.len() && domain(bytes[end]) {
            end += 1;
        }
        while end > at + 1 && matches!(bytes[end - 1], b'.' | b'-') {
            end -= 1;
        }
        let host = &text[at + 1..end];
        let tld_ok = host.rsplit_once('.').is_some_and(|(name, tld)| {
            !name.is_empty() && tld.len() >= 2 && tld.bytes().all(|b| b.is_ascii_alphabetic())
        });
        if start < at && tld_ok && !host.contains("..") && starts_word_or_punct(text, start) {
            spans.push(Span {
                range: start..end,
                kind: Kind::Email,
            });
            taken = end;
        }
    }
    spans
}

fn starts_word_or_punct(text: &str, i: usize) -> bool {
    i == 0 || !text.as_bytes()[i - 1].is_ascii_alphanumeric()
}

/// IBANs, written as one block or in groups of four. A candidate counts only
/// if its check digits pass the mod-97 test, so a part number that happens to
/// start with two letters and two digits stays text.
fn ibans(text: &str) -> Vec<Span> {
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;
    while i + 4 <= bytes.len() {
        let head = &bytes[i..i + 4];
        let candidate = starts_word(text, i)
            && head[0].is_ascii_uppercase()
            && head[1].is_ascii_uppercase()
            && head[2].is_ascii_digit()
            && head[3].is_ascii_digit();
        if !candidate {
            i += 1;
            continue;
        }
        // Collect characters, allowing single spaces between groups. `ends`
        // records every position where the IBAN could end.
        let mut chars = Vec::new();
        let mut ends = Vec::new();
        let mut j = i;
        while j < bytes.len() && chars.len() < 34 {
            let b = bytes[j];
            if b.is_ascii_uppercase() || b.is_ascii_digit() {
                chars.push(b);
                j += 1;
                ends.push((chars.len(), j));
            } else if b == b' '
                && j + 1 < bytes.len()
                && (bytes[j + 1].is_ascii_uppercase() || bytes[j + 1].is_ascii_digit())
            {
                j += 1;
            } else {
                break;
            }
        }
        let hit = ends.iter().rev().find(|&&(len, end)| {
            len >= 15
                && (end == bytes.len() || !is_word_byte(bytes[end]))
                && iban_checksum_ok(&chars[..len])
        });
        match hit {
            Some(&(_, end)) => {
                spans.push(Span {
                    range: i..end,
                    kind: Kind::Iban,
                });
                i = end;
            }
            None => i += 1,
        }
    }
    spans
}

/// ISO 13616: move the first four characters to the end, turn letters into
/// numbers (A = 10), and the remainder modulo 97 must be 1.
fn iban_checksum_ok(chars: &[u8]) -> bool {
    let mut rem = 0u32;
    for &b in chars[4..].iter().chain(&chars[..4]) {
        let value = match b {
            b'0'..=b'9' => u32::from(b - b'0'),
            b'A'..=b'Z' => u32::from(b - b'A') + 10,
            _ => return false,
        };
        rem = if value >= 10 {
            (rem * 100 + value) % 97
        } else {
            (rem * 10 + value) % 97
        };
    }
    rem == 1
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn found(text: &str) -> Vec<(&str, Kind)> {
        protected_spans(text)
            .into_iter()
            .map(|s| (&text[s.range], s.kind))
            .collect()
    }

    #[test]
    fn pins_come_back_as_their_target() {
        let text = "Die Kündigungsfrist steht auf https://example.com/frist.";
        let spans = protected_spans(text);
        let start = text.find("Kündigungsfrist").unwrap();
        let pins = [
            Pin {
                range: start..start + "Kündigungsfrist".len(),
                target: "notice period".into(),
            },
            // Inside the URL: the span wins.
            Pin {
                range: text.find("frist.").unwrap()..text.len() - 1,
                target: "deadline".into(),
            },
        ];
        let masked = Masked::with_pins(text, &spans, &pins, Style::DoubleBracket);
        assert_eq!(masked.text(), "Die [[1]] steht auf [[2]].");
        assert_eq!(masked.kind(1), Some(Kind::Term));
        let back = masked.restore("The [[1]] is at [[2]].", &[1, 2]);
        assert!(back.is_clean());
        assert_eq!(
            back.text,
            "The notice period is at https://example.com/frist."
        );
        // Written out for a second pass, the source term is what shows.
        assert_eq!(masked.unmask_except(masked.text(), |_| false), text);
    }

    #[test]
    fn urls_lose_trailing_punctuation_but_keep_their_brackets() {
        assert_eq!(
            found("See https://example.com/a?b=1. Or (www.example.org)."),
            [
                ("https://example.com/a?b=1", Kind::Url),
                ("www.example.org", Kind::Url)
            ]
        );
        assert_eq!(
            found("Read https://en.wikipedia.org/wiki/Rust_(language), please."),
            [("https://en.wikipedia.org/wiki/Rust_(language)", Kind::Url)]
        );
        assert!(found("a bare https:// is no URL").is_empty());
    }

    #[test]
    fn emails() {
        assert_eq!(
            found("Mail an anna.schmidt+vertrag@kanzlei-beispiel.de."),
            [("anna.schmidt+vertrag@kanzlei-beispiel.de", Kind::Email)]
        );
        assert!(found("at @home or a@b").is_empty());
    }

    #[test]
    fn ibans_need_a_valid_checksum() {
        assert_eq!(
            found("IBAN DE89 3704 0044 0532 0130 00, BIC COBADEFFXXX."),
            [("DE89 3704 0044 0532 0130 00", Kind::Iban)]
        );
        assert_eq!(
            found("GB82WEST12345698765432"),
            [("GB82WEST12345698765432", Kind::Iban)]
        );
        // One digit off.
        assert!(found("DE89 3704 0044 0532 0130 01").is_empty());
    }

    #[test]
    fn control_tokens_and_code() {
        assert_eq!(
            found("Write `<end_of_turn>` or <end_of_turn> and <|extra_0|>, not <|x y|>."),
            [
                ("`<end_of_turn>`", Kind::Code),
                ("<end_of_turn>", Kind::ControlToken),
                ("<|extra_0|>", Kind::ControlToken)
            ]
        );
        assert!(found("an `unclosed span\nand` this").is_empty());
    }

    #[test]
    fn text_that_looks_like_a_placeholder_is_protected() {
        assert_eq!(
            found("see [[2]], {0}, ⟦1⟧ and <x1/> here"),
            [
                ("[[2]]", Kind::Literal),
                ("{0}", Kind::Literal),
                ("⟦1⟧", Kind::Literal),
                ("<x1/>", Kind::Literal)
            ]
        );
    }

    #[test]
    fn tags_match_in_any_case() {
        assert_eq!(Style::Tag.find("a <X3/> b"), [(2..7, 3)]);
    }

    #[test]
    fn mask_and_restore() {
        let text = "Pay to DE89 3704 0044 0532 0130 00 and mail a@b.de.";
        let spans = protected_spans(text);
        let masked = Masked::new(text, &spans, Style::DoubleBracket);
        assert_eq!(masked.text(), "Pay to [[1]] and mail [[2]].");
        let back = masked.restore("Zahlen an [[ 1 ]], Mail an [[2]].", &[1, 2]);
        assert!(back.is_clean(), "{back:?}");
        assert_eq!(
            back.text,
            "Zahlen an DE89 3704 0044 0532 0130 00, Mail an a@b.de."
        );

        let lost = masked.restore("Zahlen an [[1]] und [[1]] [[9]].", &[1, 2]);
        assert_eq!(lost.missing, [2]);
        assert_eq!(lost.duplicated, [1]);
        assert_eq!(lost.unknown, 1);
        assert!(lost.text.ends_with("[[9]]."));
    }

    #[test]
    fn unmask_except_keeps_control_tokens_masked() {
        let text = "Visit www.example.com <end_of_turn>";
        let style = Style::Tag;
        let masked = Masked::new(text, &protected_spans(text), style);
        assert_eq!(masked.text(), "Visit <x1/> <x2/>");
        assert_eq!(
            masked.unmask_except(masked.text(), |k| k == Kind::ControlToken),
            "Visit www.example.com <x2/>"
        );
    }

    #[test]
    fn every_style_finds_its_own_placeholders() {
        for style in Style::ALL {
            let text = format!("a {} b {}", style.placeholder(1), style.placeholder(12));
            let numbers: Vec<usize> = style.find(&text).into_iter().map(|(_, n)| n).collect();
            assert_eq!(numbers, [1, 12], "{style:?}");
        }
        assert!(Style::Brace.find("{0} {01} {} {12345}").is_empty());
    }

    #[test]
    fn debug_hides_the_text() {
        let masked = Masked::new("geheim", &[], Style::Brace);
        assert!(!format!("{masked:?}").contains("geheim"));
    }

    proptest! {
        #[test]
        fn restoring_an_untouched_mask_gives_the_source_back(
            text in "([a-z ]{0,6}|https://x\\.de/[a-z]{1,4}|`c`|<eos>|[[1]]|\\{2\\}|<x3/>|DE89 3704 0044 0532 0130 00|a@b\\.de|[.,()\n])*",
            style in proptest::sample::select(Style::ALL.to_vec()),
        ) {
            let spans = protected_spans(&text);
            for pair in spans.windows(2) {
                prop_assert!(pair[0].range.end <= pair[1].range.start);
            }
            let masked = Masked::new(&text, &spans, style);
            let all: Vec<usize> = (1..=masked.slot_count()).collect();
            let back = masked.restore(masked.text(), &all);
            prop_assert!(back.is_clean(), "{:?}", back);
            prop_assert_eq!(back.text, text);
        }
    }
}
