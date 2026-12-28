"""A small word-level LSTM for English word prediction, trained on the CPU.

    python tools/train_en_lm.py prep                 token stream from Tatoeba (+ subtitles if present)
    python tools/train_en_lm.py train <minutes> [threads]
    python tools/train_en_lm.py eval [theta...] [n=..] [mix=..]   same replay test as en_ngram.py

Words are lowercase, names become <name> and each stretch of a sentence starts with <s>, as in
en_ngram.py, so the two models can be compared and mixed on the same test.
"""
import math
import pickle
import sys
import time
from collections import Counter
from pathlib import Path

import numpy as np
import torch
import torch.nn as nn

sys.path.insert(0, str(Path(__file__).resolve().parent))
import en_ngram as ng  # noqa: E402

OUT = ng.OUT
VOCAB = 30000
EMB, HID = 256, 640
CUTOFFS = [2000, 10000]
SEQ, BATCH = 40, 64
# tag=x keeps a second model beside the first: lm-x.pt, lm-x_vocab.txt, lm-x_stream.npy.
TAG = next(('-' + a[4:] for a in sys.argv if a.startswith('tag=')), '')


def subtitle_lines(limit):
    """English subtitle lines, if tools/en_subs.py has extracted them; else nothing."""
    f = OUT / 'subs_train.txt'
    if not f.exists():
        return
    with open(f, encoding='utf8') as fh:
        for i, line in enumerate(fh):
            if i >= limit:
                break
            yield line.rstrip('\n')


def prep():
    test = set((OUT / 'test.txt').read_text(encoding='utf8').splitlines())
    segs = []
    for s in ng.sentences():
        if ng.test_sentence(s) or s in test:
            continue
        segs.extend(ng.segments(s))
    n_tat = len(segs)
    for s in subtitle_lines(int(dict(a.split('=') for a in sys.argv[2:] if '=' in a).get('subs', 4_000_000))):
        segs.extend(ng.segments(s))
    print('segments', n_tat, 'from Tatoeba,', len(segs) - n_tat, 'from subtitles')
    freq = Counter(w for seg in segs for w in seg)
    words = ['<pad>', '<unk>', ng.START, ng.NAME] + [w for w, _ in freq.most_common() if w != ng.NAME][:VOCAB - 4]
    index = {w: i for i, w in enumerate(words)}
    stream = []
    for seg in segs:
        stream.append(index[ng.START])
        stream.extend(index.get(w, 1) for w in seg)
    stream = np.array(stream, dtype=np.int32)
    covered = 1 - (stream == 1).mean()
    print('tokens', len(stream), f'covered by vocabulary {100 * covered:.2f}%')
    np.save(OUT / f'lm{TAG}_stream.npy', stream)
    (OUT / f'lm{TAG}_vocab.txt').write_text('\n'.join(words), encoding='utf8')


class LM(nn.Module):
    def __init__(self, n):
        super().__init__()
        self.emb = nn.Embedding(n, EMB)
        self.rnn = nn.LSTM(EMB, HID, batch_first=True)
        self.proj = nn.Linear(HID, EMB)
        self.out = nn.AdaptiveLogSoftmaxWithLoss(EMB, n, CUTOFFS, div_value=4.0)

    def hidden(self, x, state=None):
        h, state = self.rnn(self.emb(x), state)
        return self.proj(h), state


def train(minutes, threads):
    torch.set_num_threads(threads)
    torch.manual_seed(0)
    stream = torch.from_numpy(np.load(OUT / f'lm{TAG}_stream.npy').astype(np.int64))
    words = (OUT / f'lm{TAG}_vocab.txt').read_text(encoding='utf8').split('\n')
    model = LM(len(words))
    ck = OUT / f'lm{TAG}.pt'
    step = 0
    if ck.exists():
        state = torch.load(ck)
        model.load_state_dict(state['model'])
        step = state['step']
        print('resumed at step', step)
    opt = torch.optim.AdamW(model.parameters(), lr=2e-3, weight_decay=0.01)
    # Valid: the last 1% of the stream.
    cut = int(len(stream) * 0.99)
    train_s, valid_s = stream[:cut], stream[cut:]
    per = (len(train_s) - 1) // BATCH
    data = train_s[:per * BATCH + 1]
    xs = data[:-1].view(BATCH, per)
    ys = data[1:].view(BATCH, per)
    start = time.time()
    state = None
    pos = (step * SEQ) % (per - SEQ)
    last_save = time.time()
    total, count = 0.0, 0
    while time.time() - start < minutes * 60:
        if pos + SEQ >= per:
            pos, state = 0, None
        x, y = xs[:, pos:pos + SEQ], ys[:, pos:pos + SEQ]
        pos += SEQ
        model.train()
        h, state = model.hidden(x, state)
        state = tuple(s.detach() for s in state)
        loss = model.out(h.reshape(-1, EMB), y.reshape(-1)).loss
        opt.zero_grad()
        loss.backward()
        nn.utils.clip_grad_norm_(model.parameters(), 1.0)
        # Cosine-free schedule: warm up, then a slow decay.
        for g in opt.param_groups:
            g['lr'] = 2e-3 * min(1.0, (step + 1) / 500) / math.sqrt(max(1.0, step / 4000))
        opt.step()
        step += 1
        total += loss.item()
        count += 1
        if step % 200 == 0:
            print(f'step {step} loss {total / count:.3f} ppl {math.exp(total / count):.1f} '
                  f'{(time.time() - start) / 60:.1f} min', flush=True)
            total, count = 0.0, 0
        if time.time() - last_save > 300:
            torch.save({'model': model.state_dict(), 'step': step}, ck)
            last_save = time.time()
    torch.save({'model': model.state_dict(), 'step': step}, ck)
    print('valid ppl', round(valid_ppl(model, valid_s), 1))


