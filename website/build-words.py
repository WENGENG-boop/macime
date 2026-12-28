"""Build website/words.js: the small dictionary behind the page's own typing demo.

usage: python -I build-words.py
Words and pinyin come from rime-ice (GPL-3.0); how common they are in chat comes from the LCCC
validation set (MIT), counts only. The real input method uses the whole dictionary instead.
Each line of the result: word, pinyin, cost (-ln p, times 10).
"""
import collections
import gzip
import math
import pathlib
import re

HERE = pathlib.Path(__file__).resolve().parent
PARTY = HERE.parent / "third_party"
CHARS, WORDS = 3500, 9000
RUDE = re.compile("[妈操艹肏屌逼婊][的逼蛋]|傻[逼屄叉]|[卧我]槽|他妈|尼玛|妈的|做爱|强奸|婊|妓|屌|操你|贱人|自慰|鸡巴|色情|裸|奸|自杀|滚蛋|变态|混蛋|王八")


def read(name):
    body = False
    for line in (PARTY / "rime-ice" / "cn_dicts" / f"{name}.dict.yaml").read_text("utf-8").splitlines():
        if line == "...":
            body = True
        elif body and line and line[0] != "#":
            f = line.split("\t")
            if len(f) >= 3 and f[2].isdigit() and int(f[2]) > 0:
                yield f[0], f[1], int(f[2])


# Every pronunciation shares the count of its word by its weight in the dictionary.
sounds = collections.defaultdict(dict)
for name in ("8105", "base"):
    for word, pinyin, weight in read(name):
        if len(word) <= 5 and len(pinyin.split()) == len(word) and (len(word) == 1) == (name == "8105"):
            sounds[word][pinyin] = max(weight, sounds[word].get(pinyin, 0))

# The set has a space after every character: join them, then cut off the longest known word each time.
said = collections.Counter()
with gzip.open(PARTY / "lccc" / "lccc_base_valid.jsonl.gz", "rt", encoding="utf-8") as fh:
    for line in fh:
        for run in re.findall(r"[\u4e00-\u9fff]+", line.replace(" ", "")):
            i = 0
            while i < len(run):
                n = next((n for n in range(5, 1, -1) if len(run) >= i + n and run[i:i + n] in sounds), 1)
                said[run[i:i + n]] += 1
                i += n
for word in ("拼音", "汉字", "候选", "打字"):
    said[word] += 20  # hardly ever said in chat, but likely on this page
chars, words = [], []
for word, by in sounds.items():
    if RUDE.search(word):
        continue
    for pinyin, weight in by.items():
        share = weight / sum(by.values())
        if share < 0.02:
            continue
        if len(word) == 1:
            chars.append((word, pinyin, (said[word] + weight / 1e6) * share))
        elif said[word] >= 2:
            words.append((word, pinyin, said[word] * share))
chars = sorted(chars, key=lambda r: -r[2])[:CHARS]
words = sorted(words, key=lambda r: -r[2])[:WORDS]
total = sum(r[2] for r in chars + words)
lines = [f"{w}\t{p}\t{round(-10 * math.log(n / total))}" for w, p, n in chars + words]
out = HERE / "words.js"
out.write_text(
    "// Common words from rime-ice, https://github.com/iDvel/rime-ice (GPL-3.0). Made by build-words.py.\n"
    "const WORDS = `" + "\n".join(lines) + "`;\n",
    "utf-8",
    newline="\n",
)
print(len(chars), len(words), out.stat().st_size, "bytes; tokens", sum(said.values()))
print("chars:", " ".join(r[0] + r[1] for r in chars[:20]))
print("words:", " ".join(r[0] for r in words[:60]))
print("last:", " ".join(r[0] for r in words[-20:]))
have = {r[0] for r in words}
print("missing:", [w for w in "今天 晚上 天气 输入法 没关系 游泳 试试 拼音 汉字 周末 辛苦了 早上好 谢谢 怎么 键盘 电脑".split() if w not in have])
