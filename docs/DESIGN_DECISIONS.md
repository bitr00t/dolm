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

## Phase 3

### New dependencies

- `tauri` (2.13) and `tauri-build` (2.8) in the new `dolm-app` crate: the
  window, the webview and the IPC between the two. No Tauri plugins at all.
- `whatlang` (0.18) in `dolm-app`: language detection from trigram
  statistics, offline and without a model file. It's asked to choose between
  German and English only.
- `toml` (1.2) and `serde` in `dolm-app`, for the settings file. `toml` was
  already in the tree through `dolm-models`.
- Dev only in Rust: Tauri's `test` feature for the IPC tests, `tempfile` and
  `serde_json`.
- On the npm side, `svelte` and `@tauri-apps/api` are the only packages
  whose code ends up in the window. Everything else is build and test
  tooling: Vite, TypeScript, svelte-check, Vitest with jsdom and Testing
  Library, the Tauri CLI, and WebdriverIO for the end-to-end tests. All of
  them are pinned to exact versions in `app/package.json`, and
  `package-lock.json` pins the rest.

None of the new Rust crates opens a socket or reads a file on its own.

### The app needs Rust 1.92

Tauri 2.13 and its webview crate need Rust 1.92, so `dolm-app` says so in its
own `rust-version`. The rest of the workspace stays at 1.88. The CLI and the
library crates don't get a newer minimum just because the window exists.

### No plugins, one permission

The window can call dolm's own commands and listen for events, and that's
all. Its capability file grants `core:event:allow-listen` and
`core:event:allow-unlisten`. There's no file system plugin, no shell, no
HTTP client, no dialog. The pieces that would usually come from a plugin are
small enough to do without:

- Copy uses the webview's own `navigator.clipboard`.
- A dropped file arrives as a path through Tauri's drag-and-drop event. The
  `open_file` command reads it, and only if it ends in `.txt`, `.md` or
  `.markdown`, is at most 5 MB and is valid UTF-8. The page itself never
  gets file access.

Tauri only lets the app's own page call commands. The IPC tests check that a
request from any other origin gets refused.

### The content security policy blocks the network

A webview can fetch whatever it likes unless something stops it. The CSP
does: `default-src 'self'`, no inline scripts, and `connect-src` allows only
Tauri's IPC. `freezePrototype` is on and `withGlobalTauri` off, so a script
that did get in would find neither a patched prototype chain nor the Tauri
API on `window`. The Vite dev server on `localhost:5173` exists only for
`tauri dev`. A release build embeds the files and serves them itself.

Phase 4 tests this. The CSP is the claim, not the proof.

### The manifest is compiled in

The app embeds `models.toml` with `include_str!`. A window has no working
directory worth relying on, and a manifest next to the executable would be
one more file someone could swap. Changing a pin now means a new build,
which is how it should be.

The models directory is the one thing that's configurable: by default
`models` in the app's data directory, or whatever the settings name.
`DOLM_MODELS_DIR` wins over both, for the tests and for pointing the app at
the directory the CLI uses.

### One thread owns the model

A worker thread holds the engine and takes messages from a queue: load a
model, or run a job. The commands only queue work and return, so the UI
never waits on the model. Loading drops the current model before it starts
on the next one, which keeps a single model in memory. An 8 GB card has no
room for two.

