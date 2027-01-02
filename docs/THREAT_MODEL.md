# Threat model

Phase 0 wrote the first draft of this file as a list of promises. Phase 4
turned each promise that can have a test into one, and added a drill for
every run-time check: a build that breaks the promise on purpose, which the
check has to catch. This file says what each test shows and, just as
plainly, what it doesn't.

## What dolm protects

**The text.** The source a person pastes or opens, and the translation of it.
Those are the assets. Everything else (model files, settings, the manifest) is
public or replaceable.

**The glossary** sits in between. It's a file the user owns and keeps where
they like, so it's theirs to protect at rest, but its terms can be as
confidential as the text: client names, product names, the words of a deal.
dolm treats them like the text while it has them. It reads the file and
never writes it, the terms stay out of `Debug` output, and warnings name an
entry by its line in the file, never by its terms. The app's settings keep
the file's path, not its contents. The window shows a flagged term next to
its flag, the way it shows the text, and keeps it in no webview storage.

## The promise

When dolm translates a text, that text and its translation:

1. never leave the machine over the network,
2. never land on disk in plaintext, unless the user saves them on purpose,
3. never appear in a log,
4. reach a model whose file was checked against a pinned hash first.

And while dolm has them:

5. the buffers that hold them get overwritten when they're freed,
6. a copy to the clipboard stays out of the clipboard history and the cloud,
   and goes away again (Windows),
7. the window stays out of screenshots and screen sharing (Windows).

## Who it's against

| Adversary | Example | In scope? |
| --- | --- | --- |
| A network observer or a remote service | A cloud translation API, telemetry, an update check | Yes. dolm makes no network connections at all. |
| Another local program talking to dolm | A browser tab hitting `localhost:11434` | Yes. dolm opens no port. |
| Someone who reads the disk later | A lost laptop, a backup, a forensic copy | Yes, for files dolm and its webview write. Not for the OS's own files, see below. |
| A tampered model file | A GGUF from an unknown upload, or a corrupted download | Yes, as far as the hash check reaches. |
| User text that tries to steer the model | A document containing `<end_of_turn>` and new instructions | Yes. Prompts are built from parts, so user text can't become a control token. |
| Someone watching from afar | A screen share, a screenshot tool, clipboard history synced to a phone | Partly. See promises 6 and 7. |
| Malware on the same machine, or an administrator | A keylogger, a debugger attached to dolm | No. Whoever controls the OS can read dolm's memory. |

## The checks, one promise at a time

Each section says how the promise is kept, what checks it, and where the
check stops.

### 1. No network

**How.** Nothing in dolm can open a socket, and three layers make sure of it.

- The dependency tree. `cargo deny check bans` (config in
  [`deny.toml`](../deny.toml)) refuses HTTP clients and servers, TLS stacks,
  socket and async I/O crates and DNS resolvers, on every desktop target. The
  app is the one place where some of them show up, because Tauri brings them:
  `tokio` without its `net` feature, which is banned separately, and on Linux
  `dbus` for the desktop bus. `deny.toml` lists each exception with the one
  crate allowed to bring it. Tauri's own HTTP client only exists on Android
  and iOS, which dolm doesn't build for.
- dolm's own code. Clippy refuses `std::net::TcpStream`, `TcpListener`,
  `UdpSocket` and `std::process::Command` ([`clippy.toml`](../clippy.toml)).
  cargo-deny can't see the standard library, and this covers it. Tests that
  start the binaries they check allow the lint, with a comment.
- llama.cpp. cargo-deny can't see C++ either. `llama-cpp-2` always builds
  llama.cpp's `common` library, and that includes a model downloader with an
  HTTP client. dolm calls none of it, so the linker leaves it out, and a test
  in the CLI and one in the app look for strings from that code in the
  binary.
- The webview. No Tauri plugins, one capability that allows listening for
  events and nothing else, and a CSP whose `connect-src` is Tauri's IPC.
  `app/src-tauri/tests/config.rs` checks all three as data, so loosening one
  fails a test.
- The webview runtime. WebView2 makes connections of its own, with nothing
  to do with dolm's page, and the first run of the leak suite on Windows
  found two. It looked for a proxy script on the local network (WPAD), and
  when the Windows user was signed in with a Microsoft account, it called
  `substrate.office.com` over HTTPS a few seconds after start. The second
  goes through WinINet, not Chromium's network stack, so WebView2's network
  log doesn't show it and Chromium's switches for background traffic don't
  stop it. The app now starts WebView2 with `--no-proxy-server` and with
  the features `msOneAuthWAM` and `msForceOneAuthWAM` off. It takes both:
  with either one still on, the call happens. `tests/config.rs` pins the
  arguments.

