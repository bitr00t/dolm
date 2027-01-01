//! The checks behind the leak suite, as a library and as the
//! `dolm-leakcheck` command the test harnesses call.
//!
//! Two questions, each answered from the outside, without trusting dolm:
//!
//! - [`scan`]: does any file written since a point in time contain a
//!   marker? It reads every regular file under the given roots whose
//!   modification time is at or after that point and looks for each marker
//!   as UTF-8 and as UTF-16LE, ignoring ASCII case.
//! - [`sockets`]: which TCP and UDP sockets do a process and its children
//!   hold right now?
//!
//! Neither check proves a negative on its own. `docs/THREAT_MODEL.md` says
//! what each one covers and what it misses.

pub mod scan;
pub mod sockets;

pub use scan::{Encoding, Hit, Needles, ScanReport, scan};
pub use sockets::{Proto, Socket, descendants, find_processes, sockets, unexpected};