Each job gets a cancel token when it's queued, not when it starts. Cancel
therefore works on a job that's still waiting behind another one. The
status (which model, loading, the last job's numbers) sits behind a mutex
of its own, so the status bar can read it while a job runs.

Switching models is explicit. Picking one in the status bar does nothing
until you press Load. At start the app loads the model from the settings,
but only if `dolm models import` or the settings dialog has checked its
file. An unchecked file waits for you.

### Long commands don't block the window

Tauri runs synchronous commands on the main thread, the same one that
draws the window. `translate` and `cancel` return right away, so they can
stay synchronous. Loading a model and hashing a model file take seconds to
minutes, so `load_model` and `import_model` are async and do their waiting
on Tauri's blocking pool.

### Text streams per unit

The job sends its text back over a Tauri `Channel` as each unit finishes,
the same units Phase 2 streams in the CLI. Per token would be smoother to
watch, but the pipeline checks each unit before it's final, and a unit that
gets retried would have to be taken back on screen.

`JobEvent`, the type that carries the text, doesn't implement `Debug`, and
neither do the job or an opened file. A stray `{:?}` in a log line can't
print a translation because it won't compile.

### Detection follows until you choose

The app guesses the source language 400 ms after the last keystroke and
turns the direction to match. It needs at least 12 letters and a reliable
answer from `whatlang`; anything less leaves the direction alone. Once you
swap or pick a language yourself, detection keeps quiet until you clear
the panes. Swap also moves a finished translation over to the source, so
you can translate it back.

### The settings file has no place for text

`settings.toml` holds the model, the models directory, GPU layers, the
context size, the default direction, whether to detect, and the theme.
The struct refuses unknown keys, and a test fails if a key gets added
without updating the list. There's no history, no last source text and no
window title that could carry a file name.

A broken file gives the defaults and a notice in the status bar. The app
doesn't rewrite it until you save, so a typo doesn't cost you the rest of
the file.

### No GPU clock in the status bar

Phase 2's notes asked for a warning when the GPU drops to its low clock.
Reading clocks means loading NVIDIA's management library at run time, one
more native library in a process that holds confidential text, and it would
only help on NVIDIA cards. The status bar shows the progress per unit while
a job runs and the speed of the last job after it, which tells the same
story a little later. If that turns out not to be enough, it's a small
change with a clear cost.

### Three layers of tests

- Vitest renders the Svelte components in jsdom against a fake of the Rust
  side, so the UI's logic runs without a window.
- The Rust tests call the real commands by name with JSON arguments through
  Tauri's mock runtime, on the mock engine.
- The end-to-end smoke test drives the built app through `tauri-driver`, on
  the mock engine, in CI under Xvfb.

The latency spec is the same machinery with a real model and a long
document. It measures in the page, from a key event's timestamp to the next
frame, because that's the part the app can make slow.

### The worker thread is enough

The latency measurement asked whether a job on another thread still slows
the window down. It doesn't. During the 20-page document every key reached
the screen within 6.2 ms, with the 95th percentile at 4.6 ms against 4.5
at rest. So there's no second process for the engine, no lowered thread
priority and no batching of the events that carry text. If a slower
machine or a bigger model changes that, the spec in `app/e2e` measures it
again.

### What the webview keeps is Phase 4's question

WebView2 and WebKitGTK keep a profile of their own: caches, local storage,
crash dumps. dolm doesn't use local storage, but that's not the same as
knowing nothing lands there. Phase 4's leak tests look at those
directories after a session, and that's where the answer belongs.

## Phase 4

### New dependencies

- `zeroize` (1.9) in `dolm-core` and `dolm-app`, without default features.
  It overwrites memory in a way the optimizer isn't allowed to remove.
- `windows-sys` (0.61) in `dolm-app`, on Windows only, for the clipboard.
- A new crate, `dolm-leakcheck`, that only the tests use. It brings `clap`
  and `anyhow` (both already in the tree through the CLI), `memchr` for the
  search, `serde_json` for its output, and `windows-sys` on Windows for the
  socket tables and the process list.
- Dev only: `trybuild` for the compile-fail suite, and `tracing` and
  `serde_json` in `dolm-core`, so the suite can show that they refuse a
  `SecretText`.
- `cargo-deny` (0.22.3) is a tool CI installs, not a dependency.

### The bans cover the app too

The roadmap exempted the app from the dependency bans and asked for its
exceptions to be listed. dolm does it the other way round: the bans apply to
every crate, and `deny.toml` names each crate that may still bring a banned
one, with the reason. Today that's `tokio` through Tauri and `dbus` through
`tao` on Linux. A new path to either of them fails the check, even through
Tauri. So does `tokio` with its `net` feature, from anywhere.

The check runs for the three desktop targets only. Tauri's mobile targets
pull in `reqwest`, and dolm doesn't build for them.

### Clippy covers the standard library

cargo-deny sees crates, and `std::net` isn't one. `clippy.toml` forbids the
socket types and `std::process::Command`. Starting another program is a way
out too: `curl` would be happy to send the text anywhere. The tests that
start dolm's binaries allow the lint at the top of the file, so each
exception is one line that's easy to find.

### llama.cpp's downloader stays out of the binary

`llama-cpp-2` turns on the `common` feature of `llama-cpp-sys-2` without a
way to turn it off, so every build compiles llama.cpp's `common` library.
Among other things it holds the code behind llama.cpp's `-hf` option, which
downloads models over HTTP. dolm uses nothing from it, and a static library
only adds the object files something refers to, so none of that code ends
up in `dolm` or `dolm-app`. A test in each reads the binary and looks for
strings from the downloader, so a change that pulls it in fails. Patching
the crate to skip `common` would have been tidier and a lot more to keep up.

### No override for an unverified model

The roadmap allowed loading a model outside the manifest with an explicit,
logged override. dolm has no override. An override is a switch someone
flips once and forgets, and the log line that records it is one more place
to look. Adding a model to `models.toml` takes a few lines and writes the
hash down, which is the point of the manifest.

### One checker, two harnesses

The checks live in a small program, `dolm-leakcheck`, with a `scan` and a
`sockets` command and JSON output. The CLI's leak test links it as a
library, the app's suite in Node calls it as a program. Both use the same
code to decide what counts as a leak, and that code has its own unit tests.
Writing the checks twice, once in Rust and once in JavaScript, would have
meant two sets of bugs.

### Scan everything that changed, not a list of places

The first idea was a list of directories: app data, config, the WebView2
profile, temp. It would have been wrong as soon as a webview update moved
something. The scan looks at every file under home and temp whose
modification time is after the start of the run. It doesn't need to know
where anything lives. It's slower on a busy machine, but the marker is random,
so every hit is a real one.

The marker is plain letters, so the model copies it into the translation
unchanged. One search then covers the source and the translation, and the
suite fails if the marker didn't make it through, instead of passing
without having looked. The scan looks for UTF-16LE as well as UTF-8, because
Windows and WebKit store strings that way. The drill that writes to
`localStorage` showed it: WebKitGTK had the marker in UTF-16, and a UTF-8
search would have missed it.

### Drills need a feature and a variable

A drill build leaks on purpose, so it mustn't be possible to ship one by
accident. The leaking code only exists with the `leak-drill` cargo feature,
and even then it does nothing unless `DOLM_LEAK_DRILL` names a drill. A test
in each crate reads the normal binary and fails if the name of the variable
is in it.

### Sampling, and strace where it's cheap

Listing sockets every 20 ms can miss a short one. On Linux, strace sees
every `socket` call, so the CLI's test uses it when it's installed and CI
installs it. For the app it buys less: with WebDriver attached, WebKit opens IPv4
sockets on loopback for the automation, so the trace would need the same
exception as the sampling, with less to go on, since a `socket` call has
no port yet. Windows would need ETW and an administrator. The sampling and the
network-free runs have to cover that.

### No network in CI, a firewall rule at home

CI runs the leak suites in a network namespace with nothing but loopback.
That's stricter than a firewall rule and needs only `sudo`, which the
runners have. On Windows a namespace doesn't exist, so the reference laptop
uses an outbound block rule for the two executables, as the roadmap said.

### WebDriver gets one exception

With WebDriver attached, WebKit listens on a loopback port for the
automation and connects to it. The socket check allows exactly that: a
loopback listener and loopback connections to its port. Everything else
fails, and the first check of each run, before WebDriver exists, allows
nothing.

### SecretText grows by hand

`String` reallocates when it grows and frees the old buffer without clearing
it. `SecretText::push_str` moves the text to a buffer at least twice the
size itself and zeroes the old one. That's the only method that grows it.
`into_exposed` hands the buffer over without zeroing, which its name is
meant to say.

### The clipboard on Windows belongs to the app

In Phase 3 the webview copied, through `navigator.clipboard`. A webview
can't mark the copy as private, so on Windows the app copies through the
Win32 clipboard now, about 150 lines on `windows-sys`, and sets the formats
that keep the copy out of the history and the cloud clipboard. The delay
before it clears is a setting (30 seconds by default, 0 keeps the copy),
and the clear only happens if the clipboard's sequence number is still the
one from the copy. Emptying the clipboard after the user copied something
else would lose their data, which is worse than leaving a translation
there.

On Linux and macOS the webview still copies, without a clear. Neither has a
standard way to keep a copy out of a clipboard manager, and clearing after
a delay on X11 or Wayland means owning the selection until then. It can come back if someone
needs it.

### Content protection is on by default

Screen sharing in a meeting is the easiest way for a confidential text to
reach someone it shouldn't. The window is created protected, so even the
first frame stays out of a capture, and a setting allows capture for bug
reports. On Linux the setting does nothing.

### WebView2 gets three switches

The first Windows run of the leak suite failed before it translated
anything. A few seconds after start, WebView2's browser process opened HTTPS
connections to `substrate.office.com`, a Microsoft 365 service, and got a
401 back. Nothing of dolm's was in them, because there was no text
yet. It's still a connection the app promises not to make.

Finding out what it was took a few rounds. Chromium's network log of the
run showed a WPAD lookup but not the HTTPS calls, and switching off
background networking, component updates and the proxy changed nothing.
Windows' ETW trace named the host and showed the calls going through
WinINet. Edge keeps the names of its switchable features as text in
`msedge.dll`, so the next step was to take the 325 that sound like sign-in,
accounts or Office and switch them all off. That stopped it. Shrinking the
list step by step came down to `msOneAuthWAM` and `msForceOneAuthWAM`,
which have to be off together. With `msOneAuthWAM` off alone, the calls
still happen.

So the window config passes
`--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,msOneAuthWAM,msForceOneAuthWAM --no-proxy-server`.
The first three are what wry sets when the app sets nothing, and setting
the option replaces them, so they're repeated here. `--no-proxy-server`
stops the WPAD lookup; dolm has nothing to send through a proxy.

These are undocumented names and WebView2 updates itself, so this can
break without any change in dolm. The Windows leak suite is what notices,
and the threat model says so.

### What the webview keeps, answered

Phase 3 left this open. On Linux the leak suite found nothing from dolm in
WebKitGTK's profile after a run, and the `localStorage` drill showed that
it would have seen text there: WebKitGTK keeps it in SQLite, as UTF-16.

WebView2 gives the same answer. After the run with the real model, no file
in its profile held the marker. The drill's entry turned up in the log file
of the profile's LevelDB database, `Local Storage\leveldb\000003.log`, in
plain bytes. One thing differs from Linux: under WebDriver, `msedgedriver`
starts WebView2 with a new profile in a temp folder, not the app's own. The
scan covers temp, so the check holds, but the profile it looked at was
brand new, never one with months of use behind it. Since dolm never
calls the storage APIs, that shouldn't matter, and the threat model lists
it anyway. [`CHECKPOINT.md`](CHECKPOINT.md) has the numbers.

## Phase 5

### New dependencies

- `roxmltree` (0.21) in the new `dolm-glossary` crate, for TBX. It reads
  XML into a tree and does nothing else. It never fetches an external DTD
  or entity, and its only dependency is `memchr`, already in the tree.
- No CSV crate. The format a glossary needs (a header, a guessed
  separator, RFC 4180 quotes, comment lines) takes about 100 lines.

### A crate for the glossary

The glossary touches the CLI, the pipeline and the app, and it's the first
thing in dolm that reads a file format somebody else defined. It gets a
crate of its own, with no knowledge of engines or prompts: it loads a file
and answers "which terms are in this text, and where". The pipeline decides
what to do with the answer.

### Entries work both ways, and every listed term counts

A term base describes concepts, not directions, so one entry serves German
to English and back. The first term per language is the one dolm asks
for and pins. The others are accepted by the check, because a company
that lists "NDA" next to "non-disclosure agreement" is fine with either.
The price is that a glossary can't say "accept this, but never ask for
it" beyond the order. No real glossary has needed that yet.

### Word rules, not a stemmer

A proper German lemmatizer needs a dictionary, and a dictionary is a large
download that dolm would have to pin and ship. The rules dolm uses instead
fit on a page: a list of endings per language, a rule for adjectives and one
for compounds. [`GLOSSARY.md`](GLOSSARY.md) lists them with what they miss.
Umlaut plurals are the biggest gap. A user can close it for one term by
listing the plural as a second form, which a stemmer wouldn't let them do
for its own mistakes.

Compounds count only in translations. "Mietvertrag" in a translation shows
the model used "Vertrag"; "Kündigungsfrist" in a source doesn't mean the
writer wants the glossary's "Frist" on its own.

### Terms go to the prompt only where the model has a slot

Hy-MT2's model card gives a prompt for terms. TranslateGemma's doesn't,
and making one up for it would be guessing at a format it wasn't trained
on. So Hy-MT2 gets the terms each chunk uses, at most 32 of them, in its
own template, and the golden fixtures pin that prompt like the others.
TranslateGemma gets no terms, and the check and the pinning are all it has.

Hy-MT2's prompt for terms has no room for context. A chunk that uses
glossary terms goes without the text before it; context is off by default
since Phase 2 anyway.

### The check runs for every model

Whether or not the model saw the terms, every unit's translation gets
checked. `term-missing` means the source uses an entry and the translation
has none of its terms. `term-inconsistent` means the document switched
between accepted terms of one entry. The check runs on the text with
protected spans taken out, so a URL that happens to hold a term doesn't
count. Warnings name the entry by its line in the glossary file, never by
its terms, for the same reason they never quote the text.

### A missed term gets pinned, not asked for again

Decoding is greedy, so asking the same model the same question gives the
same answer. A retry with a stronger prompt would only work for Hy-MT2.
Pinning works for any model: the source term goes to the model as a
placeholder, the same way a URL does, and comes back as the glossary's
preferred target term. The cost is grammar. A pinned term stays in the
form the glossary writes it, so a German plural or genitive comes out
wrong, and the model may build the sentence around a placeholder a little
awkwardly. That's why it's off by default: `--pin-missed` in the CLI, a
setting in the app, and a button per flagged paragraph there.

### The app retries one paragraph

The app's retry sends the whole source again with the flagged paragraph's
range, and the pipeline translates only the unit that starts and ends
there. The UI replaces that paragraph's translation and its flags and
leaves the rest alone. Nothing else runs, so a fix to one paragraph costs
one paragraph. Without a glossary in the settings, the button doesn't show.

### Flag offsets in the app are UTF-16

The app used to send flag positions as byte offsets and slice the source
with them in JavaScript, which counts UTF-16 units. Any "ü" before a flag
shifted its excerpt. Flags and units now cross the IPC boundary as UTF-16
offsets, and the worker converts them back for a retry.

### Terms aren't SecretText

The Phase 4 notes asked to keep terms in `SecretText` as far as they go.
They go everywhere: the matcher walks every term of every entry for each
unit, char by char, and the prompt and the pin need them as plain strings.
Wrapping them would only have moved `expose()` into the inner loop. So
terms are plain `String`s in types whose `Debug` shows counts, not text
(`Entry`, `Glossary`, `Term`, `Pin`), and no error or warning prints one.
The compile-fail suite doesn't cover them; review and the leak suites do.
Phase 5 added five `expose()` call sites, for 32 in all.

### The leak suites carry a glossary

A glossary is a new way for text to travel: from a file, through the
prompt, back out in a flag. Both leak suites now run with a glossary that
holds the marker as a term, with pinning on, and the app's spec checks
that the glossary actually shaped the translation. The file is dated before
the run, because the scan flags every changed file that holds the marker,
and this one is the user's own.

### The lab checks terms its own way

The lab doesn't trust dolm's check to grade dolm. `phase5.py` counts a term
as kept when any of its target forms appears in the translation as a plain
substring, ignoring case. That's looser than dolm's rules, and the table
shows where the two disagree. Two German test segments hold terms dolm
can't see in the source, so the known misses show up in the numbers
instead of only in this file.
