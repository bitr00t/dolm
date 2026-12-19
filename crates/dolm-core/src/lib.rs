//! Shared types for dolm.
//!
//! Two things live here because every other crate needs them: the languages
//! the app translates between, and [`SecretText`], the wrapper that every piece
//! of user text travels in. `SecretText` arrives in the first phase on purpose.
//! If it showed up later, the code written before it would already be used to
//! printing text, and that habit is exactly what Phase 4 has to rule out.

mod lang;
mod secret;

pub use lang::{Lang, LangPair, ParseLangError, SameLanguageError};
pub use secret::SecretText;
