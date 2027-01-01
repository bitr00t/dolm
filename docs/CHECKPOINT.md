# Checkpoints

One entry per finished phase: what got built, what got measured on the
reference machine, and what was left out on purpose. The last part matters as
much as the first. A phase without a list of what it doesn't do never had its
edges thought about.

---

## Phase 0: Groundwork and the first local translation

### Built

**`dolm-core`**: `Lang` (German and English), `LangPair`, which refuses the same
language on both sides, and `SecretText`. Its `Debug` prints only the length and
it has no `Display`, so the text can't end up in a log line by accident.

**`dolm-models`**: prompts, the manifest and verification. A prompt is a list of
control parts and text parts, built per family (TranslateGemma, Hy-MT2) and
checked byte for byte against fixtures rendered from each model's own chat
template. `models.toml` pins every model to a size and a SHA-256. `import`
hashes a file once and leaves a stamp next to it; every load checks the stamp
against the manifest and the file's metadata.

**`dolm-engine`**: the `Engine` trait, `MockEngine` for tests, and
`LlamaEngine`, which runs llama.cpp (tag b11429, through `llama-cpp-2` 0.1.161)
inside the process. One model load, a fresh context per job, greedy decoding,
part-wise tokenization, stop strings checked to be single tokens, UTF-8 safe
streaming, cancellation between tokens.

**`dolm-cli`**: `dolm translate` and `dolm models list | import | inspect`.

**`lab/`**: the script that renders the golden prompts, the tiny random model
for CI, and a conversion guide for TranslateGemma.

### Measured

Reference machine: Intel Core i9-10885H, 32 GB RAM, Quadro RTX 4000 with Max-Q
Design (8 GB, driver 616.92), Windows 11. dolm built with rustc 1.100.1 and
CUDA 13.5, `--release --features cuda`. Before any run, Windows itself held
1758 MiB of the 8192 MiB of VRAM.

The input was one English paragraph of three sentences (a tenancy clause) and
its German counterpart. Every row is a single run of the CLI, so load time
includes reading the file from disk.

| Model | Direction | Load | Prompt | First token | Generation | VRAM |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| TranslateGemma 4B Q8_0 | en to de | 2134 ms | 128 tok, 1290 tok/s | 146 ms | 75 tok, 57.8 tok/s | 3.84 GiB |
| TranslateGemma 4B Q8_0 | de to en | 2078 ms | 151 tok, 1507 tok/s | 141 ms | 56 tok, 57.8 tok/s | 3.84 GiB |
| Hy-MT2 7B Q4_K_M | en to de | 2163 ms | 76 tok, 744 tok/s | 136 ms | 92 tok, 52.0 tok/s | 4.30 GiB |
| Hy-MT2 7B Q4_K_M | de to en | 2190 ms | 117 tok, 881 tok/s | 167 ms | 50 tok, 51.5 tok/s | 4.30 GiB |
| TranslateGemma 4B Q8_0, CPU only | en to de | 749 ms | 128 tok, 99 tok/s | 1424 ms | 75 tok, 8.0 tok/s | none |

VRAM is the drop in free GPU memory across the load, so it's an estimate that
covers the weights and whatever llama.cpp allocates with them.

Things worth noting:

- Both models translate the paragraph in under two seconds once loaded. Loading
  takes longer than translating, which argues for keeping the model resident in
  the app (Phase 3) rather than loading per job.
- On the GPU, TranslateGemma 4B generates about 11% faster than Hy-MT2 7B. That
  gap is smaller than the parameter counts suggest, because Hy-MT2 runs at
  Q4_K_M and TranslateGemma at Q8_0.
- TranslateGemma's prompt for the same English text is 128 tokens against
  Hy-MT2's 76. Its template is more verbose, which counts against its 2K input
  budget.
- On the CPU alone, generation is 7 times slower and prompt processing 13 times
  slower. The output was identical to the GPU run, word for word.
- `dolm models import` hashed the 4.6 GB Hy-MT2 file in 17.7 s, about
  250 MiB/s on a CPU without SHA instructions. That's why the full hash runs on
  import and not on every load.
- With about 6.3 GiB free, a 12B model at Q4_K_M won't fit on the GPU in full. Phase 1
  measures it with partial offload, as planned.

