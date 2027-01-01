//! Markdown: which parts to translate and which to keep.
//!
//! The parser is pulldown-cmark, with GitHub's tables, strikethrough and task
//! lists switched on. Its offset iterator says where every event sits in the
//! source, and that's all this module needs. A run of inline events (text,
//! emphasis, links, code spans) inside a block becomes one [`Unit`]. Every
//! byte outside such a run stays as it is: heading markers, list bullets,
//! table pipes, code blocks, HTML blocks, link reference definitions.
//!
//! Emphasis markers stay inside the text the model sees, because they wrap
//! words that move during translation. Whether they survive is checked
//! afterwards by comparing the parsed structure of the source and the
//! translation. Link targets, code spans and inline HTML are protected and
//! go to the model as placeholders.
//!
//! One case doesn't work: a link written as `[text]` or `[text][]` uses its
//! text as the reference label, so translating the text breaks the link. The
//! structure check flags it.

use std::ops::Range;

use pulldown_cmark::{Event, LinkType, Options, Parser, Tag, TagEnd};

use crate::mask::{Kind, Span};
use crate::split::push_keep;
use crate::{Piece, Unit};

fn options() -> Options {
    Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS
}

/// An inline event inside a run, reduced to what building the unit needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    Plain,
    Break,
    Protect(Kind),
}

#[derive(Default)]
struct Run {
    range: Option<Range<usize>>,
    events: Vec<(Range<usize>, Mark)>,
    /// Open links and images: their range, their type, and where their text
    /// ends so far.
    links: Vec<(Range<usize>, LinkType, usize)>,
}

/// Split a Markdown document into pieces. Like [`crate::paragraphs`], the
/// pieces cover the source byte for byte.
pub fn pieces(source: &str) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut run = Run::default();
    let mut verbatim = 0usize;
    for (event, range) in Parser::new_ext(source, options()).into_offset_iter() {
        let mark = match &event {
            Event::Start(Tag::CodeBlock(_) | Tag::HtmlBlock | Tag::MetadataBlock(_)) => {
                verbatim += 1;
                None
            }
            Event::End(TagEnd::CodeBlock | TagEnd::HtmlBlock | TagEnd::MetadataBlock(_)) => {
                verbatim = verbatim.saturating_sub(1);
                None
            }
            _ if verbatim > 0 => None,
            Event::Text(_) => Some(Mark::Plain),
            Event::SoftBreak | Event::HardBreak => Some(Mark::Break),
            Event::Code(_) | Event::InlineHtml(_) | Event::InlineMath(_) => {
                Some(Mark::Protect(Kind::Code))
            }
            Event::FootnoteReference(_) => Some(Mark::Protect(Kind::LinkTarget)),
            Event::Start(Tag::Emphasis | Tag::Strong | Tag::Strikethrough) => Some(Mark::Plain),
            Event::End(TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough) => {
                Some(Mark::Plain)
            }
            Event::Start(Tag::Link { link_type, .. } | Tag::Image { link_type, .. }) => {
                let text_start = range.start
                    + if source[range.clone()].starts_with('!') {
                        2
                    } else {
                        1
                    };
                run.links.push((range.clone(), *link_type, text_start));
                Some(Mark::Plain)
            }
            Event::End(TagEnd::Link | TagEnd::Image) => {
                if let Some((link, link_type, text_end)) = run.links.pop()
                    && let Some(target) = link_target(source, &link, link_type, text_end)
                {
                    run.events.push((target, Mark::Protect(Kind::LinkTarget)));
                }
                Some(Mark::Plain)
            }
            _ => None,
        };
        match mark {
            Some(mark) => {
                let r = run.range.get_or_insert(range.clone());
                r.end = r.end.max(range.end);
                if let Some(top) = run.links.last_mut()
                    && !matches!(event, Event::Start(Tag::Link { .. } | Tag::Image { .. }))
                {
                    top.2 = top.2.max(range.end);
                }
                run.events.push((range, mark));
            }
            None => close(source, &mut run, &mut pieces),
        }
    }
    close(source, &mut run, &mut pieces);
    let covered = pieces.last().map_or(0, |p| p.range().end);
    push_keep(&mut pieces, covered..source.len());
    pieces
}

