"""Scores of every system on the paper's test set, from the predictions that run.ps1 wrote.

usage: python -I score.py <test|dev|c246> [system ...] [--against full] [--fold]
For each kind of text and way of typing: how often the target is first, and among the first nine, with
95% intervals (bootstrap over rows); and McNemar's exact test of each system against one of them.
Only rows that every compared system has are counted.
"""
import collections
import math
import pathlib
import sys

import numpy as np

ROOT = pathlib.Path(__file__).resolve().parents[2]
WAYS = ["full", "word", "half", "initial"]
ORDER = ["google", "rime", "rime+gram", "lm-given", "lm", "decoder", "rerank", "full-mini", "full"]


def fold(text):
    """他, 她 and 它 are one, and so are 的, 地 and 得, as rime-schema-compare counts."""
    return text.translate(str.maketrans("她它地得", "他他的的"))


def table(path):
    return [l.split("\t") for l in path.read_text("utf-8").splitlines()]


def mcnemar(a, b):
    """Two-sided exact p: of the rows only one of the two gets right, how even is the split?"""
    x, y = int((a & ~b).sum()), int((~a & b).sum())
    n, k = x + y, min(x, y)
    if n == 0:
        return 1.0
    logs = [math.lgamma(n + 1) - math.lgamma(i + 1) - math.lgamma(n - i + 1) - n * math.log(2) for i in range(k + 1)]
    return min(1.0, 2 * sum(math.exp(v) for v in logs))


def interval(hit, rng):
    # The mean of a resample of n rows is a binomial draw.
    draws = rng.binomial(len(hit), hit.mean(), 4000) / len(hit)
    return np.percentile(draws, [2.5, 97.5]) * 100


if __name__ == "__main__":
    args = sys.argv[1:]
    against = args.pop(args.index("--against") + 1) if "--against" in args else "full"
    args = [a for a in args if a != "--against"]
    same = fold if "--fold" in args else str
    args = [a for a in args if a != "--fold"]
    which, wanted = args[0], args[1:]
    rows = table(ROOT / f"data/paper/{which}.tsv")[1:]
    target = {r[0]: same(r[3]) for r in rows}
    pred = collections.defaultdict(dict)
    for f in (ROOT / f"data/paper/pred/{which}").glob("*.tsv"):
        system, way = f.name[:-4].rsplit(".", 1)
        if not wanted or system in wanted:
            pred[way][system] = {r[0]: [same(c) for c in r[1:]] for r in table(f)}
    rng = np.random.default_rng(0)
    for way in WAYS:
        if way not in pred:
            continue
        systems = sorted(pred[way], key=lambda s: (ORDER.index(s) if s in ORDER else 99, s))
        typed = {r[0] for r in rows if r[4 + WAYS.index(way)]}
        for domain in dict.fromkeys(r[0].split("-")[0] for r in rows):
            ids = [i for i in target if i.startswith(domain + "-") and i in typed and all(i in pred[way][s] for s in systems)]
            if not ids:
                continue
            print(f"\n{way} / {domain}  n={len(ids)}")
            hits = {s: np.array([pred[way][s][i][:1] == [target[i]] for i in ids]) for s in systems}
            for s in systems:
                nine = np.mean([target[i] in pred[way][s][i][:9] for i in ids]) * 100
                low, high = interval(hits[s], rng)
                p = "" if s == against or against not in hits else f"  p vs {against} {mcnemar(hits[s], hits[against]):.2g}"
                print(f"  {s:<14} first {hits[s].mean() * 100:5.1f} [{low:.1f}, {high:.1f}]  nine {nine:5.1f}{p}")