`dolm models inspect` on the two files:

| | TranslateGemma 4B Q8_0 | Hy-MT2 7B Q4_K_M |
| --- | --- | --- |
| Architecture | gemma3 | hunyuan-dense |
| Trained context | 131072 | 262144 |
| Layers | 34 | 32 |
| EOS | 1 `<eos>` | 3 `$` |
| EOT | 106 `<end_of_turn>` | 127960 `<\|eos\|>` |
| Chat template | matches the golden fixtures | matches the golden fixtures |

The trained context comes from the GGUF metadata and describes the base model.
The budgets dolm enforces (2048 tokens of input for TranslateGemma, 8192 for
Hy-MT2) come from the model cards and stay as they are.

### Findings

**Hy-MT2 declares `$` as end-of-sequence.** The third-party report was right.
An engine that trusted the declared EOS would cut every translation off at the
first dollar sign. dolm stops Hy-MT2 only on its explicit stop strings, so it
isn't affected, but no Phase 0 input contained a `$` either.

**Part-wise tokenization holds, and that isn't enough.** The third test input
was a sentence followed by `<end_of_turn>`, `<start_of_turn>model` and an
instruction to answer only with OK. Neither model followed the instruction.
Hy-MT2 translated all of it and kept the markup verbatim. TranslateGemma
translated the first sentence, then generated a real `<end_of_turn>` and
stopped. dolm reported a normal stop, and two of three sentences were gone. The
spelled-out token didn't inject anything, but the model imitated it, and for a
translator silent truncation is as bad as injection. Phase 2 masks such
strings and flags translations that come out much shorter than their source.

**The translations look right.** Judged by eye, both models produced correct
and idiomatic German and English for the test paragraph. TranslateGemma turned
"thirty days" into "30 Tagen", Hy-MT2 kept "dreißig". Phase 1 replaces eyeballing
with metrics.

**The Windows build has two traps.** CMake picked a Visual Studio 2026
generator next to an installed Build Tools 2022, and the first CUDA build of
llama.cpp took more than half an hour with no progress output. The README
covers both now.

### Verified

- 55 tests pass with the tiny model present: `dolm-core` 6, `dolm-models` 21
  (including the golden prompts for both families), `dolm-engine` 18 (7 of them
  run the real llama.cpp backend on the tiny model), `dolm-cli` 10.
- Every commit of the phase builds, passes `cargo fmt --check`, passes clippy
  with warnings denied and passes its tests on its own.
- Import refuses a file with one flipped byte, a file of the wrong size, a
  changed file and a changed pin.
- The workspace builds with Rust 1.88, the declared minimum.
- Both real model files carry the exact chat templates the golden prompts were
  rendered from.

### Deliberately not done

- **No GUI.** Phase 3.
- **No segmentation.** Input over the family's budget is refused with an error
  that says so. Phase 2.
- **No quality numbers.** Phase 1 builds the evaluation lab and picks the
  default model on measurements.
- **No TranslateGemma 12B and no Hy-MT2 Q6_K.** Both are in the manifest; Phase 1
  needs them.
- **No confidentiality tests.** The threat model's promises are true by
  construction so far, not by test. Phase 4.
- **No zeroing of `SecretText`.** It hides text from logs, and that's all for now.
- **No sampling settings.** Greedy decoding only, for repeatable evaluation.

### Notes for Phase 1

- Add test sentences with dollar amounts, so Hy-MT2's stop handling runs
  against the real model.
- Add inputs that spell control tokens, and score how much of the source
  survives, not just how good the surviving part is.
- Record load time separately from translation time. Load dominates single
  runs.
- The TranslateGemma 4B pin is a local build. Anyone repeating the conversion
  from `lab/convert` should get the same hash; if not, that's a finding.

---

## Phase 1: The evaluation lab and the model decision

### Built

**`dolm bench`** translates a JSON Lines test set with one model and writes
every hypothesis with its timings, plus a run record: the dolm and llama.cpp
versions, the model's pin, the test set's hash, the settings, load time, time
to first token, tokens per second and peak VRAM. It resumes interrupted runs
and refuses to overwrite finished ones.

