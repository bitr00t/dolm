"""Run the candidate grid, score it and build the results table.

    uv run grid.py sweep tg12b-q4_k_m 24 28 32 36   # find the GPU layer count
    uv run grid.py run                               # dolm bench, every run x test set
    uv run grid.py speed                             # a short speed pass on a cool GPU
    uv run --group comet grid.py score --comet       # chrF++, BLEU, COMET-22
    uv run grid.py table                             # results/table.md and summary.json

`run` calls the dolm binary (target/release/dolm by default, --dolm to change
it) from the repository root, so it finds models.toml and models/ there. It
resumes interrupted runs and skips finished ones, so it's safe to start again
after a crash or a reboot. `score` only rescores a run whose hypotheses
changed. `table` reads nothing but the files in runs/.

Quality and speed come from different passes. The reference laptop's GPU
drops to a slow clock state after a few minutes of full load and stays there
until the load stops, so the hours-long `run` pass can't be trusted for speed.
`speed` and `sweep` wait for the GPU to cool down before each model and watch
its clocks through nvidia-smi while dolm runs. The table takes speed, first
token, peak VRAM and load time from the speed pass when there is one.

The test sets must be in data/ first: `uv run testsets.py fetch`.
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
import threading
import time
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


GPU_QUERY = "temperature.gpu,pstate,clocks.sm,clocks.mem,clocks.max.mem,utilization.gpu,power.draw"


def parse_gpu_line(line: str) -> dict | None:
    """One line of `nvidia-smi --query-gpu=<GPU_QUERY> --format=csv,noheader,nounits`."""
    parts = [p.strip() for p in line.split(",")]
    if len(parts) != 7:
        return None

    def num(s: str) -> float | None:
        try:
            return float(s)
        except ValueError:
            return None

    temp, pstate, sm, mem, mem_max, util, power = parts
    return {
        "temp_c": num(temp),
        "pstate": pstate,
        "sm_mhz": num(sm),
        "mem_mhz": num(mem),
        "mem_max_mhz": num(mem_max),
        "util_pct": num(util),
        "power_w": num(power),
    }


def gpu_sample() -> dict | None:
    """The first GPU's state right now, or None without a working nvidia-smi."""
    try:
        out = subprocess.run(
            ["nvidia-smi", f"--query-gpu={GPU_QUERY}", "--format=csv,noheader,nounits"],
            capture_output=True,
            text=True,
            timeout=10,
            check=True,
        ).stdout
    except (OSError, subprocess.SubprocessError):
        return None
    lines = out.strip().splitlines()
    return parse_gpu_line(lines[0]) if lines else None


def cool_down(below: float, timeout: float = 900, poll: float = 10, settle: float = 0) -> None:
    """Wait until the GPU is at `below` degrees C or cooler.

    With `settle`, also wait until it has sat idle in P8 for that many
    seconds. A laptop GPU that throttled under a long load can stay at its
    low clock while it cools, and only resets once it has idled.
    """
    start = time.monotonic()
    idle_since = None
    while True:
        s = gpu_sample()
        if s is None or s["temp_c"] is None:
            print("no reading from nvidia-smi, so not waiting for the GPU to cool down", flush=True)
            return
        now = time.monotonic()
        cool = s["temp_c"] <= below
        if cool and s.get("pstate") == "P8":
            idle_since = now if idle_since is None else idle_since
        else:
            idle_since = None
        if cool and (not settle or (idle_since is not None and now - idle_since >= settle)):
            return
        if now - start >= timeout:
            print(f"GPU at {s['temp_c']:.0f} C in {s.get('pstate')} after {timeout / 60:.0f} min, going on anyway", flush=True)
            return
        if not cool:
            print(f"GPU at {s['temp_c']:.0f} C, waiting for {below:.0f} C", flush=True)
        elif idle_since is None:
            print(f"GPU in {s.get('pstate')}, waiting for it to idle in P8", flush=True)
        time.sleep(poll)


def gpu_summary(samples: list[dict]) -> dict:
    """What the GPU did during a run. It counts as throttled if it was busy
    while its memory ran below 90% of the top memory clock, since decoding
    speed follows memory bandwidth."""
    busy = [s for s in samples if (s.get("util_pct") or 0) >= 50]
    slow = [
        s
        for s in busy
        if s.get("mem_mhz") is not None
        and s.get("mem_max_mhz")
        and s["mem_mhz"] < 0.9 * s["mem_max_mhz"]
    ]
    temps = [s["temp_c"] for s in samples if s.get("temp_c") is not None]
    return {
        "samples": len(samples),
        "busy_samples": len(busy),
        "throttled_samples": len(slow),
        "throttled": bool(slow),
        "max_temp_c": max(temps) if temps else None,
        "pstates": sorted({s["pstate"] for s in samples if s.get("pstate")}),
    }


class GpuWatch:
    """Samples the GPU in the background while a block runs."""

    def __init__(self, every: float = 2.0):
        self.every = every
        self.samples: list[dict] = []
        self._stop = threading.Event()
        self._thread = threading.Thread(target=self._loop, daemon=True)

    def _loop(self) -> None:
        while not self._stop.is_set():
            s = gpu_sample()
            if s is not None:
                self.samples.append(s)
            self._stop.wait(self.every)

    def __enter__(self) -> GpuWatch:
        self._thread.start()
        return self

    def __exit__(self, *exc) -> None:
        self._stop.set()
        self._thread.join()

    def summary(self) -> dict:
        return gpu_summary(self.samples)


