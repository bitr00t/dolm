import phase5
import testsets
from score import read_jsonl


def test_the_committed_config_loads():
    config = phase5.load_config()
    assert [m["name"] for m in config["mode"]] == ["off", "terms", "pinned"]
    assert config["glossary"] == "lab/testsets/glossary.csv"


def test_modes_run_through_the_pipeline_with_the_glossary_filled_in():
    config = phase5.load_config()
    modes = {m["name"]: m for m in config["mode"]}
    assert phase5.mode_args(modes["off"], config) == ["--pipeline"]
    assert phase5.mode_args(modes["pinned"], config) == [
        "--pipeline",
        "--glossary",
        "lab/testsets/glossary.csv",
        "--pin-missed",
    ]


def test_the_glossary_reads_variants_and_skips_comments():
    glossary = phase5.read_glossary(testsets.LAB / "testsets" / "glossary.csv")
    assert glossary["Kündigungsfrist"] == {"de": ["Kündigungsfrist"], "en": ["notice period"]}
    assert glossary["Geheimhaltungsvereinbarung"]["en"] == ["non-disclosure agreement", "NDA"]
    assert glossary["Geschäftsführerin"]["de"] == ["Geschäftsführerin", "Geschäftsführer"]


def test_every_listed_term_is_in_the_glossary_and_the_reference():
    # The references follow the glossary, so they'd score full marks.
    glossary = phase5.read_glossary(testsets.LAB / "testsets" / "glossary.csv")
    for name, target in (("terms-en-de", "de"), ("terms-de-en", "en")):
        rows = read_jsonl(testsets.LAB / "testsets" / f"{name}.jsonl")
        assert all(key in glossary for row in rows for key in row["terms"])
        hyps = [{"id": r["id"], "hypothesis": r["reference"]} for r in rows]
        result = phase5.terms(rows, hyps, glossary, target)
        assert result["kept"] == result["terms"], result["misses"]


def test_terms_counts_by_substring_and_compares_with_the_flags():
    glossary = {
        "Kündigungsfrist": {"de": ["Kündigungsfrist"], "en": ["notice period"]},
        "Mietvertrag": {"de": ["Mietvertrag"], "en": ["lease"]},
    }
    testset = [
        {"id": "1", "source": "a", "terms": ["Kündigungsfrist"]},
        {"id": "2", "source": "b", "terms": ["Kündigungsfrist", "Mietvertrag"]},
        {"id": "3", "source": "c", "terms": ["Mietvertrag"]},
        {"id": "4", "source": "d", "terms": ["Mietvertrag"]},
        {"id": "5", "source": "no terms listed"},
    ]
    hyps = [
        {"id": "1", "hypothesis": "Two Notice Periods apply."},
        {"id": "2", "hypothesis": "The notice period of the rental agreement.", "flags": ["term-missing"]},
        {"id": "3", "hypothesis": "The rental contract.", "flags": ["numbers-differ"]},
        {"id": "4", "hypothesis": "Leases.", "flags": ["term-missing"]},
        {"id": "5", "hypothesis": "x", "flags": ["term-missing"]},
    ]
    assert phase5.terms(testset, hyps, glossary, "en") == {
        "segments": 4,
        "terms": 5,
        "kept": 3,
        "accuracy": 0.6,
        "both": 1,
        "lab_only": 1,
        "dolm_only": 1,
        "misses": {"Mietvertrag": 2},
    }


def test_render_handles_missing_runs_and_sets_without_terms():
    config = phase5.load_config()
    assert phase5.render({}, config) == ""
    entry = {
        "scores": {"chrf++": {"score": 61.23}, "comet22": {"mean": 0.8512, "ci95": [0.83, 0.87]}},
        "terms": {"segments": 0, "terms": 0, "kept": 0, "accuracy": None, "both": 0, "lab_only": 0, "dolm_only": 0, "misses": {}},
        "flagged": 2,
        "inconsistent": 0,
        "pinned": 1,
        "in_prompt": True,
        "tokens_per_second": 50.0,
    }
    out = phase5.render({"inhouse-en-de": {"hymt2-7b-q4_k_m": {"terms": entry}}}, config)
    assert "## inhouse-en-de" in out
    assert "| hymt2-7b-q4_k_m | terms | 2 | 1 | 0.851 [0.830, 0.870] | 61.2 |" in out
    assert "Terms kept" not in out
    annotated = {**entry, "terms": {**entry["terms"], "segments": 2, "terms": 4, "kept": 3, "accuracy": 0.75}}
    out = phase5.render({"terms-en-de": {"tg4b-q4_k_m": {"off": annotated}}}, config)
    assert "| tg4b-q4_k_m | off | 3/4 (75%) | 2 | 0 | 0 | 0 | 1 |" in out