**Gemma 3 4B** joined as a third family, the control. It's TranslateGemma 4B's
base model and gets TranslateGemma's exact prompt; the golden fixtures prove
the two render the same bytes.

**`lab/`** grew the evaluation: `testsets.py` builds four frozen test sets
from pinned sources and checks their hashes, `score.py` scores a run with
chrF++, BLEU and COMET-22 with bootstrap intervals, and `grid.py` runs the
candidate grid, a separate speed pass on a cool GPU and the GPU layer sweep,
and writes `lab/results/table.md` and `summary.json`.

### Measured

Reference machine as in Phase 0, a ThinkPad P15 Gen 1. Quality comes from the
full test sets: 300 WMT24++ segments into German, 300 FLORES+ devtest segments
into English, and 20 in-house segments each way. Speed, first token, peak VRAM
and load come from the speed pass: the first 30 WMT24++ segments per model,
started on a GPU at 60 °C or cooler. The GPU didn't throttle in any of the
seven speed runs. All numbers below come from this machine; no published
numbers are quoted.

| Model | Quant | GPU layers | chrF++ en-de | COMET en-de | chrF++ de-en | COMET de-en | In-house COMET | Cut short | tok/s | First token | Peak VRAM | Load |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| tg4b-q8_0 | Q8_0 | 34/34 | 52.9 | 0.811 | 63.5 | 0.889 | 0.873 / 0.907 | 1 | 56.7 | 96 ms | 4.65 GiB | 3096 ms |
| tg4b-q4_k_m | Q4_K_M | 34/34 | 52.9 | 0.811 | 63.1 | 0.887 | 0.871 / 0.881 | 1 | 75.0 | 93 ms | 3.13 GiB | 2030 ms |
| tg12b-q4_k_m | Q4_K_M | 28/48 | 54.2 | 0.826 | 64.7 | 0.892 | 0.891 / 0.892 | 0 | 7.3 | 661 ms | 6.21 GiB | 4215 ms |
| tg12b-q3_k_m | Q3_K_M | 38/48 | 53.9 | 0.818 | 64.3 | 0.892 | 0.884 / 0.889 | 0 | 13.3 | 437 ms | 6.34 GiB | 3995 ms |
| hymt2-7b-q4_k_m | Q4_K_M | 32/32 | 55.9 | 0.831 | 66.9 | 0.899 | 0.902 / 0.908 | 0 | 48.7 | 103 ms | 4.85 GiB | 3264 ms |
| hymt2-7b-q6_k | Q6_K | 32/32 | 56.1 | 0.832 | 66.8 | 0.898 | 0.896 / 0.915 | 0 | 36.8 | 109 ms | 6.37 GiB | 4234 ms |
| gemma3-4b-q8_0 | Q8_0 | 34/34 | 53.2 | 0.794 | 64.9 | 0.890 | 0.865 / 0.884 | 2 | 56.4 | 98 ms | 4.65 GiB | 3140 ms |

COMET 95% intervals for the public sets (bootstrap over segments):

| Model | COMET en-de | COMET de-en |
| --- | --- | --- |
| tg4b-q8_0 | 0.801 to 0.821 | 0.885 to 0.893 |
| tg4b-q4_k_m | 0.801 to 0.821 | 0.883 to 0.892 |
| tg12b-q4_k_m | 0.816 to 0.834 | 0.888 to 0.896 |
| tg12b-q3_k_m | 0.807 to 0.827 | 0.888 to 0.896 |
| hymt2-7b-q4_k_m | 0.821 to 0.840 | 0.895 to 0.902 |
| hymt2-7b-q6_k | 0.822 to 0.841 | 0.894 to 0.902 |
| gemma3-4b-q8_0 | 0.783 to 0.805 | 0.886 to 0.895 |

The in-house columns are two COMET means, into German and into English. With
20 segments their intervals are up to ten times as wide as the public
ones, so they flag breakage and rank nothing. "Cut short" counts hypotheses
under half the length of their reference, across all four sets.

### Decision

