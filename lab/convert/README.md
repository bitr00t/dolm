# Building the model files

dolm loads GGUF files. Tencent publishes them for Hy-MT2, so those are a
download. Google publishes no GGUF files for TranslateGemma, so you build them
from the official weights with llama.cpp's converter. The same goes for
Gemma 3 4B, the control model in the Phase 1 evaluation. Third-party GGUF uploads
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
you the download is wrong. Phase 1 also needs the Q6_K file, which works the
same way:

```powershell
hf download tencent/Hy-MT2-7B-GGUF HY-MT2-7B-Q6_K.gguf `
    --revision 0924f827befbb4f3db4cea8a07dc74fa94024662 `
    --local-dir C:\Projekte\dolm\models
dolm models import hy-mt2-7b-q6_k
```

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

## Gemma 3 4B, Q8_0 (build, the Phase 1 control)

Exactly the 4B steps above with `google/gemma-3-4b-it` at revision
`093f9f388b31de276ce2de164bdc2081324b9767`. Accept its licence on the model
page first: each Gemma repository has its own gate.

```powershell
hf download google/gemma-3-4b-it `
    --revision 093f9f388b31de276ce2de164bdc2081324b9767 `
    --local-dir C:\Modelle\hf\gemma-3-4b-it
cd C:\Modelle\llama.cpp
.venv\Scripts\python.exe convert_hf_to_gguf.py C:\Modelle\hf\gemma-3-4b-it `
    --outtype q8_0 `
    --outfile C:\Projekte\dolm\models\gemma-3-4b-it-Q8_0.gguf
```

Then `inspect`, `import` and pin `gemma3-4b-q8_0` as in step 5.

## Smaller quantizations (needed from Phase 1)

Q8_0 comes straight out of the converter. Everything smaller takes two steps:
convert to F16, then quantize with `llama-quantize`. Build that tool from the
same `b11429` checkout, CPU only, so it matches the converter and the runtime:

```powershell
cd C:\Modelle\llama.cpp
cmake -B build -DGGML_CUDA=OFF -DLLAMA_CURL=OFF
cmake --build build --config Release --target llama-quantize
$quantize = "C:\Modelle\llama.cpp\build\bin\Release\llama-quantize.exe"
```

TranslateGemma 4B at Q4_K_M:

```powershell
.venv\Scripts\python.exe convert_hf_to_gguf.py C:\Modelle\hf\translategemma-4b-it `
    --outtype f16 --outfile C:\Modelle\translategemma-4b-it-F16.gguf
& $quantize C:\Modelle\translategemma-4b-it-F16.gguf `
    C:\Projekte\dolm\models\translategemma-4b-it-Q4_K_M.gguf Q4_K_M
```

TranslateGemma 12B (revision `d1b225e1caa17f1ddc7e62065d8637d0923f34e2`, with
its own licence click) at Q4_K_M and Q3_K_M:

```powershell
hf download google/translategemma-12b-it `
    --revision d1b225e1caa17f1ddc7e62065d8637d0923f34e2 `
    --local-dir C:\Modelle\hf\translategemma-12b-it
.venv\Scripts\python.exe convert_hf_to_gguf.py C:\Modelle\hf\translategemma-12b-it `
    --outtype f16 --outfile C:\Modelle\translategemma-12b-it-F16.gguf
& $quantize C:\Modelle\translategemma-12b-it-F16.gguf `
    C:\Projekte\dolm\models\translategemma-12b-it-Q4_K_M.gguf Q4_K_M
& $quantize C:\Modelle\translategemma-12b-it-F16.gguf `
    C:\Projekte\dolm\models\translategemma-12b-it-Q3_K_M.gguf Q3_K_M
```

Pin each result as in step 5. The F16 files take 8 and 24 GB; delete them
once the quantized files are pinned.

These quantizations run without an importance matrix. K-quants don't need
one, and building one would mean choosing calibration text that can't overlap
the test sets. That's why the grid has Q3_K_M where the roadmap first named
IQ4_XS: the i-quants are designed around one, and without it the comparison
would measure the missing matrix more than the format.

## Why the hashes are pinned after the build

Conversion with the same converter version and the same weights produces the
same bytes, so the hash you pin is reproducible: anyone who repeats these steps
gets the same file. What it can't be is checked against Google, because Google
never published a GGUF hash. That's the honest version of "trust on first
use", and it's why the pin goes into its own commit.
