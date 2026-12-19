//! Everything dolm knows about a model before it loads a single weight.
//!
//! - [`manifest`]: `models.toml`, the list of models dolm will run, each pinned
//!   to a size and a SHA-256.
//! - [`prompt`]: the prompt format of each model family, built as a sequence
//!   of control tokens and plain text so user text can never turn into a
//!   control token.

pub mod manifest;
pub mod prompt;

pub use manifest::{Manifest, ManifestError, ModelEntry, Provenance};
pub use prompt::{Family, Part, Prompt, PromptError};