/// The part of a link that must not be translated: what's inside the
/// brackets after the text for a reference link, inside the parentheses for
/// an inline link, and the whole thing for an autolink.
fn link_target(
    source: &str,
    link: &Range<usize>,
    link_type: LinkType,
    text_end: usize,
) -> Option<Range<usize>> {
    match link_type {
        LinkType::Autolink | LinkType::Email => Some(link.clone()),
        LinkType::Inline => {
            let tail = &source[text_end..link.end];
            let open = tail.find("](")? + 2;
            let end = link.end - 1;
            (text_end + open < end).then(|| text_end + open..end)
        }
        LinkType::Reference => {
            let tail = &source[text_end..link.end];
            let open = tail.find("][")? + 2;
            let end = link.end - 1;
            (text_end + open < end).then(|| text_end + open..end)
        }
        _ => None,
    }
}

/// Turn the open run into a unit, with the kept bytes before it.
fn close(source: &str, run: &mut Run, pieces: &mut Vec<Piece>) {
    let Some(range) = run.range.take() else {
        return;
    };
    let mut events = std::mem::take(&mut run.events);
    run.links.clear();
    events.sort_by_key(|(r, _)| r.start);

    // Container markers at the start of each continuation line: whatever
    // spaces, tabs and `>` sit between a line break and the next event.
    let mut removed: Vec<Range<usize>> = Vec::new();
    for (i, (r, mark)) in events.iter().enumerate() {
        if *mark != Mark::Break {
            continue;
        }
        let next = events[i + 1..]
            .iter()
            .map(|(n, _)| n.start)
            .find(|&s| s >= r.end)
            .unwrap_or(range.end);
        let gap = &source[r.end..next];
        let len = gap.len() - gap.trim_start_matches([' ', '\t', '>']).len();
        removed.push(r.end..r.end + len);
    }

    let mut text = String::with_capacity(range.len());
    let mut line_prefixes = Vec::new();
    let mut at = range.start;
    for gap in &removed {
        text.push_str(&source[at..gap.start]);
        at = gap.end;
    }
    text.push_str(&source[at..range.end]);
    // One prefix per line break in the text. Line breaks that aren't break
    // events, inside a code span for instance, get an empty one.
    let mut gaps = removed.iter().peekable();
    for (i, b) in source[range.clone()].bytes().enumerate() {
        if b != b'\n' {
            continue;
        }
        let after = range.start + i + 1;
        match gaps.peek() {
            Some(g) if g.start == after => {
                line_prefixes.push(source[gaps.next().expect("peeked").clone()].to_owned());
            }
            _ if removed.iter().any(|g| g.start < after && after < g.end) => {}
            _ => line_prefixes.push(String::new()),
        }
    }

    let shift = |pos: usize| {
        pos - range.start
            - removed
                .iter()
                .filter(|g| g.end <= pos)
                .map(|g| g.len())
                .sum::<usize>()
    };
    let protect = events
        .iter()
        .filter_map(|(r, mark)| match mark {
            Mark::Protect(kind) => Some(Span {
                range: shift(r.start)..shift(r.end),
                kind: *kind,
            }),
            _ => None,
        })
        .collect();
    let unit = Unit {
        range: range.clone(),
        text,
        line_prefixes,
        protect: crate::mask::normalize(protect),
    };

    let gap_start = pieces.last().map_or(0, |p| p.range().end);
    push_keep(pieces, gap_start..range.start);
    if unit.has_words() {
        pieces.push(Piece::Translate(unit));
    } else {
        push_keep(pieces, range);
    }
}