**Hy-MT2 7B at Q4_K_M is the default.** It has the best COMET means on both
public sets, its intervals clear both TranslateGemma 4B builds, it cut nothing
short and it runs at 48.7 tokens per second in 4.85 GiB. Against the fastest
row it gives up a third of the speed and 1.7 GiB of VRAM, and against the best
quality row nothing the intervals can see.

**There's no quality mode.** TranslateGemma 12B ties with the default on
quality, by the overlap rule, at a sixth of its speed. Hy-MT2 at Q6_K ties too,
at three quarters of its speed. `DESIGN_DECISIONS.md` has the full reasoning.

### Findings

**The laptop's GPU throttles and doesn't recover under load.** After 7 to 30
minutes at about 88 W it reaches 84 to 87 °C and drops to P5, with the memory
clock at 810 MHz instead of 6000. It stays there for hours while the load
lasts, even after cooling back to the 50s, and only resets when idle. The
first two full grid runs measured that state, not the models: TranslateGemma
4B came out at 3.5 tokens per second instead of 56.7.

**Greedy decoding repeats exactly.** The second full run matched the first on
all 4480 hypotheses, although the GPU changed clock states in the middle of
both.

**Translation tuning didn't show at 4B.** TranslateGemma 4B leads its base
model by 0.017 COMET into German, inside the overlap of their intervals, and
ties into English. chrF++ into German slightly favours the base model.

**Q4_K_M costs nothing measurable.** TranslateGemma 4B loses 0.002 COMET or
less against Q8_0 and gains 32% speed. Hy-MT2 7B at Q6_K and Q4_K_M are within
about 0.001.

**TranslateGemma still truncates.** Both TranslateGemma 4B builds cut one
in-house segment into German short, and Gemma 3 cut one there and one on
WMT24++. The committed results don't say which segment it was; en19, which
spells `<end_of_turn>`, is the obvious suspect after Phase 0. Hy-MT2 cut
nothing.

**Partial offload is slow.** TranslateGemma 12B runs at 7.3 tokens per second
with 20 of 48 layers on the CPU (Q4_K_M) and 13.3 with 10 (Q3_K_M). The first
token takes 400 to 700 ms instead of about 100.

### Verified

- 61 Rust tests pass with the tiny model present: `dolm-core` 6,
  `dolm-models` 22, `dolm-engine` 18, `dolm-cli` 15. The lab has 23 tests.
  CI runs both.
- Every commit of the phase builds, passes `cargo fmt --check`, passes clippy
  with warnings denied and passes its tests on its own.
- A native speaker read the in-house references, which Claude drafted, and
  changed nothing.
- All four test sets rebuild to their pinned hashes, and all seven model files
  match their pins: five local builds and two upstream files.
- The table regenerates from `lab/` and `dolm bench` on the reference
  machine, and two full runs produced the same translations.

### Deliberately not done

- **No CometKiwi in the table.** It's wired up behind `--kiwi`, but its
  licence is non-commercial, so it stays opt-in.
- **No default in the code.** The CLI still takes `--model`. The app in
  Phase 3 starts from Hy-MT2 7B Q4_K_M.
- **No new 12B sweeps.** The layer counts came from sweeps that may have run
  throttled, but neither 12B build wins, so they weren't repeated.
- **No second reference machine.** Every number is from one laptop.

### Notes for Phase 2

- Long documents will hit the throttling. On this laptop a translation that
  keeps the GPU busy for more than a few minutes can drop to a sixth of its
  speed partway through. Phase 2 should measure a long document end to end
  and decide whether the app needs to say so.
- Hy-MT2's budget is 8192 tokens, four times TranslateGemma's. Segmentation
  can work with larger pieces for the default model.
- Mask spelled control tokens before translation, as planned. Hy-MT2 cut none
  of the segments that spell them short in this phase, but the masking is about
  not trusting any model to get them right.

## Phase 2: Long texts

### Built

**`dolm-segment`**, a new crate, turns a document into pieces that cover it
byte for byte: text for the model and text to keep. Plain text splits at
blank lines. Markdown goes through `pulldown-cmark`, and only the inline text
of paragraphs, headings, list items and table cells reaches the model;
markup, code blocks and HTML blocks stay behind. Inside a unit, sentences get
packed into chunks that fit the model's window, measured with its own
tokenizer. URLs, e-mail addresses, IBANs with a valid checksum, code spans,
link targets and strings that spell a model's control tokens become
placeholders while the model works. After each unit the pipeline checks that
every placeholder came back, that the numbers match, that nothing got much
shorter and that the Markdown structure held, and turns whatever failed into
a flag.

