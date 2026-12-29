"""The 246 sentences of rime-schema-compare as a test set, with what others answered to them.

usage: python -I make_246.py
Writes data/paper/c246.tsv and data/paper/pred/c246/<system>.full.tsv from the per-sentence tables in
third_party/rime-schema-compare: WeChat's input method typed into Notepad, and rime schemas. That
project says nothing of a license, so its sentences stay out of what we publish. For Microsoft, Sogou
and Shouxin it gives totals only (report/other_latest.md): 167, 134 and 175 of 246.
"""
import collections
import csv
import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
REPORT = ROOT / "third_party/rime-schema-compare/src/rime-schema-compare-main/report"
OUT = ROOT / "data/paper"
sys.path.insert(0, str(pathlib.Path(__file__).parent))
from score import fold  # noqa: E402

wechat = list(csv.DictReader((REPORT / "other/benchmark_wechat_pinyin_all_corpus_20260426T021122Z_long_by_sentence.csv").open(encoding="utf-8-sig")))
rime = list(csv.DictReader((REPORT / "benchmark_all_corpus_20260421T121742Z_long_by_sentence.csv").open(encoding="utf-8-sig")))
rime = [r for r in rime if "wubi" not in r["vendor"]]  # typed by the shape of the characters, not pinyin
key = lambda r: f"c246-{r['corpus']}{r['index']}"
rows = {key(r): r for r in wechat}
assert len(rows) == 246 and all(rows[key(r)]["gold"] == r["gold"] and rows[key(r)]["input"] == r["input"] for r in rime)
(OUT / "c246.tsv").write_text("id\tbefore\twords\ttarget\tfull\tword\thalf\tinitial\n"
                              + "".join(f"{i}\t\t\t{r['gold']}\t{r['input']}\t\t\t\n" for i, r in rows.items()), "utf-8", newline="\n")
theirs = collections.defaultdict(list)
for r in wechat + rime:
    theirs[r["vendor"]].append((key(r), r["prediction"], r["exact"] == "True", r["gold"]))
(OUT / "pred/c246").mkdir(parents=True, exist_ok=True)
for name, got in theirs.items():
    # They forgive what sounds the same and only grammar tells apart: score.py --fold does as they do.
    odd = [(p, g) for _, p, ok, g in got if ok != (fold(p) == fold(g))]
    assert not odd, (name, odd)
    (OUT / f"pred/c246/their-{name}.full.tsv").write_text("".join(f"{i}\t{p}\n" for i, p, _, _ in got), "utf-8", newline="\n")
    print(name, sum(x[2] for x in got), "of", len(got))
