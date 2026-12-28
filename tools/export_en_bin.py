"""Write the English prediction models as one binary file for the input method (engine/src/predict.rs).

    python tools/export_en_bin.py [model.json] [lm tag] [out]

Defaults: data/en/model.json (the pruned Kneser-Ney 4-gram from `en_ngram.py export`), the LSTM
data/en/lm-subs.pt, and data/en/predict.bin. All numbers little-endian.

    "MENP" u32 version=1
    n-gram:
      u32 n, then n words (u8 len, utf-8), sorted by bytes
      f32 p1[n]                                  unigram probabilities
      u32 d, then d × (u32 word, u8 len, utf-8)  how a word is written when not as its key
      u32 h, then h × (u8 len, utf-8 history "w1 w2", f32 Z, f32 g, u32 k, k × (u32 word, f32 a))
                                                 P(w|h) = a/Z + g·P(w|shorter h); words ascending
    LSTM:
      u32 v, then v words (u8 len, utf-8) in vocabulary order
      matrices as (u32 rows, u32 cols, f32 scale[rows], i8 q[rows·cols]), vectors as (u32 n, f32[n]):
      emb, w_ih, w_hh, b, proj_w, proj_b, head, u32 tails, tails × (a, b), u32 c, u32 cutoffs[c]
"""
import json
import struct
import sys
from pathlib import Path

import numpy as np
import torch

ROOT = Path(__file__).resolve().parent.parent
src = Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / 'data/en/model.json'
tag = sys.argv[2] if len(sys.argv) > 2 else 'subs'
out = Path(sys.argv[3]) if len(sys.argv) > 3 else ROOT / 'data/en/predict.bin'

buf = bytearray(b'MENP')
u32 = lambda v: buf.extend(struct.pack('<I', v))
f32 = lambda v: buf.extend(struct.pack('<f', v))


def word(s):
    b = s.encode('utf8')
    assert len(b) < 256, s
    buf.append(len(b))
    buf.extend(b)


u32(1)

# ---- n-gram ----
m = json.loads(src.read_text(encoding='utf8'))
words = m['words']
order = sorted(range(len(words)), key=lambda i: words[i].encode('utf8'))
new = {old: k for k, old in enumerate(order)}
u32(len(words))
for i in order:
    word(words[i])
p1 = np.exp(-np.array(m['p1'], dtype=np.float64) / 8)
buf.extend(p1[order].astype('<f4').tobytes())
index = {w: i for i, w in enumerate(words)}
u32(len(m['display']))
for k, d in m['display'].items():
    u32(new[index[k]])
    word(d)
u32(len(m['hist']))
pairs_total = 0
for h, (z, g, pairs) in m['hist'].items():
    word(h)
    # Z and a are both stored ×10 in the JSON; only their ratio matters.
    f32(z)
    f32(g)
    ps = sorted((new[pairs[2 * j]], pairs[2 * j + 1]) for j in range(len(pairs) // 2))
    u32(len(ps))
    for w, a in ps:
        u32(w)
        f32(a)
    pairs_total += len(ps)
print(f'n-gram: {len(words)} words, {len(m["hist"])} histories, {pairs_total} entries')

# ---- LSTM ----
suffix = f'-{tag}' if tag and tag != '-' else ''
state = torch.load(ROOT / f'data/en/lm{suffix}.pt')['model']
vocab = (ROOT / f'data/en/lm{suffix}_vocab.txt').read_text(encoding='utf8').split('\n')
u32(len(vocab))
for w in vocab:
    word(w)


def mat(t):
    a = t.float().numpy()
    if a.ndim == 1:
        a = a[None, :]
    scale = np.abs(a).max(axis=1) / 127.0
    scale[scale == 0] = 1.0
    q = np.clip(np.round(a / scale[:, None]), -127, 127).astype(np.int8)
    u32(a.shape[0])
    u32(a.shape[1])
    buf.extend(scale.astype('<f4').tobytes())
    buf.extend(q.tobytes())


def vec(t):
    a = t.float().numpy().astype('<f4')
    u32(a.size)
    buf.extend(a.tobytes())


mat(state['emb.weight'])
mat(state['rnn.weight_ih_l0'])
mat(state['rnn.weight_hh_l0'])
vec(state['rnn.bias_ih_l0'] + state['rnn.bias_hh_l0'])
mat(state['proj.weight'])
vec(state['proj.bias'])
mat(state['out.head.weight'])
tails = len([k for k in state if k.startswith('out.tail.') and k.endswith('.0.weight')])
u32(tails)
for i in range(tails):
    mat(state[f'out.tail.{i}.0.weight'])
    mat(state[f'out.tail.{i}.1.weight'])
cut = [2000, 10000, len(vocab)]
u32(len(cut))
for c in cut:
    u32(c)
out.write_bytes(bytes(buf))
print('wrote', out, len(buf), 'bytes')
