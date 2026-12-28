"""Write the English LSTM (data/en/lm[-tag].pt) as a JavaScript file for the mockup page.

    python tools/export_en_lm.py [tag|-] [out.js]

Each matrix is stored as int8 with one scale per row, base64 encoded. Words are listed in
vocabulary order; the page sorts them itself for prefix search.
"""
import base64
import json
import sys
from pathlib import Path

import numpy as np
import torch

ROOT = Path(__file__).resolve().parent.parent
# "-" (or nothing): the model without a tag.
tag = sys.argv[1] if len(sys.argv) > 1 and sys.argv[1] != '-' else ''
out = Path(sys.argv[2]) if len(sys.argv) > 2 else ROOT / 'design/english-neural.js'
suffix = f'-{tag}' if tag else ''
state = torch.load(ROOT / f'data/en/lm{suffix}.pt')['model']
words = (ROOT / f'data/en/lm{suffix}_vocab.txt').read_text(encoding='utf8').split('\n')


def q8(t):
    """int8 rows and their scales."""
    a = t.float().numpy()
    if a.ndim == 1:
        a = a[None, :]
    scale = np.abs(a).max(axis=1) / 127.0
    scale[scale == 0] = 1.0
    q = np.clip(np.round(a / scale[:, None]), -127, 127).astype(np.int8)
    return {'rows': a.shape[0], 'cols': a.shape[1], 'q': base64.b64encode(q.tobytes()).decode(),
            'scale': base64.b64encode(scale.astype(np.float32).tobytes()).decode()}


def f32(t):
    return base64.b64encode(t.float().numpy().astype(np.float32).tobytes()).decode()


m = {
    'words': words,
    'emb': q8(state['emb.weight']),
    'w_ih': q8(state['rnn.weight_ih_l0']),
    'w_hh': q8(state['rnn.weight_hh_l0']),
    'b': f32(state['rnn.bias_ih_l0'] + state['rnn.bias_hh_l0']),
    'proj_w': q8(state['proj.weight']),
    'proj_b': f32(state['proj.bias']),
    'head': q8(state['out.head.weight']),
    'tails': [[q8(state[f'out.tail.{i}.0.weight']), q8(state[f'out.tail.{i}.1.weight'])]
              for i in range(len([k for k in state if k.startswith('out.tail.') and k.endswith('.0.weight')]))],
    'cutoffs': [int(x) for x in [2000, 10000, len(words)]],
}
out.write_text('const NEURAL = ' + json.dumps(m, separators=(',', ':')) + ';\n', encoding='utf8')
print('wrote', out, out.stat().st_size, 'bytes')
for k, v in state.items():
    print(k, tuple(v.shape))