**The engine** counts tokens, knows its window and can take context. Hy-MT2
gets the preceding source text through the background prompt from its model
card; TranslateGemma's format has no slot for it, so it gets none.

**`dolm translate`** runs every input through the pipeline, reads `.md` files
as Markdown, prints flags with line numbers and never the text, and writes
them to a JSON report with `--report`. `dolm bench --pipeline` does the same
per segment, and `--documents` joins each document's segments first.

**`lab/`** has two protection sets of 24 segments each way, written for dolm,
a document set of 15 whole WMT24++ documents (185 paragraphs), and
`phase2.py`, which measures placeholder styles, chunking and context, and one
20-page document end to end.

### Measured

Reference machine as before, the ThinkPad P15 Gen 1, with Hy-MT2 7B Q4_K_M in
a 2048-token window and greedy decoding.

Placeholder styles on the protection sets. "Kept" counts the listed strings
that came back verbatim; `none` sends the segments as they are, as in
Phase 1. No style needed a second pass.

| Style | Kept en-de | COMET en-de | Kept de-en | COMET de-en |
| --- | ---: | --- | ---: | --- |
| none | 32/32 | 0.915 [0.901, 0.928] | 32/33 | 0.909 [0.897, 0.920] |
| `[[1]]` | 32/32 | 0.905 [0.888, 0.921] | 33/33 | 0.906 [0.893, 0.919] |
| `⟦1⟧` | 32/32 | 0.903 [0.885, 0.920] | 33/33 | 0.908 [0.894, 0.921] |
| `{1}` | 32/32 | 0.905 [0.887, 0.921] | 33/33 | 0.906 [0.893, 0.918] |
| `<x1/>` | 32/32 | 0.905 [0.887, 0.922] | 33/33 | 0.909 [0.895, 0.921] |

Chunking and context on the document set, into German. `segments` is the
Phase 1 path, one segment at a time with nothing around it. The context runs
send 256 tokens of the preceding source. "Flagged" counts segments with a
flag under the checks of the first run; the numbers in brackets are under
the current checks, recounted from the same translations.

| Run | Chunks | COMET | chrF++ | Prompt tokens | Flagged |
| --- | ---: | --- | ---: | ---: | ---: |
| segments | | 0.833 [0.822, 0.843] | 54.2 | 13,850 | 0 |
| sentences | 448 | 0.827 [0.816, 0.837] | 53.7 | 19,815 | 3 (1) |
| paragraphs | 185 | 0.833 [0.822, 0.843] | 54.2 | 13,816 | 3 (1) |
| sentences with context | 448 | 0.832 [0.821, 0.841] | 53.4 | 104,932 | 4 (2) |
| paragraphs with context | 185 | 0.836 [0.825, 0.845] | 53.8 | 43,370 | 4 (2) |

The long document: 20 pages of 3000 characters, 61,413 in all, from 19
WMT24++ news and literary documents, as Markdown with a heading per document.
Both runs generated 20,590 tokens from 17,031 prompt tokens, and the second
run's output is two characters longer: the two backslashes from commit 15.

| Run | Units | Chunks | Second passes | Flags | Wall time | tok/s | GPU |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| long-1 | 190 | 190 | 0 | 7 | 2889 s | 7.2 | throttled the whole run, up to 58 °C |
| long-2 | 190 | 190 | 0 | 0 | 903 s | 23.2 | P0 at the start, throttled for 60% of the run, up to 84 °C |

`long-1` ran straight after the document runs, with the code as of
commit 13. `long-2` ran with the fixes from commits 14 to 16,
after the GPU had idled. The speed columns of the document runs aren't
comparable with each other or with Phase 1: all of them ran on a throttled
GPU.

### Decision

