"""Train the character model on LCCC chat, mixed with film subtitles when they are present.

usage: python -I train_lm.py <minutes> [threads] [minutes already done] [subtitle share]
Writes data/lm/{vocab.txt,corpus-full.npy,valid.npy,model.pt} (+ corpus-subs.npy, valid-subs.npy).
Resumes from model.pt when it exists. The learning rate falls linearly to a tenth over the run; to
continue a run that was cut off, pass its original <minutes> and how many of them were done.

Chat alone left a wide gap on ordinary written sentences (test-set perplexity 98 against 45 on
chat), so a share of each batch (default half) comes from OpenSubtitles zh_CN: short everyday
sentences. Subtitle lines with a clause equal to one in the test set are dropped.
"""
import array
import collections
import gzip
import math
import re
import sys
import time

import numpy as np
import torch

sys.path.insert(0, str(__import__("pathlib").Path(__file__).parent))
from lm import BOS, LM_DIR, ROOT, CharLM, Vocab, utterances  # noqa: E402

MINUTES = float(sys.argv[1]) if len(sys.argv) > 1 else 30
torch.set_num_threads(int(sys.argv[2]) if len(sys.argv) > 2 else 6)
DONE = float(sys.argv[3]) if len(sys.argv) > 3 else 0
SUBS_SHARE = float(sys.argv[4]) if len(sys.argv) > 4 else 0.5
# A larger hidden size than model.pt has: the model is grown (see grow), not started over.
HIDDEN = int(sys.argv[5]) if len(sys.argv) > 5 else None
SUBS = ROOT / "third_party" / "opensubtitles" / "zh_CN.txt.gz"
torch.manual_seed(0)
# bfloat16 matrix products on the CPU: about 2.3x the characters per second of float32 at batch
# 256 (measured on a Ryzen AI 7 350); the weights and the optimizer stay float32.
SEQ, BATCH = 96, 256
LCCC = ROOT / "third_party" / "lccc"


def encode_file(path, vocab, out):
    """Stream one LCCC file into a uint16 .npy, two bytes per character, without holding the text."""
    buf, lines = array.array("H"), 0
    for u in utterances(path):
        buf.append(BOS)
        buf.extend(vocab.encode(u))
        lines += 1
    np.save(out, np.frombuffer(buf, dtype=np.uint16))
    return lines


def test_clauses():
    """Every Chinese clause of the benchmark sentences, to keep them out of the training text."""
    out = set()
    for name in ("sent.tsv", "word.tsv"):
        p = ROOT / "data" / "bench" / name
        if p.exists():
            for line in p.read_text("utf-8").splitlines():
                f = line.split("\t")
                out.update(re.findall(r"[\u4e00-\u9fff]+", f[0] + "，" + f[1]))
    return {c for c in out if len(c) >= 3}


def subtitle_lines(vocab):
    """Clean subtitle lines: styling tags and music marks gone; lines with Chinese characters the
    vocabulary lacks (the zh_CN set still holds some traditional-character files) left out."""
    banned = test_clauses()
    dropped = foreign = 0
    with gzip.open(SUBS, "rt", encoding="utf-8", errors="replace") as fh:
        for line in fh:
            s = re.sub(r"\{[^}]*\}|<[^>]*>|[\ufeff♪♫]", "", line.strip())
            s = re.sub(r"^[\s\-–—]+", "", s)
            s = re.sub(r"\s+", " ", s).strip()
            if not re.search(r"[\u4e00-\u9fff]", s):
                continue
            if any(c not in vocab.index for c in re.findall(r"[\u3400-\u9fff]", s)):
                foreign += 1
                continue
            if any(c in banned for c in re.findall(r"[\u4e00-\u9fff]+", s)):
                dropped += 1
                continue
            yield s
    print(f"subtitles: dropped {dropped} lines that share a clause with the test set, "
          f"{foreign} with characters outside the vocabulary", flush=True)


def encode_subs(vocab, out, valid_out):
    """Like encode_file; every 200th line goes to the validation file."""
    buf, vbuf, lines = array.array("H"), array.array("H"), 0
    for s in subtitle_lines(vocab):
        b = vbuf if lines % 200 == 0 else buf
        b.append(BOS)
        b.extend(vocab.encode(s))
        lines += 1
    np.save(out, np.frombuffer(buf, dtype=np.uint16))
    np.save(valid_out, np.frombuffer(vbuf, dtype=np.uint16))
    return lines


