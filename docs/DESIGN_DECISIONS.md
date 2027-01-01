# Design decisions

Decisions that weren't forced, with the reasoning at the time. Entries get
appended, never rewritten: if a later phase reverses one, the reversal gets its
own entry and the original stays.

---

## Phase 0

### The dependency line

Tokenization, GPU kernels, hashing, TOML and argument parsing come from crates.
Prompt formats, the manifest, verification, the engine loop and everything that
decides what happens to user text are written here.

Each dependency, with its reason:

- `llama-cpp-2` (0.1.161): Rust bindings to llama.cpp, which it builds from
  source. llama.cpp is the inference engine; writing one is a different project.
  Default features are off. `openmp` stays on for CPU threading. `common` goes,
  because it pulls in llama.cpp's helper library for its own example programs,
  which dolm doesn't use.
- `sha2`: SHA-256 for model files and template hashes.
- `serde` and `toml`: the manifest and the verification stamps.
- `thiserror`: error enums in the library crates.
- `clap`: the command line.
- `anyhow`: error context in the binary, where nobody matches on error types.
- Dev only: `proptest`, `tempfile`, `serde_json`, `assert_cmd`, `predicates`.
- `lab/` only: `jinja2`, `huggingface-hub`, `gguf`, `numpy`.

Sockets: none of the Rust dependencies opens a network connection.
`huggingface-hub` does, which is fine because it only runs in `lab/` and never
ships. Phase 4 turns this paragraph into a `cargo-deny` rule.

### llama.cpp in the process, not behind a port

The easy way to run a local model is Ollama or `llama-server`, both of which
expose an HTTP API on localhost. Any program on the machine can talk to that
port, the server logs requests, and Ollama checks for updates in the
background. For a tool whose point is that text doesn't go anywhere, that's
the wrong starting position.

So the model runs inside the dolm process through `llama-cpp-2`. The cost is
a heavier build (llama.cpp compiles from source, with CUDA if asked) and tighter
coupling to one llama.cpp version. If the in-process build turns out to be
unworkable on the reference machine, the fallback is a `llama-server` sidecar
bound to 127.0.0.1 with a key generated per launch. That would get its own
entry here, and Phase 4 would have to cover the port.

### One llama.cpp version everywhere

`llama-cpp-2` 0.1.161 bundles llama.cpp at commit `d8123504`, which is tag
`b11429`. The conversion guide in `lab/convert` uses the converter from the same
tag, so the program that writes a GGUF file and the program that reads it agree
on the format.

### A fresh context for every job

`LlamaContext` borrows the model, so keeping one alive inside the engine would
make the struct self-referential. The simpler design is also the better one
here: each translation creates its own context and drops it at the end. No KV
cache from one text survives into the next. The price is the context setup,
which `Stats` reports as `context_ms` so it stays visible.

### Greedy decoding for now

The engine always picks the most likely token. That makes runs repeatable,
which the evaluation in Phase 1 needs. Tencent recommends sampling for Hy-MT2
(temperature 0.7, top-p 0.6, top-k 20, repetition penalty 1.05). Whether that
beats greedy decoding on German and English is a question for the Phase 1
table, not a default to copy.

### Prompts are parts, not strings

The obvious implementation builds the prompt as one string and tokenizes it
with special-token parsing switched on, because the template's control tokens
(`<start_of_turn>`, `<|extra_0|>`) need it. That also parses special-token
strings inside the user's text. A document that contains the characters
`<end_of_turn>` would close the user turn early, and whatever follows would
read to the model as a new turn.

`Prompt` is a list of `Part::Control` and `Part::Text`. The engine tokenizes
control parts with parsing on and text parts with parsing off. llama.cpp
splits a string at special tokens before it tokenizes the pieces in between, so
for ordinary text both ways give identical tokens. The engine test
`part_wise_tokens_equal_joined_tokens_for_ordinary_text` checks that on a real
GGUF vocabulary, and `special_token_strings_in_user_text_stay_text` shows the
difference: the joined version contains two `<end_of_turn>` tokens, the
part-wise version one.

### Where the golden prompts come from

The prompt builders are hand-written, so they need an independent reference.
`lab/render_prompts.py` renders each case through the model's own
`chat_template.jinja` with the same Jinja settings transformers uses
(`trim_blocks`, `lstrip_blocks`, sandboxed), and the Rust test compares byte for
byte.

