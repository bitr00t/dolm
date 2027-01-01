import json
from collections import Counter

import pytest

import testsets


def rows(domains: dict[str, int]) -> list[dict]:
    out = []
    for d, n in domains.items():
        out += [{"id": f"{d}{i}", "source": "s", "reference": "r", "domain": d} for i in range(n)]
    return out


def test_the_draw_is_proportional_and_repeatable():
    data = rows({"social": 50, "news": 30, "speech": 20})
    ids = testsets.stratified_sample(data, 10, seed=7)
    assert ids == testsets.stratified_sample(data, 10, seed=7)
    assert ids != testsets.stratified_sample(data, 10, seed=8)
    by_domain = Counter(i.rstrip("0123456789") for i in ids)
    assert by_domain == {"social": 5, "news": 3, "speech": 2}


def test_leftover_slots_go_to_the_largest_remainders():
    data = rows({"a": 5, "b": 3, "c": 2})
    ids = testsets.stratified_sample(data, 4, seed=1)
    # Shares are 2.0, 1.2 and 0.8, so c gets the one slot left over.
    assert Counter(i[0] for i in ids) == {"a": 2, "b": 1, "c": 1}


def test_the_draw_keeps_the_data_order():
    data = rows({"a": 40})
    ids = testsets.stratified_sample(data, 10, seed=3)
    order = [r["id"] for r in data]
    assert ids == sorted(ids, key=order.index)


def test_asking_for_too_much_fails():
    with pytest.raises(ValueError):
        testsets.stratified_sample(rows({"a": 3}), 4, seed=1)


def test_canonical_bytes_ignore_key_order_and_extra_fields():
    a = {"id": "1", "source": "Grüße", "reference": "Regards", "domain": "email", "x": 1}
    b = {"domain": "email", "reference": "Regards", "source": "Grüße", "id": "1"}
    assert testsets.canonical([a]) == testsets.canonical([b])
    assert testsets.canonical([a]).decode("utf-8").endswith('"source": "Grüße"}\n')


def test_canonical_bytes_keep_the_optional_fields():
    a = {"id": "1", "source": "s", "reference": "r", "domain": "d", "document": "x", "keep": ["s"]}
    line = json.loads(testsets.canonical([a]))
    assert line["document"] == "x" and line["keep"] == ["s"]


def test_document_sample_takes_whole_documents():
    data = []
    for d, docs in {"news": 4, "social": 3}.items():
        for doc in range(docs):
            data += [
                {"id": f"{d}{doc}-{i}", "domain": d, "document": f"{d}{doc}"} for i in range(3)
            ]
    ids = testsets.document_sample(data, {"news": 2, "social": 1}, seed=5)
    assert ids == testsets.document_sample(data, {"news": 2, "social": 1}, seed=5)
    docs = {i.split("-")[0] for i in ids}
    assert len(ids) == 9 and len(docs) == 3
    assert ids == [r["id"] for r in data if r["id"] in set(ids)]
    with pytest.raises(ValueError):
        testsets.document_sample(data, {"social": 4}, seed=5)


def test_wmt24pp_drops_the_canary_and_bad_sources(tmp_path):
    lines = [
        {"lp": "en-de_DE", "domain": "canary", "document_id": "c", "segment_id": 0,
         "is_bad_source": True, "source": "CANARY", "target": "CANARY", "original_target": "x"},
        {"lp": "en-de_DE", "domain": "news", "document_id": "d", "segment_id": 1,
         "is_bad_source": False, "source": "Hi", "target": "Hallo", "original_target": "x"},
        {"lp": "en-de_DE", "domain": "news", "document_id": "d", "segment_id": 2,
         "is_bad_source": True, "source": "??", "target": "??", "original_target": "x"},
    ]
    path = tmp_path / "en-de_DE.jsonl"
    path.write_text("\n".join(json.dumps(x) for x in lines), encoding="utf-8")
    assert testsets.load_wmt24pp(path) == [
        {"id": "1", "source": "Hi", "reference": "Hallo", "domain": "news"}
    ]
    assert testsets.load_wmt24pp(path, documents=True)[0]["document"] == "d"


def test_flores_pairs_both_sides_by_id(tmp_path):
    de = tmp_path / "deu.jsonl"
    en = tmp_path / "eng.jsonl"
    de.write_text('{"id": 2, "text": "zwei", "domain": "wikinews"}\n'
                  '{"id": 10, "text": "zehn", "domain": "wikivoyage"}\n', encoding="utf-8")
    en.write_text('{"id": 10, "text": "ten"}\n{"id": 2, "text": "two"}\n', encoding="utf-8")
    assert [r["id"] for r in testsets.load_flores(de, en)] == ["2", "10"]
    assert testsets.load_flores(de, en)[1]["reference"] == "ten"


def test_the_committed_manifest_is_consistent():
    manifest = json.loads(testsets.MANIFEST.read_text(encoding="utf-8"))
    names = [s["name"] for s in manifest["sets"]]
    assert len(names) == len(set(names))
    for spec in manifest["sets"]:
        assert spec["pair"] in ("en-de", "de-en")
        if spec.get("ids"):
            # A set drawn by document has as many ids as its documents have
            # segments, so only a set drawn by segment has a fixed size.
            if "size" in spec["sample"]:
                assert len(spec["ids"]) == spec["sample"]["size"]
            assert len(set(spec["ids"])) == len(spec["ids"])
        if spec["kind"] == "local":
            data = testsets.canonical(testsets.load_local(testsets.LAB / spec["file"]))
            assert testsets.sha256(data) == spec["sha256"]
