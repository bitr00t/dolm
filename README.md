# dolm

A desktop translator for confidential text, German to English and back, that
runs a language model on your own machine and nowhere else.

> **This is a learning project.** Nobody has audited it, and it can't protect
> text from a machine that's already compromised. Don't rely on it for anything
> that matters until the confidentiality checks of Phase 4 exist, and read
> [`docs/THREAT_MODEL.md`](docs/THREAT_MODEL.md) even then.

## Status

| Phase | Contents                                                                   | State       |
| ----- | -------------------------------------------------------------------------- | ----------- |
| 0     | Workspace, verified model loading, prompt formats, llama.cpp in-process, CLI | done        |
| 1     | Evaluation lab and the model decision                                      | done        |
| 2     | Long texts: segmentation, placeholders, token budget                       | done        |
| 3     | The desktop app (Tauri 2, Svelte 5)                                        |             |
| 4     | Confidentiality as a tested property                                       |             |
| 5     | Terminology and consistency                                                |             |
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

`--model mock` swaps in a fake engine that needs no model file, which is handy
for trying the command line out.

`dolm bench` translates a whole test set and records every output with its
timings, for the evaluation in [`lab/`](lab). That's where the model comparison
lives.

## Licence

The code is MIT. The models aren't part of this repository and come with their
own terms: the Gemma Terms of Use for TranslateGemma and Gemma 3, and Apache
2.0 for Hy-MT2. The public test sets aren't in the repository either;
[`lab/testsets/testsets.json`](lab/testsets/testsets.json) says where each one
comes from and under which licence.
