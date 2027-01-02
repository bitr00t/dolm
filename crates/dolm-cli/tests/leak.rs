//! The leak suite for the command line: translate a text that carries a
//! random marker, then look for the marker everywhere it mustn't be.
//!
//! - On disk: every file under the home and temp directories that changed
//!   during the run, as UTF-8 and UTF-16LE. The `--report` file is among
//!   them, on purpose.
//! - In the log: standard error.
//! - On the network: the TCP and UDP sockets of the process, sampled every
//!   20 ms while it runs, and on Linux every `socket` call it makes, traced
//!   with strace when strace is installed.
//!
//! With the `leak-drill` feature the same checks run against a build that
//! leaks on purpose, once per kind of leak, and each has to catch it. Run
//! those with `cargo test -p dolm-cli --features leak-drill --test leak`.

#![allow(clippy::disallowed_types)] // the tests start the binary they check

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

use dolm_leakcheck::{Hit, Needles, Socket, descendants, scan, sockets};

/// A marker that no file on the machine contains yet: "qz" and 14 letters.
fn marker(salt: &str) -> String {
    let mut h = DefaultHasher::new();
    (SystemTime::now(), std::process::id(), salt).hash(&mut h);
    let mut n = h.finish();
    let mut m = String::from("qz");
    for _ in 0..14 {
        m.push(char::from(b'a' + (n % 26) as u8));
        n /= 26;
    }
    m
}

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn strace() -> Option<PathBuf> {
    if !cfg!(target_os = "linux") || std::env::var_os("DOLM_LEAK_NO_STRACE").is_some() {
        return None;
    }
    let ok = Command::new("strace")
        .arg("-V")
        .output()
        .is_ok_and(|o| o.status.success());
    ok.then(|| PathBuf::from("strace"))
}

struct Run {
    since: SystemTime,
    stdout: String,
    stderr: String,
    sockets: Vec<Socket>,
    /// The `socket` calls strace saw, if it ran.
    socket_calls: Option<Vec<String>>,
    dir: tempfile::TempDir,
}

