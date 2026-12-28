"""Small character language model: the shared pieces of training, evaluation and export."""
import gzip
import json
import pathlib

import torch
from torch import nn

ROOT = pathlib.Path(__file__).parent.parent
LM_DIR = ROOT / "data" / "lm"
BOS, UNK = 0, 1


def utterances(path, limit=None):
    """Lines of chat from an LCCC jsonl.gz file. A file still downloading ends early, quietly."""
    n = 0
    try:
        with gzip.open(path, "rt", encoding="utf-8") as fh:
            for line in fh:
                for u in json.loads(line):
                    toks = u.split()
                    out = []
                    for t in toks:
                        # LCCC splits every character; keep a space only between two ASCII words.
                        if out and t.isascii() and t.isalnum() and out[-1][-1:].isascii() and out[-1][-1:].isalnum():
                            out.append(" ")
                        out.append(t)
                    yield "".join(out)
                    n += 1
                    if limit and n >= limit:
                        return
    except (EOFError, gzip.BadGzipFile, OSError):
        return


class Vocab:
    def __init__(self, chars):
        self.chars = ["<bos>", "<unk>"] + list(chars)
        self.index = {c: i for i, c in enumerate(self.chars)}

    def encode(self, text):
        return [self.index.get(c, UNK) for c in text]

    def save(self, path):
        path.write_text("\n".join(self.chars[2:]), "utf-8")

    @staticmethod
    def load(path):
        return Vocab(path.read_text("utf-8").split("\n"))


class CharLM(nn.Module):
    """One GRU layer; the output layer shares the embedding table to keep the file small."""

    def __init__(self, vocab, emb=256, hidden=768):
        super().__init__()
        self.emb = nn.Embedding(vocab, emb)
        self.rnn = nn.GRU(emb, hidden, batch_first=True)
        self.proj = nn.Linear(hidden, emb)
        self.bias = nn.Parameter(torch.zeros(vocab))

    def forward(self, x, h=None):
        y, h = self.rnn(self.emb(x), h)
        return self.proj(y) @ self.emb.weight.T + self.bias, h


def load_model(path=None):
    path = path or LM_DIR / "model.pt"
    ck = torch.load(path, map_location="cpu")
    vocab = Vocab.load(LM_DIR / "vocab.txt")
    m = CharLM(len(vocab.chars), **ck["shape"])
    m.load_state_dict(ck["state"])
    m.eval()
    return m, vocab


@torch.no_grad()
def score(model, vocab, context, candidates, max_context=48):
    """log P(candidate | context) for each candidate, in nats."""
    ctx = [BOS] + vocab.encode(context[-max_context:])
    # Run the context once; every candidate continues from that state.
    h = model(torch.tensor([ctx[:-1]]))[1] if len(ctx) > 1 else None
    last = ctx[-1]
    out = [0.0] * len(candidates)
    by_len = {}
    for i, c in enumerate(candidates):
        by_len.setdefault(len(c), []).append(i)
    for n, idx in by_len.items():
        if n == 0:
            continue
        seqs = torch.tensor([[last] + vocab.encode(candidates[i]) for i in idx])
        hh = None if h is None else h.expand(-1, len(idx), -1).contiguous()
        logits, _ = model(seqs[:, :-1], hh)
        lp = torch.log_softmax(logits, -1).gather(2, seqs[:, 1:, None]).squeeze(2).sum(1)
        for j, i in enumerate(idx):
            out[i] = lp[j].item()
    return out
