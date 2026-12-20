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
