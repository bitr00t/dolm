"""Score one `dolm bench` run against its test set.

    uv run score.py data/wmt24pp-en-de.jsonl runs/tg4b-q8/wmt24pp-en-de
    uv run --group comet score.py --comet data/... runs/...

Writes `scores.json` into the run directory. The string metrics come from
sacrebleu: chrF++ and BLEU, corpus level, with their signatures so anyone can
reproduce them. With --comet it adds COMET-22 (wmt22-comet-da, which reads the
reference), and with --kiwi CometKiwi (wmt22-cometkiwi-da, which doesn't). Both
report the mean over segments and a bootstrap 95% interval for that mean.

COMET needs the `comet` dependency group, which pulls in PyTorch. On a GPU it
takes a few minutes per run, on a CPU much longer. CometKiwi is gated and its
licence is non-commercial, so it's opt-in.

Every score also records how many translations came out much shorter than
their reference. Phase 0 showed TranslateGemma stopping halfway through a
segment without any error, and a mean score can hide that.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import sys
from pathlib import Path

import numpy as np
import sacrebleu

# Model repositories and the revisions the scores in results/ came from.
COMET = ("Unbabel/wmt22-comet-da", "2760a223ac957f30acfb18c8aa649b01cf1d75f2")
KIWI = ("Unbabel/wmt22-cometkiwi-da", "1ad785194e391eebc6c53e2d0776cada8f83179a")

# A translation shorter than this fraction of its reference (in characters)
# counts as cut short.
SHORT = 0.5

BOOTSTRAP_SAMPLES = 1000


def read_jsonl(path: Path) -> list[dict]:
    return [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines() if line]


def sha256_file(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def align(testset: list[dict], hyps: list[dict]) -> tuple[list[dict], list[str], int]:
    """Pair every test segment with its hypothesis, in test set order.

    A segment the run never translated, or that ended in an error, scores as
    an empty translation. Returns the segments, the hypotheses and how many
    were missing.
    """
    by_id = {h["id"]: h for h in hyps}
    out, missing = [], 0
    for seg in testset:
        h = by_id.get(seg["id"])
        if h is None:
            missing += 1
        out.append(h["hypothesis"] if h else "")
    return testset, out, missing


def string_metrics(refs: list[str], hyps: list[str], target: str) -> dict:
    chrf = sacrebleu.metrics.CHRF(word_order=2)
    bleu = sacrebleu.metrics.BLEU(trg_lang=target)
    c = chrf.corpus_score(hyps, [refs])
    b = bleu.corpus_score(hyps, [refs])
    return {
        "chrf++": {"score": round(c.score, 2), "signature": str(chrf.get_signature())},
        "bleu": {"score": round(b.score, 2), "signature": str(bleu.get_signature())},
    }


def cut_short(refs: list[str], hyps: list[str]) -> int:
    return sum(1 for r, h in zip(refs, hyps, strict=True) if r and len(h) < SHORT * len(r))


def bootstrap_ci(scores: list[float], seed: int = 0) -> list[float]:
    """95% percentile interval for the mean, from resampled segments."""
    values = np.asarray(scores, dtype=np.float64)
    rng = np.random.default_rng(seed)
    idx = rng.integers(0, len(values), size=(BOOTSTRAP_SAMPLES, len(values)))
    means = values[idx].mean(axis=1)
    lo, hi = np.percentile(means, [2.5, 97.5])
    return [round(float(lo), 4), round(float(hi), 4)]


class Comet:
    """A COMET model, loaded once and reused across runs."""

    def __init__(self, repo: str, revision: str, batch_size: int = 16):
        import torch
        from comet import load_from_checkpoint
        from huggingface_hub import snapshot_download

        path = Path(snapshot_download(repo, revision=revision))
        self.model = load_from_checkpoint(str(path / "checkpoints" / "model.ckpt"))
        self.repo, self.revision = repo, revision
        self.batch_size = batch_size
        self.gpus = 1 if torch.cuda.is_available() else 0

    def score(self, sources: list[str], hyps: list[str], refs: list[str] | None) -> dict:
        data = [
            {"src": s, "mt": h, **({"ref": r} if refs is not None else {})}
            for s, h, r in zip(sources, hyps, refs or [None] * len(hyps), strict=True)
        ]
        out = self.model.predict(data, batch_size=self.batch_size, gpus=self.gpus)
        seg = [float(x) for x in out.scores]
        return {
            "model": self.repo,
            "revision": self.revision,
            "mean": round(float(np.mean(seg)), 4),
            "ci95": bootstrap_ci(seg),
            "segments": [round(x, 4) for x in seg],
        }


def score_run(
    testset_path: Path,
    run_dir: Path,
    comet: Comet | None = None,
    kiwi: Comet | None = None,
) -> dict:
    testset = read_jsonl(testset_path)
    hyp_path = run_dir / "hypotheses.jsonl"
    run = json.loads((run_dir / "run.json").read_text(encoding="utf-8"))
    target = run["pair"].split("-")[1]
    segs, hyps, missing = align(testset, read_jsonl(hyp_path))
    sources = [s["source"] for s in segs]
    refs = [s["reference"] for s in segs]

    scores = {
        "testset": testset_path.name,
        "testset_sha256": sha256_file(testset_path),
        "hypotheses_sha256": sha256_file(hyp_path),
        "segments": len(segs),
        "missing": missing,
        "cut_short": cut_short(refs, hyps),
        "length_ratio": round(sum(map(len, hyps)) / max(1, sum(map(len, refs))), 4),
        **string_metrics(refs, hyps, target),
    }
    if comet:
        scores["comet22"] = comet.score(sources, hyps, refs)
    if kiwi:
        scores["cometkiwi"] = kiwi.score(sources, hyps, None)
    return scores


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("testset", type=Path)
    parser.add_argument("run", type=Path, help="directory dolm bench wrote")
    parser.add_argument("--comet", action="store_true", help="add COMET-22")
    parser.add_argument("--kiwi", action="store_true", help="add CometKiwi (gated)")
    args = parser.parse_args()

    comet = Comet(*COMET) if args.comet else None
    kiwi = Comet(*KIWI) if args.kiwi else None
    scores = score_run(args.testset, args.run, comet, kiwi)
    (args.run / "scores.json").write_text(json.dumps(scores, indent=2) + "\n", encoding="utf-8")
    shown = {k: v for k, v in scores.items() if k not in ("comet22", "cometkiwi")}
    print(json.dumps(shown, indent=2))
    for key in ("comet22", "cometkiwi"):
        if key in scores:
            print(f"{key}: {scores[key]['mean']} {scores[key]['ci95']}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
