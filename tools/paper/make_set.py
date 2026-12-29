"""The paper's test set: clauses from several kinds of text, each typed in four ways.

usage: python -I make_set.py   (after fetch_wiki.py; needs third_party/{lccc,openime,rime-schema-compare,tatoeba})
Writes data/paper/{test,dev}.tsv and data/paper/manifest.json (sources, counts, SHA-256).

Domains
  wiki    Chinese Wikipedia articles created after Evil-1 was published: it cannot have read them
  weekly  a technology weekly, issues of the six weeks before
  chat    LCCC (validation split), comments and replies
  pd, tp  the 2000 segments each that earlier papers report on: People's Daily, and what users of
          the TouchPal keyboard typed. They come with their own pinyin and nothing before them
  dev     Tatoeba, the half the engine was tuned on: for tuning anything, never reported
  tune    (tune.tsv) for tuning too: the same kinds of text as the test set and none of its clauses.
          Wikipedia articles of the week before, older issues of the weekly, LCCC's training split,
          and segments of the PD and TP training sets

Ways of typing (columns; the letters of each character are set apart by a space)
  full     jin tian wan shang     every syllable spelled out
  word     jin t wan s            the first syllable of a word, then initials
  half     jin t w shang          each syllable cut to its initial with probability 1/2
  initial  j t w s                initials only
"""
import bz2
import collections
import gzip
import hashlib
import itertools
import json
import logging
import pathlib
import random
import re

import jieba
from pypinyin import Style, lazy_pinyin

jieba.setLogLevel(logging.ERROR)
ROOT = pathlib.Path(__file__).resolve().parents[2]
RAW, OUT = ROOT / "data/paper/raw", ROOT / "data/paper"
THIRD = ROOT / "third_party"
EACH = 1000
WAYS = ["full", "word", "half", "initial"]
HAN = re.compile(r"[\u4e00-\u9fff]+")


def dictionary():
    """Readings of every word in the rime-ice dictionaries, and the characters in ordinary use."""
    words, chars = collections.defaultdict(set), set()
    for name in ("8105", "base", "ext"):
        for line in (ROOT / f"data/shared/cn_dicts/{name}.dict.yaml").read_text("utf-8").splitlines():
            f = line.split("\t")
            if len(f) >= 2 and not line.startswith("#"):
                words[f[0]].add(f[1])
                if name == "8105":
                    chars.add(f[0])
    return words, chars


WORDS, CHARS = dictionary()


def spell(text):
    return [{"n": "en", "ng": "en"}.get(s, s) for s in lazy_pinyin(text, style=Style.NORMAL, v_to_u=False)]


def read(clause):
    """[(word, syllables)], or None when pypinyin and the dictionary do not agree on how it is read."""
    out = []
    syllables = spell(clause)
    if len(syllables) != len(clause):
        return None
    at = 0
    for w in jieba.cut(clause):
        s = syllables[at:at + len(w)]
        at += len(w)
        if w in WORDS:
            if " ".join(s) not in WORDS[w]:
                return None
        elif any(y not in WORDS[c] for c, y in zip(w, s)):
            return None
        out.append((w, s))
    return out


def ways(words, key):
    """The four ways of typing it; what `half` cuts depends only on the text."""
    rng = random.Random(hashlib.sha256(key.encode()).digest())
    full = [s for _, ss in words for s in ss]
    word = [s if i == 0 else s[0] for _, ss in words for i, s in enumerate(ss)]
    return [" ".join(x) for x in (full, word, [s[0] if rng.random() < 0.5 else s for s in full], [s[0] for s in full])]


def clauses(paragraph):
    """Every stretch of 4 to 16 characters between punctuation, with what stands before it."""
    for m in HAN.finditer(paragraph):
        before, after = paragraph[:m.start()], paragraph[m.end():m.end() + 1]
        # Next to letters or digits it is part of something that is not typed as pinyin.
        if re.search(r"[A-Za-z0-9·]$", before) or re.match(r"[A-Za-z0-9·]", after):
            continue
        if 4 <= len(m[0]) <= 16 and all(c in CHARS for c in m[0]):
            yield before, m[0]


def row(domain, before, clause):
    words = read(clause)
    if not words:
        return None
    # The last words before, for engines that only know what was typed in the same session.
    last = HAN.findall(before)[-1:] if HAN.search(before[-1:] or "") or before else []
    typed = [(w, s) for w, s in (read(last[0]) or [])][-3:] if last else []
    key = f"{domain}\t{before[-64:]}\t{clause}"
    return {"id": f"{domain}-{hashlib.sha256(key.encode()).hexdigest()[:10]}", "before": before[-64:],
            "words": " ".join(f"{w}|{''.join(s)}" for w, s in typed), "target": clause, "typed": ways(words, key)}


def pick(domain, documents, each_document, n=EACH, avoid=frozenset()):
    """n clauses in an order set by their hash, at most `each_document` from one text, no target twice."""
    rows, seen, dropped, short = [], set(avoid), 0, collections.Counter()
    found = [(hashlib.sha256(f"{d}\t{b}\t{c}".encode()).hexdigest(), d, b, c)
             for d, text in enumerate(documents) for p in text.split("\n") for b, c in clauses(p.replace("\t", " "))]
    for _, d, before, clause in sorted(found):
        if clause in seen or short[d] >= each_document:
            continue
        r = row(domain, before, clause)
        if r is None:
            dropped += 1
            continue
        seen.add(clause)
        short[d] += 1
        rows.append(r)
        if len(rows) == n:
            break
    return rows, {"documents": len(documents), "clauses": len(found), "readings that disagree, dropped": dropped, "rows": len(rows)}