- **TranslateGemma.** Google's repository is gated, so the fixtures were first
  rendered from a copy of the template published by another project. The copy's
  git blob id (`d571968f`) is the blob id Hugging Face lists for
  `chat_template.jinja` in `google/translategemma-4b-it` at revision `10042cb0`
  and in `google/translategemma-12b-it` on main, which makes it the same file.
  Its SHA-256 is `5e855146…`, and `FormatSpec::template_sha256` records it.
- **Hy-MT2.** Downloaded from `tencent/Hy-MT2-7B` at revision `9b0eb4e8`,
  SHA-256 `788ac16c…`. The instruction inside the user turn ("Translate the
  following text into…") comes from Tencent's README. Both the Python script and
  the Rust code type it in, so the fixtures check the template wrapping
  independently but not that sentence.

`dolm models inspect` hashes the template embedded in a GGUF file and compares
it with the recorded hash, which closes the loop on the reference machine.

### Trimming like Python

TranslateGemma's template runs the text through Jinja's `trim`, which is
Python's `str.strip()`. Python treats U+001C to U+001F as whitespace and Rust's
`str::trim` doesn't, so the builder uses its own predicate. The golden case
`translategemma_strip` starts with U+001F to keep it honest. Hy-MT2's template
doesn't trim, so neither does its builder.

### Hy-MT2's end-of-sequence token can't be trusted

Another project that integrated Hy-MT2 reports that Tencent's GGUF files declare
token 3 as end-of-sequence, and token 3 is a dollar sign. An engine that stops on
the file's declared EOS would cut a translation off at the first `$`. dolm
hasn't confirmed this on the actual files yet, so `FormatSpec::trust_model_eog`
is off for Hy-MT2: only its explicit stop strings (`<|eos|>` and
`<|extra_5|>`) end a generation. `dolm models inspect` prints the declared EOS
and EOT tokens, so the claim gets checked in the Phase 0 checkpoint.

Every stop string has to be exactly one token in the model's vocabulary. The
engine checks that at load time and refuses the model otherwise, because a stop
string that tokenizes into two pieces would never match.

### Hash once, stamp, check cheaply

The reference CPU (Comet Lake) has no SHA instructions, so hashing a 4 GB model
takes several seconds and a 7 GB one longer. Doing that on every launch would
make the app feel broken. `dolm models import` hashes the file once and writes
`<file>.verified` with the hash, size and modification time. Every load compares
that stamp with the manifest and with the file's current size and time.

The gap is a deliberate one: someone who rewrites the file and restores its
timestamp gets past the cheap check. That someone already controls the
machine, which the threat model puts out of scope.

### Upstream and local-build models

Tencent publishes GGUF files with hashes, so those entries are `upstream` and
pinned before anyone downloads them. Google publishes no GGUF files for
TranslateGemma, and third-party uploads have no verifiable origin. Those
entries are `local-build`: the user converts the official weights, the first
import prints the size and hash, and the user pins them in a commit. The
manifest refuses an `upstream` entry without a pin, and import refuses to stamp
any unpinned entry.

### An enum for the families, not a trait

The roadmap sketched prompt formats as a trait. With two families that are both
known at compile time, an enum with a `match` per method is shorter, and the
compiler points at every place a new family has to be handled. A trait would
pay off once families come from a plugin or a config file, which isn't planned.

### SecretText from the first commit

`SecretText` has no `Display`, and its `Debug` shows only the length. It doesn't
zero its memory yet; Phase 4 adds that along with the tests that check it. It
exists now so that no code gets written in the habit of printing user text.

### Two languages

`Lang` has German and English and nothing else, although both model families
cover dozens of languages. Every language in that enum is a direction Phase 1
has to measure. Regional codes such as `en-GB` parse but collapse to the base
language, because the prompts in Phase 0 can't tell the variants apart.

### Context budgets

TranslateGemma's model card says it was tuned on inputs of about 2K tokens, and
Tencent's README gives 8192 tokens for Hy-MT2. `FormatSpec::context_tokens`
records both, and Phase 0 refuses longer inputs with an error that says
splitting comes in Phase 2. The context window itself defaults to 4096 tokens,
which leaves TranslateGemma room for an answer as long as its input.

### Threads and VRAM

The engine uses half the logical cores by default. On a hyper-threaded CPU that
is the number of physical cores, which is where llama.cpp's CPU path usually
peaks. VRAM use is the drop in free GPU memory across the model load. Other
programs allocate memory too, so the CLI labels the figure as an estimate.

### A random-weight model for CI

The real models are gigabytes and need a licence click. `lab/make_tiny_model.py`
writes a 2-layer llama-architecture model of about 500 KB with a fixed seed and
a vocabulary that holds both families' control tokens. It translates nothing,
but llama.cpp loads, tokenizes and decodes with it exactly as with a real model,
so CI runs the real backend end to end.

### CUDA for one architecture

`.cargo/config.toml` sets `CMAKE_CUDA_ARCHITECTURES=75`. llama.cpp otherwise
compiles its kernels for a list of GPU generations, which multiplies a build
that's already slow. The reference GPU is compute capability 7.5, and the
setting does nothing for CPU builds. An environment variable of the same name
overrides it.

### Minimum Rust version

The workspace uses edition 2024 and declares Rust 1.88, the oldest compiler
that builds the current dependency versions (`sha2` 0.11 and `proptest` 1.12
need it). `cargo +1.88 check --workspace --all-targets` passed when this was
written.

### Hy-MT2's `$` is real

`dolm models inspect` on `Hy-MT2-7B-Q4_K_M.gguf` shows the declared EOS as
token 3, `"$"`, and EOT as token 127960, `<|eos|>`. So the report was right, and
`trust_model_eog` stays off for Hy-MT2. Nothing in Phase 0 translated a dollar
amount, though. Phase 1 adds sentences with `$` to the test set so the stop
logic gets exercised on the real model and not just reasoned about.

### Control-token strings in the input get masked

Part-wise tokenization did its job on the reference machine: a text that spells
`<end_of_turn>` and `<start_of_turn>model` reached both models as plain text,
and neither answered the injected instruction. TranslateGemma still failed in a
different way. It translated the first sentence, emitted a real `<end_of_turn>`
and stopped, and dolm reported a normal stop. Two of three sentences vanished
without a warning.

The tokenizer can't fix that. The model sees the characters and imitates them.
So Phase 2's placeholder masking also covers strings that spell one of the
family's control tokens, and the pipeline flags a segment whose translation is
much shorter than its source. Hy-MT2 translated the same input in full and kept
the markup verbatim, which makes it a useful comparison in Phase 1.

---

## Phase 1

### New dependencies

- `serde` and `serde_json` in `dolm-cli`: `dolm bench` reads test sets and
  writes hypotheses and run records as JSON. JSON Lines, because the lab's
  Python side reads it with nothing but the standard library. Neither opens a
  socket.
- `lab/` only: `sacrebleu` for chrF++ and BLEU, with the signatures that make
  them reproducible; `pytest` for the lab's tests; and, in a separate
  `comet` dependency group, `unbabel-comet` 2.2.7 and PyTorch.

`unbabel-comet` 2.2.7 pins `numpy` below 2.0 and `huggingface-hub` below 1.0,
so the whole lab moved down to those and to Python 3.12, the newest version
with `numpy` 1.x wheels. The tiny test model comes out byte for byte the same.
PyTorch on Windows comes from PyTorch's own CUDA 12.6 index, because PyPI only
carries CPU builds for Windows. Sockets: `huggingface-hub` and COMET download
from Hugging Face, which is fine for tools that never ship.

### The control model is TranslateGemma's own base

The roadmap named Gemma 4 E4B or Qwen 3.5 9B as the general model to compare
against. Both would answer "is a translation model better than some general
model", which mixes the tuning with everything else that differs: the base,
the size, the tokenizer, the prompt.

Gemma 3 4B is the model TranslateGemma 4B was tuned from. dolm gives it
TranslateGemma's exact prompt: Gemma 3's chat template wraps a plain user
message in the same turn markers, so the rendered prompts come out identical,
and the golden fixtures for both families prove it byte for byte. Both models
get converted by the same converter at the same quantization. What's left to
differ is the weights, and the difference in score is what the translation
tuning bought.

### Q3_K_M instead of IQ4_XS for the 12B model

The roadmap paired TranslateGemma 12B Q4_K_M with IQ4_XS. The i-quants are
built to use an importance matrix, and making one means picking calibration
text that can't overlap the test sets. Without it, IQ4_XS would measure the
missing matrix as much as the format. Q3_K_M needs no matrix and answers the
same question: is a smaller 12B that fits more of itself on the GPU faster,
and what does it lose?

### The test sets stay out of the repository

WMT24++ carries a canary string so it stays out of training data, and FLORES+
asks people not to repost its text where crawlers can read it. So the
repository holds `lab/testsets/testsets.json` instead: the dataset revision,
the segment ids and a SHA-256 of the file `testsets.py` builds. Anyone with
access to the sources rebuilds the same bytes or gets a hash mismatch.

Each public set is 300 segments, drawn once with a fixed seed and spread over
the source's domains in proportion to their size. FLORES+ is gated and its ids
weren't visible when the code was written, so its draw happens on the first
fetch and gets pinned the way a locally built model does: `fetch --pin`, then
a commit of its own.

The in-house sets are 20 segments per direction in the registers dolm is for,
plus two segments per direction that spell control tokens. Claude drafted
them, so their references needed a native speaker's review before their
scores could count. They got it before Phase 1 closed and came through
unchanged, so the hashes in `testsets.json` still hold. Twenty segments make a
smoke test, not a ranking: they catch a model
that falls apart on contract language or drops text after a control token.

### How dolm bench measures

The model loads once per run, and each segment then goes through the normal
`translate` path: a fresh context, greedy decoding, the same stop rules as the
CLI. Speed totals are summed over segments (all generated tokens over all
generation time), not averaged per segment, so long segments count for what
they cost. Time to first token includes creating the context and processing
the prompt, because that's what a user waits for.

Peak VRAM gets sampled once per segment, at the first token, while the
context is alive. It's the drop in free GPU memory since just before the
load, so it covers weights and KV cache together. Other programs can move the
number a little, the same caveat as in Phase 0.

The bench context is 2048 tokens. The longest test segment is under 1000
characters, so that leaves room for prompt and answer, and a smaller KV cache
leaves more VRAM for the 12B model's layers.

On Windows the NVIDIA driver can quietly spill GPU allocations into system
memory when VRAM runs out. That doesn't fail; it just gets slow. So the GPU
layer count for a model that doesn't fit isn't "as many as load": it's the
count where `grid.py sweep` shows the best speed.

### What gets committed

Hypotheses and per-segment timings stay in `lab/runs/`, which git ignores.
They're large, they contain test set text, and they can be rebuilt. The
results table and `summary.json` (every number in the table, plus the run
records and metric signatures behind it) get committed.

### Scores come with intervals

Every COMET score carries a bootstrap 95% interval over its segments. Two
models whose intervals overlap aren't ranked by this table, whatever the
means say. With 300 segments, small differences in COMET are noise, and the
decision in the checkpoint has to say which differences it relies on.

### Speed comes from its own pass

The first full grid run reported TranslateGemma 4B at 3.5 tokens per second.
Phase 0 had measured 58, and the same run processed prompts at over 3000
tokens per second, so the weights were on the GPU. A 20-segment bench on a
cool machine got 55.5. The code was fine; the laptop wasn't.

An `nvidia-smi` log over a second full run showed the pattern. Under load the
GPU draws about 88 W and reaches 84 to 87 °C within 7 to 30 minutes. Then it
drops to P5: 300 MHz on the core and 810 MHz on the memory, down from 6000.
It stays in P5 as long as the load lasts, for hours, even after it has cooled
back down to the 50s. Only going idle resets it. Decoding reads every weight
once per token, so its speed follows memory bandwidth, and the models that fit
on the GPU entirely ran six to seven times slower.

So the table takes its speed from `grid.py speed`: 30 WMT24++ segments per
model, each model started once the GPU is at 60 °C or cooler, with the GPU
sampled every two seconds. A model that was busy on a low memory clock gets
marked as throttled. None of the seven was. The long runs still matter for
quality: the second one matched the first on all 4480 segments, as greedy
decoding should. Their run records stay in `summary.json` as recorded, so
most of their speed fields show throttled numbers. Only the `speed` entries
count for speed.

### No published numbers next to the table

The roadmap allows quoting published scores beside the table as long as each
carries its source. This checkpoint quotes none. The TranslateGemma and
HY-MT1.5 reports evaluate unquantized weights on whole test sets and language
pairs of their choosing, with their own prompts and metric versions. Any of their numbers would sit next to
ours and invite a comparison neither supports.

### The default model is Hy-MT2 7B at Q4_K_M

Hy-MT2 7B Q4_K_M has the highest mean COMET on both public sets, 0.831 into
German and 0.899 into English. Its intervals clear both TranslateGemma 4B
builds in both directions and the Gemma 3 control into German. Into German the
margin over TranslateGemma 4B is thin: 0.0001 between the intervals for Q4_K_M
and 0.0004 for Q8_0. Into English Gemma 3's interval reaches 0.0002 into
Hy-MT2's, so that pair isn't ranked. Hy-MT2 cut no segment short, and two of
the in-house segments carry dollar amounts, so stopping on explicit strings
instead of the declared `$` end-of-sequence holds up on the real model. It
runs at 48.7 tokens per second with the first token after 103 ms and a peak of
4.85 GiB, which leaves about 1.4 GiB of headroom on the reference GPU.

Two things count for it beyond the table. Its prompt is shorter: the 30
segments of the speed pass came to 2631 prompt tokens against 4170 for the
Gemma-based models, and its context budget is 8192 tokens against
TranslateGemma's 2048, which Phase 2 will want. And it's Apache 2.0, where
TranslateGemma comes under the Gemma Terms of Use.

What it costs against the best row in each column:

| Column | Best row | Best value | Hy-MT2 7B Q4_K_M |
| --- | --- | ---: | ---: |
| COMET en-de | Hy-MT2 7B Q6_K | 0.832 | 0.831 |
| COMET de-en | Hy-MT2 7B Q4_K_M | 0.899 | 0.899 |
| tok/s | TranslateGemma 4B Q4_K_M | 75.0 | 48.7 |
| First token | TranslateGemma 4B Q4_K_M | 93 ms | 103 ms |
| Peak VRAM | TranslateGemma 4B Q4_K_M | 3.13 GiB | 4.85 GiB |
| Load | TranslateGemma 4B Q4_K_M | 2030 ms | 3264 ms |

On quality it gives up nothing the intervals can see. On cost it gives up a
third of the speed of the fastest build, 1.7 GiB of VRAM and a bit over a
second of load time. A 100-token answer takes about 2.1 seconds instead of
1.3, which is a fair price for the step up in COMET.

### No quality mode

The roadmap asked for a second, slower "quality mode" model. Nothing in the
grid earns the slot. TranslateGemma 12B Q4_K_M scores lower means than
Hy-MT2 7B Q4_K_M in both directions, its intervals overlap Hy-MT2's, and it
runs at 7.3 tokens per second with 6.21 GiB of VRAM, because 20 of its 48
layers stay on the CPU. Q3_K_M fits 38 layers and gets to 13.3, with the same
result on quality. Hy-MT2 at Q6_K matches Q4_K_M to within about 0.001 COMET
and costs a quarter of the speed and 1.5 GiB more. The slot stays empty until a
candidate beats the default with intervals that don't overlap.

### What the translation tuning bought

TranslateGemma 4B Q8_0 and its base, Gemma 3 4B Q8_0, ran with the same
prompt at the same quantization. Into German, TranslateGemma scores 0.811 COMET
against 0.794, but the intervals overlap (0.801 to 0.821 against 0.783 to
0.805), so by this project's own rule the table doesn't rank them. Into
English they're level, 0.889 and 0.890. chrF++ even favours the base model
slightly into German, 53.2 against 52.9. At 4B and for German and English, the
tuning didn't buy a difference these test sets can show.

### Q4_K_M is enough at this size

TranslateGemma 4B at Q4_K_M scores within 0.002 COMET of Q8_0 on both public
sets and runs 32% faster in 1.5 GiB less. Hy-MT2 7B at Q4_K_M and Q6_K are
within about 0.001. Neither family loses anything measurable at Q4_K_M.

### The 12B layer counts weren't measured again

The 12B models got their GPU layer counts (28 for Q4_K_M, 38 for Q3_K_M) from
sweeps that ran before `grid.py` knew about the throttling, and some tries may
have run throttled. Neither 12B build wins on quality, so a better layer count
wouldn't change the decision, and the sweeps weren't repeated.

---

## Phase 2

### New dependencies

- `unicode-segmentation` (1.14) in `dolm-segment`: the Unicode sentence
  boundary rules (UAX #29). Writing those tables by hand would be busywork,
  and they're the part of sentence splitting that isn't language knowledge.
  The abbreviation list on top of them is written here.
- `pulldown-cmark` (0.13, default features off) in `dolm-segment`: a
  CommonMark parser with source offsets for every event. Markdown parsing
  is a project of its own; deciding which parts of a parsed document go to
  the model is the part that's written here.
- `dolm-engine` in `dolm-segment` without its default features, so the
  segmentation crate builds and tests without llama.cpp.
- Dev only: `serde_json` in `dolm-segment`, for the test that reads the
  lab's protection sets.

Neither new crate opens a socket or reads a file.

### The pieces cover the source byte for byte

Every splitter returns pieces that tile its input: text to translate and text
to keep, in order, with nothing added or dropped. Reassembly is then just
concatenation, and the property tests can check the strongest claim there is:
with an engine that echoes its input, the whole pipeline returns the source
unchanged, masking, chunking and line prefixes included.

### A paragraph is the largest unit

Chunks never cross a paragraph, a heading or a table cell, even when two
short paragraphs would fit in one prompt. A model that gets two paragraphs
may merge them, and then there's no telling which output belongs to which
source. Inside a paragraph, sentences get packed up to the budget. The
document-level lab run compares that with one sentence per chunk.

### Numbers and dates get checked, not masked

The roadmap planned to mask numbers with units and dates. They can't go to the
model as placeholders, because a correct translation changes them: "13.2 g/dL"
is "13,2 g/dL" in German, and "14 March 2027" is "14. März 2027". Phase 1's
in-house references do exactly that.

So the pipeline reads every number in the source and in the translation, each
the way its own language writes numbers, and compares the two as values. A
numeric date counts as its parts and a month name as its number, so
"14.03.2027" and "March 14, 2027" match. A number the target language can't
read gets a second try in the other language's convention: a model that
leaves "1.250,50" alone in English hasn't changed the value. "1,250" is the
exception. In English it reads as 1250, and a German 1,25 written that way in
an English text would mislead a reader, so it gets flagged. A mismatch never
stops the translation; it becomes a flag.

The first 20-page lab run raised six number flags, and all six were wrong.
Three rewrites that translators make all the time now count as a match:

- "Jan. 13" and "13. Januar". Short month names count when a full stop
  follows them, and month names in capitals count too. English "may" still
  doesn't, in any spelling but "May" and "MAY".
- "10:26 PM" and "22:26 Uhr". An hour matches the same hour plus 12, but
  only when the English side says "p.m." or "PM" somewhere. Without that,
  "6 days" against "18 Tage" is still a change.
- "1981-87" and "1981 bis 1987". A two-digit number matches a year from the
  1900s or 2000s that ends in it.

What's left after that is worth a look. On the document set it's "0500"
against "05:00", "24/7" against "rund um die Uhr", and a "2009" that the
model replaced with "dieser" the second time round. Each of those is right,
but each also changes what a reader sees, and the check can't tell that
apart from a dropped number.

### Control tokens stay masked, even in the second pass

When a placeholder goes missing, the chunk goes through again with the
protected spans written out. Control-token strings are the exception. They
stay placeholders in the second pass, and they never appear in the context
either, because the failure they cause (the model emits the real token and
stops) is worse than a lost placeholder. If their placeholder gets lost
twice, the flag says so and the output lacks them.

### Placeholder look-alikes get masked too

Text that already looks like a placeholder, in any of the four styles, is
protected like a URL. Otherwise a translation file's own `{0}` or `<x1/>`
would read as one of dolm's placeholders on the way back. Matching on the way
back tolerates the two changes models make most: spaces inside the brackets
and, for `<x1/>`, a capital X.

### The chunk gets a third of the room

A job needs room for the prompt template, the context, the chunk and the
answer. The answer limit is twice the chunk plus 32 tokens: German runs longer
than English in tokens, and a short chunk still gets room to finish. So the
chunk gets a third of what's left after template, context and that slack,
capped by `--chunk-tokens`. With Hy-MT2 in a 2048-token window and 256 tokens
of context that leaves a little under 600 tokens, more than the default cap
of 512. The cap on the answer also stops a model that loops, which a fixed
cap per document couldn't.

### Context comes from the source

Hy-MT2's model card documents a prompt with background information. dolm puts
the source text that precedes the chunk there, trimmed from the front to
`--context-tokens`, with protected spans written out and control tokens
left out. The translation of the preceding text would carry the model's own
mistakes forward, and the source is what a human translator rereads.
TranslateGemma's format has no such slot, so the engine reports that it takes
no context and the pipeline doesn't send any. The golden fixtures cover the
context prompt the same way as the others.

### Markdown: emphasis stays in the text

Headings, list markers, table pipes, code blocks and HTML blocks stay out of
the model's sight. Emphasis can't: it wraps words, and the words move during
translation. So `*` and `_` go to the model with the text, and the pipeline
compares the parsed structure of source and translation afterwards, unit by
unit and for the whole document. Link targets, code spans and inline HTML go
as placeholders. One case breaks: a link written `[text]` or `[text][]` uses
its text as the reference label, so translating the text breaks the link.
The structure check flags it.

### Block markers in a translation get escaped

A model doesn't know its answer goes back into Markdown. In the first long
run, "JANUARY 14th, 10:26 PM, 2543." came back as "14. JANUAR, 22:26, 2543.",
and at the start of a paragraph that's an ordered list starting at 14. The
structure check caught it, but the document was already wrong.

So the pipeline looks at the start of every line of a translated unit. If it
finds a list, heading, quote, rule or fence marker there, and the same line
of the source didn't start with one, it puts a backslash in front: `14\.`,
`\-`, `\#`. CommonMark renders the escaped character and drops the
backslash, so the reader sees the date. A source line that already started
with a marker, such as "1986. That year" in the middle of a paragraph, where
it can't start a list, stays as the model wrote it, so an echo still gives
the source back byte for byte. Plain text is left alone.

### Streaming per unit

The sink gets a unit's translation once all its chunks are back and checked,
not token by token. Placeholders only get resolved once a chunk is complete,
and a second pass would have to take back text that was already shown.
Cancellation still stops between tokens, since the engine checks for it before
every token, and the result holds every unit that finished.

### Flags instead of failures

A lost placeholder, a changed number, a translation under half the length of
its source, a structure change or a chunk that hit its token limit each
become a flag with the unit's position in the source. The CLI prints them
with line numbers and never quotes the text. Failing the whole document over
one paragraph would be worse for the person reading it, and the app in
Phase 3 can show the flags next to the paragraphs they're about.

### Paragraphs up to 512 tokens

The lab translated 15 whole WMT24++ documents, 185 paragraphs, five ways. By
paragraph the pipeline scored COMET 0.833, the same as Phase 1's one segment
at a time, and chrF++ 54.2 for both. One sentence per chunk scored 0.827 and
53.7. The roadmap asked for the chunked translation to land within a stated
tolerance of the sentence-by-sentence one. The tolerance is 0.01 COMET, about
half the width of these intervals, and chunking comes out 0.006 ahead, not
behind. Sentences also cost 43% more prompt tokens, since every chunk repeats
the template.

No paragraph in either lab document came near 512 tokens, so every paragraph
went out as one chunk, and the sentence packing inside a paragraph only ran in
the unit tests. The cap stays at 512. It's under what the window allows
for Hy-MT2 even with context, and a larger cap would only matter for
paragraphs longer than anything the lab had.

### Placeholders stay on, as `[[1]]`

All four styles brought back every protected string, 32 of 32 into German and
33 of 33 into English, and none needed a second pass. Their COMET means sit
within 0.006 of each other, well inside the intervals. `[[1]]` stays, since it
was already the default and costs the fewest prompt tokens with `{1}`: 1007
on the English set, against 1081 for `⟦1⟧`.

Without masking the means were higher: 0.915 against 0.905 into German, and
chrF++ 79.5 against 76.3. The intervals overlap, and the gap comes from word
choice next to the placeholders ("an" instead of "auf" before an IBAN, say),
measured against references Claude drafted from the unmasked text. The
unmasked run also turned `kaution@example.at` into `caution@example.at`. A
translation can survive a slightly stiffer preposition. It can't survive a
changed e-mail address, so masking stays on.

### Context stays off

256 tokens of preceding source as context moved COMET from 0.833 to 0.836 by
paragraph and from 0.827 to 0.832 by sentence, both inside the intervals.
chrF++ went down, from 54.2 to 53.8 by paragraph, and the output got longer:
the length ratio against the references rose from 1.028 to 1.046. Each chunk
carries its context too, so paragraphs with context took 3.1 times the prompt
tokens. That's not worth a default. `--context-tokens` stays for Hy-MT2, for
anyone who wants to try it on their own documents.

### The engine error for long inputs

Phase 0's `TooLong` error said splitting would come in Phase 2. It now says
the document pipeline splits longer texts. The engine still refuses an input
over the family's budget; only callers that skip the pipeline can hit it.
