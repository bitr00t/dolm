# End-to-end tests

Three specs drive the built app through WebDriver. `tauri-driver` starts the
app and passes the commands on to the platform's own driver: WebKitWebDriver
on Linux, msedgedriver on Windows. macOS has no WebDriver for its webview,
so these don't run there.

- `smoke.e2e.ts` runs on the mock engine: paste, translate, cancel with the
  button and with Escape, swap. CI runs it on every push.
- `latency.e2e.ts` runs on a real model. It translates a document of about
  20 pages and measures how quickly the window answers key presses while
  the job runs. It writes the numbers to `e2e/results/`, which git ignores.
- `leak.e2e.ts` is the app's part of the leak suite. It doesn't run on its
  own: `npm run leak` starts it and does the checks around it.

Every run gets a fresh settings directory in the temp folder, so your own
settings stay as they are.

## Setup

```powershell
cargo install tauri-driver --version 2.2.0 --locked
```

On Windows you also need msedgedriver in the same major version as the
WebView2 runtime. This prints the runtime version:

```powershell
(Get-ItemProperty "HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}").pv
```

Download the matching driver from
<https://developer.microsoft.com/en-us/microsoft-edge/tools/webdriver/>,
unpack it, and point `NATIVE_DRIVER` at `msedgedriver.exe` (or put it on
your `PATH`).

On Linux, install `webkitgtk-webdriver` (called `webkit2gtk-driver` before
Ubuntu 25.10), and `xvfb` if there's no display. The CLI's leak test also
uses `strace` when it's there.

## The smoke test

The specs run the debug build. The mock engine is all the smoke test needs,
so the build can leave llama.cpp out:

```powershell
cd app
npx tauri build --debug --no-bundle -- --no-default-features
npm run e2e
```

On a Linux machine without a display, use `xvfb-run -a npm run e2e`.

## The latency measurement

This one needs a release build with the real engine, since a debug build
says little about speed, and a model that `dolm models import` has checked.
The release build reuses the llama.cpp the CLI's release build compiled, as
long as the features match:

```powershell
cd app
npx tauri build --no-bundle --features cuda
$env:DOLM_APP = "C:\Projekte\dolm\target\release\dolm-app.exe"
$env:DOLM_E2E_MODEL = "hy-mt2-7b-q4_k_m"
$env:DOLM_MODELS_DIR = "C:\Projekte\dolm\models"
$env:DOLM_E2E_DOC = "C:\Projekte\dolm\lab\data\long-en.md"
npm run e2e
```

`DOLM_E2E_DOC` defaults to `lab/data/long-en.md`, the document
`phase2.py long` writes. `DOLM_E2E_MODEL=mock` runs the same spec on the
mock engine, which checks the spec without a GPU.

The spec presses an arrow key 200 times into the translation pane, once
with the model idle and once while the document is being translated. For
each key it takes the time from the event's timestamp to the next frame
after the handler ran. A 50 ms timer measures how late the page's event
loop runs. Both come out as median, 95th percentile and maximum. The time
between WebDriver and the event isn't in there, because it's not the app's.

The run on the reference laptop for Phase 3 is in
[`lab/results/phase3-latency.json`](../../lab/results/phase3-latency.json),
and [`docs/CHECKPOINT.md`](../../docs/CHECKPOINT.md) explains it.

## The leak suite

`npm run leak` runs [`leak.mjs`](leak.mjs), which checks that a translation
leaves nothing behind. It makes a random marker, starts the app on its own
and lists its sockets, then translates 30 paragraphs with the marker in them
through WebDriver while it samples the sockets again. Once the app has gone,
it looks for the marker in the output of the run and in every file under
the home and temp directories that changed meanwhile.
[`docs/THREAT_MODEL.md`](../../docs/THREAT_MODEL.md) explains what that
proves and what it doesn't.

The settings it starts the app with name a glossary that holds the marker
as a term, with "pin missed terms" on, so the terms take the same paths as
the text. The glossary is written before the run starts and dated a minute
back, because it's the user's file and dolm only reads it. The spec checks
that the translation has the glossary's "Mieter" for "tenant", so a
glossary that silently didn't load would fail the run.

It needs the app and the checker built:

```powershell
cd app
npx tauri build --debug --no-bundle -- --no-default-features
cargo build -p dolm-leakcheck
npm run leak
```

On a real model, as for the latency measurement, with a release build:

```powershell
npx tauri build --no-bundle --features cuda
$env:DOLM_APP = "C:\Projekte\dolm\target\release\dolm-app.exe"
$env:DOLM_E2E_MODEL = "hy-mt2-7b-q4_k_m"
$env:DOLM_MODELS_DIR = "C:\Projekte\dolm\models"
npm run leak
```

`DOLM_LEAKCHECK` names the checker if it isn't in `target/debug`. The scan
walks the whole home directory, so on a full one it takes a minute or two.

### Drills

A build with the `leak-drill` feature leaks on purpose, and `--expect` says
which leak to expect. The run passes only if that check catches it and the
others stay clean:

```powershell
npx tauri build --debug --no-bundle --features leak-drill -- --no-default-features
npm run leak -- --expect disk     # a file in the temp directory
npm run leak -- --expect log      # the text on standard error
npm run leak -- --expect socket   # a UDP packet to 192.0.2.1 during the job
npm run leak -- --expect webview  # the text in the page's localStorage
```

Two things to know about them:

- The suite passes the test run's output on with the marker blanked out as
  `<marker>`, and checks the real output itself. Otherwise a log of the run
  under home or temp would hold the log drill's marker, and the disk check
  would find it there too. CI needs that: the runner keeps the log of every
  step in files under home.
- The webview drill leaves one `localStorage` entry with a marker and some
  sample text in it. The app never reads it. On Linux it lands in the
  app's real profile: delete `~/.local/share/io.github.bitr00t.dolm/localstorage`
  to get rid of it, and leave the rest of that directory alone, since the
  models live there by default. On Windows, `msedgedriver` gives WebView2 a
  new profile in a temp folder for each session, so the entry ends up under
  `%TEMP%\scoped_dir...\EBWebView`. Delete any `scoped_dir` folder that's
  still there after the run.

The drill files in the temp directory get deleted after the run.
