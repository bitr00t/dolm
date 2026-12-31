import json

import score


def test_identical_output_scores_full_marks():
    refs = ["Der Vertrag endet am 31. März.", "Bitte rufen Sie mich an."]
    m = score.string_metrics(refs, list(refs), "de")
    assert m["chrf++"]["score"] == 100.0
    assert m["bleu"]["score"] == 100.0
    assert "nw:2" in m["chrf++"]["signature"]


def test_short_translations_are_counted():
    refs = ["Das ist ein ziemlich langer Satz.", "Kurz.", ""]
    hyps = ["Das ist", "Kurz.", ""]
    assert score.cut_short(refs, hyps) == 1


def test_missing_segments_score_as_empty():
    testset = [{"id": "a", "source": "x", "reference": "y"}, {"id": "b", "source": "x", "reference": "y"}]
    _, hyps, missing = score.align(testset, [{"id": "b", "hypothesis": "y"}])
    assert hyps == ["", "y"]
    assert missing == 1


def test_bootstrap_is_seeded_and_brackets_the_mean():
    values = [0.8, 0.82, 0.79, 0.85, 0.9, 0.7, 0.88, 0.81]
    lo, hi = score.bootstrap_ci(values)
    assert (lo, hi) == tuple(score.bootstrap_ci(values))
    assert lo <= sum(values) / len(values) <= hi


def test_score_run_without_comet(tmp_path):
    testset = tmp_path / "set.jsonl"
    testset.write_text(
        '{"id": "1", "source": "Hello.", "reference": "Hallo.", "domain": "x"}\n'
        '{"id": "2", "source": "Thanks a lot.", "reference": "Vielen Dank.", "domain": "x"}\n',
        encoding="utf-8",
    )
    run = tmp_path / "run"
    run.mkdir()
    (run / "run.json").write_text(json.dumps({"pair": "en-de"}), encoding="utf-8")
    (run / "hypotheses.jsonl").write_text(
        '{"id": "1", "hypothesis": "Hallo.", "finish": "stop"}\n'
        '{"id": "2", "hypothesis": "", "finish": "error"}\n',
        encoding="utf-8",
    )
    s = score.score_run(testset, run)
    assert s["segments"] == 2
    assert s["missing"] == 0
    assert s["cut_short"] == 1
    assert 0 < s["chrf++"]["score"] < 100
    assert "comet22" not in s
