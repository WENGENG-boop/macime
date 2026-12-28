"""Build data/bench/{sent,word}.tsv from Tatoeba sentences (deterministic sample).

Columns: context, target, quanpin letters, flypy letters, abbreviated letters.
Abbreviated: how the user types, full syllables mixed with bare initials (mei s m = meism).
"""
import bz2
import hashlib
import logging
import pathlib
import re

import jieba
from pypinyin import Style, lazy_pinyin

jieba.setLogLevel(logging.ERROR)
ROOT = pathlib.Path(__file__).parent.parent
SENTENCES = 1500

simplified = set()
for line in (ROOT / "third_party/rime-ice/cn_dicts/8105.dict.yaml").read_text("utf-8").splitlines():
    if "\t" in line and not line.startswith("#"):
        simplified.add(line[0])

names, codes, scheme = [], {}, None
for line in (ROOT / "data/shared/syllable_model.txt").read_text("utf-8").splitlines():
    f = line.split("\t")
    if f[0] == "S":
        names.append(f[1])
    elif f[0] == "C":
        scheme = f[1]
    elif f[0] == "K" and scheme == "mi_sp_flypy" and f[3] == "0" and len(f[2]) == 2:
        codes.setdefault(names[int(f[1])], f[2])


def encode(text):
    syl = [{"n": "en", "ng": "en"}.get(s, s) for s in lazy_pinyin(text, style=Style.NORMAL, v_to_u=False)]
    if len(syl) != len(text) or any(s not in codes for s in syl):
        return None
    return "".join(syl), "".join(codes[s] for s in syl)


def abbreviate(text):
    """Single characters stay full; longer words are full, first-full or all initials."""
    out = ""
    for w in jieba.cut(text):
        syl = [{"n": "en", "ng": "en"}.get(s, s) for s in lazy_pinyin(w, style=Style.NORMAL, v_to_u=False)]
        style = int(hashlib.md5((text + w).encode()).hexdigest(), 16) % 4
        if len(syl) == 1 or style == 0:
            out += "".join(syl)
        elif style == 1:
            out += "".join(s[0] for s in syl)
        else:
            out += syl[0] + "".join(s[0] for s in syl[1:])
    return out


rows = [l.split("\t")[2] for l in bz2.open(ROOT / "third_party/tatoeba/cmn.tsv.bz2", "rt", encoding="utf-8").read().splitlines()]
rows = sorted(set(rows), key=lambda s: hashlib.md5(s.encode()).hexdigest())
sent, word, used = [], [], 0
for s in rows:
    clauses = re.findall(r"[\u4e00-\u9fff]+", s)
    body = re.sub(r"[，。？！、；：“”‘’《》…,.?!\s]", "", s)
    if not clauses or "".join(clauses) != body or not all(c in simplified for c in body):
        continue
    enc = [encode(c) for c in clauses]
    if None in enc:
        continue
    used += 1
    pos = 0
    for c, e in zip(clauses, enc):
        pos = s.index(c, pos)
        if 4 <= len(c) <= 16:
            sent.append((s[:pos], c, *e, abbreviate(c)))
        p = pos
        for w in jieba.cut(c):
            we = encode(w)
            if we:
                word.append((s[:p], w, *we, abbreviate(w)))
            p += len(w)
        pos += len(c)
    if used == SENTENCES:
        break

out = ROOT / "data/bench"
out.mkdir(parents=True, exist_ok=True)
for name, data in (("sent", sent), ("word", word)):
    (out / f"{name}.tsv").write_text("".join("\t".join(r) + "\n" for r in data), "utf-8", newline="\n")
    print(name, len(data), data[:3])