@torch.no_grad()
def valid_ppl(model, s):
    model.eval()
    n = min(len(s) - 1, 200_000)
    x, y = s[:n].view(1, -1), s[1:n + 1].view(1, -1)
    h, _ = model.hidden(x)
    return math.exp(model.out(h.reshape(-1, EMB), y.reshape(-1)).loss.item())


class Neural:
    """Same predict() as the n-gram models: best word with this prefix and its share."""

    def __init__(self, mix_with=None, mix=0.0):
        self.words = (OUT / f'lm{TAG}_vocab.txt').read_text(encoding='utf8').split('\n')
        self.index = {w: i for i, w in enumerate(self.words)}
        self.model = LM(len(self.words))
        self.model.load_state_dict(torch.load(OUT / f'lm{TAG}.pt')['model'])
        self.model.eval()
        order = sorted(range(4, len(self.words)), key=lambda i: self.words[i])
        self.sorted = [self.words[i] for i in order]
        self.sorted_ids = np.array(order)
        self.cache = {}
        self.ngram, self.mix = mix_with, mix

    @torch.no_grad()
    def dist(self, ctx):
        key = tuple(ctx)
        if key not in self.cache:
            if len(self.cache) > 50000:
                self.cache.clear()
            ids = torch.tensor([[self.index.get(w, 1) for w in ctx]])
            h, _ = self.model.hidden(ids)
            self.cache[key] = self.model.out.log_prob(h[0, -1:]).exp()[0].numpy()
        return self.cache[key]

    def predict(self, context, prefix):
        from bisect import bisect_left
        p = self.dist(context)
        i = bisect_left(self.sorted, prefix)
        j = bisect_left(self.sorted, prefix + '\x7f')
        if i >= j:
            return self.ngram.predict(context, prefix) if self.ngram else (None, 0.0)
        ids = self.sorted_ids[i:j]
        q = p[ids]
        mass = float(q.sum())
        if self.ngram and self.mix:
            # P = λ·P_ngram + (1-λ)·P_neural, over the likely words of both.
            top = ids[np.argsort(-q)[:20]]
            pn, mass_n = self.ngram.scores(context, prefix, extra=[self.words[t] for t in top])
            lam = self.mix
            best, best_p = None, -1.0
            for w, png in pn.items():
                wi = self.index.get(w)
                pw = lam * png + (1 - lam) * (float(p[wi]) if wi is not None else 0.0)
                if pw > best_p:
                    best, best_p = w, pw
            total = lam * mass_n + (1 - lam) * mass
            return (best, best_p / total) if best and total > 0 else (None, 0.0)
        k = int(q.argmax())
        return self.words[ids[k]], float(q[k] / mass)


def main():
    cmd = sys.argv[1]
    if cmd == 'prep':
        prep()
    elif cmd == 'train':
        train(float(sys.argv[2]), int(sys.argv[3]) if len(sys.argv) > 3 else 8)
    elif cmd == 'eval':
        opts = dict(a.split('=') for a in sys.argv[2:] if '=' in a)
        thetas = [float(a) for a in sys.argv[2:] if '=' not in a] or [0.3, 0.4]
        opts.setdefault('n', '1500')
        test = ng.load_test(opts)
        mix = float(opts.get('mix', 0))
        ngram = None
        if mix:
            with open(OUT / opts.get('counts', 'counts.pkl'), 'rb') as f:
                counts = pickle.load(f)
            ngram = ng.Model(counts, web=0.001, prune=2, method=opts.get('method', 'kn'))
        print(f'neural, mixed with n-gram {mix}')
        ng.evaluate(Neural(ngram, mix), test, thetas)


if __name__ == '__main__':
    main()
