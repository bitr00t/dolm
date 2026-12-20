"""Run the candidate grid, score it and build the results table.

    uv run grid.py sweep tg12b-q4_k_m 24 28 32 36   # find the GPU layer count
    uv run grid.py run                               # dolm bench, every run x test set
    uv run --group comet grid.py score --comet       # chrF++, BLEU, COMET-22
    uv run grid.py table                             # results/table.md and summary.json

`run` calls the dolm binary (target/release/dolm by default, --dolm to change
it) from the repository root, so it finds models.toml and models/ there. It
resumes interrupted runs and skips finished ones, so it's safe to start again
after a crash or a reboot. `score` only rescores a run whose hypotheses
changed. `table` reads nothing but the files in runs/.

The test sets must be in data/ first: `uv run testsets.py fetch`.
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
import tomllib
from pathlib import Path

from score import COMET, KIWI, Comet, read_jsonl, score_run, sha256_file

LAB = Path(__file__).resolve().parent
ROOT = LAB.parent
DATA = LAB / "data"
RUNS = LAB / "runs"
RESULTS = LAB / "results"

# The test sets whose scores make up the table's main columns.
MAIN = {"en-de": "wmt24pp-en-de", "de-en": "flores-de-en"}
INHOUSE = {"en-de": "inhouse-en-de", "de-en": "inhouse-de-en"}


def load_grid(path: Path) -> dict:
    grid = tomllib.loads(path.read_text(encoding="utf-8"))
    names = [r["name"] for r in grid["run"]]
    if len(names) != len(set(names)):
        raise SystemExit("grid.toml: run names must be unique")
    return grid


def testset_pairs() -> dict[str, str]:
    manifest = json.loads((LAB / "testsets" / "testsets.json").read_text(encoding="utf-8"))
    return {s["name"]: s["pair"] for s in manifest["sets"]}


def default_dolm() -> Path:
    exe = "dolm.exe" if os.name == "nt" else "dolm"
    return ROOT / "target" / "release" / exe


def bench(dolm: Path, model: str, pair: str, testset: Path, out: Path, extra: list[str]) -> None:
    source, target = pair.split("-")
    cmd = [
        str(dolm),
        "--manifest",
        str(ROOT / "models.toml"),
        "--models-dir",
        str(ROOT / "models"),
        "bench",
        "-m",
        model,
        "--from",
        source,
        "--to",
        target,
        # Relative to the repository root, so the paths in run.json (and in
        # the committed summary) don't depend on where the checkout lives.
        "-i",
        testset.relative_to(ROOT).as_posix(),
        "-o",
        out.relative_to(ROOT).as_posix(),
        *extra,
    ]
    print("+ dolm", " ".join(cmd[cmd.index("bench") :]), flush=True)
    subprocess.run(cmd, check=True, cwd=ROOT)


def finished(out: Path, testset: Path) -> bool:
    run_file = out / "run.json"
    if not run_file.exists():
        return False
    run = json.loads(run_file.read_text(encoding="utf-8"))
    return (
        run["testset"]["sha256"] == sha256_file(testset)
        and run["testset"]["limit"] is None
        and run["totals"]["segments"] == len(read_jsonl(testset))
    )


def cmd_run(grid: dict, dolm: Path, only: list[str]) -> int:
    pairs = testset_pairs()
    for r in grid["run"]:
        if only and r["name"] not in only:
            continue
        for name in grid["testsets"]:
            testset = DATA / f"{name}.jsonl"
            if not testset.exists():
                raise SystemExit(f"{testset} is missing; run `uv run testsets.py fetch` first")
            out = RUNS / r["name"] / name
            if finished(out, testset):
                print(f"{r['name']}/{name}: done already")
                continue
            extra = ["--context", str(grid["context"]), "--max-tokens", str(grid["max_tokens"])]
            if "gpu_layers" in r:
                extra += ["--gpu-layers", str(r["gpu_layers"])]
            if (out / "hypotheses.jsonl").exists():
                extra.append("--resume")
            bench(dolm, r["model"], pairs[name], testset, out, extra)
    return 0


def cmd_sweep(grid: dict, dolm: Path, run_name: str, layers: list[int], limit: int) -> int:
    """Try several GPU layer counts on the first segments of the main set."""
    run = next((r for r in grid["run"] if r["name"] == run_name), None)
    if run is None:
        raise SystemExit(f"no run {run_name!r} in grid.toml")
    testset = DATA / f"{MAIN['en-de']}.jsonl"
    rows = []
    for n in layers:
        out = RUNS / "_sweep" / run_name / f"layers-{n}"
        extra = ["--context", str(grid["context"]), "--max-tokens", str(grid["max_tokens"])]
        extra += ["--gpu-layers", str(n), "--limit", str(limit)]
        if (out / "hypotheses.jsonl").exists():
            extra.append("--resume")
        try:
            bench(dolm, run["model"], "en-de", testset, out, extra)
        except subprocess.CalledProcessError:
            rows.append((n, None, None, None))
            continue
        t = json.loads((out / "run.json").read_text(encoding="utf-8"))["totals"]
        rows.append((n, t["tokens_per_second"], t["first_token_ms_median"], t["peak_vram_bytes"]))
    print(f"\n{'layers':>6}  {'tok/s':>7}  {'first token':>11}  {'peak VRAM':>9}")
    for n, tps, ttft, vram in rows:
        if tps is None:
            print(f"{n:>6}  failed")
            continue
        print(f"{n:>6}  {tps:>7.1f}  {ttft:>8.0f} ms  {gib(vram):>9}")
    return 0


def cmd_score(grid: dict, use_comet: bool, use_kiwi: bool, force: bool) -> int:
    comet = Comet(*COMET) if use_comet else None
    kiwi = Comet(*KIWI) if use_kiwi else None
    for r in grid["run"]:
        for name in grid["testsets"]:
            out = RUNS / r["name"] / name
            if not (out / "run.json").exists():
                print(f"{r['name']}/{name}: no run yet")
                continue
            path = out / "scores.json"
            old = json.loads(path.read_text(encoding="utf-8")) if path.exists() else None
            fresh = old and old["hypotheses_sha256"] == sha256_file(out / "hypotheses.jsonl")
            has_all = old and (not use_comet or "comet22" in old) and (
                not use_kiwi or "cometkiwi" in old
            )
            if fresh and has_all and not force:
                print(f"{r['name']}/{name}: scored already")
                continue
            # Keep a COMET score from an earlier pass if this one doesn't
            # recompute it and the hypotheses haven't changed.
            scores = score_run(DATA / f"{name}.jsonl", out, comet, kiwi)
            if fresh:
                for key in ("comet22", "cometkiwi"):
                    if key in old and key not in scores:
                        scores[key] = old[key]
            path.write_text(json.dumps(scores, indent=2) + "\n", encoding="utf-8")
            print(f"{r['name']}/{name}: chrF++ {scores['chrf++']['score']}")
    return 0


def gib(n: int | None) -> str:
    return "n/a" if n is None else f"{n / 2**30:.2f} GiB"


def collect(grid: dict) -> list[dict]:
    """Everything the table needs, one entry per grid run."""
    out = []
    for r in grid["run"]:
        entry = {"name": r["name"], "model": r["model"], "sets": {}}
        for name in grid["testsets"]:
            d = RUNS / r["name"] / name
            if not (d / "run.json").exists():
                continue
            run = json.loads((d / "run.json").read_text(encoding="utf-8"))
            scores = (
                json.loads((d / "scores.json").read_text(encoding="utf-8"))
                if (d / "scores.json").exists()
                else {}
            )
            entry["sets"][name] = {"run": run, "scores": scores}
        out.append(entry)
    return out


def cell(value, fmt: str = "{:.1f}") -> str:
    return "" if value is None else fmt.format(value)


def render(entries: list[dict]) -> str:
    head = [
        "Model",
        "Quant",
        "GPU layers",
        "chrF++ en→de",
        "COMET en→de",
        "chrF++ de→en",
        "COMET de→en",
        "In-house COMET",
        "Cut short",
        "tok/s",
        "First token",
        "Peak VRAM",
        "Load",
    ]
    lines = ["| " + " | ".join(head) + " |", "|" + "---|" * len(head)]
    for e in entries:
        sets = e["sets"]
        if not sets:
            continue
        any_run = next(iter(sets.values()))["run"]
        model, load = any_run["model"], any_run.get("load") or {}

        def score(name: str, key: str):
            s = sets.get(name, {}).get("scores", {})
            v = s.get(key)
            return v.get("score", v.get("mean")) if isinstance(v, dict) else None

        inhouse = [score(INHOUSE[p], "comet22") for p in ("en-de", "de-en")]
        inhouse_cell = (
            " / ".join(cell(v, "{:.3f}") for v in inhouse) if any(v is not None for v in inhouse) else ""
        )
        cut = [s["scores"].get("cut_short") for s in sets.values() if s.get("scores")]
        speed = sets.get(MAIN["en-de"], {}).get("run", {}).get("totals", {})
        peaks = [s["run"]["totals"].get("peak_vram_bytes") for s in sets.values()]
        peaks = [p for p in peaks if p is not None]
        layers = f"{load.get('gpu_layers', '')}/{load.get('layers', '')}" if load else ""
        row = [
            e["name"],
            model.get("quant") or "",
            layers,
            cell(score(MAIN["en-de"], "chrf++")),
            cell(score(MAIN["en-de"], "comet22"), "{:.3f}"),
            cell(score(MAIN["de-en"], "chrf++")),
            cell(score(MAIN["de-en"], "comet22"), "{:.3f}"),
            inhouse_cell,
            str(sum(cut)) if cut else "",
            cell(speed.get("tokens_per_second")),
            cell(speed.get("first_token_ms_median"), "{:.0f} ms"),
            gib(max(peaks)) if peaks else "",
            cell(load.get("load_ms"), "{:.0f} ms"),
        ]
        lines.append("| " + " | ".join(row) + " |")
    return "\n".join(lines) + "\n"


def summary(entries: list[dict]) -> dict:
    """The numbers behind the table, without per-segment scores."""
    out = []
    for e in entries:
        sets = {}
        for name, s in e["sets"].items():
            scores = {
                k: ({kk: vv for kk, vv in v.items() if kk != "segments"} if isinstance(v, dict) else v)
                for k, v in s["scores"].items()
            }
            sets[name] = {"run": s["run"], "scores": scores}
        out.append({"name": e["name"], "model": e["model"], "sets": sets})
    return {"runs": out}


def cmd_table(grid: dict) -> int:
    entries = collect(grid)
    RESULTS.mkdir(exist_ok=True)
    table = render(entries)
    (RESULTS / "table.md").write_text(table, encoding="utf-8")
    (RESULTS / "summary.json").write_text(
        json.dumps(summary(entries), indent=2, ensure_ascii=False) + "\n", encoding="utf-8"
    )
    print(table)
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--grid", type=Path, default=LAB / "grid.toml")
    parser.add_argument("--dolm", type=Path, default=None, help="the dolm binary")
    sub = parser.add_subparsers(dest="command", required=True)
    p = sub.add_parser("run", help="benchmark every run on every test set")
    p.add_argument("only", nargs="*", help="only these runs")
    p = sub.add_parser("sweep", help="try GPU layer counts for one run")
    p.add_argument("run")
    p.add_argument("layers", nargs="+", type=int)
    p.add_argument("--limit", type=int, default=20, help="segments per try")
    p = sub.add_parser("score", help="score every finished run")
    p.add_argument("--comet", action="store_true")
    p.add_argument("--kiwi", action="store_true")
    p.add_argument("--force", action="store_true", help="rescore everything")
    sub.add_parser("table", help="write results/table.md and results/summary.json")
    args = parser.parse_args()

    grid = load_grid(args.grid)
    dolm = (args.dolm or default_dolm()).resolve()
    if args.command == "run":
        return cmd_run(grid, dolm, args.only)
    if args.command == "sweep":
        return cmd_sweep(grid, dolm, args.run, args.layers, args.limit)
    if args.command == "score":
        return cmd_score(grid, args.comet, args.kiwi, args.force)
    return cmd_table(grid)


if __name__ == "__main__":
    sys.exit(main())
