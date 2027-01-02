//! Everything dolm knows about a model before it loads a single weight.
//!
//! - [`manifest`]: `models.toml`, the list of models dolm will run, each pinned
//!   to a size and a SHA-256.
//! - [`verify`]: hashing a model file and leaving a stamp next to it, so the
//!   expensive check runs on import and not on every launch.
//! - [`prompt`]: the prompt format of each model family, built as a sequence
//!   of control tokens and plain text so user text can never turn into a
//!   control token.

pub mod manifest;
pub mod prompt;
pub mod verify;

pub use manifest::{Manifest, ManifestError, ModelEntry, Provenance};
pub use prompt::{Family, Part, Prompt, PromptError, Term};
pub use verify::{Stamp, VerifyError};
