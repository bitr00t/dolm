# End-to-end tests

Two specs drive the built app through WebDriver. `tauri-driver` starts the
app and passes the commands on to the platform's own driver: WebKitWebDriver
on Linux, msedgedriver on Windows. macOS has no WebDriver for its webview,
so these don't run there.

- `smoke.e2e.ts` runs on the mock engine: paste, translate, cancel with the
  button and with Escape, swap. CI runs it on every push.
- `latency.e2e.ts` runs on a real model. It translates a document of about
  20 pages and measures how quickly the window answers key presses while
  the job runs. It writes the numbers to `e2e/results/`, which git ignores.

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

On Linux, install `webkit2gtk-driver`, and `xvfb` if there's no display.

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
