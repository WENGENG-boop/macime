"""A character n-gram model counted from the training splits of the benchmarks (PD, TP, LCCC), as a
second opinion on the sentences the engine chose from: how much does knowing the kind of text help?

usage: python -I ngram.py <set> <name> <out.tsv> [--order 4] [--corpus pd,tp,lccc] [--smooth dirichlet|discount]
Reads data/paper/pred/<set>/feats<name>.<way>.txt for every way there is; writes, for each row,
"<way>:<id>" and ln P(sentence | text before) for each sentence, in the feats order.

Only what those sentences need is counted, so it stays small. Lines that are a target of the test
or tuning set are left out, and so are LCCC's first 20000 talks (the tuning set's).
Smoothing, down to add-one over characters:
  dirichlet  P(w|h) = (c(hw) + MU * P(w|h')) / (c(h) + MU)
  discount   P(w|h) = (max(c(hw) - D, 0) + D * T(h) * P(w|h')) / c(h), T(h) the characters seen after h
"""
import argparse
import gzip
import itertools
import json
import math
import pathlib
from collections import Counter, defaultdict

ROOT = pathlib.Path(__file__).resolve().parents[2]
THIRD = ROOT / "third_party"
MU = 2.0
D = 0.75
BOS = "\x02"


def rows(which):
    return {l.split("\t")[0]: l.split("\t") for l in (ROOT / f"data/paper/{which}.tsv").read_text("utf-8").splitlines()[1:]}


def corpus(names, skip):
    for name in ("pd", "tp"):
        if name not in names:
            continue
        with (THIRD / f"openime/{name}.train.ali").open(encoding="utf-8") as f:
            for line in f:
                t = "".join(w.rsplit("_", 1)[-1] for w in line.split())
                if t and t not in skip:
                    yield t
    if "lccc" in names:
        with gzip.open(THIRD / "lccc/lccc_base_train.jsonl.gz", "rt", encoding="utf-8") as f:
            for line in itertools.islice(f, 20000, 1_500_000):
                for u in json.loads(line):
                    u = u.replace(" ", "")
                    if u not in skip:
                        yield u


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("set")
    ap.add_argument("name")
    ap.add_argument("out")
    ap.add_argument("--order", type=int, default=4)
    ap.add_argument("--corpus", default="pd,tp,lccc")
    ap.add_argument("--smooth", default="dirichlet", choices=["dirichlet", "discount"])
    ap.add_argument("--only", default="", help="only rows whose id starts with this")
    a = ap.parse_args()
    order, names = a.order, set(a.corpus.split(","))
    skip = {r[3] for r in rows("test").values()} | {r[3] for r in rows("tune").values()}
    data = rows(a.set)
    pools = []
    for f in sorted((ROOT / f"data/paper/pred/{a.set}").glob(f"feats{a.name}.*.txt")):
        way = f.name.split(".")[-2]
        for line in f.read_text("utf-8").splitlines():
            i, _, *items = line.split("\t")
            if not i.startswith(a.only):
                continue
            texts = [c.split("|")[0] for c in items if c.count("|") == 6]
            ctx = BOS + data[i][1].replace("\\n", "\n")[-(order - 1):] if data[i][1] else BOS
            pools.append((f"{way}:{i}", ctx, texts))
    need, ctxs = set(), set()
    for _, ctx, texts in pools:
        for t in texts:
            s = ctx + t
            for j in range(len(ctx), len(s)):
                for n in range(1, order + 1):
                    if j - n + 1 >= 0:
                        need.add(s[j - n + 1:j + 1])
                        ctxs.add(s[j - n + 1:j])
    count, total, lines = Counter(), 0, 0
    after = defaultdict(set)
    for t in corpus(names, skip):
        s = BOS + t
        lines += 1
        total += len(t)
        for j in range(1, len(s)):
            for n in range(1, order + 1):
                if j - n + 1 < 0:
                    break
                g = s[j - n + 1:j + 1]
                h = g[:-1]
                if h not in ctxs:
                    if n > 1:
                        break
                    continue
                count[("h", h)] += 1
                if a.smooth == "discount" and n > 1:
                    after[h].add(g[-1])
                if g in need:
                    count[g] += 1
    print(f"{lines} lines, {total} characters; {len(need)} n-grams wanted, {sum(1 for g in need if count[g])} seen")
    vocab = 9000

    def logp(s, start):
        lp = 0.0
        for j in range(start, len(s)):
            p = (count[s[j]] + 1) / (total + vocab)
            for n in range(2, order + 1):
                if j - n + 1 < 0:
                    break
                h = s[j - n + 1:j]
                ch = count[("h", h)]
                if a.smooth == "dirichlet":
                    p = (count[h + s[j]] + MU * p) / (ch + MU)
                elif ch:
                    p = (max(count[h + s[j]] - D, 0) + D * len(after[h]) * p) / ch
            lp += math.log(p)
        return lp

    with open(a.out, "w", encoding="utf-8") as f:
        for key, ctx, texts in pools:
            f.write(key + "\t" + "\t".join(f"{logp(ctx + t, len(ctx)):.4f}" for t in texts) + "\n")


if __name__ == "__main__":
    main()
