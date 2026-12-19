"""Render the golden prompt fixtures from the models' own chat templates.

The Rust prompt builders in `crates/dolm-models/src/prompt.rs` are hand-written.
This script is the independent side of the comparison: it renders every case in
`cases.json` through the chat template that ships with the model, using the same
Jinja settings as Hugging Face transformers, and writes one `.txt` fixture per
case. The Rust golden test then checks its own output against those files.

By default the templates come from the Hugging Face Hub at pinned revisions.
TranslateGemma is gated, so you need to accept Google's licence on the model
page and run `hf auth login` once. For offline work, pass a local template file
per family with --template.

    uv run render_prompts.py
    uv run render_prompts.py --template translategemma=path/to/chat_template.jinja

If a fixture changes after a run, that's a finding, not noise: either the
upstream template moved or the Rust side is wrong. Don't edit fixtures by hand.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import sys
from pathlib import Path

from jinja2.exceptions import TemplateError
from jinja2.sandbox import ImmutableSandboxedEnvironment

ROOT = Path(__file__).resolve().parent.parent
FIXTURES = ROOT / "crates" / "dolm-models" / "tests" / "fixtures" / "prompts"

# Where each family's template lives upstream, pinned to the commits the
# committed fixtures were checked against.
HUB = {
    "translategemma": ("google/translategemma-4b-it", "10042cb0e6e7fdce748996a71dc3dc432a4e0c89"),
    "hy-mt2": ("tencent/Hy-MT2-7B", "9b0eb4e8f001def3e5ff6469a0ac96fdb39ec223"),
}

NAMES = {"de": "German", "en": "English"}


def raise_exception(message: str) -> None:
    raise TemplateError(message)


def environment() -> ImmutableSandboxedEnvironment:
    # The same two options transformers compiles chat templates with.
    env = ImmutableSandboxedEnvironment(trim_blocks=True, lstrip_blocks=True)
    env.globals["raise_exception"] = raise_exception
    return env


def fetch_template(family: str) -> str:
    from huggingface_hub import hf_hub_download

    repo, revision = HUB[family]
    path = hf_hub_download(repo, "chat_template.jinja", revision=revision)
    return Path(path).read_text(encoding="utf-8")


def messages(case: dict) -> list[dict]:
    if case["family"] == "translategemma":
        return [
            {
                "role": "user",
                "content": [
                    {
                        "type": "text",
                        "source_lang_code": case["source"],
                        "target_lang_code": case["target"],
                        "text": case["text"],
                    }
                ],
            }
        ]
    # Hy-MT2 takes a plain string. The instruction is the default English
    # prompt from the model card.
    target = NAMES[case["target"]]
    prompt = (
        f"Translate the following text into {target}. Note that you should only "
        "output the translated result without any additional explanation:\n\n"
        f"{case['text']}"
    )
    return [{"role": "user", "content": prompt}]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "--template",
        action="append",
        default=[],
        metavar="FAMILY=FILE",
        help="use a local template file instead of the Hub",
    )
    args = parser.parse_args()

    local = {}
    for item in args.template:
        family, _, file = item.partition("=")
        if family not in HUB or not file:
            parser.error(f"bad --template {item!r}, expected FAMILY=FILE")
        local[family] = Path(file).read_text(encoding="utf-8")

    cases = json.loads((FIXTURES / "cases.json").read_text(encoding="utf-8"))["cases"]
    env = environment()
    templates = {}
    for family in sorted({c["family"] for c in cases}):
        source = local.get(family) or fetch_template(family)
        digest = hashlib.sha256(source.encode("utf-8")).hexdigest()
        print(f"{family}: template sha256 {digest}")
        templates[family] = env.from_string(source)

    for case in cases:
        rendered = templates[case["family"]].render(
            messages=messages(case),
            bos_token="<bos>",
            add_generation_prompt=True,
        )
        out = FIXTURES / f"{case['name']}.txt"
        # newline="" keeps "\n" as is on Windows, so the bytes match on every OS.
        with out.open("w", encoding="utf-8", newline="") as f:
            f.write(rendered)
        print(f"wrote {out.relative_to(ROOT)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