def wiki(name="wiki"):
    return [json.loads(l)["text"] for l in (RAW / f"{name}.jsonl").read_text("utf-8").splitlines()]


ISSUES = sorted((THIRD / "rime-schema-compare/src/rime-schema-compare-main/data/corpus").glob("public_articles_*.txt"))


def weekly(files=ISSUES):
    out = []
    for f in files:
        t = f.read_text("utf-8").split("## 往年回顾")[0]
        t = re.sub(r"!\[[^\]]*\]\([^)]*\)", "", t)
        t = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", t)
        out.append(re.sub(r"[*#`>]+", "", t))
    return out


def chat(split="valid", most=None):
    talks = [json.loads(l) for l in itertools.islice(gzip.open(THIRD / f"lccc/lccc_base_{split}.jsonl.gz", "rt", encoding="utf-8"), most)]
    return ["\n".join(u.replace(" ", "") for u in t) for t in talks]


def published(name, lines=None):
    """PD or TP: "pinyin_word pinyin_word ...", with the pinyin as published, cut where our own agrees."""
    rows, odd = [], 0
    for i, line in enumerate(lines or (THIRD / f"openime/{name}.test2k.ali").read_text("utf-8").splitlines()):
        # ü is "u:" there and v on a keyboard.
        pairs = [w.rsplit("_", 1) for w in line.replace("u:", "v").split()]
        text, letters = "".join(w for _, w in pairs), "".join(p for p, _ in pairs)
        words = []
        for p, w in pairs:
            s = cut(p, w)
            if s is None:
                break
            words.append((w, s))
        r = {"id": f"{name}-{i:04}", "before": "", "words": "", "target": text}
        if len(words) == len(pairs):
            r["typed"] = ways(words, text)
        else:
            odd += 1
            r["typed"] = [letters, "", "", ""]
        rows.append(r)
    return rows, {"rows": len(rows), "syllables not cut, full only": odd}


def cut(letters, word):
    """The published letters of a word as one syllable per character, by the readings of its characters."""
    if not word:
        return [] if not letters else None
    for y in sorted(WORDS.get(word[0], ()), key=len, reverse=True):
        for form in {y, y.replace("v", "u") if y[1:2] == "v" else y, y.replace("ve", "ue")}:
            if letters.startswith(form):
                rest = cut(letters[len(form):], word[1:])
                if rest is not None:
                    return [form, *rest]
    return None


def tatoeba():
    """The sentences of data/bench/sent.tsv's even half, as they are there."""
    n, out = 0, []
    for l in (ROOT / "data/bench/sent.tsv").read_text("utf-8").splitlines():
        before, target = l.split("\t")[:2]
        n += before == ""
        if n % 2 == 0:
            r = row("dev", before, target)
            if r:
                out.append(r)
    return out


def tuning(test, n=400):
    """n rows of every kind of text, with none of the clauses of `test`."""
    used, out = {r["target"] for r in test}, []
    for domain, texts, most in (("wiki", wiki("wiki-dev"), 8), ("weekly", weekly(sorted((RAW / "weekly-dev").glob("*.md"))), 100), ("chat", chat("train", 20000), 1)):
        out += pick(domain, texts, most, n, avoid=used)[0]
    for name in ("pd", "tp"):
        with (THIRD / f"openime/{name}.train.ali").open(encoding="utf-8") as f:
            lines = [l.strip() for l in itertools.islice(f, 600000)]
        text = lambda l: "".join(w.rsplit("_", 1)[-1] for w in l.split())
        lines = sorted({l for l in lines if l}, key=lambda l: hashlib.sha256(l.encode()).hexdigest())
        rows = published(name, [l for l in lines[:2 * n] if text(l) not in used][:n])[0]
        out += rows
    return out


def write(name, rows):
    f = OUT / f"{name}.tsv"
    head = ["id", "before", "words", "target", *WAYS]
    lines = ["\t".join(head)] + ["\t".join([r["id"], r["before"], r["words"], r["target"], *r["typed"]]) for r in rows]
    f.write_text("\n".join(lines) + "\n", "utf-8", newline="\n")
    return hashlib.sha256(f.read_bytes()).hexdigest()


if __name__ == "__main__":
    dev = tatoeba()
    known = {r["target"] for r in dev}
    test, about = [], {}
    for domain, texts, most in (("wiki", wiki(), 8), ("weekly", weekly(), 200), ("chat", chat(), 1)):
        rows, about[domain] = pick(domain, texts, most, avoid=known)
        test += rows
    for name in ("pd", "tp"):
        rows, about[name] = published(name)
        test += rows
    tune = tuning(test)
    about["dev"], about["tune"] = {"rows": len(dev)}, {"rows": len(tune)}
    hashes = {name: write(name, rows) for name, rows in (("test", test), ("dev", dev), ("tune", tune))}
    typed = {w: sum(len(r["typed"][k].replace(" ", "")) for r in test if all(r["typed"])) for k, w in enumerate(WAYS)}
    keys = {w: round(n / typed["full"], 3) for w, n in typed.items()}
    (OUT / "manifest.json").write_text(json.dumps({"sha256": hashes, "domains": about, "letters typed, share of full": keys}, ensure_ascii=False, indent=1), "utf-8")
    print(json.dumps({"domains": about, "keys": keys}, ensure_ascii=False, indent=1))
    for d in ("wiki", "weekly", "chat", "pd", "tp"):
        for r in [r for r in test if r["id"].startswith(d)][:3]:
            print(r["id"], "|", r["before"][-20:], "|", r["words"], "|", r["target"], "|", " / ".join(r["typed"]))
