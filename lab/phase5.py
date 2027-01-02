"""Phase 5 experiment: glossary terms in the prompt, checked, and pinned.

    uv run phase5.py run                            # every model x mode x test set
    uv run --group comet phase5.py score --comet    # chrF++, BLEU, COMET-22
    uv run phase5.py table                          # results/phase5.md and phase5.json

`run` calls `dolm bench --pipeline` from the repository root, once per model,
mode and test set, with the settings in phase5.toml. It skips what's already
finished, so it's safe to run again after an interruption.

Term accuracy comes from a check of its own here, not from dolm's: each
segment of a glossary set lists the entries its source uses, and a term
counts as kept when any of the entry's target forms shows up in the
translation, ignoring case. A plain substring test, so it accepts endings
and compounds that dolm's word rules might not, and it doesn't share dolm's
blind spots. The table puts the two side by side: how often dolm flagged a
segment that this check also found short of a term, and how often either
one saw a miss the other didn't.

The test sets must be in data/ first: `uv run testsets.py fetch`.
"""

from __future__ import annotations

import argparse
import csv
import io
import json
import sys
import tomllib
from pathlib import Path

from grid import DATA, LAB, RESULTS, ROOT, RUNS, bench, default_dolm
from score import COMET, Comet, read_jsonl, score_run, sha256_file

CONFIG = LAB / "phase5.toml"
OUT = RUNS / "_phase5"


def load_config(path: Path = CONFIG) -> dict:
    config = tomllib.loads(path.read_text(encoding="utf-8"))
    for key in ("mode", "model"):
        names = [r["name"] for r in config[key]]
        if len(names) != len(set(names)):
            raise SystemExit(f"phase5.toml: {key} names must be unique")
    return config


def read_glossary(path: Path) -> dict[str, dict[str, list[str]]]:
    """The entries of a glossary CSV by their first German term.

    Only what the lab's own files use: a `de,en` header, `|` between
    variants, `#` for comment lines.
    """
    lines = [
        line
        for line in path.read_text(encoding="utf-8-sig").splitlines()
        if line.strip() and not line.lstrip().startswith("#")
    ]
    entries = {}
    for row in csv.DictReader(io.StringIO("\n".join(lines))):
        de = [t.strip() for t in row["de"].split("|") if t.strip()]
        en = [t.strip() for t in row["en"].split("|") if t.strip()]
        entries[de[0]] = {"de": de, "en": en}
    return entries


def pair_of(testset: str) -> str:
    manifest = json.loads((LAB / "testsets" / "testsets.json").read_text(encoding="utf-8"))
    return next(s["pair"] for s in manifest["sets"] if s["name"] == testset)


def finished(out: Path) -> bool:
    return (out / "run.json").exists()


def mode_args(mode: dict, config: dict) -> list[str]:
    return ["--pipeline", *(a.replace("{glossary}", config["glossary"]) for a in mode["args"])]


def run_dir(model: dict, mode: dict, testset: str) -> Path:
    return OUT / model["name"] / mode["name"] / testset


def all_runs(config: dict) -> list[tuple[dict, dict, str]]:
    return [
        (model, mode, testset)
        for model in config["model"]
        for mode in config["mode"]
        for testset in config["testsets"]
    ]


def cmd_run(config: dict, dolm: Path) -> int:
    for model, mode, testset in all_runs(config):
        out = run_dir(model, mode, testset)
        if finished(out):
            print(f"{out.relative_to(LAB)}: done already")
            continue
        path = DATA / f"{testset}.jsonl"
        if not path.exists():
            raise SystemExit(f"{path} is missing; run `uv run testsets.py fetch` first")
        extra = ["--context", str(config["context"]), *mode_args(mode, config)]
        if "gpu_layers" in model:
            extra += ["--gpu-layers", str(model["gpu_layers"])]
        if (out / "hypotheses.jsonl").exists():
            extra.append("--resume")
        bench(dolm, model["model"], pair_of(testset), path, out, extra)
    return 0


def cmd_score(config: dict, use_comet: bool, force: bool) -> int:
    comet = Comet(*COMET) if use_comet else None
    for model, mode, testset in all_runs(config):
        out = run_dir(model, mode, testset)
        if not finished(out):
            print(f"{out.relative_to(LAB)}: no run yet")
            continue
        path = out / "scores.json"
        old = json.loads(path.read_text(encoding="utf-8")) if path.exists() else None
        fresh = old and old["hypotheses_sha256"] == sha256_file(out / "hypotheses.jsonl")
        if fresh and (not use_comet or "comet22" in old) and not force:
            print(f"{out.relative_to(LAB)}: scored already")
            continue
        scores = score_run(DATA / f"{testset}.jsonl", out, comet)
        if fresh and "comet22" in old and "comet22" not in scores:
            scores["comet22"] = old["comet22"]
        path.write_text(json.dumps(scores, indent=2) + "\n", encoding="utf-8")
        print(f"{out.relative_to(LAB)}: chrF++ {scores['chrf++']['score']}")
    return 0


