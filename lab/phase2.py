"""Phase 2 experiments: placeholders, chunking and context, one long document.

    uv run phase2.py protect                        # placeholder styles
    uv run phase2.py docs                           # chunking and context
    uv run phase2.py long [--name NAME]             # a 20-page document, GPU watched
    uv run --group comet phase2.py score --comet    # chrF++, BLEU, COMET-22
    uv run phase2.py table                          # results/phase2.md and phase2.json

`protect` and `docs` call `dolm bench`, `long` calls `dolm translate`, all from
the repository root with the model named in phase2.toml. Every command skips
what's already finished, so it's safe to run again after an interruption.

`protect` answers one question: which way of writing placeholders does the
model leave alone most often? It counts, per style, how many of the strings
in each segment's `keep` list came back verbatim, and how many segments
needed the pipeline's second pass because a placeholder went missing.

`docs` compares one sentence at a time against whole paragraphs, each with
and without the text before it as context, on whole WMT24++ documents.

`long` is the end-to-end check: one Markdown document of about 20 pages,
translated in one go, with the wall time and the GPU's clock state recorded.
It waits for an idle, cool GPU first. `--name` keeps a second run next to the
first one, and the table lists every run whose name starts with `long`.

The test sets must be in data/ first: `uv run testsets.py fetch`.
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
import time
import tomllib
from pathlib import Path

from grid import DATA, LAB, RESULTS, ROOT, RUNS, GpuWatch, bench, cool_down, default_dolm
from score import COMET, Comet, read_jsonl, score_run, sha256_file

CONFIG = LAB / "phase2.toml"
OUT = RUNS / "_phase2"


def load_config(path: Path = CONFIG) -> dict:
    config = tomllib.loads(path.read_text(encoding="utf-8"))
    names = [r["name"] for r in config["docs"]["run"]]
    if len(names) != len(set(names)):
        raise SystemExit("phase2.toml: docs run names must be unique")
    return config


def pair_of(testset: str) -> str:
    manifest = json.loads((LAB / "testsets" / "testsets.json").read_text(encoding="utf-8"))
    return next(s["pair"] for s in manifest["sets"] if s["name"] == testset)


def finished(out: Path) -> bool:
    return (out / "run.json").exists()


def run_bench(dolm: Path, config: dict, testset: str, out: Path, extra: list[str]) -> None:
    if finished(out):
        print(f"{out.relative_to(LAB)}: done already")
        return
    path = DATA / f"{testset}.jsonl"
    if not path.exists():
        raise SystemExit(f"{path} is missing; run `uv run testsets.py fetch` first")
    resume = ["--resume"] if (out / "hypotheses.jsonl").exists() else []
    args = ["--context", str(config["context"]), *extra, *resume]
    bench(dolm, config["model"], pair_of(testset), path, out, args)


def style_args(style: str) -> list[str]:
    return [] if style == "none" else ["--pipeline", "--placeholders", style]


def cmd_protect(config: dict, dolm: Path) -> int:
    for style in config["protect"]["styles"]:
        for testset in config["protect"]["testsets"]:
            run_bench(dolm, config, testset, OUT / "protect" / style / testset, style_args(style))
    return 0


def cmd_docs(config: dict, dolm: Path) -> int:
    testset = config["docs"]["testset"]
    for r in config["docs"]["run"]:
        run_bench(dolm, config, testset, OUT / "docs" / r["name"] / testset, r["args"])
    return 0


def long_document(rows: list[dict], pages: int, chars_per_page: int) -> tuple[str, int]:
    """Markdown from whole documents, in order, until it's long enough.

    Each document gets a numbered heading, and each segment becomes a
    paragraph. Returns the text and the number of documents used.
    """
    want = pages * chars_per_page
    parts: list[str] = []
    docs: list[str] = []
    length = 0
    for row in rows:
        if row["document"] not in docs:
            if length >= want:
                break
            docs.append(row["document"])
            parts.append(f"## Part {len(docs)}")
        parts.append(row["source"])
        length += len(row["source"])
    return "\n\n".join(parts) + "\n", len(docs)


def long_rows(config: dict) -> list[dict]:
    """News and literary documents from the pinned WMT24++ file."""
    import testsets

    manifest = json.loads(testsets.MANIFEST.read_text(encoding="utf-8"))
    spec = next(s for s in manifest["sets"] if s["name"] == config["docs"]["testset"])
    rows = testsets.load_wmt24pp(testsets.download(spec, spec["files"]["data"]), documents=True)
    return [r for r in rows if r["domain"] in ("news", "literary")]


def cmd_long(config: dict, dolm: Path, name: str = "long") -> int:
    if not name.startswith("long"):
        print(f"long: the name has to start with 'long', so the table finds it: {name}")
        return 2
    out = OUT / name
    if (out / "result.json").exists():
        print(f"{name}: done already")
        return 0
    out.mkdir(parents=True, exist_ok=True)
    long = config["long"]
    text, documents = long_document(long_rows(config), long["pages"], long["chars_per_page"])
    # WMT24++ text stays out of the repository, so the document lives in
    # data/ with the other test sets.
    source = DATA / "long-en.md"
    DATA.mkdir(exist_ok=True)
    source.write_text(text, encoding="utf-8", newline="")
    src, tgt = long["pair"].split("-")
    cmd = [
        str(dolm),
        "--manifest",
        str(ROOT / "models.toml"),
        "--models-dir",
        str(ROOT / "models"),
        "translate",
        "-m",
        config["model"],
        "--from",
        src,
        "--to",
        tgt,
        "-i",
        source.relative_to(ROOT).as_posix(),
        "--context",
        str(config["context"]),
        "--report",
        (out / "report.json").relative_to(ROOT).as_posix(),
        "--stats",
        *long["args"],
    ]
    cool_down(config["cool_below_c"], settle=config["settle_s"])
    print("+ dolm", " ".join(cmd[cmd.index("translate") :]), flush=True)
    started = time.monotonic()
    with GpuWatch() as watch, (out / "translation.md").open("w", encoding="utf-8") as f:
        subprocess.run(cmd, check=True, cwd=ROOT, stdout=f)
    wall = time.monotonic() - started
    report = json.loads((out / "report.json").read_text(encoding="utf-8"))
    result = {
        "pages": long["pages"],
        "chars_per_page": long["chars_per_page"],
        "documents": documents,
        "source_sha256": sha256_file(source),
        "wall_s": round(wall, 1),
        "report": report,
        "gpu": watch.summary(),
    }
    (out / "result.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    gpu = result["gpu"]
    state = "throttled" if gpu["throttled"] else "ok"
    print(f"{name}: {wall:.0f} s, {report['tokens_per_second'] or 0:.1f} tok/s, GPU {state}")
    return 0


def all_runs(config: dict) -> list[tuple[str, Path]]:
    """Every bench run this script makes, as test set and directory."""
    runs = []
    for style in config["protect"]["styles"]:
        for testset in config["protect"]["testsets"]:
            runs.append((testset, OUT / "protect" / style / testset))
    testset = config["docs"]["testset"]
    for r in config["docs"]["run"]:
        runs.append((testset, OUT / "docs" / r["name"] / testset))
    return runs


def cmd_score(config: dict, use_comet: bool, force: bool) -> int:
    comet = Comet(*COMET) if use_comet else None
    for testset, out in all_runs(config):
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


def kept(testset: list[dict], hyps: list[dict]) -> dict:
    """How many protected strings came back verbatim, and how often the
    pipeline had to go round twice.

    A string counts as kept when the translation holds it as often as the
    source does. A segment counts as kept when all of its strings are.
    """
    by_id = {h["id"]: h for h in hyps}
    strings = strings_kept = segments_kept = retries = flagged = 0
    for seg in testset:
        h = by_id.get(seg["id"], {})
        hyp = h.get("hypothesis", "")
        ok = True
        for k in seg.get("keep", []):
            strings += 1
            if hyp.count(k) == seg["source"].count(k):
                strings_kept += 1
            else:
                ok = False
        segments_kept += ok
        retries += h.get("retries") or 0
        flagged += bool(h.get("flags"))
    return {
        "segments": len(testset),
        "segments_kept": segments_kept,
        "strings": strings,
        "strings_kept": strings_kept,
        "retries": retries,
        "flagged": flagged,
    }


def collect(config: dict) -> dict:
    """Everything the table needs."""

    def load(out: Path) -> dict | None:
        if not finished(out):
            return None
        entry = {"run": json.loads((out / "run.json").read_text(encoding="utf-8"))}
        scores = out / "scores.json"
        entry["scores"] = json.loads(scores.read_text(encoding="utf-8")) if scores.exists() else {}
        entry["hyps"] = read_jsonl(out / "hypotheses.jsonl")
        return entry

    protect = {}
    for style in config["protect"]["styles"]:
        protect[style] = {}
        for testset in config["protect"]["testsets"]:
            entry = load(OUT / "protect" / style / testset)
            if entry is None:
                continue
            entry["kept"] = kept(read_jsonl(DATA / f"{testset}.jsonl"), entry.pop("hyps"))
            protect[style][testset] = entry
    docs = {}
    testset = config["docs"]["testset"]
    for r in config["docs"]["run"]:
        entry = load(OUT / "docs" / r["name"] / testset)
        if entry is None:
            continue
        hyps = entry.pop("hyps")
        entry["chunks"] = sum(h.get("chunks") or 0 for h in hyps) or None
        entry["flagged"] = sum(bool(h.get("flags")) for h in hyps)
        docs[r["name"]] = entry
    long = {
        d.name: json.loads((d / "result.json").read_text(encoding="utf-8"))
        for d in sorted(OUT.glob("long*"))
        if (d / "result.json").exists()
    }
    return {"protect": protect, "docs": docs, "long": long}


def metric(entry: dict | None, key: str) -> float | None:
    if not entry:
        return None
    v = entry.get("scores", {}).get(key)
    return v.get("score", v.get("mean")) if isinstance(v, dict) else None


def ci(entry: dict | None) -> str:
    c = (entry or {}).get("scores", {}).get("comet22")
    if not c:
        return ""
    return f"{c['mean']:.3f} [{c['ci95'][0]:.3f}, {c['ci95'][1]:.3f}]"


def fmt(value, spec: str = "{:.1f}") -> str:
    return "" if value is None else spec.format(value)


def render(data: dict, config: dict) -> str:
    lines = ["## Placeholder styles", ""]
    sets = config["protect"]["testsets"]
    head = ["Style"]
    for s in sets:
        head += [f"Kept {s}", f"Second pass {s}", f"COMET {s}"]
    lines += ["| " + " | ".join(head) + " |", "|" + "---|" * len(head)]
    for style, by_set in data["protect"].items():
        if not by_set:
            continue
        row = [style]
        for s in sets:
            e = by_set.get(s)
            if not e:
                row += ["", "", ""]
                continue
            k = e["kept"]
            second = "" if style == "none" else str(k["retries"])
            row += [f"{k['strings_kept']}/{k['strings']}", second, ci(e)]
        lines.append("| " + " | ".join(row) + " |")

    lines += ["", "## Chunking and context", ""]
    head = ["Run", "Chunks", "COMET", "chrF++", "Flagged segments", "tok/s"]
    lines += ["| " + " | ".join(head) + " |", "|" + "---|" * len(head)]
    for name, e in data["docs"].items():
        totals = e["run"].get("totals", {})
        row = [
            name,
            fmt(e["chunks"], "{}"),
            ci(e),
            fmt(metric(e, "chrf++")),
            str(e["flagged"]),
            fmt(totals.get("tokens_per_second")),
        ]
        lines.append("| " + " | ".join(row) + " |")

    if data["long"]:
        first = next(iter(data["long"].values()))
        lines += [
            "",
            "## The long document",
            "",
            f"{first['pages']} pages of {first['chars_per_page']} characters "
            f"({first['report']['source_chars']} in all, {first['documents']} documents).",
            "",
            "| Run | Units | Chunks | Second passes | Flags | Wall time | tok/s | GPU |",
            "|---|---|---|---|---|---|---|---|",
        ]
        for name, long in data["long"].items():
            r, gpu = long["report"], long["gpu"]
            hottest = "" if gpu["max_temp_c"] is None else f", up to {gpu['max_temp_c']:.0f} C"
            state = ("throttled" if gpu["throttled"] else "ok") + hottest
            row = [
                name,
                str(r["units"]),
                str(r["chunks"]),
                str(r["retries"]),
                str(len(r["flags"])),
                f"{long['wall_s']:.0f} s",
                fmt(r["tokens_per_second"]),
                state,
            ]
            lines.append("| " + " | ".join(row) + " |")
    return "\n".join(lines) + "\n"


def summary(data: dict) -> dict:
    """The numbers behind the table, without per-segment scores."""

    def strip(entry: dict) -> dict:
        scores = {
            k: ({kk: vv for kk, vv in v.items() if kk != "segments"} if isinstance(v, dict) else v)
            for k, v in entry.get("scores", {}).items()
        }
        return {**entry, "scores": scores}

    return {
        "protect": {
            style: {s: strip(e) for s, e in by_set.items()}
            for style, by_set in data["protect"].items()
        },
        "docs": {name: strip(e) for name, e in data["docs"].items()},
        "long": data["long"],
    }


def cmd_table(config: dict) -> int:
    data = collect(config)
    RESULTS.mkdir(exist_ok=True)
    table = render(data, config)
    (RESULTS / "phase2.md").write_text(table, encoding="utf-8")
    (RESULTS / "phase2.json").write_text(
        json.dumps(summary(data), indent=2, ensure_ascii=False) + "\n", encoding="utf-8"
    )
    print(table)
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--config", type=Path, default=CONFIG)
    parser.add_argument("--dolm", type=Path, default=None, help="the dolm binary")
    sub = parser.add_subparsers(dest="command", required=True)
    sub.add_parser("protect", help="placeholder styles on the protection sets")
    sub.add_parser("docs", help="chunking and context on whole documents")
    p = sub.add_parser("long", help="one long document end to end")
    p.add_argument("--name", default="long", help="run directory under runs/_phase2/")
    p = sub.add_parser("score", help="score every finished bench run")
    p.add_argument("--comet", action="store_true")
    p.add_argument("--force", action="store_true", help="rescore everything")
    sub.add_parser("table", help="write results/phase2.md and results/phase2.json")
    args = parser.parse_args()

    config = load_config(args.config)
    dolm = (args.dolm or default_dolm()).resolve()
    if args.command == "protect":
        return cmd_protect(config, dolm)
    if args.command == "docs":
        return cmd_docs(config, dolm)
    if args.command == "long":
        return cmd_long(config, dolm, args.name)
    if args.command == "score":
        return cmd_score(config, args.comet, args.force)
    return cmd_table(config)


if __name__ == "__main__":
    sys.exit(main())
