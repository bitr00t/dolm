# dolm: Roadmap

> `dolm`, from *Dolmetscher*.

## Thesis

`dolm` is a desktop application that translates confidential text between German
and English with a language model that runs entirely on the local machine.

"Local" is easy to claim and hard to check. Most local-LLM tools still open a
loopback HTTP server, write a request log, keep a WebView cache, or phone home for
updates, and nobody notices because nothing breaks. The engineering thesis of this
project is that **confidentiality should be a tested property of the build, not a
sentence in the README**. By Phase 4 it must be impossible for a release build to
open a network socket, write source or target text to disk in plaintext, or print
it to a log, and each of those must be shown by a test that fails when someone
introduces the leak.

The second thesis is about quality: **the model choice is a measurement, not a
preference**. Phase 1 produces a table of models, quantizations and directions
scored on public test sets, and every later change that touches prompting,
segmentation or terminology reports against it.

## Target machine

The reference machine for every number in this repository:

- Intel Core i9-10885H, 8 cores, 16 threads
- 32 GB RAM
- NVIDIA Quadro RTX 4000 with Max-Q Design: Turing (TU104), 8 GB GDDR6,
  compute capability 7.5, tensor cores for FP16 and INT8, no native BF16
- Windows 11, PowerShell 7

8 GB of VRAM is the binding constraint. It decides the model sizes, the
quantizations, the context budget, and whether some layers have to move to the
CPU.

## Ground rules

- Language: Rust for everything that ships. TypeScript with Svelte 5 for the UI
  inside Tauri 2. Python only in `lab/`, for evaluation, never at runtime.
- Inference runs **in-process** through llama.cpp (`llama-cpp-2` crate, CUDA
  backend). No Ollama, no `llama-server`, no loopback port. If the in-process
  build turns out to be unworkable on the target machine, the fallback is a
  `llama-server` sidecar bound to 127.0.0.1 with a per-launch API key, and that
  reversal gets its own entry in `DESIGN_DECISIONS.md`.
- The line: anything that is *the object of study* is built here. Prompt
  formats, segmentation, placeholder protection, token budgeting, glossary
  enforcement, the leak tests, the vault format and the evaluation harness are
  written from scratch. Tokenization, sampling kernels, GPU code, AEAD, KDF,
  Unicode segmentation tables and DOCX parsing come from crates.
- Every dependency gets a one-line justification in `DESIGN_DECISIONS.md` in
  the commit that adds it. A dependency that can open a socket needs a second line explaining
  why it can't.
- The application never downloads anything. The user fetches models outside
  the app, and the import step checks them against a pinned SHA-256 manifest.
- Every phase ends with a reproducible artifact: a results table, a passing leak
  check, a failing-by-design test. "Works on my machine" doesn't close a phase,
  even though the machine is part of the spec.
- Every phase has a `CHECKPOINT.md` entry: what got built, what we measured,
  what we deliberately left out.
- CI runs without a GPU. The engine sits behind a trait with a deterministic mock
  backend, and GPU tests are `#[ignore]` and run locally before a phase closes.
- This is a learning implementation. The README carries a notice from the first
  commit: no audit, no guarantee against a compromised host.

## Repository layout (target)

```
dolm/
  crates/
    dolm-core/       language codes, SecretText, segments, shared errors
    dolm-models/     model manifest, hash verification, prompt formats
    dolm-engine/     Engine trait, llama.cpp backend, mock backend, streaming
    dolm-segment/    Phase 2: segmentation, placeholders, token budget, reassembly
    dolm-glossary/   Phase 5: term bases, injection, enforcement
    dolm-doc/        Phase 6: Markdown and DOCX in and out
    dolm-vault/      Phase 6: encrypted, opt-in history
    dolm-cli/        `dolm translate`, `dolm bench`, `dolm models`
  app/
    src-tauri/       Tauri 2 shell, commands, worker thread, capabilities
    ui/              Svelte 5 + TypeScript + Vite
  lab/               Python (uv): datasets, scoring, result tables
  docs/
    ROADMAP.md
    CHECKPOINT.md
    DESIGN_DECISIONS.md
    THREAT_MODEL.md
  models.toml        pinned model manifest (names, files, SHA-256, licences)
```

---

## Phase 0: Groundwork and the first local translation

**Goal.** Get one sentence translated on the GPU, in-process, from a model whose
bytes we've verified, and know how fast it was.

**Scope.**
- Cargo workspace, rustfmt, clippy configuration, CI (fmt, clippy, test, no GPU).
- `dolm-core`: `Lang` (de, en, with room for more), `LangPair`, and `SecretText`,
  a string wrapper whose `Debug` prints only its length and which has no
  `Display`. It arrives now so no later phase gets used to logging text.
