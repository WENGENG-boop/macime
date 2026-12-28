"""Write data/lm/charlm.bin for the Rust engine, and print reference scores to check it against.

Format (little endian): b"MCLM1\\0\\0\\0", u32 vocab, emb, hidden, u32 byte length of the
vocabulary text (characters after <bos>/<unk>, one per line), the text, then f32 arrays:
emb[V,E] w_ih[3H,E] w_hh[3H,H] b_ih[3H] b_hh[3H] proj_w[E,H] proj_b[E] bias[V].
"""
import struct
import sys

import torch

sys.path.insert(0, str(__import__("pathlib").Path(__file__).parent))
from lm import LM_DIR, load_model, score  # noqa: E402

model, vocab = load_model()
s = model.state_dict()
V, E = s["emb.weight"].shape
H = s["rnn.weight_hh_l0"].shape[1]
text = "\n".join(vocab.chars[2:]).encode("utf-8")
out = LM_DIR / "charlm.bin"
with open(out, "wb") as fh:
    fh.write(b"MCLM1\0\0\0" + struct.pack("<4I", V, E, H, len(text)) + text)
    for k in ["emb.weight", "rnn.weight_ih_l0", "rnn.weight_hh_l0", "rnn.bias_ih_l0", "rnn.bias_hh_l0",
              "proj.weight", "proj.bias", "bias"]:
        fh.write(s[k].float().contiguous().numpy().astype("<f4").tobytes())
print(f"wrote {out} ({out.stat().st_size / 2**20:.1f} MB)")
for ctx, cands in [("我是保罗，", ["你的事业", "你的室友"]), ("最近的图书馆在", ["哪里", "那里"]), ("", ["你好", "拟好"])]:
    print("reference", repr(ctx), [f"{c}={v:.4f}" for c, v in zip(cands, score(model, vocab, ctx, cands))])
