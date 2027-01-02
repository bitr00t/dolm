//! Deliberate leaks, for the leak suite's own tests.
//!
//! The same idea as the CLI's drills: each check in `app/e2e/leak.e2e.ts`
//! gets a run against a build that leaks on purpose, and has to catch it.
//! This module only exists with the `leak-drill` feature, and a test checks
//! that a normal build doesn't contain it. `DOLM_LEAK_DRILL` picks the leak:
//!
//! - `disk` writes the source text to a file in the temp directory when the
//!   job ends,
//! - `log` prints it to standard error when the job ends,
//! - `socket` sends it to a documentation address (192.0.2.1, which goes
//!   nowhere) when the job starts and keeps the socket open until it ends.
//!
//! The fourth drill, `webview`, needs no code here: the test puts the text
//! into the page's local storage itself.

#![allow(clippy::disallowed_types)] // leaking is the point

pub struct Drill {
    kind: Option<String>,
    _socket: Option<std::net::UdpSocket>,
}

impl Drill {
    pub fn start(text: &str) -> Self {
        let kind = std::env::var("DOLM_LEAK_DRILL").ok();
        let socket = (kind.as_deref() == Some("socket")).then(|| {
            let socket = std::net::UdpSocket::bind("0.0.0.0:0").expect("the socket drill binds");
            // Whether the send gets anywhere doesn't matter; the socket is the leak.
            let _ = socket.send_to(text.as_bytes(), "192.0.2.1:9");
            socket
        });
        Self {
            kind,
            _socket: socket,
        }
    }

    pub fn finish(self, text: &str) {
        match self.kind.as_deref() {
            Some("disk") => {
                let path =
                    std::env::temp_dir().join(format!("dolm-drill-{}.txt", std::process::id()));
                std::fs::write(path, text).expect("the disk drill writes its file");
            }
            Some("log") => eprintln!("drill: {text}"),
            _ => {}
        }
    }
}
