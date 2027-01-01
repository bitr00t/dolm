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
/// It runs the same input checks as the real engine by building a real
/// prompt and throwing it away, so empty input fails here too. Tokens are
/// words, and the prompt around the text costs [`MockEngine::PROMPT_TOKENS`].
#[derive(Debug)]
pub struct MockEngine {
    delay: Duration,
    window: u32,
    family: Family,
}

impl Default for MockEngine {
    fn default() -> Self {
        Self {
            delay: Duration::ZERO,
            window: 4096,
            family: Family::TranslateGemma,
        }
    }
}

impl MockEngine {
    /// What the prompt template costs, in tokens.
    pub const PROMPT_TOKENS: usize = 16;

    pub fn new() -> Self {
        Self::default()
    }

    /// Sleep this long before each token, to simulate a slow model.
    pub fn with_delay(delay: Duration) -> Self {
        Self {
            delay,
            ..Self::default()
        }
    }

    /// Report a different window, to test chunking with small inputs.
    pub fn window_tokens(mut self, window: u32) -> Self {
        self.window = window;
        self
    }

    /// Accept context, as Hy-MT2 does. The context is checked and then
    /// ignored.
    pub fn taking_context(mut self) -> Self {
        self.family = Family::HyMt2;
        self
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
        self.family
            .prompt_with_context(request.pair, request.text, request.context)?;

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

    fn count_tokens(&self, text: &str) -> usize {
        text.split_whitespace().count()
    }

    fn prompt_tokens(&self, request: &Request<'_>) -> Result<usize, EngineError> {
        self.family
            .prompt_with_context(request.pair, request.text, request.context)?;
        let context = request.context.map_or(0, |c| self.count_tokens(c.expose()));
        Ok(Self::PROMPT_TOKENS + context + self.count_tokens(request.text.expose()))
    }

    fn window(&self) -> u32 {
        self.window
    }

    fn takes_context(&self) -> bool {
        self.family.spec().takes_context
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
            context: None,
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
    fn context_only_where_the_family_takes_it() {
        let text = SecretText::new("eins zwei");
        let context = SecretText::new("null");
        let mut req = request(&text, 10, CancelToken::new());
        req.context = Some(&context);
        assert!(MockEngine::new().translate(&req, &mut |_| {}).is_err());
        let mut engine = MockEngine::new().taking_context();
        assert!(engine.translate(&req, &mut |_| {}).is_ok());
        assert_eq!(
            engine.prompt_tokens(&req).unwrap(),
            MockEngine::PROMPT_TOKENS + 3
        );
    }

    #[test]
    fn empty_input_is_an_error() {
        let text = SecretText::new(" \n ");
        let result =
            MockEngine::new().translate(&request(&text, 10, CancelToken::new()), &mut |_| {});
        assert!(matches!(result, Err(EngineError::Prompt(_))));
    }
}
