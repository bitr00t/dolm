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
