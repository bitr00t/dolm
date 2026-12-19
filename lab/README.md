# lab

Python tooling that supports the Rust code but never ships with it. Nothing in
here runs inside the app.

Run everything through [uv](https://docs.astral.sh/uv/), which reads
`pyproject.toml` and `uv.lock` and sets up its own environment:

```powershell
cd lab
uv run render_prompts.py
uv run make_tiny_model.py ..\target\tiny.gguf
```

| File                 | What it does                                                                 |
| -------------------- | ---------------------------------------------------------------------------- |
| `render_prompts.py`  | Renders the golden prompt fixtures through each model's own chat template.  |
| `make_tiny_model.py` | Writes a tiny random-weight GGUF model for the engine tests.                |
| `convert/`           | How to build the TranslateGemma GGUF files from Google's official weights.  |

The evaluation harness arrives here in Phase 1.
