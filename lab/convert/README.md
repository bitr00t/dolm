# Building the model files

dolm loads GGUF files. Tencent publishes them for Hy-MT2, so those are a
download. Google publishes no GGUF files for TranslateGemma, so you build them
from the official weights with llama.cpp's converter. Third-party GGUF uploads
exist, but a confidentiality tool shouldn't start from a file whose origin it
can't check.

The commands below are for PowerShell 7 on Windows. They put the work files
under `C:\Modelle` and the finished models in `C:\Projekte\dolm\models`;
change the paths to taste.

## Hy-MT2 7B (download)

```powershell
uv tool install huggingface_hub
hf download tencent/Hy-MT2-7B-GGUF Hy-MT2-7B-Q4_K_M.gguf `
    --revision 0924f827befbb4f3db4cea8a07dc74fa94024662 `
    --local-dir C:\Projekte\dolm\models

cd C:\Projekte\dolm
dolm models import hy-mt2-7b-q4_k_m
```

The manifest already pins this file, so the import either succeeds or tells
you the download is wrong.

If PowerShell doesn't find `hf` after the install, uv's tool directory isn't on
your PATH yet. `uv tool update-shell` adds it for new terminals, and
`$env:Path += ";$env:USERPROFILE\.local\bin"` fixes the current one.

## TranslateGemma 4B, Q8_0 (build)

1. Open <https://huggingface.co/google/translategemma-4b-it>, sign in, click
   **Acknowledge license** and agree to the Gemma Terms of Use. Access is usually
   granted right away. Then create a token under Settings, Access Tokens, and
   log in from the shell once:

   ```powershell
   uv tool install huggingface_hub
   hf auth login
   hf auth whoami
   ```

   A token with the Read role is enough. A fine-grained token also needs read
   access to the public gated repositories you can access. Without it the
   download fails with "Access denied" even after the licence is accepted.

2. Download the weights at the revision the golden prompts were checked against:

   ```powershell
   hf download google/translategemma-4b-it `
       --revision 10042cb0e6e7fdce748996a71dc3dc432a4e0c89 `
       --local-dir C:\Modelle\hf\translategemma-4b-it
   ```

3. Get llama.cpp's converter at tag `b11429`. That's the llama.cpp commit the
   `llama-cpp-2` crate (0.1.161) bundles, so the converter and the runtime
   agree on the file format:

   ```powershell
   git clone --depth 1 --branch b11429 https://github.com/ggml-org/llama.cpp C:\Modelle\llama.cpp
   cd C:\Modelle\llama.cpp
   uv venv .venv --python 3.12
   uv pip install --python .venv -r requirements\requirements-convert_hf_to_gguf.txt
   ```

4. Convert. Q8_0 can be written directly, no separate quantize step:

   ```powershell
   .venv\Scripts\python.exe convert_hf_to_gguf.py C:\Modelle\hf\translategemma-4b-it `
       --outtype q8_0 `
       --outfile C:\Projekte\dolm\models\translategemma-4b-it-Q8_0.gguf
   ```

5. Pin and import:

   ```powershell
   cd C:\Projekte\dolm
   dolm models inspect translategemma-4b-q8_0
   dolm models import translategemma-4b-q8_0
   ```

   `inspect` should report that the embedded chat template matches the one
   the golden prompts were rendered from. The first `import` exits with code 2
   and prints a `size` and a `sha256` line. Paste both into the
   `translategemma-4b-q8_0` entry in `models.toml`, commit that change on its
   own, and run the import again.

## TranslateGemma 12B, Q4_K_M (build, needed from Phase 1)

Same as the 4B steps with `translategemma-12b-it` (revision
`d1b225e1caa17f1ddc7e62065d8637d0923f34e2`). Accept the licence on that model's
page too, because each repository has its own gate. The other difference is that Q4_K_M needs two
steps: convert to F16 first, then quantize with `llama-quantize` from the
`b11429` release on GitHub.

```powershell
.venv\Scripts\python.exe convert_hf_to_gguf.py C:\Modelle\hf\translategemma-12b-it `
    --outtype f16 --outfile C:\Modelle\translategemma-12b-it-F16.gguf
llama-quantize C:\Modelle\translategemma-12b-it-F16.gguf `
    C:\Projekte\dolm\models\translategemma-12b-it-Q4_K_M.gguf Q4_K_M
```

The F16 file is about 24 GB. Delete it once the quantized file is pinned.

## Why the hashes are pinned after the build

Conversion with the same converter version and the same weights produces the
same bytes, so the hash you pin is reproducible: anyone who repeats these steps
gets the same file. What it can't be is checked against Google, because Google
never published a GGUF hash. That's the honest version of "trust on first
use", and it's why the pin goes into its own commit.
