import json

import phase2


def test_the_committed_config_loads():
    config = phase2.load_config()
    assert config["protect"]["styles"][0] == "none"
    assert {r["name"] for r in config["docs"]["run"]} >= {"segments", "sentences", "paragraphs"}


def test_style_args():
    assert phase2.style_args("none") == []
    assert phase2.style_args("brace") == ["--pipeline", "--placeholders", "brace"]


def test_kept_counts_strings_and_segments():
    testset = [
        {"id": "1", "source": "see a@b.de and a@b.de", "keep": ["a@b.de"]},
        {"id": "2", "source": "x `c` y www.x.de", "keep": ["`c`", "www.x.de"]},
        {"id": "3", "source": "nothing", "keep": []},
    ]
    hyps = [
        {"id": "1", "hypothesis": "siehe a@b.de", "retries": 1, "flags": ["placeholder-lost"]},
        {"id": "2", "hypothesis": "x `c` y www.x.de", "retries": 0},
        {"id": "3", "hypothesis": "nichts"},
    ]
    assert phase2.kept(testset, hyps) == {
        "segments": 3,
        "segments_kept": 2,
        "strings": 3,
        "strings_kept": 2,
        "retries": 1,
        "flagged": 1,
    }


def test_the_long_document_stops_after_the_document_that_fills_it():
    rows = [
        {"document": "a", "source": "x" * 20},
        {"document": "a", "source": "y" * 20},
        {"document": "b", "source": "z" * 10},
        {"document": "c", "source": "never"},
    ]
    text, docs = phase2.long_document(rows, pages=1, chars_per_page=50)
    assert docs == 2
    assert text == f"## Part 1\n\n{'x' * 20}\n\n{'y' * 20}\n\n## Part 2\n\n{'z' * 10}\n"


def test_render_handles_missing_runs():
    config = phase2.load_config()
    empty = {"protect": {s: {} for s in config["protect"]["styles"]}, "docs": {}, "long": {}}
    out = phase2.render(empty, config)
    assert "## Placeholder styles" in out
    assert "## The long document" not in out


def test_render_shows_scores_and_the_long_run():
    config = phase2.load_config()
    comet = {"mean": 0.8312, "ci95": [0.82, 0.84]}
    entry = {
        "run": {"totals": {"tokens_per_second": 48.7}},
        "scores": {"comet22": comet, "chrf++": {"score": 61.2}},
    }
    data = {
        "protect": {"brace": {"protect-en-de": {**entry, "kept": {
            "segments": 2, "segments_kept": 2, "strings": 3, "strings_kept": 3,
            "retries": 1, "flagged": 0}}}},
        "docs": {"sentences": {**entry, "chunks": 12, "flagged": 1}},
        "long": {"long": {
            "pages": 20, "chars_per_page": 3000, "documents": 9, "wall_s": 812.4,
            "report": {"source_chars": 61000, "units": 400, "chunks": 420, "retries": 2,
                       "flags": [{"line": 3, "issue": "too-short"}], "tokens_per_second": 41.0},
            "gpu": {"throttled": True, "max_temp_c": 87.0},
        }},
    }
    out = phase2.render(data, config)
    assert "| brace | 3/3 | 1 | 0.831 [0.820, 0.840] |" in out
    assert "| sentences | 12 | 0.831 [0.820, 0.840] | 61.2 | 1 | 48.7 |" in out
    assert "20 pages of 3000 characters (61000 in all, 9 documents)." in out
    assert "| long | 400 | 420 | 2 | 1 | 812 s | 41.0 | throttled, up to 87 C |" in out
    json.dumps(phase2.summary(data))


def test_long_runs_need_a_name_the_table_finds(tmp_path):
    assert phase2.cmd_long(phase2.load_config(), tmp_path / "dolm", "second") == 2