def build_subs(vocab):
    full, valid = LM_DIR / "corpus-subs.npy", LM_DIR / "valid-subs.npy"
    if not SUBS.exists():
        return None, None
    if not full.exists():
        t = time.time()
        lines = encode_subs(vocab, full, valid)
        print(f"subtitles: {lines} lines, {time.time()-t:.0f}s", flush=True)
    corpus = np.load(full, mmap_mode="r")
    print(f"subtitles: {len(corpus)/1e6:.1f}M chars, unk {float((corpus[:5_000_000] == 1).mean()):.2%}", flush=True)
    return corpus, np.load(valid)


def build_corpus():
    """The full training file, read through a memory map so it costs no RAM up front."""
    LM_DIR.mkdir(parents=True, exist_ok=True)
    vocab_path = LM_DIR / "vocab.txt"
    if not vocab_path.exists():
        # Every character the dictionary knows, plus anything common in chat (emoji, letters).
        counts = collections.Counter()
        for u in utterances(LCCC / "lccc_base_train.jsonl.gz"):
            counts.update(u)
        known = set()
        for line in (ROOT / "third_party/rime-ice/cn_dicts/8105.dict.yaml").read_text("utf-8").splitlines():
            if "\t" in line and not line.startswith("#"):
                known.add(line[0])
        Vocab(sorted(known | {c for c, n in counts.items() if n >= 50})).save(vocab_path)
    vocab = Vocab.load(vocab_path)
    full, valid = LM_DIR / "corpus-full.npy", LM_DIR / "valid.npy"
    if not full.exists():
        t = time.time()
        lines = encode_file(LCCC / "lccc_base_train.jsonl.gz", vocab, full)
        print(f"corpus: {lines} lines, {time.time()-t:.0f}s", flush=True)
    if not valid.exists():
        encode_file(LCCC / "lccc_base_valid.jsonl.gz", vocab, valid)
    corpus = np.load(full, mmap_mode="r")
    unk = float((corpus[:5_000_000] == 1).mean())
    print(f"corpus: {len(corpus)/1e6:.1f}M chars, vocab {len(vocab.chars)}, unk {unk:.2%}", flush=True)
    return vocab, corpus, np.load(valid)

def batch(data, rng, subs=None):
    k = int(round(BATCH * SUBS_SHARE)) if subs is not None else 0
    at = rng.integers(0, len(data) - SEQ - 1, BATCH - k)
    parts = [data[a:a + SEQ + 1] for a in at]
    if k:
        parts += [subs[a:a + SEQ + 1] for a in rng.integers(0, len(subs) - SEQ - 1, k)]
    x = np.stack(parts).astype(np.int64)
    return torch.from_numpy(x[:, :-1]), torch.from_numpy(x[:, 1:])


@torch.no_grad()
def evaluate(model, val):
    model.eval()
    n = (len(val) - 1) // SEQ * SEQ
    x = torch.from_numpy(val[:n + 1].astype(np.int64))
    xs, ys = x[:-1].view(-1, SEQ), x[1:].view(-1, SEQ)
    total = 0.0
    for i in range(0, len(xs), 256):
        logits, _ = model(xs[i:i + 256])
        total += torch.nn.functional.cross_entropy(logits.reshape(-1, logits.shape[-1]), ys[i:i + 256].reshape(-1), reduction="sum").item()
    model.train()
    return total / n


def save(model, opt, step, seen, shape, path):
    # Write then rename, so an evaluation reading the file never sees half of it.
    tmp = path.with_suffix(".tmp")
    torch.save({"state": model.state_dict(), "opt": opt.state_dict(), "step": step, "seen": seen, "shape": shape}, tmp)
    tmp.replace(path)