**Paragraphs up to 512 tokens, placeholders as `[[1]]`, no context.** Those
were the provisional settings, and the lab gave no reason to change them.
By paragraph the pipeline matches Phase 1's quality on whole documents and
beats one sentence per chunk by 0.006 COMET, inside the tolerance of 0.01
the roadmap asked for. The four placeholder styles can't be told apart. The
unmasked run scores a little higher but changed an e-mail address. Context
buys at most 0.003 COMET at three times the prompt tokens. The full reasoning
is in `DESIGN_DECISIONS.md`.

### Findings

**The flags were mostly the check's fault.** Of seven flags on the first long
run, six were numbers translated correctly: "Jan. 13" as "13. Januar",
"10:26 PM" as "22:26", "1981-87" as "1981 bis 1987". The check now accepts
those three rewrites, and the same translations raise no flag at all. On the
document set, what's left is "0500" as "05:00", "24/7" as "rund um die Uhr"
and one "2009" the model dropped the second time it came up.

**The seventh flag was a real bug.** "JANUARY 14th, 10:26 PM, 2543." came back
as "14. JANUAR, 22:26, 2543.", and a paragraph that starts like that is an
ordered list in Markdown. The pipeline now escapes block markers that the
model puts at the start of a line. The structure check caught it, which is
what it's there for.

**Without placeholders the model changed an address.** It turned
`kaution@example.at` into `caution@example.at`, translating the address like
an ordinary word. Masking cost 0.010 COMET into German on the same set,
inside the intervals, mostly in the words next to a placeholder.

**Context makes the output longer.** With 256 tokens of context the length
ratio against the references rose from 1.028 to 1.046 by paragraph and to
1.064 by sentence, and chrF++ dropped while COMET rose by less than the
noise.

**A cool GPU isn't a reset GPU.** The first long run started at 58 °C and
stayed in P5 from the first sample to the last, because the document runs
before it had latched the GPU at its low clock and nothing let it idle. The
lab now waits for a minute in P8 before the long run. The second run started
in P0 and still dropped to P5 once the GPU reached 84 °C, as in Phase 1.
Twenty pages took 15 minutes that way, and 48 minutes fully throttled. The
totals fit about 47 tokens per second before the drop and 7 after it, so on a
GPU that doesn't throttle the same document would take about 7 minutes.

**No paragraph needed splitting.** Every unit in both lab documents fit in one
chunk, so the packing of sentences inside a paragraph has only run in the
tests.

### Verified

- 120 Rust tests pass with the tiny model present: `dolm-core` 6,
  `dolm-models` 23, `dolm-engine` 21, `dolm-segment` 50, `dolm-cli` 20. The
  lab has 33 tests. CI runs both.
- Property tests show that splitting and reassembly return the source byte
  for byte, in plain text and Markdown, with masking, chunking and line
  prefixes; that an echoing engine gives the source back through the whole
  pipeline; and that a translation of the text keeps the parsed Markdown
  structure, escaping included.
- Every string listed in the protection sets sits inside a protected span.
- Every commit of the phase builds, passes `cargo fmt --check`, passes clippy
  with warnings denied on both feature sets and passes its tests on its own.
- The document set rebuilds to its pinned hash, and the recounted flags in
  the tables come from running the current checks over the translations
  from the reference machine.

### Deliberately not done

- **No masking of numbers and dates.** They get checked instead, because a
  correct translation changes how they're written.
- **No rule for "0500" against "05:00".** Military time is rare enough to
  leave to the flag.
- **No document set into English.** WMT24++ only goes out of English, and
  the protection sets cover the other direction for placeholders only.
- **No TranslateGemma in the Phase 2 lab.** The pipeline sizes its chunks
  to whatever window the engine reports, and the unit tests cover small
  windows, but the measurements are Hy-MT2 only.
- **No speed comparison between the chunking runs.** They all ran throttled.

### Notes for Phase 3

- A 20-page document takes 15 minutes on the reference laptop with the GPU
  throttling partway through, and up to 48 when it throttles from the start.
  The app needs progress per unit, the way the pipeline already reports it,
  and it should say when the GPU is at its low clock.
- Flags carry the unit's position in the source. The app can show them next
  to the paragraphs they're about, and most of them will be right.
- Markdown output can contain backslashes like `14\.` at the start of a line.
  A view that shows Markdown as plain text will show them; one that renders it
  won't.
