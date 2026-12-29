"""What Google's pinyin input method answers for the test set, as earlier papers used it for a baseline.

usage: python -I google.py <test|dev> <way> <rows per domain> [domain ...]
Sends the letters of public test sentences to inputtools.google.com, nothing else: a few at a time, and only what
is not in the file yet. It gets no text before the letters, so compare it with systems that got none.
"""
import concurrent.futures
import json
import pathlib
import sys
import time
import urllib.parse
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parents[2]
WAYS = ["full", "word", "half", "initial"]
URL = "https://inputtools.google.com/request?itc=zh-t-i0-pinyin&num=10&cp=0&cs=1&ie=utf-8&oe=utf-8&text="


def ask(item):
    i, letters = item
    for wait in (1, 4, 15):
        try:
            req = urllib.request.Request(URL + urllib.parse.quote(letters), headers={"User-Agent": "ime-bench/0.1"})
            with urllib.request.urlopen(req, timeout=20) as r:
                d = json.load(r)
            if d[0] == "SUCCESS":
                return i, d[1][0][1]
        except (OSError, ValueError, IndexError, KeyError):
            pass
        time.sleep(wait)
    return i, None


if __name__ == "__main__":
    which, way, most, domains = sys.argv[1], sys.argv[2], int(sys.argv[3]), sys.argv[4:]
    rows = [l.split("\t") for l in (ROOT / f"data/paper/{which}.tsv").read_text("utf-8").splitlines()[1:]]
    out = ROOT / f"data/paper/pred/{which}/google.{way}.tsv"
    out.parent.mkdir(parents=True, exist_ok=True)
    have = {l.split("\t")[0] for l in out.read_text("utf-8").splitlines()} if out.exists() else set()
    count, todo = {}, []
    for r in rows:
        d = r[0].split("-")[0]
        letters = r[4 + WAYS.index(way)].replace(" ", "")
        if (domains and d not in domains) or not letters or count.get(d, 0) >= most:
            continue
        count[d] = count.get(d, 0) + 1
        if r[0] not in have:
            todo.append((r[0], letters))
    start, failed = time.time(), 0
    with concurrent.futures.ThreadPoolExecutor(4) as pool, out.open("a", encoding="utf-8", newline="\n") as f:
        for i, list_ in pool.map(ask, todo):
            if list_ is None:
                failed += 1
            else:
                f.write("\t".join([i, *list_]) + "\n")
    print(f"{which} {way}: {len(todo)} asked, {failed} failed, {time.time() - start:.0f} s -> {out}")
