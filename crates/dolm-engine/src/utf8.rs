/// Turns a stream of byte pieces into a stream of valid UTF-8 text.
///
/// A token isn't a character. Byte-level vocabularies split "ü" (two bytes)
/// or an emoji (four bytes) across tokens, so a single token's bytes can end
/// in the middle of a character. This buffer holds an incomplete tail back
/// until the next piece completes it, and replaces bytes that can never
/// become valid with U+FFFD, the way `String::from_utf8_lossy` would.
#[derive(Debug, Default)]
pub struct Utf8Stream {
    pending: Vec<u8>,
}

impl Utf8Stream {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed bytes and append everything that's complete to `out`.
    pub fn push(&mut self, bytes: &[u8], out: &mut String) {
        self.pending.extend_from_slice(bytes);
        let mut start = 0;
        loop {
            match std::str::from_utf8(&self.pending[start..]) {
                Ok(text) => {
                    out.push_str(text);
                    start = self.pending.len();
                    break;
                }
                Err(e) => {
                    let valid = start + e.valid_up_to();
                    out.push_str(
                        std::str::from_utf8(&self.pending[start..valid])
                            .expect("valid_up_to marks a valid prefix"),
                    );
                    match e.error_len() {
                        // A broken sequence: replace it and keep going.
                        Some(len) => {
                            out.push(char::REPLACEMENT_CHARACTER);
                            start = valid + len;
                        }
                        // An incomplete sequence at the end: wait for more.
                        None => {
                            start = valid;
                            break;
                        }
                    }
                }
            }
        }
        self.pending.drain(..start);
    }

    /// End of stream. An incomplete tail becomes U+FFFD.
    pub fn finish(&mut self, out: &mut String) {
        if !self.pending.is_empty() {
            out.push_str(&String::from_utf8_lossy(&self.pending));
            self.pending.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn feed(chunks: &[&[u8]]) -> String {
        let mut stream = Utf8Stream::new();
        let mut out = String::new();
        for chunk in chunks {
            stream.push(chunk, &mut out);
        }
        stream.finish(&mut out);
        out
    }

    #[test]
    fn holds_back_a_split_character() {
        let bytes = "ü".as_bytes();
        let mut stream = Utf8Stream::new();
        let mut out = String::new();
        stream.push(&bytes[..1], &mut out);
        assert_eq!(out, "");
        stream.push(&bytes[1..], &mut out);
        assert_eq!(out, "ü");
    }

    #[test]
    fn replaces_bytes_that_can_never_be_valid() {
        assert_eq!(feed(&[b"a\xffb"]), "a\u{fffd}b");
        assert_eq!(feed(&[b"a\xc3", b"(b"]), "a\u{fffd}(b");
    }

    #[test]
    fn an_unfinished_tail_becomes_a_replacement_at_the_end() {
        assert_eq!(feed(&[b"ok\xe2\x82"]), "ok\u{fffd}");
    }

    proptest! {
        #[test]
        fn any_split_of_valid_text_round_trips(
            text in "\\PC{0,64}",
            cuts in proptest::collection::vec(any::<usize>(), 0..8),
        ) {
            let bytes = text.as_bytes();
            let mut points: Vec<usize> = cuts.iter().map(|c| c % (bytes.len() + 1)).collect();
            points.sort_unstable();
            let mut chunks = Vec::new();
            let mut last = 0;
            for p in points {
                chunks.push(&bytes[last..p]);
                last = p;
            }
            chunks.push(&bytes[last..]);
            prop_assert_eq!(feed(&chunks), text);
        }

        #[test]
        fn agrees_with_from_utf8_lossy_on_arbitrary_bytes(
            bytes in proptest::collection::vec(any::<u8>(), 0..64),
            cut in any::<usize>(),
        ) {
            let cut = cut % (bytes.len() + 1);
            let streamed = feed(&[&bytes[..cut], &bytes[cut..]]);
            prop_assert_eq!(streamed, String::from_utf8_lossy(&bytes).into_owned());
        }
    }
}