def terms(testset: list[dict], hyps: list[dict], glossary: dict, target: str) -> dict:
    """Term accuracy by substring, and how it lines up with dolm's flags.

    Segments without a `terms` list don't count towards accuracy. `both`,
    `lab_only` and `dolm_only` count segments: the lab check found a term
    missing, dolm flagged one, or both.
    """
    by_id = {h["id"]: h for h in hyps}
    expected = kept = segments = both = lab_only = dolm_only = 0
    misses: dict[str, int] = {}
    for seg in testset:
        if "terms" not in seg:
            continue
        segments += 1
        h = by_id.get(seg["id"], {})
        hyp = h.get("hypothesis", "").casefold()
        missed = False
        for key in seg["terms"]:
            expected += 1
            if any(t.casefold() in hyp for t in glossary[key][target]):
                kept += 1
            else:
                missed = True
                misses[key] = misses.get(key, 0) + 1
        flagged = "term-missing" in (h.get("flags") or [])
        both += missed and flagged
        lab_only += missed and not flagged
        dolm_only += flagged and not missed
    return {
        "segments": segments,
        "terms": expected,
        "kept": kept,
        "accuracy": round(kept / expected, 4) if expected else None,
        "both": both,
        "lab_only": lab_only,
        "dolm_only": dolm_only,
        "misses": dict(sorted(misses.items())),
    }


def collect(config: dict) -> dict:
    glossary = read_glossary(ROOT / config["glossary"])
    runs: dict = {}
    for model, mode, testset in all_runs(config):
        out = run_dir(model, mode, testset)
        if not finished(out):
            continue
        run = json.loads((out / "run.json").read_text(encoding="utf-8"))
        scores_path = out / "scores.json"
        scores = json.loads(scores_path.read_text(encoding="utf-8")) if scores_path.exists() else {}
        hyps = read_jsonl(out / "hypotheses.jsonl")
        target = run["pair"].split("-")[1]
        pipeline = run["config"].get("pipeline") or {}
        entry = {
            "scores": {
                k: ({kk: vv for kk, vv in v.items() if kk != "segments"} if isinstance(v, dict) else v)
                for k, v in scores.items()
            },
            "terms": terms(read_jsonl(DATA / f"{testset}.jsonl"), hyps, glossary, target),
            "flagged": sum("term-missing" in (h.get("flags") or []) for h in hyps),
            "inconsistent": sum("term-inconsistent" in (h.get("flags") or []) for h in hyps),
            "pinned": sum(h.get("pinned") or 0 for h in hyps),
            "in_prompt": (pipeline.get("glossary") or {}).get("in_prompt"),
            "tokens_per_second": run["totals"].get("tokens_per_second"),
        }
        runs.setdefault(testset, {}).setdefault(model["name"], {})[mode["name"]] = entry
    return runs


def fmt(value, spec: str = "{:.1f}") -> str:
    return "" if value is None else spec.format(value)


def comet(entry: dict) -> str:
    c = entry["scores"].get("comet22")
    if not c:
        return ""
    return f"{c['mean']:.3f} [{c['ci95'][0]:.3f}, {c['ci95'][1]:.3f}]"


def render(data: dict, config: dict) -> str:
    lines: list[str] = []
    for testset in config["testsets"]:
        by_model = data.get(testset)
        if not by_model:
            continue
        annotated = any(e["terms"]["segments"] for m in by_model.values() for e in m.values())
        lines += [f"## {testset}", ""]
        head = ["Model", "Mode"]
        if annotated:
            head += ["Terms kept", "Flagged by dolm", "Both", "Lab only", "dolm only"]
        else:
            head += ["Flagged by dolm"]
        head += ["Pinned", "COMET", "chrF++"]
        lines += ["| " + " | ".join(head) + " |", "|" + "---|" * len(head)]
        for model in config["model"]:
            for mode in config["mode"]:
                e = by_model.get(model["name"], {}).get(mode["name"])
                if e is None:
                    continue
                row = [model["name"], mode["name"]]
                if annotated:
                    t = e["terms"]
                    row += [
                        f"{t['kept']}/{t['terms']} ({100 * t['accuracy']:.0f}%)",
                        str(e["flagged"]),
                        str(t["both"]),
                        str(t["lab_only"]),
                        str(t["dolm_only"]),
                    ]
                else:
                    row += [str(e["flagged"])]
                chrf = e["scores"].get("chrf++", {})
                row += [str(e["pinned"]), comet(e), fmt(chrf.get("score"))]
                lines.append("| " + " | ".join(row) + " |")
        lines.append("")
    return "\n".join(lines)


def cmd_table(config: dict) -> int:
    data = collect(config)
    RESULTS.mkdir(exist_ok=True)
    table = render(data, config)
    (RESULTS / "phase5.md").write_text(table, encoding="utf-8")
    (RESULTS / "phase5.json").write_text(
        json.dumps(data, indent=2, ensure_ascii=False) + "\n", encoding="utf-8"
    )
    print(table)
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--config", type=Path, default=CONFIG)
    parser.add_argument("--dolm", type=Path, default=None, help="the dolm binary")
    sub = parser.add_subparsers(dest="command", required=True)
    sub.add_parser("run", help="every model x mode x test set")
    p = sub.add_parser("score", help="score every finished run")
    p.add_argument("--comet", action="store_true")
    p.add_argument("--force", action="store_true", help="rescore everything")
    sub.add_parser("table", help="write results/phase5.md and results/phase5.json")
    args = parser.parse_args()

    config = load_config(args.config)
    if args.command == "run":
        return cmd_run(config, (args.dolm or default_dolm()).resolve())
    if args.command == "score":
        return cmd_score(config, args.comet, args.force)
    return cmd_table(config)


if __name__ == "__main__":
    sys.exit(main())
