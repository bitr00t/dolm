# dolm

A desktop translator for confidential text, German to English and back, that
runs a language model on your own machine and nowhere else.

> **This is a learning project.** Nobody has audited it, and it can't protect
> text from a machine that's already compromised. Its confidentiality checks
> show that the obvious ways out are closed, not that the text is safe.
> [`docs/THREAT_MODEL.md`](docs/THREAT_MODEL.md) says where they stop; read it
> before you rely on dolm for anything.

## Status

| Phase | Contents                                                                   | State       |
| ----- | -------------------------------------------------------------------------- | ----------- |
| 0     | Workspace, verified model loading, prompt formats, llama.cpp in-process, CLI | done        |
| 1     | Evaluation lab and the model decision                                      | done        |
| 2     | Long texts: segmentation, placeholders, token budget                       | done        |
| 3     | The desktop app (Tauri 2, Svelte 5)                                        | done        |
| 4     | Confidentiality as a tested property                                       | done        |
| 5     | Terminology and consistency                                                | in progress |
| 6     | Documents and the encrypted history                                        |             |
| 7     | Packaging and the writeup                                                  |             |

[`docs/ROADMAP.md`](docs/ROADMAP.md) has the plan,
[`docs/CHECKPOINT.md`](docs/CHECKPOINT.md) what each phase delivered, and
[`docs/DESIGN_DECISIONS.md`](docs/DESIGN_DECISIONS.md) why it looks the way it
does.

## How it works

The model runs inside the dolm process through llama.cpp. There's no local
server, no open port and no second process, so there's nothing on the machine
another program could talk to. dolm never downloads anything either: you fetch
or build the model files yourself, and `dolm models import` checks each one
against a size and SHA-256 pinned in [`models.toml`](models.toml) before it'll
load.

Three model families are wired up:

- **TranslateGemma** (Google, 4B and 12B). Google publishes no GGUF files, so
  you convert the official weights yourself; [`lab/convert`](lab/convert)
  walks through it.
- **Hy-MT2** (Tencent, 7B). Tencent publishes GGUF files, and the manifest pins
  their hashes.
- **Gemma 3** (Google, 4B), the general model TranslateGemma 4B was tuned from.
  It's only there as the control in the evaluation.

## Which model

Hy-MT2 7B at Q4_K_M is the default. Phase 1 measured seven builds on 640 test
segments on the reference laptop, and nothing beat it on quality by more than
the noise. It scored the best COMET means in both directions, ran at 48.7
tokens per second and peaked at 4.85 GiB of VRAM. TranslateGemma 4B at Q4_K_M
is the fastest build, at 75 tokens per second in 3.13 GiB, but scores lower.
TranslateGemma 12B ties with Hy-MT2 on quality at a sixth of its speed, so
there's no separate quality mode.

| Model | COMET en-de | COMET de-en | tok/s | Peak VRAM |
| --- | ---: | ---: | ---: | ---: |
| Hy-MT2 7B Q4_K_M | 0.831 | 0.899 | 48.7 | 4.85 GiB |
| Hy-MT2 7B Q6_K | 0.832 | 0.898 | 36.8 | 6.37 GiB |
| TranslateGemma 12B Q4_K_M | 0.826 | 0.892 | 7.3 | 6.21 GiB |
| TranslateGemma 12B Q3_K_M | 0.818 | 0.892 | 13.3 | 6.34 GiB |
| TranslateGemma 4B Q8_0 | 0.811 | 0.889 | 56.7 | 4.65 GiB |
| TranslateGemma 4B Q4_K_M | 0.811 | 0.887 | 75.0 | 3.13 GiB |
| Gemma 3 4B Q8_0 (control) | 0.794 | 0.890 | 56.4 | 4.65 GiB |

The full table with chrF++, the in-house sets and the intervals is in
[`docs/CHECKPOINT.md`](docs/CHECKPOINT.md), and the reasoning in
[`docs/DESIGN_DECISIONS.md`](docs/DESIGN_DECISIONS.md).

