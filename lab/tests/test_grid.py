import json

import grid


def fake_run(root, run_name, testset, pair, tps, peak, scores):
    d = root / run_name / testset
    d.mkdir(parents=True)
    run = {
        "model": {"id": "m", "quant": "Q8_0"},
        "pair": pair,
        "load": {"load_ms": 2100.0, "gpu_layers": 34, "layers": 34},
        "testset": {"sha256": "x", "limit": None, "segments": 1},
        "totals": {"tokens_per_second": tps, "first_token_ms_median": 140.0, "peak_vram_bytes": peak},
    }
    (d / "run.json").write_text(json.dumps(run), encoding="utf-8")
    (d / "scores.json").write_text(json.dumps(scores), encoding="utf-8")


def test_the_table_reads_the_main_sets(tmp_path, monkeypatch):
    monkeypatch.setattr(grid, "RUNS", tmp_path)
    comet = {"mean": 0.8512, "ci95": [0.84, 0.86], "segments": [0.85]}
    fake_run(tmp_path, "tg4b", "wmt24pp-en-de", "en-de", 57.8, 4 * 2**30,
             {"chrf++": {"score": 61.23}, "comet22": comet, "cut_short": 2})
    fake_run(tmp_path, "tg4b", "flores-de-en", "de-en", 50.0, 5 * 2**30,
             {"chrf++": {"score": 63.0}, "cut_short": 0})
    g = {"testsets": ["wmt24pp-en-de", "flores-de-en"], "run": [{"name": "tg4b", "model": "m"}]}
    table = grid.render(grid.collect(g))
    row = table.splitlines()[2]
    assert row.startswith("| tg4b | Q8_0 | 34/34 | 61.2 | 0.851 | 63.0 |  |")
    # Speed comes from the en-de set, peak VRAM from the larger of the two.
    assert "| 2 | 57.8 | 140 ms | 5.00 GiB | 2100 ms |" in row
    s = grid.summary(grid.collect(g))
    assert "segments" not in s["runs"][0]["sets"]["wmt24pp-en-de"]["scores"]["comet22"]


def test_runs_without_results_are_left_out(tmp_path, monkeypatch):
    monkeypatch.setattr(grid, "RUNS", tmp_path)
    g = {"testsets": ["wmt24pp-en-de"], "run": [{"name": "none", "model": "m"}]}
    assert len(grid.render(grid.collect(g)).splitlines()) == 2


def test_the_committed_grid_names_known_test_sets():
    g = grid.load_grid(grid.LAB / "grid.toml")
    assert set(g["testsets"]) <= set(grid.testset_pairs())
    assert set(grid.MAIN.values()) <= set(g["testsets"])


def test_the_speed_pass_wins_over_the_long_runs(tmp_path, monkeypatch):
    monkeypatch.setattr(grid, "RUNS", tmp_path)
    fake_run(tmp_path, "tg4b", "wmt24pp-en-de", "en-de", 3.5, 6 * 2**30,
             {"chrf++": {"score": 61.23}, "cut_short": 0})
    fake_run(tmp_path / "_speed", "tg4b", ".", "en-de", 55.5, 4 * 2**30, {})
    gpu = {"samples": 10, "throttled": False}
    (tmp_path / "_speed" / "tg4b" / "gpu.json").write_text(json.dumps(gpu), encoding="utf-8")
    g = {"testsets": ["wmt24pp-en-de"], "run": [{"name": "tg4b", "model": "m"}]}
    entries = grid.collect(g)
    row = grid.render(entries).splitlines()[2]
    assert "| 55.5 | 140 ms | 4.00 GiB | 2100 ms |" in row
    assert grid.summary(entries)["runs"][0]["speed"]["gpu"] == gpu

    gpu["throttled"] = True
    (tmp_path / "_speed" / "tg4b" / "gpu.json").write_text(json.dumps(gpu), encoding="utf-8")
    assert "| 55.5 (throttled) |" in grid.render(grid.collect(g))


def test_nvidia_smi_lines_parse():
    s = grid.parse_gpu_line("84, P5, 300, 810, 6001, 99, 33.13")
    assert s == {"temp_c": 84.0, "pstate": "P5", "sm_mhz": 300.0, "mem_mhz": 810.0,
                 "mem_max_mhz": 6001.0, "util_pct": 99.0, "power_w": 33.13}
    assert grid.parse_gpu_line("[N/A], P0, 1440, 6000, 6001, 90, [N/A]")["temp_c"] is None
    assert grid.parse_gpu_line("garbage") is None