/// Escape what a translation put at the start of a line that Markdown would
/// read as a block marker.
///
/// A model has no idea its answer goes back into Markdown. "January 14th"
/// comes back as "14. Januar", and at the start of a paragraph that's an
/// ordered list starting at 14. So a line of `translation` that starts with a
/// list, heading, quote, rule or fence marker gets a backslash in front of
/// it, unless the same line of `source` started with one too. The backslash
/// doesn't show when the Markdown is rendered.
pub fn escape_line_starts(source: &str, translation: &str) -> String {
    let marked: Vec<bool> = source
        .split('\n')
        .map(|line| block_marker(line).is_some())
        .collect();
    let mut out = String::with_capacity(translation.len() + 2);
    for (i, line) in translation.split_inclusive('\n').enumerate() {
        match block_marker(line) {
            Some(at) if !marked.get(i).copied().unwrap_or(false) => {
                out.push_str(&line[..at]);
                out.push('\\');
                out.push_str(&line[at..]);
            }
            _ => out.push_str(line),
        }
    }
    out
}

/// Where the backslash goes if `line` starts with a block marker: before
/// the dot or bracket of "14." or "3)", before anything else otherwise.
fn block_marker(line: &str) -> Option<usize> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let rest = &line[indent..];
    let body = rest.trim_end_matches(['\n', '\r']);
    let ends = |s: &str| s.is_empty() || s.starts_with([' ', '\t']);
    let digits = body.len() - body.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if (1..=9).contains(&digits)
        && body[digits..].starts_with(['.', ')'])
        && ends(&body[digits + 1..])
    {
        return Some(indent + digits);
    }
    let hashes = body.len() - body.trim_start_matches('#').len();
    let first = body.chars().next()?;
    let marker = (matches!(first, '-' | '+' | '*') && ends(&body[1..]))
        || ((1..=6).contains(&hashes) && ends(&body[hashes..]))
        || first == '>'
        || body.starts_with("```")
        || body.starts_with("~~~")
        || (matches!(first, '-' | '*' | '_' | '=')
            && body.chars().all(|c| c == first || c == ' ' || c == '\t'));
    marker.then_some(indent)
}

/// The parsed shape of a document: every tag that opens or closes, and the
/// atoms that have no text of their own, without the text in between. Two
/// documents with equal structure have the same headings, lists, tables,
/// emphasis, links and code in the same places.
pub fn structure(source: &str) -> Vec<String> {
    shape(source, false)
}

/// Like [`structure`], but only the inline tags. For comparing one unit
/// with its translation.
pub fn inline_structure(text: &str) -> Vec<String> {
    shape(text, true)
}

