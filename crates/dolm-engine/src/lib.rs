//! The inference engine behind dolm.
//!
//! Everything above this crate talks to the [`Engine`] trait and nothing else.
//! There are two implementations:
//!
//! - [`LlamaEngine`] runs a GGUF model through llama.cpp in this process. No
//!   server, no port, no second process. It's behind the `llama` feature (on by
//!   default) and uses the GPU when the `cuda` feature is on.
//! - [`MockEngine`] is deterministic and needs no model. CI and the UI tests
//!   run against it.
//!
//! An engine streams the translation as it's generated: each call to the sink
//! gets the next piece of text, always valid UTF-8. The finished text comes
//! back in the [`Translation`] as well.

mod cancel;
mod mock;
mod stats;
mod utf8;

#[cfg(feature = "llama")]
mod llama;

pub use cancel::CancelToken;
pub use mock::MockEngine;
pub use stats::Stats;
pub use utf8::Utf8Stream;

#[cfg(feature = "llama")]
pub use llama::{
    EngineConfig, LLAMA_CPP_BUILD, LlamaEngine, LoadInfo, ModelInfo, gpu_free_bytes, inspect,
};

use dolm_core::{LangPair, SecretText};
use dolm_models::PromptError;
pub use dolm_models::Term;

/// One translation job.
#[derive(Debug)]
pub struct Request<'a> {
    pub pair: LangPair,
    pub text: &'a SecretText,
    /// Text that comes before `text`, for the model to read and not
    /// translate. Only engines whose [`Engine::takes_context`] is true accept
    /// it.
    pub context: Option<&'a SecretText>,
    /// Glossary terms the translation should use. Only engines whose
    /// [`Engine::takes_terms`] is true accept them, and not together with
    /// `context`.
    pub terms: &'a [Term],
    /// Upper bound on generated tokens. The engine may stop earlier if the
    /// context is full.
    pub max_new_tokens: u32,
    pub cancel: CancelToken,
}

/// Why generation stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finish {
    /// The model ended its answer.
    Stop,
    /// The token limit or the context ran out first. The text is probably cut
    /// off.
    Length,
    /// The caller cancelled.
    Cancelled,
}

#[derive(Debug)]
pub struct Translation {
    pub text: SecretText,
    pub finish: Finish,
    pub stats: Stats,
}

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error(transparent)]
    Prompt(#[from] PromptError),
    #[error(
        "the input is {tokens} tokens long, and this model takes at most {limit}; \
         the document pipeline splits longer texts"
    )]
    TooLong { tokens: usize, limit: u32 },
    #[error("can't load the model: {0}")]
    Load(String),
    #[error("stop string {0:?} isn't a single token in this model's vocabulary")]
    StopToken(&'static str),
    #[error("control token {0:?} isn't a single token in this model's vocabulary")]
    ControlToken(&'static str),
    #[error("inference failed: {0}")]
    Inference(String),
}

pub trait Engine {
    /// A short human-readable name, for status lines.
    fn name(&self) -> &str;

    /// Translate one text. `sink` receives the output piece by piece while it
    /// is generated.
    fn translate(
        &mut self,
        request: &Request<'_>,
        sink: &mut dyn FnMut(&str),
    ) -> Result<Translation, EngineError>;

    /// How many tokens `text` takes on its own, without a prompt around it.
    /// The document pipeline packs sentences into chunks with this.
    fn count_tokens(&self, text: &str) -> usize;

    /// How many tokens the whole prompt for `request` takes, template and
    /// context included.
    fn prompt_tokens(&self, request: &Request<'_>) -> Result<usize, EngineError>;

    /// The most tokens one job can use, prompt and answer together.
    fn window(&self) -> u32;

    /// Whether requests may carry [`Request::context`].
    fn takes_context(&self) -> bool;

    /// Whether requests may carry [`Request::terms`].
    fn takes_terms(&self) -> bool;
}