def speed_settings(grid: dict) -> tuple[int, float]:
    speed = grid.get("speed", {})
    return int(speed.get("segments", 30)), float(speed.get("cool_below_c", 60))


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
    _, below = speed_settings(grid)
    rows = []
    for n in layers:
        out = RUNS / "_sweep" / run_name / f"layers-{n}"
        # A resumed try would mix two GPU states, so every try starts over.
        if out.exists():
            shutil.rmtree(out)
        extra = ["--context", str(grid["context"]), "--max-tokens", str(grid["max_tokens"])]
        extra += ["--gpu-layers", str(n), "--limit", str(limit)]
        cool_down(below)
        try:
            with GpuWatch() as watch:
                bench(dolm, run["model"], "en-de", testset, out, extra)
        except subprocess.CalledProcessError:
            rows.append((n, None, None, None, None))
            continue
        t = json.loads((out / "run.json").read_text(encoding="utf-8"))["totals"]
        rows.append(
            (n, t["tokens_per_second"], t["first_token_ms_median"], t["peak_vram_bytes"], watch.summary())
        )
    print(f"\n{'layers':>6}  {'tok/s':>7}  {'first token':>11}  {'peak VRAM':>9}  GPU")
    for n, tps, ttft, vram, gpu in rows:
        if tps is None:
            print(f"{n:>6}  failed")
            continue
        print(f"{n:>6}  {tps:>7.1f}  {ttft:>8.0f} ms  {gib(vram):>9}  {gpu_note(gpu)}")
    return 0


def gpu_note(gpu: dict | None) -> str:
    if not gpu or not gpu["samples"]:
        return "no readings"
    return "throttled" if gpu["throttled"] else "ok"


def cmd_speed(grid: dict, dolm: Path, only: list[str]) -> int:
    """Measure every run on the first segments of the main en-de set, each on
    a cool GPU."""
    segments, below = speed_settings(grid)
    testset = DATA / f"{MAIN['en-de']}.jsonl"
    if not testset.exists():
        raise SystemExit(f"{testset} is missing; run `uv run testsets.py fetch` first")
    for r in grid["run"]:
        if only and r["name"] not in only:
            continue
        out = RUNS / "_speed" / r["name"]
        if (out / "run.json").exists() and (out / "gpu.json").exists():
            print(f"{r['name']}: measured already")
            continue
        if out.exists():
            shutil.rmtree(out)
        extra = ["--context", str(grid["context"]), "--max-tokens", str(grid["max_tokens"])]
        extra += ["--limit", str(segments)]
        if "gpu_layers" in r:
            extra += ["--gpu-layers", str(r["gpu_layers"])]
        cool_down(below)
        with GpuWatch() as watch:
            bench(dolm, r["model"], "en-de", testset, out, extra)
        gpu = watch.summary()
        (out / "gpu.json").write_text(json.dumps(gpu, indent=2) + "\n", encoding="utf-8")
        hottest = "" if gpu["max_temp_c"] is None else f", up to {gpu['max_temp_c']:.0f} C"
        print(f"{r['name']}: GPU {gpu_note(gpu)}{hottest}", flush=True)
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
        speed = RUNS / "_speed" / r["name"]
        if (speed / "run.json").exists():
            gpu = speed / "gpu.json"
            entry["speed"] = {
                "run": json.loads((speed / "run.json").read_text(encoding="utf-8")),
                "gpu": json.loads(gpu.read_text(encoding="utf-8")) if gpu.exists() else None,
            }
        out.append(entry)
    return out


def cell(value, fmt: str = "{:.1f}") -> str:
    return "" if value is None else fmt.format(value)


def render(entries: list[dict]) -> str:
    head = [
        "Model",
        "Quant",
        "GPU layers",
        "chrF++ en-de",
        "COMET en-de",
        "chrF++ de-en",
        "COMET de-en",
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
        speed_pass = e.get("speed")
        model = any_run["model"]
        load = (speed_pass["run"] if speed_pass else any_run).get("load") or {}

        def score(name: str, key: str):
            s = sets.get(name, {}).get("scores", {})
            v = s.get(key)
            return v.get("score", v.get("mean")) if isinstance(v, dict) else None

        inhouse = [score(INHOUSE[p], "comet22") for p in ("en-de", "de-en")]
        inhouse_cell = (
            " / ".join(cell(v, "{:.3f}") for v in inhouse) if any(v is not None for v in inhouse) else ""
        )
        cut = [s["scores"].get("cut_short") for s in sets.values() if s.get("scores")]
        if speed_pass:
            speed = speed_pass["run"].get("totals", {})
            peaks = [speed.get("peak_vram_bytes")]
        else:
            speed = sets.get(MAIN["en-de"], {}).get("run", {}).get("totals", {})
            peaks = [s["run"]["totals"].get("peak_vram_bytes") for s in sets.values()]
        peaks = [p for p in peaks if p is not None]
        tps = cell(speed.get("tokens_per_second"))
        if speed_pass and (speed_pass.get("gpu") or {}).get("throttled") and tps:
            tps += " (throttled)"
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
            tps,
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
        item = {"name": e["name"], "model": e["model"], "sets": sets}
        if "speed" in e:
            item["speed"] = e["speed"]
        out.append(item)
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
    p = sub.add_parser("speed", help="measure speed on a cool GPU, one short run each")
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
    if args.command == "speed":
        return cmd_speed(grid, dolm, args.only)
    if args.command == "sweep":
        return cmd_sweep(grid, dolm, args.run, args.layers, args.limit)
    if args.command == "score":
        return cmd_score(grid, args.comet, args.kiwi, args.force)
    return cmd_table(grid)


if __name__ == "__main__":
    sys.exit(main())
