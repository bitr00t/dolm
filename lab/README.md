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
| `testsets/`          | The test set manifest and the in-house sets.                                 |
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

The whole table comes out of five commands:

```powershell
cd lab
uv run testsets.py fetch                    # data/*.jsonl, hash-checked
uv run grid.py sweep tg12b-q4_k_m 24 28 32  # only to pick GPU layers for a new model
uv run grid.py run                          # dolm bench for every run and test set
uv run --group comet grid.py score --comet  # chrF++, BLEU and COMET-22
uv run grid.py table                        # results/table.md, results/summary.json
```

`grid.py run` expects a release build of dolm with CUDA in `target/release`
and the model files imported. It skips finished runs and resumes interrupted
ones, so you can stop it and start it again. Hypotheses and timings land in
`runs/`, which git ignores; the table and the summary in `results/` get
committed.

COMET needs the `comet` dependency group: PyTorch with CUDA 12.6 on Windows,
plus `unbabel-comet`. The first scoring run downloads the COMET checkpoint and
XLM-R from Hugging Face (about 2.3 GB). CometKiwi (`--kiwi`) is gated and
licensed for non-commercial use only, so it stays opt-in.