## Building

You need Rust 1.88 or newer, CMake, a C++ compiler and LLVM (for libclang).
For the GPU you also need the CUDA toolkit.

```powershell
# CPU only
cargo build --release -p dolm-cli

# NVIDIA GPU
cargo build --release -p dolm-cli --features cuda
```

The first build compiles llama.cpp and takes a while. With CUDA it took more
than half an hour on the reference laptop, and Cargo shows no progress during
that step. Later builds reuse the result until the `llama-cpp-2` version changes.
`.cargo/config.toml` limits the CUDA kernels to compute capability 7.5, the
reference GPU. Set `CMAKE_CUDA_ARCHITECTURES` yourself for a different card.

On Windows, CMake can pick a Visual Studio generator you don't have. On the
reference machine it chose Visual Studio 18 2026 next to an installed Build
Tools 2022, and the build stopped with `could not find any instance of Visual
Studio`. Name the generator yourself and clear CMake's cache, which remembers
the old choice:

```powershell
[Environment]::SetEnvironmentVariable("CMAKE_GENERATOR", "Visual Studio 17 2022", "User")
$env:CMAKE_GENERATOR = "Visual Studio 17 2022"
cargo clean -p llama-cpp-sys-2
```

## Using it

```powershell
# Which models does the manifest know, and which are ready?
dolm models list

# Check a model file in models/ against the manifest. Run once per file.
dolm models import hy-mt2-7b-q4_k_m

# Translate. Text comes from standard input or --input, the result goes to
# standard output, and --stats prints timings to standard error.
"The tenant may terminate the lease." | dolm translate -m hy-mt2-7b-q4_k_m --from en --to de --stats

# A whole document. A .md file is read as Markdown, anything else as plain
# text; --format overrides that. Warnings about the result go to standard
# error with line numbers, and --report writes them to a JSON file.
dolm translate -m hy-mt2-7b-q4_k_m --from de --to en -i vertrag.md > contract.md
```

Long texts go through a pipeline. It cuts the text into paragraphs (or, in
Markdown, headings, list items and table cells), packs whole sentences into
chunks that fit the model, and swaps URLs, e-mail addresses, IBANs, code and
strings that spell a model's control tokens for placeholders while the model
works. Markup, code blocks and blank lines never reach the model. After each
chunk it checks that every placeholder came back, that the numbers match and
that nothing got much shorter, and it warns about anything that didn't.
`--sentences`, `--chunk-tokens` and `--context-tokens` change how it chunks;
`dolm translate --help` lists them. The defaults, whole paragraphs up to 512
tokens and no context, came out of the Phase 2 lab, and
[`docs/CHECKPOINT.md`](docs/CHECKPOINT.md) has its numbers.
A 20-page Markdown document took 15 minutes on the reference laptop.

In Markdown output, a line the model starts with something that reads as a
list or a heading, such as "14. Januar", gets a backslash (`14\.`) so the
paragraph stays a paragraph. Rendered Markdown doesn't show it.

`--glossary` takes a CSV or TBX file of house terms. Hy-MT2 gets the terms
each chunk uses in its prompt, every model's translation gets checked for
them, and `--pin-missed` translates a paragraph that missed one again with
the term pinned. [`docs/GLOSSARY.md`](docs/GLOSSARY.md) has the file format,
the matching rules and what they miss.

`--model mock` swaps in a fake engine that needs no model file, which is handy
for trying the command line out.

`dolm bench` translates a whole test set and records every output with its
timings, for the evaluation in [`lab/`](lab). That's where the model comparison
lives.

## The desktop app

The window lives in [`app/`](app): a Tauri 2 shell in `app/src-tauri` and a
Svelte 5 UI in `app/ui`. It runs the same engine and pipeline as the CLI,
with the model on a worker thread of its own. Paste or drop a `.txt` or
`.md` file on the left, and the translation streams in on the right,
paragraph by paragraph. The app detects whether the source is German or
English and turns the direction to match until you pick one yourself.
The window stays quick while a job runs: during a 20-page document on the
reference laptop, every key press reached the screen within 7 ms.

