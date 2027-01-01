//! Packing sentences into chunks that fit the model.
//!
//! A chunk is a run of whole sentences from one unit. Sentences only get cut
//! when one alone is over the limit, and then at a comma, semicolon or colon
//! if there is one, at a space if not.

use std::ops::Range;

/// Pack `sentences`, byte ranges into `text` as [`crate::sentences`] returns
/// them, into chunks of at most `limit` tokens. `count` gives the tokens of a
/// piece of text.
///
/// The chunks cover the same bytes as the sentences, in order.
pub fn pack(
    text: &str,
    sentences: &[Range<usize>],
    limit: usize,
    count: &dyn Fn(&str) -> usize,
) -> Vec<Range<usize>> {
    let limit = limit.max(1);
    let mut chunks: Vec<Range<usize>> = Vec::new();
    let mut open: Option<(Range<usize>, usize)> = None;
    for sentence in sentences {
        let tokens = count(&text[sentence.clone()]);
        if tokens > limit {
            if let Some((chunk, _)) = open.take() {
                chunks.push(chunk);
            }
            chunks.extend(split_long(text, sentence.clone(), limit, count));
            continue;
        }
        match &mut open {
            Some((chunk, used)) if *used + tokens <= limit => {
                chunk.end = sentence.end;
                *used += tokens;
            }
            _ => {
                if let Some((chunk, _)) = open.take() {
                    chunks.push(chunk);
                }
                open = Some((sentence.clone(), tokens));
            }
        }
    }
    if let Some((chunk, _)) = open {
        chunks.push(chunk);
    }
    chunks
}

/// Cut one sentence that's over the limit into pieces under it.
fn split_long(
    text: &str,
    range: Range<usize>,
    limit: usize,
    count: &dyn Fn(&str) -> usize,
) -> Vec<Range<usize>> {
    // Word by word, each word with the whitespace after it. A word that ends
    // in clause punctuation is a good place to cut.
    let mut words: Vec<(Range<usize>, usize, bool)> = Vec::new();
    let mut at = range.start;
    for word in text[range.clone()].split_inclusive(char::is_whitespace) {
        let r = at..at + word.len();
        at = r.end;
        // Runs of whitespace come back one character at a time; fold them
        // into the word before.
        if word.trim().is_empty()
            && let Some(last) = words.last_mut()
        {
            last.0.end = r.end;
            continue;
        }
        let clause = word.trim_end().ends_with([',', ';', ':']);
        words.push((r, count(word), clause));
    }

    let mut out = Vec::new();
    let mut start = 0;
    while start < words.len() {
        let mut used = 0;
        let mut end = start;
        let mut last_clause = None;
        while end < words.len() && (end == start || used + words[end].1 <= limit) {
            used += words[end].1;
            if words[end].2 {
                last_clause = Some(end);
            }
            end += 1;
        }
        // Prefer ending on a clause unless that leaves a tiny piece.
        if end < words.len()
            && let Some(c) = last_clause.filter(|&c| c + 1 - start >= (end - start) / 2)
        {
            end = c + 1;
        }
        out.push(words[start].0.start..words[end - 1].0.end);
        start = end;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sentences;
    use dolm_core::Lang;
    use proptest::prelude::*;

    fn words(s: &str) -> usize {
        s.split_whitespace().count()
    }

    fn texts<'a>(text: &'a str, chunks: &[Range<usize>]) -> Vec<&'a str> {
        chunks.iter().map(|r| &text[r.clone()]).collect()
    }

    #[test]
    fn whole_sentences_fill_a_chunk() {
        let text = "One two three. Four five. Six seven eight nine. Ten.";
        let s = sentences(text, Lang::En);
        assert_eq!(
            texts(text, &pack(text, &s, 5, &words)),
            ["One two three. Four five. ", "Six seven eight nine. Ten."]
        );
        let whole = pack(text, &s, 100, &words);
        assert_eq!(whole.len(), 1);
        assert_eq!(whole[0], 0..text.len());
    }

    #[test]
    fn a_long_sentence_is_cut_at_a_comma() {
        let text = "Short. One two three, four five six seven eight. End.";
        let s = sentences(text, Lang::En);
        assert_eq!(
            texts(text, &pack(text, &s, 4, &words)),
            [
                "Short. ",
                "One two three, ",
                "four five six seven ",
                "eight. ",
                "End."
            ]
        );
    }

    proptest! {
        #[test]
        fn chunks_cover_the_text_and_respect_the_limit(
            text in "([a-z]{1,6}[,.]? {1,2}){0,60}",
            limit in 1usize..12,
        ) {
            let s = sentences(&text, Lang::En);
            let chunks = pack(&text, &s, limit, &words);
            let mut at = 0;
            for c in &chunks {
                prop_assert_eq!(c.start, at);
                at = c.end;
                prop_assert!(words(&text[c.clone()]) <= limit);
            }
            prop_assert_eq!(at, s.last().map_or(0, |r| r.end));
        }
    }
}
