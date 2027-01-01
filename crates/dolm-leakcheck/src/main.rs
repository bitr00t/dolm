//! `dolm-leakcheck`: the leak suite's checks as a command, for the test
//! harnesses in `crates/dolm-cli/tests` and `app/e2e`.
//!
//! It prints its findings as JSON on standard output and exits with 0 when
//! it found nothing, 1 when it found something and 2 when it couldn't look.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use dolm_leakcheck::{Needles, descendants, find_processes, scan, sockets, unexpected};

#[derive(Parser)]
#[command(name = "dolm-leakcheck", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Look for markers in every file modified since a point in time.
    Scan {
        /// The point in time, in milliseconds since the Unix epoch.
        #[arg(long)]
        since_ms: u64,
        /// A marker to look for, as UTF-8 and UTF-16LE, ignoring ASCII case.
        #[arg(long = "marker", required = true)]
        markers: Vec<String>,
        /// Leave out everything under this path.
        #[arg(long)]
        skip: Vec<PathBuf>,
        /// Add the home directory and the temp directory to the roots.
        #[arg(long)]
        home_and_temp: bool,
        /// Directories to search.
        roots: Vec<PathBuf>,
    },
    /// List the TCP and UDP sockets of a process and its children.
    Sockets {
        /// The process, by id.
        #[arg(long, conflicts_with = "exe")]
        pid: Option<u32>,
        /// The process, by executable name (every match, with its children).
        #[arg(long)]
        exe: Option<String>,
        /// Let a loopback listener and its connections through, as WebDriver
        /// needs them to reach a webview.
        #[arg(long)]
        allow_automation: bool,
    },
}

fn main() -> ExitCode {
    match run(Cli::parse().command) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("dolm-leakcheck: {e:#}");
            ExitCode::from(2)
        }
    }
}

/// Ok(true) when nothing turned up.
fn run(command: Command) -> Result<bool> {
    match command {
        Command::Scan {
            since_ms,
            markers,
            skip,
            home_and_temp,
            mut roots,
        } => {
            if home_and_temp {
                let home = std::env::var_os("HOME")
                    .or_else(|| std::env::var_os("USERPROFILE"))
                    .context("no HOME or USERPROFILE")?;
                roots.push(PathBuf::from(home));
                roots.push(std::env::temp_dir());
            }
            if roots.is_empty() {
                bail!("nothing to scan: give roots or --home-and-temp");
            }
            // The temp directory usually sits inside the home directory on
            // Windows. Read it once.
            let all = roots.clone();
            roots.retain(|r| !all.iter().any(|o| o != r && r.starts_with(o)));
            roots.dedup();
            let since = SystemTime::UNIX_EPOCH + Duration::from_millis(since_ms);
            let report = scan(&roots, since, &Needles::new(&markers), &skip);
            println!("{}", serde_json::to_string_pretty(&report)?);
            Ok(report.hits.is_empty())
        }
        Command::Sockets {
            pid,
            exe,
            allow_automation,
        } => {
            let roots = match (pid, exe) {
                (Some(pid), _) => vec![pid],
                (None, Some(name)) => find_processes(&name)?.into_iter().map(|p| p.pid).collect(),
                (None, None) => bail!("give --pid or --exe"),
            };
            if roots.is_empty() {
                bail!("no such process");
            }
            let mut tree = Vec::new();
            for root in roots {
                tree.extend(descendants(root)?);
            }
            let all = sockets(&tree)?;
            let bad = unexpected(&all, allow_automation);
            let report = serde_json::json!({
                "processes": tree.iter().map(|p| format!("{} {}", p.pid, p.name)).collect::<Vec<_>>(),
                "sockets": all,
                "unexpected": bad,
            });
            println!("{}", serde_json::to_string_pretty(&report)?);
            Ok(bad.is_empty())
        }
    }
}
