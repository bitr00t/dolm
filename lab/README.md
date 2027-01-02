# lab

Python tooling that supports the Rust code but never ships with it. Nothing in
here runs inside the app.

Run everything through [uv](https://docs.astral.sh/uv/), which reads
`pyproject.toml` and `uv.lock` and sets up its own Python 3.12 environment:

```powershell
cd lab
uv run render_prompts.py
uv run make_tiny_model.py ..\target\tiny.gguf
uv run pytest
```

| File                 | What it does                                                                  |
| -------------------- | ----------------------------------------------------------------------------- |
| `render_prompts.py`  | Renders the golden prompt fixtures through each model's own chat template.    |
| `make_tiny_model.py` | Writes a tiny random-weight GGUF model for the engine tests.                 |
| `testsets.py`        | Builds the test sets in `data/` from pinned sources and checks their hashes. |
| `score.py`           | Scores one `dolm bench` run: chrF++, BLEU, and optionally COMET.             |
| `grid.py`            | Runs the whole candidate grid, scores it, and writes the results table.      |
| `grid.toml`          | The candidate grid: which models, at which GPU layer counts.                 |
| `phase2.py`          | The Phase 2 experiments: placeholders, chunking and context, a long document. |
| `phase2.toml`        | What `phase2.py` runs, and with which model.                                 |
| `phase5.py`          | The Phase 5 experiment: glossary terms off, in the prompt, and pinned.        |
| `phase5.toml`        | What `phase5.py` runs: models, modes and test sets.                           |
| `testsets/`          | The test set manifest, the in-house, protection and glossary sets.           |
| `convert/`           | How to build the model files from the official weights.                      |
| `tests/`             | Tests for the scripts above. CI runs them.                                   |

## The evaluation

Phase 1 measures every candidate model on four test sets:

| Set             | Direction | Segments | Source                                                     |
| --------------- | --------- | -------: | ---------------------------------------------------------- |
| `wmt24pp-en-de` | en→de     |      300 | WMT24++ (Google), post-edited references, Apache 2.0       |
| `flores-de-en`  | de→en     |      300 | FLORES+ devtest, CC BY-SA 4.0, gated                        |
| `inhouse-en-de` | en→de     |       20 | Written for dolm: contracts, e-mails, HR, medical, markup  |
| `inhouse-de-en` | de→en     |       20 | The same registers, written in German                      |

The public sets stay out of the repository on purpose (both ask not to be
reposted where crawlers can find them). `testsets/testsets.json` pins each one
to a dataset revision, a list of segment ids and a SHA-256 of the built file.

The whole table comes out of six commands:

```powershell
cd lab
uv run testsets.py fetch                    # data/*.jsonl, hash-checked
uv run grid.py sweep tg12b-q4_k_m 24 28 32  # only to pick GPU layers for a new model
uv run grid.py run                          # dolm bench for every run and test set
uv run grid.py speed                        # a short speed pass, one model at a time
uv run --group comet grid.py score --comet  # chrF++, BLEU and COMET-22
uv run grid.py table                        # results/table.md, results/summary.json
```

`grid.py run` expects a release build of dolm with CUDA in `target/release`
and the model files imported. It skips finished runs and resumes interrupted
ones, so you can stop it and start it again. Hypotheses and timings land in
`runs/`, which git ignores; the table and the summary in `results/` get
committed.

Quality and speed come from separate passes. On the reference laptop (a
ThinkPad P15 Gen 1) the GPU runs at about 88 W until it reaches 84 to 87 °C,
which takes 7 to 30 minutes. Then it drops to its P5 state, with the memory
clock at 810 MHz instead of 6000, and it stays there as long as the load
lasts, even after it has cooled back down to the 50s. Decoding speed follows
memory bandwidth, so the models that fit on the GPU entirely ran six to
seven times slower than on a cool one. The translations don't change, since
decoding is greedy, but the timings from the hours-long `run` pass are
useless.

`grid.py speed` measures each run on the first 30 segments of the WMT24++ set,
which takes a few minutes per model. Before each one it waits until
`nvidia-smi` reports 60 °C or less, and while dolm runs it samples the GPU
every two seconds into `runs/_speed/<run>/gpu.json`. A run counts as
throttled if the GPU was busy while its memory clock sat below 90% of the
top clock, and the table marks its speed that way. `grid.py sweep` waits and
watches the same way. The table takes tok/s, first token, peak VRAM and load
time from the speed pass when there is one. The `[speed]` table in
`grid.toml` sets the segment count and the temperature.

COMET needs the `comet` dependency group: PyTorch with CUDA 12.6 on Windows,
plus `unbabel-comet`. The first scoring run downloads the COMET checkpoint and
XLM-R from Hugging Face (about 2.3 GB). CometKiwi (`--kiwi`) is gated and
licensed for non-commercial use only, so it stays opt-in.

On Windows, turn on Developer Mode (Settings > System > For developers) before
the first scoring run. The Hugging Face cache stores files as symlinks, and
Windows only lets administrators create those otherwise. `huggingface_hub`
checks for that, but it downloads with several threads, and one of them can
try a symlink before the check is done. The download then fails with
`WinError 1314`.

## Long texts

Phase 2 adds three test sets and one script:

| Set                  | Direction | Segments | Source                                                        |
| -------------------- | --------- | -------: | ------------------------------------------------------------- |
| `wmt24pp-en-de-docs` | en→de     |      185 | 15 whole WMT24++ documents: 6 news, 6 social, 3 literary      |
| `protect-en-de`      | en→de     |       24 | Written for dolm: URLs, e-mails, IBANs, code, control tokens  |
| `protect-de-en`      | de→en     |       24 | The same kinds of strings, written in German                  |

The protection sets list, for each segment, the strings that must come back
verbatim (`keep`). The IBANs in them have valid check digits and belong to
nobody. `dolm-segment`'s tests check that every listed string sits inside a
protected span.

```powershell
cd lab
uv run testsets.py fetch --pin wmt24pp-en-de-docs  # once, to pin the documents
uv run phase2.py protect                           # placeholder styles
uv run phase2.py docs                              # chunking and context
uv run phase2.py long [--name long-2]              # one 20-page document
uv run --group comet phase2.py score --comet
uv run phase2.py table                             # results/phase2.md, phase2.json
```

`protect` runs each placeholder style through `dolm bench --pipeline`, plus
`none`, which sends the segments to the model as they are. `docs` translates
the document set five ways: one segment at a time as in Phase 1, and through
the pipeline by sentence and by paragraph, each with and without the
preceding text as context. `long` builds a Markdown document of about 20
pages from WMT24++ news and literary documents into `data/long-en.md`,
translates it with `dolm translate`, and records the wall time and the GPU's
clock state the same way `grid.py speed` does. It waits for the GPU to cool
down and then to sit idle in P8 for a minute, because the reference laptop's
GPU stays at its throttled clock after a long load until it has idled. It
still runs long enough to throttle, and that's part of what it measures.
`--name` writes a second run next to the first, and the table lists every
run whose name starts with `long`.

## Glossary terms

Phase 5 adds a glossary and two test sets written against it:

| Set           | Direction | Segments | Source                                                          |
| ------------- | --------- | -------: | --------------------------------------------------------------- |
| `terms-en-de` | en→de     |       22 | Written for dolm: contract, HR, finance and IT sentences        |
| `terms-de-en` | de→en     |       23 | The same domains, written in German                             |

`testsets/glossary.csv` holds 30 house terms of a made-up company, in the
format [docs/GLOSSARY.md](../docs/GLOSSARY.md) describes. Most of them are
words a model has a good alternative for: "client" or "customer", "sick note"
or "doctor's certificate". Each segment lists the entries its source uses
under `terms`, by their first German term, and its reference uses the
glossary's terms. Two German segments, td22 and td23, hold terms that dolm
can't find in a German source (an umlaut plural and the start of a
compound), so they show up as misses dolm doesn't flag.

```powershell
cd lab
uv run phase5.py run                             # 3 models x 3 modes x 4 sets
uv run --group comet phase5.py score --comet
uv run phase5.py table                           # results/phase5.md, phase5.json
```

Each model translates the two glossary sets and the two in-house sets
through `dolm bench --pipeline` three times: without the glossary (`off`),
with it (`terms`), and with it and `--pin-missed` (`pinned`). Only Hy-MT2
gets the terms in its prompt; for the TranslateGemma models `terms` only
checks. The in-house sets weren't written with the glossary in mind, so they
show whether the terms cost quality on ordinary text.

Term accuracy in the table comes from the script's own check, not from dolm:
a term counts as kept when any of its target forms appears in the
translation, ignoring case. That's looser than dolm's word rules, on
purpose, and the columns next to it count the segments where the two
disagree. dolm flags nothing in `off` mode, since it has no glossary there.

