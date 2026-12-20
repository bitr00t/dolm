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
| 1     | Evaluation lab and the model decision                                      | in progress |
| 2     | Long texts: segmentation, placeholders, token budget                       |             |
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
dolm models import translategemma-4b-q8_0

# Translate. Text comes from standard input or --input, the result goes to
# standard output, and --stats prints timings to standard error.
"The tenant may terminate the lease." | dolm translate -m translategemma-4b-q8_0 --from en --to de --stats
```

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
