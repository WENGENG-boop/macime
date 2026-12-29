"""What the engine chose from on the tuning set (MACIME_FEATS), and which weights would choose best.

usage: python -I tune.py <name> [--set tune] [--extra label=file.tsv ...] [--by-kind]
Reads data/paper/pred/<set>/feats<name>.<way>.txt. An extra file (rescore.py, ngram.py) gives one
more score per sentence: lines "<id>" or "<way>:<id>", then the scores in the feats order.
For every way of typing: how often the target is among the sentences of rime, of the decoder, of the
model's own search and of all; how often it is first with the engine's weights, from the old sources
alone, from the model alone, and from all; and weights fitted by maximum likelihood (softmax over the
candidates), scored on rows they were not fitted on (two halves). --by-kind fits each kind of text
apart.
"""
import argparse
import collections
import pathlib

import numpy as np
import torch

ROOT = pathlib.Path(__file__).resolve().parents[2]
BASE = ["lm", "gram", "dict", "ln rime", "not rime", "model only"]


def read_extra(path):
    out = {}
    for line in pathlib.Path(path).read_text("utf-8").splitlines():
        key, *s = line.split("\t")
        out[key] = [float(x) for x in s if x]
    return out


def load(name, way, which, extras=()):
    target = {l.split("\t")[0]: l.split("\t")[3] for l in (ROOT / f"data/paper/{which}.tsv").read_text("utf-8").splitlines()[1:]}
    out = []
    f = ROOT / f"data/paper/pred/{which}/feats{name}.{way}.txt"
    if not f.exists():
        return out
    for line in f.read_text("utf-8").splitlines():
        i, short, *items = line.split("\t")
        cands = [c.split("|") for c in items if c.count("|") == 6]
        for e in extras:
            more = e.get(f"{way}:{i}", e.get(i))
            if more is None or len(more) != len(cands):
                cands = None
                break
            cands = [c + [x] for c, x in zip(cands, more)]
        if cands is not None:
            out.append((i, int(short), target[i], cands))
    return out


def features(c):
    lm, gram, dic, rime = float(c[1]), float(c[2]), float(c[3]), int(c[4])
    base = [lm, gram, dic, -np.log1p(rime) if rime >= 0 else 0.0, -float(rime < 0), -float(rime < 0 and int(c[5]) < 0)]
    return base + [float(x) for x in c[7:]]


def first(rows, w, allowed=lambda c: True):
    hit = []
    for _, _, t, cands in rows:
        some = [c for c in cands if allowed(c)]
        hit.append(bool(some) and max(some, key=lambda c: float(np.dot(w, features(c))))[0] == t)
    return np.array(hit)


def fit(rows, l2=1e-3):
    """Weights by maximum likelihood, shown divided by lm's."""
    x, y, mask = [], [], []
    most = max(len(r[3]) for r in rows)
    k = len(features(rows[0][3][0]))
    for _, _, t, cands in rows:
        at = [j for j, c in enumerate(cands) if c[0] == t]
        if at:
            f = [features(c) for c in cands]
            x.append(f + [[0.0] * k] * (most - len(f)))
            mask.append([0.0] * len(f) + [-1e9] * (most - len(f)))
            y.append(at[0])
    x, y, mask = torch.tensor(x, dtype=torch.float32), torch.tensor(y), torch.tensor(mask)
    w = torch.zeros(k)
    w[0] = 1.0
    w.requires_grad_(True)
    opt = torch.optim.LBFGS([w], max_iter=300, line_search_fn="strong_wolfe")

    def loss():
        opt.zero_grad()
        v = torch.nn.functional.cross_entropy(x @ w + mask, y) + l2 * (w[1:] ** 2).sum()
        v.backward()
        return v

    opt.step(loss)
    w = w.detach().numpy()
    return w / w[0]


def held_out(rows, by_kind):
    """Whether each row is right with weights fitted on the other half (of its kind, with by_kind)."""
    out = {}
    groups = collections.defaultdict(list)
    for r in rows:
        groups[r[0].split("-")[0] if by_kind else ""].append(r)
    for some in groups.values():
        for half in (0, 1):
            train = [r for j, r in enumerate(some) if j % 2 != half]
            w = fit(train)
            out.update({r[0]: h for r, h in zip(some[half::2], first(some[half::2], w))})
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("name")
    ap.add_argument("--set", default="tune")
    ap.add_argument("--extra", action="append", default=[])
    ap.add_argument("--by-kind", action="store_true")
    a = ap.parse_args()
    labels = [e.split("=", 1)[0] for e in a.extra]
    extras = [read_extra(e.split("=", 1)[1]) for e in a.extra]
    old = lambda c: int(c[4]) >= 0 or int(c[5]) >= 0
    model = lambda c: int(c[6]) >= 0
    for way in ("full", "word", "half", "initial"):
        rows = load(a.name, way, a.set, extras)
        if not rows:
            continue
        k = len(BASE) + len(extras)
        now = np.zeros(k)
        now[0], now[2] = 1, 0.1
        alone = np.zeros(k)
        alone[0] = 1
        have = [r for r in rows if r[3]]
        kinds = collections.defaultdict(list)
        for r in have:
            kinds[r[0].split("-")[0]].append(r)
        print(f"\n== {way}: {len(rows)} rows, {len(have)} with a pool of sentences")
        print(f"  {'':8} among: rime  decoder  model  all  | first: old sources  model alone  all, same weights  all, fitted")
        fitted = held_out(have, a.by_kind)
        for kind, some in [*kinds.items(), ("all", have)]:
            among = [np.mean([any(c[0] == t and ok(c) for c in cs) for _, _, t, cs in some]) for ok in
                     (lambda c: int(c[4]) >= 0, lambda c: int(c[5]) >= 0, model, lambda c: True)]
            tops = [first(some, now, old), first(some, alone, model), first(some, now), np.array([fitted[r[0]] for r in some])]
            print(f"  {kind:8}" + "".join(f"{100 * x:7.1f}" for x in among) + "   |" + "".join(f"{100 * t.mean():12.1f}" for t in tops) + f"   n={len(some)}")
        print("  fitted on all:", ", ".join(f"{n} {v:.3f}" for n, v in zip(BASE + labels, fit(have))))


if __name__ == "__main__":
    main()
