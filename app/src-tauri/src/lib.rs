//! The dolm desktop app.
//!
//! The model lives on one worker thread ([`worker`]), which loads the
//! models the [`catalog`] knows and runs translation jobs one at a time.
//! [`state`] ties it together with the [`settings`] and language
//! detection ([`detect`]), so the window's commands can stay thin. The
//! settings file holds choices and paths, never text.

pub mod catalog;
pub mod detect;
pub mod settings;
pub mod state;
pub mod worker;
