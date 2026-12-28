"""Evil-1 (huggingface.co/tsubaki39/Evil-1, CC BY-SA 4.0): a character-level Chinese Llama made for
choosing pinyin candidates. Reads the GGUF (f16 or Q8_0) and scores texts; for experiments, and to check the
Rust version (crates/engine/src/llama.rs) against.

usage: python evil.py <file.gguf> <text before> <candidate>...
"""
import math
import struct
import sys

import numpy as np
import torch
import torch.nn.functional as F

CLS, UNK = 2, 1


def read_gguf(path):
    """(metadata, {name: array}) of a GGUF file with f32, f16 or Q8_0 tensors."""
    raw = np.memmap(path, dtype=np.uint8, mode="r")
    pos = 0

    def take(fmt):
        nonlocal pos
        v = struct.unpack_from("<" + fmt, raw, pos)
        pos += struct.calcsize("<" + fmt)
        return v[0]

    def text():
        nonlocal pos
        n = take("Q")
        s = bytes(raw[pos:pos + n]).decode("utf-8", "replace")
        pos += n
        return s

    kinds = {0: "B", 1: "b", 2: "H", 3: "h", 4: "I", 5: "i", 6: "f", 7: "?", 10: "Q", 11: "q", 12: "d"}

    def value(t):
        if t == 8:
            return text()
        if t == 9:
            of, n = take("I"), take("Q")
            return [value(of) for _ in range(n)]
        return take(kinds[t])

    assert take("I") == 0x46554747, "not a GGUF file"
    version, n_tensors, n_meta = take("I"), take("Q"), take("Q")
    meta = {}
    for _ in range(n_meta):
        k = text()
        meta[k] = value(take("I"))
    infos = []
    for _ in range(n_tensors):
        name = text()
        dims = [take("Q") for _ in range(take("I"))]
        infos.append((name, dims, take("I"), take("Q")))
    align = meta.get("general.alignment", 32)
    base = (pos + align - 1) // align * align
    out = {}
    for name, dims, kind, off in infos:
        n = int(np.prod(dims))
        if kind == 8:  # Q8_0: 32 signed bytes behind a half-precision scale
            b = np.frombuffer(raw, dtype=np.dtype([("s", "<f2"), ("q", "i1", 32)]), count=n // 32, offset=base + off)
            a = b["q"].astype(np.float32) * b["s"].astype(np.float32)[:, None]
        else:
            a = np.frombuffer(raw, dtype={0: np.float32, 1: np.float16}[kind], count=n, offset=base + off).astype(np.float32)
        out[name] = a.reshape(dims[::-1])
    return meta, out


class Evil:
    def __init__(self, path):
        meta, t = read_gguf(path)
        g = lambda k: meta["llama." + k]
        self.n_layer, self.dim = g("block_count"), g("embedding_length")
        self.n_head, self.n_kv = g("attention.head_count"), g("attention.head_count_kv")
        self.eps = g("attention.layer_norm_rms_epsilon")
        self.head = self.dim // self.n_head
        base = meta.get("llama.rope.freq_base", 10000.0)
        self.freq = 1.0 / base ** (torch.arange(0, self.head, 2).float() / self.head)
        self.t = {k: torch.from_numpy(v.copy()) for k, v in t.items()}
        self.tokens = meta["tokenizer.ggml.tokens"]
        self.index = {c: i for i, c in enumerate(self.tokens)}
        self.meta = {k: v for k, v in meta.items() if not isinstance(v, list)}

    def ids(self, s):
        return [self.index.get(c, UNK) for c in s]

    def rot(self, x, pos):
        # GGML_ROPE_TYPE_NORM: neighbouring pairs.
        a = pos[:, None].float() * self.freq[None]
        c, s = a.cos(), a.sin()
        x0, x1 = x[..., 0::2], x[..., 1::2]
        return torch.stack((x0 * c - x1 * s, x0 * s + x1 * c), -1).flatten(-2)

    def norm(self, x, w):
        return x * torch.rsqrt(x.pow(2).mean(-1, keepdim=True) + self.eps) * w

    @torch.inference_mode()
    def forward(self, ids, kv=None):
        """ids (batch, n); kv from an earlier batch of 1 or the same size. -> hidden (batch, n, dim), kv"""
        b, n = ids.shape
        past = kv[0][0].shape[2] if kv else 0
        pos = torch.arange(past, past + n)
        t = self.t
        x = t["token_embd.weight"][ids]
        new = []
        mask = torch.ones(n, past + n, dtype=torch.bool).tril(past)
        for i in range(self.n_layer):
            p = f"blk.{i}."
            h = self.norm(x, t[p + "attn_norm.weight"])
            q = F.linear(h, t[p + "attn_q.weight"]).view(b, n, self.n_head, self.head).transpose(1, 2)
            k = F.linear(h, t[p + "attn_k.weight"]).view(b, n, self.n_kv, self.head).transpose(1, 2)
            v = F.linear(h, t[p + "attn_v.weight"]).view(b, n, self.n_kv, self.head).transpose(1, 2)
            q, k = self.rot(q, pos), self.rot(k, pos)
            if kv:
                k = torch.cat((kv[i][0].expand(b, -1, -1, -1), k), 2)
                v = torch.cat((kv[i][1].expand(b, -1, -1, -1), v), 2)
            new.append((k, v))
            r = self.n_head // self.n_kv
            a = F.scaled_dot_product_attention(q, k.repeat_interleave(r, 1), v.repeat_interleave(r, 1), attn_mask=mask)
            x = x + F.linear(a.transpose(1, 2).reshape(b, n, self.dim), t[p + "attn_output.weight"])
            h = self.norm(x, t[p + "ffn_norm.weight"])
            x = x + F.linear(F.silu(F.linear(h, t[p + "ffn_gate.weight"])) * F.linear(h, t[p + "ffn_up.weight"]), t[p + "ffn_down.weight"])
        return self.norm(x, t["output_norm.weight"]), new

    def logp(self, h):
        return F.log_softmax(F.linear(h, self.t.get("output.weight", self.t["token_embd.weight"])), -1)

    @torch.inference_mode()
    def score(self, ctx, texts):
        """ln P(text | ctx) for each text."""
        h, kv = self.forward(torch.tensor([[CLS] + self.ids(ctx)]))
        first = self.logp(h[0, -1])
        out = [0.0] * len(texts)
        enc = [self.ids(t) for t in texts]
        for i, e in enumerate(enc):
            out[i] = first[e[0]].item()
        long = [i for i, e in enumerate(enc) if len(e) > 1]
        if long:
            n = max(len(enc[i]) for i in long) - 1
            ids = torch.tensor([(enc[i][:-1] + [0] * n)[:n] for i in long])
            lp = self.logp(self.forward(ids, kv)[0])
            for r, i in enumerate(long):
                out[i] += sum(lp[r, j, enc[i][j + 1]].item() for j in range(len(enc[i]) - 1))
        return out


if __name__ == "__main__":
    m = Evil(sys.argv[1])
    print(m.meta)
    for c, x in sorted(zip(sys.argv[3:], m.score(sys.argv[2], sys.argv[3:])), key=lambda p: -p[1]):
        print(c, "%.3f" % x)