def test_a_busy_gpu_on_a_slow_memory_clock_counts_as_throttled():
    def s(mem, util):
        return {"temp_c": 70.0, "pstate": "P0", "mem_mhz": mem, "mem_max_mhz": 6001.0, "util_pct": util}

    # An idle GPU at a low clock is just idle.
    assert not grid.gpu_summary([s(6000, 90), s(405, 1)])["throttled"]
    out = grid.gpu_summary([s(6000, 90), s(810, 99)])
    assert out["throttled"] and out["throttled_samples"] == 1 and out["busy_samples"] == 2
    assert grid.gpu_summary([])["max_temp_c"] is None


def test_cool_down_waits_for_the_threshold(monkeypatch):
    temps = iter([75.0, 68.0, 59.0])
    monkeypatch.setattr(grid, "gpu_sample", lambda: {"temp_c": next(temps)})
    slept = []
    monkeypatch.setattr(grid.time, "sleep", slept.append)
    grid.cool_down(60, poll=5)
    assert slept == [5, 5]


def test_cool_down_can_wait_for_the_gpu_to_idle(monkeypatch):
    # Cool but still stuck in P5, then idle in P8 long enough.
    states = iter([(55.0, "P5"), (54.0, "P8"), (53.0, "P8"), (52.0, "P8")])
    monkeypatch.setattr(grid, "gpu_sample", lambda: dict(zip(("temp_c", "pstate"), next(states))))
    clock = iter([0.0, 0.0, 10.0, 20.0, 80.0])
    monkeypatch.setattr(grid.time, "monotonic", lambda: next(clock))
    slept = []
    monkeypatch.setattr(grid.time, "sleep", slept.append)
    grid.cool_down(60, poll=10, settle=60)
    assert slept == [10, 10, 10]


def test_cool_down_without_nvidia_smi_goes_on(monkeypatch):
    monkeypatch.setattr(grid, "gpu_sample", lambda: None)
    monkeypatch.setattr(grid.time, "sleep", lambda _: (_ for _ in ()).throw(AssertionError))
    grid.cool_down(60)


def test_the_speed_pass_starts_over_and_records_the_gpu(tmp_path, monkeypatch):
    monkeypatch.setattr(grid, "RUNS", tmp_path / "runs")
    monkeypatch.setattr(grid, "DATA", tmp_path)
    (tmp_path / "wmt24pp-en-de.jsonl").write_text("{}\n", encoding="utf-8")
    monkeypatch.setattr(grid, "cool_down", lambda below: None)
    monkeypatch.setattr(grid, "gpu_sample", lambda: None)
    calls = []

    def fake_bench(dolm, model, pair, testset, out, extra):
        calls.append((model, extra))
        assert not (out / "stale.txt").exists()
        out.mkdir(parents=True, exist_ok=True)
        (out / "run.json").write_text("{}", encoding="utf-8")

    monkeypatch.setattr(grid, "bench", fake_bench)
    stale = tmp_path / "runs" / "_speed" / "b"
    stale.mkdir(parents=True)
    (stale / "stale.txt").write_text("", encoding="utf-8")
    g = {
        "context": 2048,
        "max_tokens": 1024,
        "speed": {"segments": 7},
        "run": [{"name": "a", "model": "ma"}, {"name": "b", "model": "mb", "gpu_layers": 28}],
    }
    assert grid.cmd_speed(g, tmp_path / "dolm", []) == 0
    assert calls == [
        ("ma", ["--context", "2048", "--max-tokens", "1024", "--limit", "7"]),
        ("mb", ["--context", "2048", "--max-tokens", "1024", "--limit", "7", "--gpu-layers", "28"]),
    ]
    gpu = json.loads((tmp_path / "runs" / "_speed" / "b" / "gpu.json").read_text(encoding="utf-8"))
    assert gpu["samples"] == 0 and not gpu["throttled"]
    # Finished runs are skipped the next time.
    calls.clear()
    grid.cmd_speed(g, tmp_path / "dolm", [])
    assert calls == []


def test_the_committed_grid_has_speed_settings():
    g = grid.load_grid(grid.LAB / "grid.toml")
    assert grid.speed_settings(g) == (30, 60.0)