fn shape(source: &str, inline_only: bool) -> Vec<String> {
    let mut out = Vec::new();
    for event in Parser::new_ext(source, options()) {
        let item = match event {
            Event::Start(tag) => {
                let inline = matches!(
                    tag,
                    Tag::Emphasis
                        | Tag::Strong
                        | Tag::Strikethrough
                        | Tag::Link { .. }
                        | Tag::Image { .. }
                );
                if inline_only && !inline {
                    continue;
                }
                match tag {
                    // The link text is translated; its target isn't, so the
                    // target is part of the shape.
                    Tag::Link {
                        link_type,
                        dest_url,
                        ..
                    }
                    | Tag::Image {
                        link_type,
                        dest_url,
                        ..
                    } => format!("link {link_type:?} {dest_url}"),
                    Tag::Heading { level, .. } => format!("heading {level:?}"),
                    Tag::List(start) => format!("list {start:?}"),
                    Tag::CodeBlock(kind) => format!("code block {kind:?}"),
                    other => format!("{other:?}"),
                }
            }
            Event::End(tag) => {
                let inline = matches!(
                    tag,
                    TagEnd::Emphasis
                        | TagEnd::Strong
                        | TagEnd::Strikethrough
                        | TagEnd::Link
                        | TagEnd::Image
                );
                if inline_only && !inline {
                    continue;
                }
                format!("end {tag:?}")
            }
            Event::Code(code) => format!("code {code}"),
            Event::InlineHtml(html) => format!("html {html}"),
            Event::HardBreak => "hard break".into(),
            Event::Rule if !inline_only => "rule".into(),
            Event::TaskListMarker(done) if !inline_only => format!("task {done}"),
            _ => continue,
        };
        out.push(item);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn units(source: &str) -> Vec<String> {
        pieces(source)
            .into_iter()
            .filter_map(|p| match p {
                Piece::Translate(u) => Some(u.text),
                Piece::Keep(_) => None,
            })
            .collect()
    }

    const DOC: &str = "# Title *x*\n\n\
        > quoted line\n> second `code` [link](http://a.b/c \"t\") and \\* esc\n\n\
        - item one\n  continued\n- [ ] task <b>x</b>\n\n\
        | a | b |\n|---|---|\n| c **d** | 42 |\n\n\
        Setext\n===\n\n```\nnot this\n```\n\n[ref][r]\n\n[r]: /x\n";

    #[test]
    fn markers_stay_out_of_the_units() {
        assert_eq!(
            units(DOC),
            [
                "Title *x*",
                "quoted line\nsecond `code` [link](http://a.b/c \"t\") and \\* esc",
                "item one\ncontinued",
                "task <b>x</b>",
                "a",
                "b",
                "c **d**",
                "Setext",
                "[ref][r]",
            ]
        );
    }

    #[test]
    fn code_html_and_link_targets_are_protected() {
        let pieces = pieces(DOC);
        let protected: Vec<String> = pieces
            .iter()
            .filter_map(|p| match p {
                Piece::Translate(u) => Some(u),
                Piece::Keep(_) => None,
            })
            .flat_map(|u| u.protect.iter().map(|s| u.text[s.range.clone()].to_owned()))
            .collect();
        assert_eq!(
            protected,
            ["`code`", "http://a.b/c \"t\"", "<b>", "</b>", "r"]
        );
    }

    #[test]
    fn quote_markers_come_back_on_every_line() {
        let pieces = pieces("> eins\n> zwei\n");
        let Piece::Translate(unit) = &pieces[1] else {
            panic!("{pieces:?}")
        };
        assert_eq!(unit.line_prefixes, ["> "]);
        assert_eq!(unit.restore_lines("one\ntwo\nthree"), "one\n> two\n> three");
    }

    #[test]
    fn block_markers_from_the_model_get_escaped() {
        let cases = [
            (
                "JANUARY 14th, 10:26 PM",
                "14. JANUAR, 22:26 Uhr",
                "14\\. JANUAR, 22:26 Uhr",
            ),
            ("Step three", "3) Schritt drei", "3\\) Schritt drei"),
            ("The second one", "- der zweite", "\\- der zweite"),
            ("hash", "# Raute", "\\# Raute"),
            ("one\nand more", "eins\n+ mehr", "eins\n\\+ mehr"),
            ("line", "===", "\\==="),
            // Nothing to do.
            ("On 14 March", "Am 14. März", "Am 14. März"),
            ("2027 was", "2027 war", "2027 war"),
            ("*stress*", "*Betonung*", "*Betonung*"),
            ("-5 degrees", "-5 Grad", "-5 Grad"),
            // The source line had a marker of its own, so the translation
            // may keep it.
            (
                "see\n1986. That year",
                "siehe\n1986. In dem Jahr",
                "siehe\n1986. In dem Jahr",
            ),
        ];
        for (source, translation, want) in cases {
            assert_eq!(
                escape_line_starts(source, translation),
                want,
                "{translation:?}"
            );
        }
    }

    #[test]
    fn escaping_keeps_the_document_structure() {
        let source = "## Part 1\n\nJANUARY 14th, 10:26 PM, 2543.\n\n- The second one\n";
        let translated = crate::reassemble(source, &pieces(source), |unit| {
            let answer = match unit.text.as_str() {
                "Part 1" => "Teil 1",
                "JANUARY 14th, 10:26 PM, 2543." => "14. JANUAR, 22:26 Uhr, 2543.",
                _ => "- der zweite",
            };
            escape_line_starts(&unit.text, answer)
        });
        assert_eq!(
            translated,
            "## Teil 1\n\n14\\. JANUAR, 22:26 Uhr, 2543.\n\n- \\- der zweite\n"
        );
        assert_eq!(structure(&translated), structure(source));
    }

    #[test]
    fn identity_on_the_sample() {
        assert_eq!(
            crate::reassemble(DOC, &pieces(DOC), |u| u.text.clone()),
            DOC
        );
    }

    fn word() -> impl Strategy<Value = String> {
        "[a-zäöü]{1,7}"
    }

    fn words() -> impl Strategy<Value = String> {
        prop::collection::vec(word(), 1..6).prop_map(|w| w.join(" "))
    }

    fn inline() -> impl Strategy<Value = String> {
        prop_oneof![
            4 => words(),
            1 => words().prop_map(|w| format!("*{w}*")),
            1 => words().prop_map(|w| format!("**{w}**")),
            1 => words().prop_map(|w| format!("`{w}`")),
            1 => words().prop_map(|w| format!("[{w}](https://example.com/{})", w.len())),
            1 => Just("<i>".to_owned()),
        ]
    }

    fn line() -> impl Strategy<Value = String> {
        prop::collection::vec(inline(), 1..4).prop_map(|parts| parts.join(" "))
    }

    fn block() -> impl Strategy<Value = String> {
        prop_oneof![
            prop::collection::vec(line(), 1..3).prop_map(|l| l.join("\n")),
            (1..4usize, line()).prop_map(|(n, l)| format!("{} {l}", "#".repeat(n))),
            prop::collection::vec(line(), 1..3).prop_map(|l| l
                .iter()
                .map(|l| format!("> {l}"))
                .collect::<Vec<_>>()
                .join("\n")),
            prop::collection::vec(line(), 1..4).prop_map(|l| l
                .iter()
                .map(|l| format!("- {l}"))
                .collect::<Vec<_>>()
                .join("\n")),
            (line(), line()).prop_map(|(a, b)| format!("1. {a}\n   {b}\n2. {b}")),
            (words(), words()).prop_map(|(a, b)| format!("| {a} | {b} |\n|---|---|\n| {b} | 7 |")),
            words().prop_map(|w| format!("```\n{w}\n```")),
            Just("---".to_owned()),
        ]
    }

    fn document() -> impl Strategy<Value = String> {
        (prop::collection::vec(block(), 1..6), any::<bool>())
            .prop_map(|(blocks, newline)| blocks.join("\n\n") + if newline { "\n" } else { "" })
    }

    /// A stand-in for a translation that changes every letter but no
    /// Markdown syntax.
    fn fake_translate(text: &str) -> String {
        text.chars()
            .map(|c| match c {
                'a'..='y' => char::from(c as u8 + 1),
                'z' => 'a',
                other => other,
            })
            .collect()
    }

    proptest! {
        #[test]
        fn pieces_cover_the_source_and_rebuild_it(doc in document()) {
            let pieces = pieces(&doc);
            let mut at = 0;
            for p in &pieces {
                prop_assert_eq!(p.range().start, at);
                at = p.range().end;
            }
            prop_assert_eq!(at, doc.len());
            prop_assert_eq!(crate::reassemble(&doc, &pieces, |u| u.text.clone()), doc);
        }

        #[test]
        fn translating_text_keeps_the_structure(doc in document()) {
            let pieces = pieces(&doc);
            // Translate everything but the protected spans, the way the
            // pipeline does.
            let out = crate::reassemble(&doc, &pieces, |u| {
                let mut text = String::new();
                let mut at = 0;
                for span in &u.protect {
                    text.push_str(&fake_translate(&u.text[at..span.range.start]));
                    text.push_str(&u.text[span.range.clone()]);
                    at = span.range.end;
                }
                text.push_str(&fake_translate(&u.text[at..]));
                escape_line_starts(&u.text, &text)
            });
            prop_assert_eq!(structure(&doc), structure(&out));
        }
    }
}
