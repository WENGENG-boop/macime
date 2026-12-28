"""Experiment: build whole sentences from dictionary words with the character model choosing.

The engine today lets the dictionary propose up to six sentences and the model only reorders them.
Here the model searches the lattice itself: every stretch of letters offers the dictionary's words
(dumped by `cli spans`), and a beam search keeps the sentences the model likes best.

usage: python -I decode_eval.py <jian|quan> <even|odd|all> [rows] [model.pt]
Score of a sentence: model log-prob + sum over words of (gamma*ln(dictionary weight) - alpha*ln(1+rank) + beta);
a negative beta favours fewer, longer words.
"""
import math
import pathlib
import sys
import time

import torch

sys.path.insert(0, str(pathlib.Path(__file__).parent))
from lm import BOS, LM_DIR, ROOT, load_model  # noqa: E402

SCHEME = sys.argv[1]
HALF = sys.argv[2]
LIMIT = int(sys.argv[3]) if len(sys.argv) > 3 else 10**9
MODEL = pathlib.Path(sys.argv[4]) if len(sys.argv) > 4 else LM_DIR / "model-43min.pt"
BEAM = 6
GRID = [(1.0, -4.0, 0.0), (2.0, -2.0, 0.0), (2.0, -4.0, 0.0), (1.0, -6.0, 0.1)]
torch.set_num_threads(4)


def load_weights():
    """Word -> largest weight over the dictionary's readings, from the frequency-bearing files."""
    weights = {}
    for name in ("8105", "base", "ext"):
        for line in (ROOT / f"third_party/rime-ice/cn_dicts/{name}.dict.yaml").read_text("utf-8").split("\n"):
            f = line.split("\t")
            if len(f) == 3 and not line.startswith("#") and f[2].isdigit():
                weights[f[0]] = max(weights.get(f[0], 0), int(f[2]))
    return weights


def load_syllables():
    syl = set()
    for line in (ROOT / "third_party/rime-ice/cn_dicts/8105.dict.yaml").read_text("utf-8").split("\n"):
        f = line.split("\t")
        if len(f) == 3 and not line.startswith("#"):
            syl.add(f[1])
    # A bare initial stands for a whole syllable.
    return syl | set("abcdefghijklmnopqrstuvwxyz") | {"zh", "ch", "sh"}


SYLLABLES = load_syllables()


def counts(letters):
    """Every number of syllables (or bare initials) the letters can be split into."""
    out = [set() for _ in range(len(letters) + 1)]
    out[0].add(0)
    for j in range(1, len(letters) + 1):
        for i in range(max(0, j - 6), j):
            if out[i] and letters[i:j] in SYLLABLES:
                out[j] |= {c + 1 for c in out[i]}
    return out[-1]


def load_rows():
    rows = []
    for k in range(3):
        cur = None
        path = ROOT / f"data/bench/dumps/spans-sent-{SCHEME}-{k}.tsv"
        for line in path.read_text("utf-8").split("\n"):
            f = line.split("\t")
            if f[0] == "R":
                cur = {"n": int(f[1]), "ctx": f[2], "target": f[3], "letters": f[4], "spans": {}}
                rows.append(cur)
            elif f[0] == "S":
                i, j = int(f[1]), int(f[2])
                # Rime offers words for a stretch it could only partly read; keep words that
                # spell every letter, one character per syllable or initial.
                ok = counts(cur["letters"][i:j])
                words = [w for w in f[3:] if len(w) in ok]
                if words:
                    cur["spans"].setdefault(i, []).append((j, words))
    rows.sort(key=lambda r: r["n"])
    # Sentence index, as eflow counts it: a row with no context starts a new sentence.
    s = 0
    for r in rows:
        if r["ctx"] == "":
            s += 1
        r["sentence"] = s
    return rows


def reachable(r):
    """Can the target be spelled with the dictionary's words for these letters?"""
    t, n = r["target"], len(r["letters"])
    seen, todo = {(0, 0)}, [(0, 0)]
    while todo:
        i, c = todo.pop()
        if i == n and c == len(t):
            return True
        for j, words in r["spans"].get(i, []):
            for w in words:
                if t.startswith(w, c) and (j, c + len(w)) not in seen:
                    seen.add((j, c + len(w)))
                    todo.append((j, c + len(w)))
    return False


@torch.no_grad()
def decode(model, vocab, weights, r, alpha, beta, gamma, cache):
    """Best sentence for the row's letters under one (alpha, beta). `cache` holds model scores
    shared across settings, keyed by (prefix text, word)."""
    n = len(r["letters"])
    ctx = [BOS] + vocab.encode(r["ctx"][-48:])
    h0 = model(torch.tensor([ctx[:-1]]))[1][0, 0] if len(ctx) > 1 else torch.zeros(model.rnn.hidden_size)
    beams = {0: [(0.0, "", h0, ctx[-1])]}
    for i in range(n):
        here = sorted(beams.pop(i, []), key=lambda b: -b[0])[:BEAM]
        if not here:
            continue
        todo = []
        for b in here:
            for j, words in r["spans"].get(i, []):
                for rank, w in enumerate(words):
                    todo.append((b, j, rank, w))
        # Model scores for (beam text, word) pairs not yet seen, batched by word length.
        need = {}
        for b, j, rank, w in todo:
            key = (b[1], w)
            if key not in cache:
                need.setdefault(len(w), {})[key] = b
        for length, group in need.items():
            keys = list(group)
            hs = torch.stack([group[k][2] for k in keys])[None]
            seqs = torch.tensor([[group[k][3]] + vocab.encode(k[1]) for k in keys])
            logits, h = model(seqs[:, :-1], hs.contiguous())
            lp = torch.log_softmax(logits, -1).gather(2, seqs[:, 1:, None]).squeeze(2).sum(1)
            for x, k in enumerate(keys):
                cache[k] = (lp[x].item(), h[0, x], seqs[x, -1].item())
        for b, j, rank, w in todo:
            lp, h, last = cache[(b[1], w)]
            s = b[0] + lp + gamma * math.log(1 + weights.get(w, 0)) - alpha * math.log(1 + rank) + beta
            beams.setdefault(j, []).append((s, b[1] + w, h, last))
    end = sorted(beams.get(n, []), key=lambda b: -b[0])
    return end[0][1] if end else ""


def main():
    rows = [r for r in load_rows() if HALF == "all" or (r["sentence"] % 2 == (0 if HALF == "even" else 1))][:LIMIT]
    model, vocab = load_model(MODEL)
    weights = load_weights()
    t = time.time()
    reach = sum(reachable(r) for r in rows)
    hits = [0] * len(GRID)
    for k, r in enumerate(rows):
        cache = {}
        for g, (a, b, c) in enumerate(GRID):
            out = decode(model, vocab, weights, r, a, b, c, cache)
            hits[g] += out == r["target"]
            if g == 2 and out != r["target"] and k < 40:
                print(f"    {r['letters']}: {out} / {r['target']}")
        if k % 100 == 99:
            print(f"  {k+1} rows, {time.time()-t:.0f}s", flush=True)
    n = len(rows)
    print(f"decode {SCHEME} {HALF}: n={n}, target spellable from dictionary words {100*reach/n:.1f}%, {time.time()-t:.0f}s")
    for g, (a, b, c) in enumerate(GRID):
        print(f"  alpha {a:<4} beta {b:<5} gamma {c:<4} top1 {100*hits[g]/n:.1f}%")


main()
