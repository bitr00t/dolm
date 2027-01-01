//! Deliberate leaks, for the leak suite's own tests.
//!
//! A check that never fails proves nothing, so each one gets a companion
//! test that leaks on purpose and expects the check to catch it. This
//! module does the leaking. It only exists in builds with the `leak-drill`
//! feature, and the leak tests check that a normal build doesn't contain
//! it. `DOLM_LEAK_DRILL` picks the leak:
//!
//! - `disk` writes the translation to a file in the temp directory,
//! - `log` prints it to standard error,
//! - `socket` sends it to a documentation address (192.0.2.1, which goes
//!   nowhere) and keeps the socket open for two seconds, so a check that
//!   looks while the process runs can see it.

#![allow(clippy::disallowed_types)] // leaking is the point

use std::time::Duration;

pub fn leak(translation: &str) {
    match std::env::var("DOLM_LEAK_DRILL").as_deref() {
        Ok("disk") => {
            let path = std::env::temp_dir().join(format!("dolm-drill-{}.txt", std::process::id()));
            std::fs::write(path, translation).expect("the disk drill writes its file");
        }
        Ok("log") => eprintln!("drill: {translation}"),
        Ok("socket") => {
            let socket = std::net::UdpSocket::bind("0.0.0.0:0").expect("the socket drill binds");
            // Whether the send gets anywhere doesn't matter; the socket is the leak.
            let _ = socket.send_to(translation.as_bytes(), "192.0.2.1:9");
            std::thread::sleep(Duration::from_secs(2));
        }
        _ => {}
    }
}
