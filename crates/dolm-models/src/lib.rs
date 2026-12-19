//! Everything dolm knows about a model before it loads a single weight.
//!
//! - [`prompt`]: the prompt format of each model family, built as a sequence
//!   of control tokens and plain text so user text can never turn into a
//!   control token.

pub mod prompt;

pub use prompt::{Family, Part, Prompt, PromptError};
