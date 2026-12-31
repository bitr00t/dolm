//! Long texts: segmentation, placeholders, the token budget and reassembly.
//!
//! This crate grows over Phase 2. It starts with the placeholders that keep
//! URLs, e-mail addresses, IBANs, code and control-token strings away from
//! the model.

pub mod mask;