**What checks it at run time.**

- `dolm-leakcheck sockets` lists the TCP and UDP sockets of a process and all
  its children (the webview's processes among them), from `/proc` on Linux
  and the IP Helper tables on Windows.
- The CLI's leak test (`crates/dolm-cli/tests/leak.rs`) samples them every
  20 ms during a translation. On Linux it also runs the CLI under strace and
  fails on any `socket` call for an IPv4 or IPv6 socket.
- The app's leak suite (`app/e2e/leak.mjs`) starts the app on its own, waits
  for the model and lists its sockets: there must be none. Then it translates
  through WebDriver and samples the sockets during the job. The one thing
  allowed there is WebDriver's own: a listener on loopback and connections
  to it.
- CI runs both again in a network namespace that has only loopback, so
  anything that needs the network fails there.
- On Windows, the same runs go behind a firewall rule that blocks all
  outbound traffic for `dolm.exe` and `dolm-app.exe`.

**Drills.** A `cargo add ureq` fails the bans. A `TcpStream` in `dolm-core`
fails clippy. The `leak-drill` build sends a UDP packet to a documentation
address (192.0.2.1) during a job, and both socket checks catch it. CI runs
all of these.

**Where it stops.**

- Sampling can miss a socket that lives less than 20 ms. strace closes that
  gap for the CLI on Linux. Nothing closes it for the app or on Windows.
- Unix domain sockets and named pipes aren't listed. The app has several on
  Linux (the X server or Wayland, the desktop bus, WebKit's own processes).
  They stay on the machine, but a local program on the other end could read
  what goes through them. That's the compromised-OS case below.
- During the WebDriver run, a leak to the automation port itself would pass.
  The run without WebDriver has no such allowance.
- The firewall and the namespace prove that dolm works without a network.
  They don't prove it never tries: a blocked attempt fails quietly. The socket
  checks are the ones that see attempts.
- The llama.cpp check looks for three strings from the downloader. It shows
  that the downloader isn't linked in, not that no other C++ code in
  llama.cpp could open a socket. llama.cpp's inference code does no network
  I/O, but nothing here tests that.
- The OS and the webview runtime are outside dolm. WebView2 belongs to Edge
  and updates with it, and Windows itself talks to the network all the time.
  The socket check covers the webview processes that dolm starts, nothing
  more.
- The two feature names are Edge internals, found by switching features
  off until the connection went away. Microsoft doesn't document them, and
  any WebView2 update can rename them or add a new path. CI runs on Linux
  and can't notice. Only the leak suite on Windows can, so it has to run
  again after WebView2 updates, and an outbound firewall rule for
  `msedgewebview2.exe` is the way to be sure in between.

### 2. No plaintext on disk

**How.** The CLI writes nothing but the verification stamps (hashes, sizes,
times) and, when asked, the `--report` file, which holds positions and never
text. The app writes `settings.toml`, whose fields can't hold text (a test
lists every key), and the stamps. dolm doesn't use the webview's storage.

**What checks it.** Both leak suites put a random marker (`qz` and 14
letters) into the text they translate, and into a glossary entry, so the
terms go through the prompt, the check and the pinned retry with it. The model passes it through into the
translation, and the test checks that it did, so one search covers source
and translation. After the run, `dolm-leakcheck scan` reads every file under
the home and temp directories that changed since the run started, and looks
for the marker as UTF-8 and UTF-16LE, ignoring case. The glossary file was
written before that and gets an older timestamp, since it's the user's own
file and dolm only reads it. On Windows that covers
`%APPDATA%` and `%LOCALAPPDATA%`, and with it the WebView2 profile in
`%LOCALAPPDATA%\io.github.bitr00t.dolm\EBWebView`. Under WebDriver,
`msedgedriver` gives WebView2 a new profile in a temp folder instead, and
the scan covers that too. On Linux it covers `~/.config`, `~/.local/share`
and `~/.cache`, where WebKitGTK keeps its profile.

**Drills.** The `leak-drill` build writes the text to a temp file and, in the
app, puts it into the webview's `localStorage`. The scan finds both. The
second one is the real test of the webview. WebKitGTK keeps `localStorage`
in an SQLite file as UTF-16, and WebView2 wrote it to the log file of its
LevelDB database in plain bytes. The scan found it in both.

**Where it stops.**

- Only files under home and temp. A file dolm wrote somewhere else (it has
  no reason to) wouldn't be looked at. Windows Error Reporting can put crash
  reports under `C:\ProgramData`, which isn't covered.
- Only plain encodings. Compressed data hides the marker. A fresh
  `localStorage` write in WebView2 lands in LevelDB's log file, where the
  drill showed the scan can read it, but LevelDB later compacts the log
  into tables that can be compressed, and the scan can't see into those.
  So the check shows that dolm doesn't write to the webview's storage
  during the run. It doesn't show that the profile could never hold text in
  a form the scan can't read.
- On Windows, the run that translates checks a fresh WebView2 profile,
  because that's what `msedgedriver` hands out, not the app's own profile
  with its history. The run without WebDriver starts the app's own profile,
  but there's no text in it yet.
- Only files that are still there. A file written and deleted during the run
  is gone by the time of the scan, and its blocks may still be on the disk.
- Only files whose time changed. Something that sets the time back on
  purpose gets past it, but that's an adversary, not a bug.
- Swap and hibernation files aren't files dolm writes. See below.

### 3. No plaintext in logs

**How.** `SecretText` holds user text. Its `Debug` output is the length, and
it has no `Display`, no `Serialize` and no `Deref` to `str`. Getting at the
text takes `expose()`, which is easy to search for. llama.cpp's own log
output is off unless `--llama-logs` turns it on for debugging.

**What checks it.** A `trybuild` suite in `crates/dolm-core/tests/ui` has one
file per way of putting a `SecretText` into a log line: `format!("{}")`,
`println!` with an inline argument, `to_string()`, `write!`, a `tracing`
field with `%`, a `tracing` message, `serde_json::to_string` and `&str`
through deref. Each has to fail to compile, and the expected error sits
next to it. A passing file shows that `{:?}` prints the length. At run time,
both leak suites look for the marker in everything the process wrote to
standard output and standard error.

**Drill.** The `leak-drill` build prints the text to standard error, and the
log check catches it.

**Where it stops.** The compile-fail suite covers the type, not what code
does after `expose()`. There are 32 such call sites today, and past them the
text is an ordinary `str` that any `println!` could print. The pipeline has
to work on plain strings, so that can't go away. Review and the run-time
check are the backstop, and the run-time check only sees the paths the test
takes. `--llama-logs` isn't tested: it's a developer switch.

### 4. A verified model

**How.** `dolm models import` hashes a model file and checks size and SHA-256
against the manifest. It writes a stamp with the size and modification time.
Loading checks the stamp against the file, and a file that changed since the
import doesn't load until it's imported again. There's no way around that:
no flag, no setting, no "load anyway". The roadmap allowed a logged override
here, and dolm leaves it out. Someone who wants to try an unlisted model can
add it to the manifest, where the hash is written down. The app compiles the
manifest in. The CLI reads `models.toml` from a path it's given.

**What checks it.** The tests in `dolm-models` and the CLI: a flipped byte, a
wrong size, a changed file and a stamp for another pin each refuse to load.

**Where it stops.** Between the stamp check and llama.cpp reading the file,
something with write access to the file could swap it. And the load-time
check trusts size and time, not the hash, so a file rewritten with the same
size and its old time restored would load. Both need write access to the
user's files, which is the compromised-machine case. The hash says the file
is the one that was pinned, not that the pinned model is harmless. A model
file can't reach the network on its own, though: llama.cpp reads weights
and does no I/O on their behalf.

### 5. Memory gets overwritten

**How.** `SecretText` overwrites its buffer with zeros when it's dropped or
cleared. When it grows, it moves the text to a bigger buffer itself and
zeroes the old one, instead of letting `String` reallocate.

**What checks it.** `crates/dolm-core/tests/zeroize.rs` swaps in an allocator
that looks at every block as it's freed and counts blocks that still hold a
marker. A plain `String` leaves one behind, which shows the check works. A
`SecretText` leaves none, after a drop, after `clear()` and after growing. CI
runs it in a release build too, where the optimizer could drop the writes if
zeroize didn't stop it.

**Where it stops.** Most copies of the text aren't a `SecretText`. The
pipeline's segments, the masked text, the prompt, the tokens and the pieces
of the answer are plain strings and vectors. On the app's side the text also
sits in JavaScript strings, which the garbage collector frees when it likes
and nobody can zero, and in the JSON of each IPC message. llama.cpp keeps
the prompt and the answer in its KV cache, in RAM or VRAM, until the next
job overwrites it or the model unloads. So the zeroing shortens how long the
text stays in memory. It doesn't make memory clean. Whoever can read dolm's
memory while it runs can read the text anyway.

### 6. The clipboard

**How.** On Windows the app writes the clipboard itself. Along with the text
it sets the three formats Windows defines for this:
`ExcludeClipboardContentFromMonitorProcessing`, plus
`CanIncludeInClipboardHistory` and `CanUploadToCloudClipboard` set to 0. So
the copy shouldn't show up in the history (Win+V) or sync to other devices.
After a delay, 30 seconds unless the settings say otherwise, the app zeroes
the clipboard's copy and empties it, but only if the clipboard's sequence
number shows nothing else was copied since. Quitting the app does the same
early. On Linux and macOS the webview copies the text, without any of this.

**What checks it.** A test in `app/src-tauri/src/clipboard.rs` copies, checks
that the formats are there, and checks that the clear happens on time, that
it leaves someone else's copy alone and that quitting clears. It uses the
real clipboard, so it only runs when asked for (`--ignored`). Whether Win+V
really leaves the copy out gets checked by hand.

**Where it stops.** The formats are a request. A clipboard manager that
ignores them keeps the text. Anything that reads the clipboard during the
delay has it, and so does whatever the user pastes it into.

### 7. Screenshots and screen sharing

**How.** The window is created with content protection on, and a setting
turns it off for someone who needs a screenshot of the app. On Windows that's
`SetWindowDisplayAffinity`, and capture tools and screen sharing get an empty
or black window instead. macOS has a similar flag, which dolm doesn't test.
Linux has none.

**What checks it.** `tests/config.rs` checks that the window starts protected,
and the IPC tests that the setting defaults to off. Whether a screenshot
really comes out blank gets checked by hand.

**Where it stops.** A phone camera, a compromised OS, and anything that reads
the window's content without capturing the screen, such as accessibility
tools.

## What the leak suite proves, and what it doesn't

When the suite passes, it has shown this. For one translation of a short
text with a marker in it, on the path the test takes (paste, translate, the
settings dialog), the process and its children held no IPv4 or IPv6 socket
at the moments it looked, beyond WebDriver's own. Afterwards, no file under
home or temp that changed during the run held the marker in plain UTF-8 or
UTF-16. Neither did the process's output. And each of those checks, pointed
at a build that leaks on purpose, caught the leak.

It doesn't show that no text ever leaves. It looks at one run, not at every
input and every code path. It looks at sockets by sampling, at files by
name and encoding, and at output as text. It can't see memory, the swap file,
compressed storage, a file that came and went, or anything the OS does with
the text once it has it. The drills show that the checks can fail, not that
they'd catch every way of leaking. A leak that looks like none of the four
drills could get past.

So "the tests pass" means that the obvious ways out are closed, and that a
change which opens one fails the build. It doesn't mean the text is safe on
this machine. That still depends on the machine.

## Out of scope, named on purpose

- **A compromised operating system.** Malware or an admin can read process
  memory, the clipboard and the screen, and can watch the unix sockets and
  pipes between dolm and its webview.
- **A malicious webview runtime.** WebView2 and WebKitGTK run dolm's page,
  and they come with the OS. dolm trusts them the way it trusts the kernel.
  The CSP keeps dolm's page from reaching the network. It doesn't stop the
  runtime itself.
- **Swap and hibernation files.** The OS may write dolm's memory to disk. Full
  disk encryption (BitLocker on the reference machine) is the defence, and it's
  the user's to switch on.
- **GPU memory after dolm exits.** Drivers don't promise to clear VRAM between
  processes, and dolm doesn't clear llama.cpp's buffers. The next process
  that gets that memory could in principle read what's left.
- **The model's output quality.** A wrong translation isn't a confidentiality
  failure, but it can still hurt. Phase 1 measures it; it doesn't fit here.

## Where the checks run

| Check | CI (Linux) | Reference laptop (Windows) |
| --- | --- | --- |
| Dependency bans and the socket lint, with drills | yes | |
| Compile-fail suite | yes | with `cargo test` |
| Zeroizing, debug and release | yes | release, with `cargo test --release` |
| CLI leak test and its drills | mock engine, with strace | mock engine |
| App leak suite | mock engine | real model |
| App leak drills | mock engine | mock engine |
| Without a network | network namespace | outbound firewall rule, real model |
| Clipboard | | by hand, and the `--ignored` test |
| Screen capture | config test | by hand |

[`CHECKPOINT.md`](CHECKPOINT.md) has the results of the Windows runs for
Phase 4.
