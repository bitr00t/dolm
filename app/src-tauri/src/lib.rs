//! The dolm desktop app.
//!
//! The model lives on one worker thread ([`worker`]), which loads the
//! models the [`catalog`] knows and runs translation jobs one at a time.
//! The window around it comes later.

pub mod catalog;
pub mod worker;