- `dolm-models`: a `models.toml` manifest with file name, size, SHA-256, licence
  and prompt format per entry. Streaming SHA-256 verification on import.
- Prompt formats as a trait with one implementation per model family:
  TranslateGemma (its structured template with source and target language
  codes) and Hy-MT2 (its plain instruction template). Each implementation is
  pinned by a golden test against the template the model ships with, rendered
  once in `lab/` with the reference tokenizer and committed as a fixture.
- `dolm-engine`: an `Engine` trait with `translate(pair, text, sink)` that
  streams tokens into a sink and honours a cancellation token. `LlamaEngine`
  over `llama-cpp-2` with the `cuda` feature, greedy decoding by default.
  `MockEngine` that returns a deterministic transformation for CI.
- GPU layer offload as configuration (`n_gpu_layers`), plus a probe that reports
  VRAM used after load.
- `dolm-cli translate --model <id> --from en --to de < input.txt`.
- `THREAT_MODEL.md`, first draft: assets, adversaries, what's in and out of scope.

**Deliverable.** `dolm translate` produces a German translation of an English
paragraph on the target machine and prints load time, prompt tokens, generated
tokens, tokens per second and VRAM used.

**Done when.**
- The prompt-format golden tests pass for both families.
- Import refuses a model file with a single flipped byte.
- The mock engine path is green in CI; the GPU path is green locally.
- Load time and throughput for TranslateGemma 4B Q8_0 are in `CHECKPOINT.md`.

**Non-goals.** No GUI. No segmentation: inputs longer than the context budget are
rejected with an error that says so. No evaluation beyond eyeballing.

---

## Phase 1: The evaluation lab and the model decision

**Goal.** Replace "TranslateGemma is supposed to be good" with a table measured
on this machine.

**Scope.**
- `dolm bench`: reads a JSONL test set, translates it with a given model,
  quantization and offload setting, and writes JSONL hypotheses plus a timing
  record (load, time to first token, tokens per second, peak VRAM).
- `lab/` as a uv project with `sacrebleu` (chrF++, BLEU) and `unbabel-comet`
  (`wmt22-comet-da` with references, `wmt22-cometkiwi-da` without).
- Test sets, frozen and checksummed:
  - EN→DE: a fixed sample from WMT24++ (en-de_DE).
  - DE→EN: a fixed sample from FLORES+ devtest (deu_Latn→eng_Latn), the
    maintained successor of FLORES-200.
  - A small in-house set written for this project in the register the app is
    for: contract clauses, internal e-mails, HR and medical-style letters. No
    real confidential text, ever.
- The candidate grid:
  - TranslateGemma 4B at Q8_0 and Q4_K_M, fully on the GPU.
  - TranslateGemma 12B at Q4_K_M and Q3_K_M, with partial offload. (The plan
    said IQ4_XS; `DESIGN_DECISIONS.md` explains the switch.)
  - Hy-MT2 7B at Q4_K_M and Q6_K, fully on the GPU.
  - One general instruction model as a control, to see what translation tuning
    actually buys. It became Gemma 3 4B, TranslateGemma 4B's own base model,
    run with TranslateGemma's prompt. (The plan said Gemma 4 E4B or Qwen 3.5
    9B; `DESIGN_DECISIONS.md` explains the switch.)
- A results table generator that renders Markdown for `CHECKPOINT.md` and the
  README.

**Deliverable.** The table: rows are model and quantization, columns are chrF++
and COMET per direction, tokens per second, time to first token, and VRAM. The
default model and a "quality mode" model are chosen from it, in writing.
(Phase 1 chose Hy-MT2 7B Q4_K_M and left the quality mode empty;
`DESIGN_DECISIONS.md` explains why.)

**Done when.**
- The whole table regenerates from `lab/` plus `dolm bench` on a clean checkout.
- `DESIGN_DECISIONS.md` justifies the default choice, including what it costs
  against the best row.
- Every published number quoted next to the table carries its source; every
  number from this machine is reproducible. The two are never mixed in a column.

**Reading.** The TranslateGemma technical report (arXiv 2601.09012); the Hy-MT2
model card and the HY-MT1.5 technical report (arXiv 2512.24092); Rei et al.,
*COMET*; Popović, *chrF*; Kocmi et al., *Preliminary Ranking of WMT25 General
Machine Translation Systems*.

---

## Phase 2: Long texts

**Goal.** Translate a ten-page document without losing structure, numbers or
names, inside the model's input budget: 8192 tokens for Hy-MT2, the default,
and about 2K for TranslateGemma, which stays supported.

**Scope.**
- `dolm-segment`: split into paragraphs, then sentences, using
  `unicode-segmentation` plus a hand-written abbreviation list for German and
  English ("z. B.", "Abs.", "Dr.", "e.g.", "No.").
