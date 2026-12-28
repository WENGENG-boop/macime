"""Build website/words-en.js: the small word model behind the page's English typing demo.

usage: python build-english.py
Counts are from Tatoeba's English sentences (CC BY 2.0), made by tools/en_ngram.py. The real input
method uses far more of them, together with a neural model.
WORDS_EN: `word count` in the order of the words. NEXT: a line for each context of one or two words:
their numbers, how often it was seen, then followers and how often, all in base 36.
"""
import json
import pathlib
import pickle
import re
from collections import defaultdict

HERE = pathlib.Path(__file__).resolve().parent
DATA = HERE.parent / "data" / "en"
VOCAB, MIN2, MIN3 = 7000, 40, 60
RUDE = re.compile(r"fuck|shit|bitch|cunt|whore|slut|nigg|fag|rape|porn|penis|vagina|dick|bastard|asshole|suicide|nazi|orgasm|masturbat|condom|sex")

_, one, two, three, _ = pickle.load(open(DATA / "counts.pkl", "rb"))
display = json.load(open(DATA / "model.json", encoding="utf8")).get("display", {})
total = sum(one.values())
words = [w for (w,), c in one.most_common() if w[0].isalpha() and not RUDE.search(w)][:VOCAB]
words = ["<s>", "<name>"] + words
at = {w: i for i, w in enumerate(words)}


def b36(n):
    s = ""
    while True:
        n, r = divmod(n, 36)
        s = "0123456789abcdefghijklmnopqrstuvwxyz"[r] + s
        if not n:
            return s


lines = []
for counts, least, keep in ((two, MIN2, 14), (three, MIN3, 5)):
    seen, after = defaultdict(int), defaultdict(list)
    for gram, c in counts.items():
        *ctx, w = gram
        if all(x in at for x in ctx):
            seen[tuple(ctx)] += c
            if c >= least and w in at and at[w] > 1:
                after[tuple(ctx)].append((c, w))
    for ctx in sorted(after, key=lambda k: -seen[k]):
        best = sorted(after[ctx], reverse=True)[:keep]
        lines.append(" ".join([".".join(b36(at[x]) for x in ctx), b36(seen[ctx])] + [f"{b36(at[w])}.{b36(c)}" for c, w in best]))
    print(len(after), "contexts")
names = {}
for w in words:
    d = display.get(w)
    if d and d != w:
        names[w] = d
out = HERE / "words-en.js"
out.write_text(
    "// English word counts from Tatoeba, https://tatoeba.org (CC BY 2.0). Made by build-english.py.\n"
    f"const ALL_EN = {total};\n"
    "const WORDS_EN = `" + "\n".join(f"{w} {b36(one.get((w,), 0))}" for w in words) + "`;\n"
    "const NEXT_EN = `" + "\n".join(lines) + "`;\n"
    "const SHOWN_EN = " + json.dumps(names, ensure_ascii=False, separators=(",", ":")) + ";\n",
    "utf-8",
    newline="\n",
)
print(len(words), "words,", len(names), "shown differently,", out.stat().st_size // 1024, "KB")
print(list(names.items())[:25])