def grow(state, old_h, new_h, scale=0.01):
    """A wider GRU that computes almost what the trained one did: its weights in place, the new
    units with small random weights (exact zeros would leave them dead), so training goes on from
    where it was instead of from nothing. PyTorch stacks the r, z, n gates in each matrix."""
    g = torch.Generator().manual_seed(1)
    rnd = lambda *s: torch.randn(*s, generator=g) * scale
    out = dict(state)
    for name in ("rnn.weight_ih_l0", "rnn.weight_hh_l0", "rnn.bias_ih_l0", "rnn.bias_hh_l0"):
        w = state[name]
        cols = w.shape[1] if w.dim() == 2 else None
        new_cols = (new_h if name == "rnn.weight_hh_l0" else cols) if cols else None
        nw = rnd(3 * new_h, new_cols) if cols else torch.zeros(3 * new_h)
        for k in range(3):
            block = w[k * old_h:(k + 1) * old_h]
            if cols:
                nw[k * new_h:k * new_h + old_h, :cols] = block
                if name == "rnn.weight_hh_l0":
                    # What old units read from new ones: tiny, so the old behaviour holds.
                    nw[k * new_h:k * new_h + old_h, cols:] *= 0.1
            else:
                nw[k * new_h:k * new_h + old_h] = block
        out[name] = nw
    p = state["proj.weight"]
    np_ = rnd(p.shape[0], new_h) * 0.1
    np_[:, :old_h] = p
    out["proj.weight"] = np_
    return out


def main():
    vocab, corpus, val = build_corpus()
    subs, subs_val = build_subs(vocab) if SUBS_SHARE > 0 else (None, None)
    shape = {"emb": 256, "hidden": 768}
    model = CharLM(len(vocab.chars), **shape)
    opt = torch.optim.AdamW(model.parameters(), lr=2e-3, weight_decay=0.01)
    step, seen = 0, 0
    path = LM_DIR / "model.pt"
    if path.exists():
        ck = torch.load(path)
        old_h = ck["shape"]["hidden"]
        if HIDDEN and HIDDEN > old_h:
            shape = {"emb": ck["shape"]["emb"], "hidden": HIDDEN}
            model = CharLM(len(vocab.chars), **shape)
            model.load_state_dict(grow(ck["state"], old_h, HIDDEN))
            # The optimizer's moments do not fit the new shapes; it starts fresh.
            opt = torch.optim.AdamW(model.parameters(), lr=2e-3, weight_decay=0.01)
            print(f"grew hidden {old_h} -> {HIDDEN}", flush=True)
        else:
            shape = ck["shape"]
            model = CharLM(len(vocab.chars), **shape)
            opt = torch.optim.AdamW(model.parameters(), lr=2e-3, weight_decay=0.01)
            model.load_state_dict(ck["state"])
            opt.load_state_dict(ck["opt"])
        step, seen = ck["step"], ck["seen"]
        print(f"resumed at step {step}, {seen/1e6:.1f}M chars", flush=True)
    params = sum(p.numel() for p in model.parameters())
    print(f"model: {params/1e6:.2f}M parameters, {params*4/2**20:.0f} MB float32", flush=True)
    rng = np.random.default_rng(step)
    end = time.time() + (MINUTES - DONE) * 60
    t0, last = time.time(), time.time()
    seen0 = seen
    base_lr = 2e-3
    while time.time() < end:
        left = max(0.0, (end - time.time()) / (MINUTES * 60))
        for g in opt.param_groups:
            g["lr"] = base_lr * (0.1 + 0.9 * left)
        x, y = batch(corpus, rng, subs)
        with torch.autocast("cpu", dtype=torch.bfloat16):
            logits, _ = model(x)
        loss = torch.nn.functional.cross_entropy(logits.float().reshape(-1, logits.shape[-1]), y.reshape(-1))
        opt.zero_grad()
        loss.backward()
        torch.nn.utils.clip_grad_norm_(model.parameters(), 1.0)
        opt.step()
        step += 1
        seen += x.numel()
        if time.time() - last > 120:
            last = time.time()
            rate = (seen - seen0) / (time.time() - t0)
            print(f"step {step} loss {loss.item():.3f} ({math.exp(loss.item()):.0f} ppl) {seen/1e6:.1f}M chars {rate:.0f}/s", flush=True)
            save(model, opt, step, seen, shape, path)
    v = evaluate(model, val)
    save(model, opt, step, seen, shape, path)
    print(f"done: step {step}, {seen/1e6:.1f}M chars, valid {v:.3f} nats/char ({math.exp(v):.0f} ppl), {(time.time()-t0)/60:.1f} min", flush=True)
    if subs_val is not None:
        vs = evaluate(model, subs_val[:2_000_000])
        print(f"      subtitles valid {vs:.3f} nats/char ({math.exp(vs):.0f} ppl)", flush=True)


if __name__ == "__main__":
    main()