- Token budgeting with the model's own tokenizer: pack sentences into chunks that
  leave room for the prompt template and the expected output length, never
  splitting a sentence unless it alone exceeds the budget.
- Placeholder protection: URLs, e-mail addresses, IBANs, numbers with units,
  dates, code spans and Markdown link targets turn into opaque tokens
  before translation and come back afterwards. When a translation drops or duplicates
  a placeholder, the pipeline notices, retries the segment once without
  masking, and flags it.
  (Numbers and dates got checked after translation instead of masked, since a
  correct translation has to localise them; `DESIGN_DECISIONS.md` explains
  the switch.)
- Strings that spell one of the model's control tokens (`<end_of_turn>`,
  `<|extra_0|>`) get masked the same way. In Phase 0 TranslateGemma stopped
  right after such a string and silently dropped the rest of the input. A
  segment whose translation comes out far shorter than its source gets flagged
  too.
- Structure preservation for plain text and Markdown: headings, lists, emphasis,
  tables and code blocks survive the round trip.
- Optional preceding-segment context for model families that support it (Hy-MT2
  has a context template; TranslateGemma doesn't and gets none).
- Streaming per segment with progress, and cancellation that stops between
  tokens, not between documents.

**Done when.**
- Property tests: segment-then-reassemble is the identity on the source; every
  placeholder survives masking and unmasking; Markdown structure is equal before
  and after (compared on the parsed tree, not the text).
- On a document-level test set, chunked translation scores within a stated
  tolerance of sentence-by-sentence translation, and the checkpoint explains why that tolerance is acceptable.
- A 20-page test document translates end to end with the time recorded, and
  with the GPU's clock state logged alongside, since the reference laptop
  throttles under sustained load (see the Phase 1 checkpoint).

**Non-goals.** DOCX and PDF. Anything but plain text and Markdown waits for
Phase 6.

---

## Phase 3: The desktop application

**Goal.** A two-pane translator that's pleasant to use every day.

**Scope.**
- Tauri 2 shell in `app/src-tauri`, Svelte 5 + TypeScript UI in `app/ui`.
- The engine on a dedicated worker thread that owns the model; Tauri commands
  enqueue jobs, and tokens stream back over a Tauri `Channel`. One model in
  memory at a time, with an explicit, visible switch.
- Source and target panes, automatic language detection (`whatlang`) with a
  one-click direction swap, streaming output, cancel, copy, clear.
- Model status: which model, quantization, GPU layers, VRAM used, tokens per
  second of the last job.
- Drag and drop for `.txt` and `.md`, keyboard shortcuts, light and dark theme.
- Settings persisted as a small TOML file that holds no text, ever.

**Done when.**
- Component tests for the UI (Vitest) and command tests for the Rust side against
  the mock engine.
- An end-to-end smoke test drives the built app through WebDriver
  (`tauri-driver`) with the mock engine: paste, translate, cancel, swap.
- The window stays responsive during a long translation: input latency is
  measured while a 20-page job runs and recorded.

**Non-goals.** Glossaries, history and documents. The UI leaves room for them
but doesn't fake them.

---

## Phase 4: The thesis, confidentiality as a tested property

**Goal.** This is the phase that makes the project an argument rather than
another wrapper around llama.cpp. Everything before it is the substrate.

**Scope.**
- **No network.** No HTTP plugin, no updater, the smallest Tauri capability set
  that works, and a CSP of `default-src 'self'` with IPC as the only connection.
  `cargo-deny` bans HTTP clients and socket crates from every crate that isn't
  `app`, and `deny.toml` lists and explains every `app` exception. A runtime test runs
  the CLI and the app behind an outbound-block firewall rule scoped to the
  executable and asserts that translation still works; a second check lists
  the process's sockets during a job and asserts there are none.
- **No plaintext on disk.** A canary test translates a text that contains a
  random marker, then searches every file the process could have written (app
  data, config, logs, temp, the WebView profile) for the marker and for its
  translation. Any hit fails the build.
- **No plaintext in logs.** `SecretText` has no `Display`, and a `trybuild`
  compile-fail suite proves that formatting it with `{}` or passing it to
  `tracing` field macros doesn't compile. This is the direct analogue of the
  compile-fail suites in `nsc` and `mih`.
- **Memory hygiene.** Clearing or dropping a text buffer zeroizes it. When the
  app copies to the clipboard, it clears it again after a configurable delay. The
  window opts out of screen capture where the platform allows it.
- **Model integrity.** Only manifest-listed hashes load without an explicit,
  logged user override.
- `THREAT_MODEL.md`, final: what each test proves, and, as precisely as possible,
  what it doesn't. Swap, hibernation files, GPU memory remnants, a compromised
  OS and a malicious WebView each get a name and a place, in scope or out.

**Done when.**
- The leak suite runs in CI (mock engine) and locally (real engine), and each
  check has a companion test that introduces the leak on purpose and is shown to
  fail.
- The compile-fail suite has one file per forbidden pattern, each failing with a
  readable error.
- A written statement of exactly what the leak suite does and doesn't prove.
  Being precise about the gap between "the tests pass" and "the text is safe" is
  part of the deliverable.

---

## Phase 5: Terminology and consistency

**Goal.** Make the app reliable for the texts it's for, where one term has one
translation and a wrong one is a real error.

**Scope.**
- `dolm-glossary`: term bases as CSV and a TBX subset, per direction, with case
  and inflection rules for German kept deliberately simple and documented.
- Injection where the model supports it (Hy-MT2's terminology template) and
  enforcement after the fact for every model: check each target segment for the
  required term, highlight violations in the UI, offer a targeted retry.
- Document-level consistency: the same source term translated two different ways
  in one document shows up as a warning.
- An evaluation of term accuracy on a glossary-annotated slice of the in-house
  set, before and after, per model.

**Done when.**
- Term accuracy and overall COMET are both reported, so a gain in one that costs
  the other is visible.
- Enforcement has unit tests for German compounds and inflected forms, and the
  docs list the known misses instead of hiding them.

---

## Phase 6: Documents and the vault

**Goal.** Get text in and out in the formats confidential text actually arrives
in, and keep a history without making the disk a liability.

**Scope.**
- `dolm-doc`: DOCX in and out with `docx-rs`, translating paragraph by paragraph
  and keeping run-level formatting where a run maps cleanly, and flattening with
  a visible note where it doesn't. Markdown export of any translation.
- `dolm-vault`: an opt-in, encrypted history. XChaCha20-Poly1305 per entry,
  keys derived with Argon2id from a passphrase, a versioned file format written
  down in `DESIGN_DECISIONS.md` before it's implemented, and zeroized key
  material. Locked by default; auto-lock after inactivity.
- The Phase 4 canary test extended to cover the vault: the marker must not
  appear in the vault file, and the vault must not open with a wrong passphrase
  or a single flipped byte.

**Done when.**
- A DOCX corpus of varied structure round-trips with formatting loss reported
  per file.
- Vault format tests: known-answer vectors, tamper tests, wrong-passphrase test,
  and a migration test from format version 1 to a dummy version 2.

---

## Phase 7: Packaging and the writeup

**Goal.** An installer that a non-developer could use, then close the project
properly.

**Scope.**
- Tauri bundler for the target OS, with the CUDA runtime libraries the build
  needs shipped alongside and their licences recorded. A CPU-only build as a
  second artifact.
- First-run flow: no model present, point to the manifest, import and verify.
- Final measured table: every phase's numbers regenerated on a clean checkout.
- Final documentation pass: README, CHECKPOINT, ROADMAP, DESIGN_DECISIONS,
  THREAT_MODEL.
- An English blog post: the arc from "local" as a claim to local as a tested
  property, with the Phase 1 table as the quality spine.

**Done when.**
- A clean machine installs, imports a model, translates, and passes the leak
  suite against the installed build.
- A reader can rebuild the project's reasoning from the documentation without
  reading the code.

---

## Sequencing notes

- Phase 0 is larger than it looks because building llama.cpp with CUDA through a
  Rust build script is the single most likely place to lose a weekend.
- Phase 1 should finish before Phase 2 starts: the token budget depends on which
  tokenizer and context limit the default model has.
- Phase 4 depends on Phase 3 being stable, since half of what it tests is the
  shipped app. Don't start the leak suite while the window is still moving.
- Phases 5 and 6 are independent of each other. Phase 7 is optional in the sense
  that Phases 0 to 4 already form a complete story; if the project needs to stop
  early, stop after Phase 4 and write it up.

## Reading list

- Google, *TranslateGemma technical report* (arXiv 2601.09012, 2026).
- Tencent Hunyuan, *HY-MT1.5 Technical Report* (arXiv 2512.24092) and the Hy-MT2
  model card.
- Kocmi et al., *Preliminary Ranking of WMT25 General Machine Translation
  Systems* (arXiv 2508.14909).
- Rei et al., *COMET: A Neural Framework for MT Evaluation* (EMNLP 2020), and
  the CometKiwi papers for reference-free estimation.
- Popović, *chrF: character n-gram F-score for automatic MT evaluation* (WMT 2015).
- The llama.cpp documentation on GGUF, quantization types and GPU offload.
- The Tauri 2 security documentation: capabilities, permissions, CSP, isolation.
