"""Freeze, fetch and check the evaluation test sets.

The public test sets don't live in this repository. WMT24++ carries a canary
string so it stays out of training data, and FLORES+ asks people not to post
its text where crawlers can read it. What the repository holds instead is
`testsets/testsets.json`: for every set, the dataset revision, the exact
segment ids, and the SHA-256 of the file this script builds from them.

    uv run testsets.py fetch          # build data/*.jsonl and check every hash
    uv run testsets.py fetch --pin    # first run only: choose ids, record hashes

A set without ids gets them from a seeded random draw over the source data,
stratified by domain. `fetch` refuses to write such a set until you pass
`--pin`, which writes the ids and the hash into testsets.json. Commit that
change on its own, the same way model pins get their own commit.

FLORES+ is gated: accept the terms on its Hugging Face page and run
`hf auth login` once before the first fetch. The in-house sets are ours and
sit in testsets/ as plain files.

Every built file has one JSON object per line with `id`, `source`,
`reference` and `domain`, keys sorted, so the hash is stable. Two fields are
optional: `document` groups the segments of a document-level set, and `keep`
lists the strings a protection set expects back verbatim.

A document-level set draws whole documents instead of segments: its sample
names how many documents to take from each domain.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import random
import sys
from collections import defaultdict
from pathlib import Path

LAB = Path(__file__).resolve().parent
MANIFEST = LAB / "testsets" / "testsets.json"
DATA = LAB / "data"

# Exit code for "worked, but the manifest needs a pin first".
NEEDS_PIN = 2


FIELDS = ("id", "source", "reference", "domain")
OPTIONAL = ("document", "keep", "terms")


def canonical(rows: list[dict]) -> bytes:
    """The bytes a set is hashed and stored as."""
    lines = [
        json.dumps(
            {k: row[k] for k in FIELDS + OPTIONAL if k in FIELDS or k in row},
            ensure_ascii=False,
            sort_keys=True,
        )
        for row in rows
    ]
    return ("\n".join(lines) + "\n").encode("utf-8")


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def stratified_sample(rows: list[dict], k: int, seed: int) -> list[str]:
    """Pick `k` ids, spread over domains in proportion to their size.

    Each domain gets its share rounded down, and the leftover slots go to the
    domains with the largest remainders (ties broken by name). Within a
    domain the draw comes from `random.Random(seed)` over the sorted ids. The
    result keeps the order of `rows`, so documents read in sequence.
    """
    if k > len(rows):
        raise ValueError(f"asked for {k} segments, the data has {len(rows)}")
    by_domain: dict[str, list[str]] = defaultdict(list)
    for row in rows:
        by_domain[row["domain"]].append(row["id"])
    total = len(rows)
    shares = {d: k * len(ids) / total for d, ids in by_domain.items()}
    counts = {d: int(s) for d, s in shares.items()}
    leftover = k - sum(counts.values())
    for d in sorted(shares, key=lambda d: (-(shares[d] - counts[d]), d))[:leftover]:
        counts[d] += 1

    rng = random.Random(seed)
    chosen: set[str] = set()
    for d in sorted(by_domain):
        chosen.update(rng.sample(sorted(by_domain[d]), counts[d]))
    return [row["id"] for row in rows if row["id"] in chosen]


def document_sample(rows: list[dict], per_domain: dict[str, int], seed: int) -> list[str]:
    """Pick whole documents: `per_domain[d]` of them from domain `d`.

    The draw comes from `random.Random(seed)` over the sorted document ids of
    each domain, domains in name order. The result holds the ids of every
    segment in the chosen documents, in the order of `rows`.
    """
    docs: dict[str, set[str]] = defaultdict(set)
    for row in rows:
        docs[row["domain"]].add(row["document"])
    rng = random.Random(seed)
    chosen: set[str] = set()
    for d in sorted(per_domain):
        if per_domain[d] > len(docs[d]):
            raise ValueError(f"domain {d!r} has only {len(docs[d])} documents")
        chosen.update(rng.sample(sorted(docs[d]), per_domain[d]))
    return [row["id"] for row in rows if row["document"] in chosen]


def load_wmt24pp(path: Path, documents: bool = False) -> list[dict]:
    rows = []
    for line in path.read_text(encoding="utf-8").splitlines():
        r = json.loads(line)
        # The canary line and the sources the WMT24++ authors flagged as
        # broken don't belong in a test set.
        if r["domain"] == "canary" or r["is_bad_source"]:
            continue
        row = {
            "id": str(r["segment_id"]),
            "source": r["source"],
            "reference": r["target"],
            "domain": r["domain"],
        }
        if documents:
            row["document"] = r["document_id"]
        rows.append(row)
    return rows


def load_flores(source: Path, reference: Path) -> list[dict]:
    def read(path: Path) -> dict[str, dict]:
        out = {}
        for line in path.read_text(encoding="utf-8").splitlines():
            r = json.loads(line)
            out[str(r["id"])] = r
        return out

    src, ref = read(source), read(reference)
    if src.keys() != ref.keys():
        raise ValueError("the FLORES+ files don't hold the same ids")
    return [
        {
            "id": i,
            "source": src[i]["text"],
            "reference": ref[i]["text"],
            "domain": src[i].get("domain") or "unknown",
        }
        for i in sorted(src, key=int)
    ]


def load_local(path: Path) -> list[dict]:
    return [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines() if line]


def download(spec: dict, name: str) -> Path:
    from huggingface_hub import hf_hub_download

    return Path(
        hf_hub_download(spec["repo"], name, repo_type="dataset", revision=spec["revision"])
    )


def rows_for(spec: dict) -> list[dict]:
    kind = spec["kind"]
    if kind == "wmt24pp":
        documents = "documents" in spec.get("sample", {})
        return load_wmt24pp(download(spec, spec["files"]["data"]), documents)
    if kind == "flores":
        return load_flores(
            download(spec, spec["files"]["source"]), download(spec, spec["files"]["reference"])
        )
    if kind == "local":
        return load_local(LAB / spec["file"])
    raise ValueError(f"unknown kind {kind!r}")


def build(spec: dict) -> tuple[list[dict], bool]:
    """The rows of a set, and whether its ids were drawn just now."""
    rows = rows_for(spec)
    if spec["kind"] == "local":
        return rows, False
    if spec.get("ids"):
        by_id = {r["id"]: r for r in rows}
        missing = [i for i in spec["ids"] if i not in by_id]
        if missing:
            raise ValueError(f"{spec['name']}: ids not in the data: {missing[:5]}")
        return [by_id[i] for i in spec["ids"]], False
    sample = spec["sample"]
    if "documents" in sample:
        ids = document_sample(rows, sample["documents"], sample["seed"])
    else:
        ids = stratified_sample(rows, sample["size"], sample["seed"])
    keep = set(ids)
    return [r for r in rows if r["id"] in keep], True


def fetch(pin: bool, only: list[str]) -> int:
    manifest = json.loads(MANIFEST.read_text(encoding="utf-8"))
    DATA.mkdir(exist_ok=True)
    status = 0
    changed = False
    for spec in manifest["sets"]:
        name = spec["name"]
        if only and name not in only:
            continue
        try:
            rows, drawn = build(spec)
        except Exception as e:
            if type(e).__name__ == "GatedRepoError":
                print(
                    f"{name}: {spec['repo']} is gated. Accept its terms on Hugging Face "
                    "and run `hf auth login`, then try again.",
                    file=sys.stderr,
                )
            else:
                print(f"{name}: {e}", file=sys.stderr)
            status = 1
            continue
        data = canonical(rows)
        digest = sha256(data)
        expected = spec.get("sha256")
        if expected and digest != expected:
            print(f"{name}: hash mismatch, expected {expected}, built {digest}", file=sys.stderr)
            status = 1
            continue
        if not expected or drawn:
            if not pin:
                print(f"{name}: not pinned yet; run again with --pin to record it")
                status = max(status, NEEDS_PIN)
                continue
            if drawn:
                spec["ids"] = [r["id"] for r in rows]
            spec["sha256"] = digest
            changed = True
            print(f"{name}: pinned {len(rows)} segments, sha256 {digest}")
        (DATA / f"{name}.jsonl").write_bytes(data)
        print(f"{name}: {len(rows)} segments, ok")
    if changed:
        MANIFEST.write_text(
            json.dumps(manifest, indent=2, ensure_ascii=False) + "\n", encoding="utf-8"
        )
        print(f"updated {MANIFEST.relative_to(LAB)}; commit it on its own")
    return status


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    sub = parser.add_subparsers(dest="command", required=True)
    p = sub.add_parser("fetch", help="build data/*.jsonl and check the hashes")
    p.add_argument("--pin", action="store_true", help="record ids and hashes for unpinned sets")
    p.add_argument("only", nargs="*", help="only these sets")
    args = parser.parse_args()
    return fetch(args.pin, args.only)


if __name__ == "__main__":
    sys.exit(main())
