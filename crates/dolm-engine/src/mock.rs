use std::time::{Duration, Instant};

use dolm_core::SecretText;
use dolm_models::Family;

use crate::{Engine, EngineError, Finish, Request, Stats, Translation};

/// An engine that needs no model.
///
/// It "translates" by tagging the text with its direction and upper-casing
/// every word, one word per token: `"hallo welt"` from German to English
/// becomes `"[de->en] HALLO WELT"`. That's useless as a translation and ideal
/// for tests: the output is predictable, it streams in several pieces, and it
/// honours cancellation and the token limit like the real engine does.
///
/// It runs the same input checks as the real engine by building the
/// TranslateGemma prompt and throwing it away, so empty input fails here too.
#[derive(Debug, Default)]
pub struct MockEngine {
    delay: Duration,
}

impl MockEngine {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sleep this long before each token, to simulate a slow model.
    pub fn with_delay(delay: Duration) -> Self {
        Self { delay }
    }
}

impl Engine for MockEngine {
    fn name(&self) -> &str {
        "mock"
    }

    fn translate(
        &mut self,
        request: &Request<'_>,
        sink: &mut dyn FnMut(&str),
    ) -> Result<Translation, EngineError> {
        Family::TranslateGemma.prompt(request.pair, request.text)?;

        let start = Instant::now();
        let words: Vec<&str> = request.text.expose().split_whitespace().collect();
        let mut text = SecretText::default();
        let mut finish = Finish::Stop;
        let mut generated = 0u32;
        let mut first_token_ms = None;

        let header = format!("[{}]", request.pair);
        let tokens = std::iter::once(header.as_str()).chain(words.iter().copied());
        for (i, word) in tokens.enumerate() {
            if request.cancel.is_cancelled() {
                finish = Finish::Cancelled;
                break;
            }
            if generated >= request.max_new_tokens {
                finish = Finish::Length;
                break;
            }
            if !self.delay.is_zero() {
                std::thread::sleep(self.delay);
            }
            let piece = if i == 0 {
                word.to_owned()
            } else {
                format!(" {}", word.to_uppercase())
            };
            first_token_ms.get_or_insert_with(|| ms(start.elapsed()));
            sink(&piece);
            text.push_str(&piece);
            generated += 1;
        }

        Ok(Translation {
            text,
            finish,
            stats: Stats {
                prompt_tokens: u32::try_from(words.len()).unwrap_or(u32::MAX),
                generated_tokens: generated,
                first_token_ms,
                generate_ms: ms(start.elapsed()),
                ..Stats::default()
            },
        })
    }
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CancelToken;
    use dolm_core::{Lang, LangPair};

    fn request<'a>(text: &'a SecretText, max: u32, cancel: CancelToken) -> Request<'a> {
        Request {
            pair: LangPair::new(Lang::De, Lang::En).unwrap(),
            text,
            max_new_tokens: max,
            cancel,
        }
    }

    #[test]
    fn streams_a_predictable_translation() {
        let text = SecretText::new("hallo  schöne\nwelt");
        let mut pieces = Vec::new();
        let out = MockEngine::new()
            .translate(&request(&text, 100, CancelToken::new()), &mut |p| {
                pieces.push(p.to_owned())
            })
            .unwrap();
        assert_eq!(out.text.expose(), "[de->en] HALLO SCHÖNE WELT");
        assert_eq!(pieces.len(), 4);
        assert_eq!(pieces.concat(), out.text.expose());
        assert_eq!(out.finish, Finish::Stop);
        assert_eq!(out.stats.generated_tokens, 4);
        assert_eq!(out.stats.prompt_tokens, 3);
    }

    #[test]
    fn stops_at_the_token_limit() {
        let text = SecretText::new("eins zwei drei");
        let out = MockEngine::new()
            .translate(&request(&text, 2, CancelToken::new()), &mut |_| {})
            .unwrap();
        assert_eq!(out.text.expose(), "[de->en] EINS");
        assert_eq!(out.finish, Finish::Length);
    }

    #[test]
    fn cancelling_mid_stream_stops_after_the_current_token() {
        let text = SecretText::new("eins zwei drei vier");
        let cancel = CancelToken::new();
        let trigger = cancel.clone();
        let mut seen = 0;
        let out = MockEngine::new()
            .translate(&request(&text, 100, cancel), &mut |_| {
                seen += 1;
                if seen == 2 {
                    trigger.cancel();
                }
            })
            .unwrap();
        assert_eq!(out.finish, Finish::Cancelled);
        assert_eq!(out.text.expose(), "[de->en] EINS");
    }

    #[test]
    fn empty_input_is_an_error() {
        let text = SecretText::new(" \n ");
        let result =
            MockEngine::new().translate(&request(&text, 10, CancelToken::new()), &mut |_| {});
        assert!(matches!(result, Err(EngineError::Prompt(_))));
    }
}