On top of the CLI's requirements it needs Rust 1.92 or newer and Node.js
22.22 or newer (24 LTS is fine). On Windows the WebView2 runtime comes with
Windows 11. On Linux, Tauri needs `libwebkit2gtk-4.1-dev` and a few more
libraries; the [CI workflow](.github/workflows/ci.yml) lists them.

```powershell
cd app
npm ci

# Build and start it. --features cuda for the GPU, as with the CLI.
npx tauri build --no-bundle --features cuda
..\target\release\dolm-app.exe

# Or run it against the Vite dev server, which reloads the UI on save.
npx tauri dev --features cuda
```

The Rust side embeds the built UI. `cargo build`, `clippy` or `test` over
the whole workspace therefore needs `npm run build` in `app/` once first,
or the app crate won't compile.

The app keeps a small `settings.toml` in its config directory
(`%APPDATA%\io.github.bitr00t.dolm` on Windows). It holds the model, the
models directory, GPU layers, the context size, the default direction, the
theme, the glossary file and the two privacy settings below, and never any
text. Models live in `models` in the app's data directory unless the
settings dialog names another one, such as the `models` folder the CLI
uses. The dialog can also check a model file the way `dolm models import`
does. The app switches models only when you press
Load, and it never keeps two in memory.

With a glossary set, the list under the translation names each missed term,
a click on a flag selects that paragraph's translation, and "Pin terms and
retry" translates just that paragraph again with the missed terms pinned.
The app reads the glossary file for every job and never writes to it.

On Windows, Copy keeps the translation out of the clipboard history (Win+V)
and the cloud clipboard, and clears the clipboard again after 30 seconds if
the translation is still on it. The window also stays out of screenshots
and screen sharing. The settings dialog changes the delay and can allow
capture, for a screenshot of the app. On Linux and macOS the copy is an
ordinary one.

| Keys | Does |
| --- | --- |
| Ctrl+Enter | translate |
| Esc | cancel |
| Ctrl+Shift+S | swap the direction |
| Ctrl+Shift+C | copy the translation |
| Ctrl+Shift+Backspace | clear both panes |

`npm test` runs the UI's component tests and `npm run check` the type check.
[`app/e2e/README.md`](app/e2e/README.md) explains the end-to-end tests, the
latency measurement and the leak suite.

## What's checked

Each promise in the [threat model](docs/THREAT_MODEL.md) has a test, and
each run-time check has a drill: a build that leaks on purpose, which the
check has to catch.

- `cargo deny check bans sources` keeps HTTP, TLS, socket and DNS crates out
  of the dependency tree, and Clippy keeps `std::net` and
  `std::process::Command` out of dolm's own code.
- A compile-fail suite shows that user text can't be formatted, serialized
  or borrowed as `&str` into a log line.
- The leak suites translate a text with a random marker in it, then look for
  the marker in every file that changed under home and temp, in the
  process's output, and in its sockets during the job. CI runs them on the
  mock engine, once more without any network, and once per drill.
- Freed text buffers get checked for leftovers, in debug and release builds.
- On Windows, the app starts WebView2 with two of Edge's sign-in features and
  its proxy lookup switched off. With a Microsoft account signed in to
  Windows, WebView2 otherwise calls a Microsoft 365 service at start. The
  leak suite found that on its first run there, and it has to run again
  after WebView2 updates, since the feature names aren't documented.

```powershell
cargo test -p dolm-cli --no-default-features --test leak
cargo test -p dolm-cli --no-default-features --features leak-drill --test leak
```

## Licence

The code is MIT. The models aren't part of this repository and come with their
own terms: the Gemma Terms of Use for TranslateGemma and Gemma 3, and Apache
2.0 for Hy-MT2. The public test sets aren't in the repository either;
[`lab/testsets/testsets.json`](lab/testsets/testsets.json) says where each one
comes from and under which licence.
