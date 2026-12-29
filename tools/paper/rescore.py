"""Scores again, with other settings of the character model, the sentences the engine chose from
(data/paper/pred/<set>/feats<name>.<way>.txt, from MACIME_FEATS), to see what a setting would do
without building and running the engine for each.

usage: python -I rescore.py <name> <way> <out.tsv> <model.gguf> <context chars> [shard shards]
Writes, for each row, the id and the model's log probability of every sentence, in the feats order.
"""
import pathlib
import sys

import torch

ROOT = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools"))
from evil import Evil  # noqa: E402


def main():
    name, way, out, model, keep = sys.argv[1:6]
    shard, shards = (int(x) for x in (sys.argv[6:8] or [0, 1]))
    torch.set_num_threads(1)
    before = {l.split("\t")[0]: l.split("\t")[1] for l in (ROOT / "data/paper/tune.tsv").read_text("utf-8").splitlines()[1:]}
    m = Evil(model)
    lines = (ROOT / f"data/paper/pred/tune/feats{name}.{way}.txt").read_text("utf-8").splitlines()
    with open(out, "w", encoding="utf-8") as f:
        for k, line in enumerate(lines):
            if k % shards != shard:
                continue
            i, _, *items = line.split("\t")
            texts = [c.split("|")[0] for c in items if c.count("|") == 6]
            ctx = before[i].replace("\\n", "\n")
            ctx = ctx[len(ctx) - int(keep):] if int(keep) > 0 else ""
            scores = m.score(ctx, texts) if texts else []
            f.write(i + "\t" + "\t".join(f"{s:.4f}" for s in scores) + "\n")


if __name__ == "__main__":
    main()