fn run(marker: &str, drill: Option<&str>) -> Run {
    let dir = tempfile::tempdir().unwrap();
    // The glossary holds the marker too, so the terms take every path the
    // text takes. It's the user's own file: it was there before the run, so
    // it gets an older timestamp than the scan looks at.
    let glossary = dir.path().join("glossary.csv");
    std::fs::write(
        &glossary,
        format!("de,en\nMieter,tenant\nMietvertrag,lease\n{marker},{marker}\n"),
    )
    .unwrap();
    std::fs::File::options()
        .write(true)
        .open(&glossary)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(60))
        .unwrap();
    // Some file systems keep coarse timestamps; a little slack is cheap.
    let since = SystemTime::now() - Duration::from_secs(2);
    let trace = dir.path().join("strace.txt");
    let dolm = env!("CARGO_BIN_EXE_dolm");
    let args = [
        "translate",
        "--model",
        "mock",
        "--from",
        "en",
        "--to",
        "de",
        "--report",
    ];
    let mut cmd = match strace() {
        Some(strace) => {
            let mut c = Command::new(strace);
            c.args(["-f", "-qq", "-e", "trace=socket", "-o"])
                .arg(&trace)
                .arg(dolm);
            c
        }
        None => Command::new(dolm),
    };
    cmd.args(args)
        .arg(dir.path().join("report.json"))
        .arg("--glossary")
        .arg(&glossary)
        .arg("--pin-missed")
        .current_dir(workspace())
        .env_remove("DOLM_MANIFEST")
        .env_remove("DOLM_LEAK_DRILL")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(d) = drill {
        cmd.env("DOLM_LEAK_DRILL", d);
    }
    let mut child = cmd.spawn().unwrap();
    let text = format!(
        "The tenant may terminate the lease. Reference {marker} applies.\n\nKeep this to yourself.\n"
    );
    child
        .stdin
        .take()
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();

    // Sample the sockets until the process is gone. Reading the pipes on
    // other threads keeps it from blocking on a full one.
    let mut out = child.stdout.take().unwrap();
    let mut err = child.stderr.take().unwrap();
    let out = std::thread::spawn(move || std::io::read_to_string(&mut out).unwrap());
    let err = std::thread::spawn(move || std::io::read_to_string(&mut err).unwrap());
    let mut seen: Vec<Socket> = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(60);
    while child.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "dolm didn't finish");
        if let Ok(tree) = descendants(child.id())
            && let Ok(now) = sockets(&tree)
        {
            for s in now {
                if !seen.contains(&s) {
                    seen.push(s);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let status = child.wait().unwrap();
    let stdout = out.join().unwrap();
    let stderr = err.join().unwrap();
    assert!(status.success(), "dolm failed: {stderr}");

    let socket_calls = trace.exists().then(|| {
        std::fs::read_to_string(&trace)
            .unwrap()
            .lines()
            .filter(|l| l.contains("socket(AF_INET") || l.contains("socket(AF_INET6"))
            .map(str::to_owned)
            .collect()
    });
    Run {
        since,
        stdout,
        stderr,
        sockets: seen,
        socket_calls,
        dir,
    }
}

fn contains(haystack: &str, marker: &str) -> bool {
    haystack.to_ascii_lowercase().contains(marker)
}

fn disk_hits(run: &Run, marker: &str) -> Vec<Hit> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .expect("a home directory");
    let roots = [home, std::env::temp_dir()];
    // The trace records socket calls, not text, but it isn't dolm's file.
    let skip = [run.dir.path().join("strace.txt")];
    scan(&roots, run.since, &Needles::new(&[marker]), &skip).hits
}

#[test]
fn the_cli_leaves_no_text_behind() {
    let m = marker("clean");
    let r = run(&m, None);
    // It did translate: the mock engine writes the words back in capitals.
    assert!(contains(&r.stdout, &m), "no translation on stdout");

    assert_eq!(disk_hits(&r, &m), vec![], "the text is on disk");
    assert!(
        !contains(&r.stderr, &m),
        "the text is in the log:\n{}",
        r.stderr
    );
    assert_eq!(r.sockets, vec![], "dolm held network sockets");
    if let Some(calls) = &r.socket_calls {
        assert_eq!(calls, &Vec::<String>::new(), "dolm opened network sockets");
    }
    // The report was written, and it's among the files the scan read. The
    // first paragraph missed its terms and ran again with them pinned.
    let report = std::fs::read_to_string(r.dir.path().join("report.json")).unwrap();
    assert!(report.contains("\"pinned\": 1"), "{report}");
}

#[cfg(not(feature = "leak-drill"))]
#[test]
fn a_normal_build_has_no_drills_in_it() {
    let binary = std::fs::read(env!("CARGO_BIN_EXE_dolm")).unwrap();
    let needle = b"DOLM_LEAK_DRILL";
    assert!(
        !binary.windows(needle.len()).any(|w| w == needle),
        "the drill code is in a normal build"
    );
}

/// llama-cpp-2 always builds llama.cpp's `common` library, and that has a
/// model downloader in it, with an HTTP client. dolm calls none of it, so
/// the linker leaves it out. These strings come from that code; if one shows
/// up in the binary, the downloader came along.
#[cfg(feature = "llama")]
#[test]
fn llama_cpp_s_downloader_isnt_linked_in() {
    let binary = std::fs::read(env!("CARGO_BIN_EXE_dolm")).unwrap();
    for needle in [&b"registry-1.docker.io"[..], b"HF_HUB_CACHE", b"HF_TOKEN"] {
        assert!(
            !binary.windows(needle.len()).any(|w| w == needle),
            "{} is in the binary",
            String::from_utf8_lossy(needle)
        );
    }
}

#[cfg(feature = "leak-drill")]
mod drills {
    use super::*;

    #[test]
    fn a_text_written_to_disk_is_found() {
        let m = marker("disk");
        let r = run(&m, Some("disk"));
        let hits = disk_hits(&r, &m);
        assert!(!hits.is_empty(), "the disk drill went unnoticed");
        assert!(
            hits.iter()
                .all(|h| h.path.to_string_lossy().contains("dolm-drill-"))
        );
        for h in hits {
            let _ = std::fs::remove_file(h.path);
        }
    }

    #[test]
    fn a_text_in_the_log_is_found() {
        let m = marker("log");
        let r = run(&m, Some("log"));
        assert!(contains(&r.stderr, &m), "the log drill went unnoticed");
    }

    #[test]
    fn a_network_socket_is_found() {
        let m = marker("socket");
        let r = run(&m, Some("socket"));
        assert!(
            r.sockets
                .iter()
                .any(|s| s.proto == dolm_leakcheck::Proto::Udp),
            "the socket sampler missed the drill: {:?}",
            r.sockets
        );
        if let Some(calls) = &r.socket_calls {
            assert!(!calls.is_empty(), "strace missed the drill");
        }
    }
}
