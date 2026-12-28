"""Does the character model improve first-candidate accuracy?

usage: python -I rerank_eval.py <dump.tsv>...
Weights are tuned on even rows and reported on odd rows only.
"""
import math
import sys

import torch

sys.path.insert(0, str(__import__("pathlib").Path(__file__).parent))
from lm import load_model, score  # noqa: E402

torch.set_num_threads(4)
WEIGHTS = [0.0, 0.25, 0.5, 0.75, 1.0, 1.5, 2.0, 3.0, 5.0, 8.0]


def rows(path):
    for line in open(path, encoding="utf-8"):
        f = line.rstrip("\n").split("\t")
        yield f[0], f[1], f[2], [c for c in f[3:] if c]


def main():
    model, vocab = load_model()
    for path in sys.argv[1:]:
        data = []
        for ctx, target, letters, cands in rows(path):
            # Only candidates that cover all the letters compete: the leading run of equal length.
            n = len(cands[0]) if cands else 0
            group = [c for c in cands[: next((i for i, c in enumerate(cands) if len(c) != n), len(cands))]][:12]
            lm = score(model, vocab, ctx, group) if len(group) > 1 else [0.0] * len(group)
            data.append((target, group, lm))

        def accuracy(rows_, w):
            ok = 0
            for target, group, lm in rows_:
                if not group:
                    continue
                best = max(range(len(group)), key=lambda i: lm[i] - w * math.log(1 + i))
                ok += group[best] == target
            return ok / len(rows_)

        dev, test = data[0::2], data[1::2]
        best = max(WEIGHTS, key=lambda w: accuracy(dev, w))
        base = sum(1 for t, g, _ in test if g and g[0] == t) / len(test)
        reach = sum(1 for t, g, _ in test if t in g) / len(test)
        print(f"{path}: n={len(test)} first-choice {base:.1%} -> {accuracy(test, best):.1%} "
              f"(prior weight {best}; target among candidates {reach:.1%})", flush=True)


if __name__ == "__main__":
    main()
