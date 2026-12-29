"""Chinese Wikipedia articles created after a day, as plain text, for the paper's test set.

usage: python -I fetch_wiki.py <YYYY-MM-DD> <out.jsonl> [<day before which>]

Evil-1 was published on 2026-12-23, so nothing in articles created later can be in what it was
trained on. Only articles written in simplified characters are kept: converting the others would add
mistakes of its own. One JSON object per article: title, page id, revision id, creation time, text.
The text is CC BY-SA 4.0; the ids say which revision it came from.
"""
import html
import json
import pathlib
import re
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parents[2]
API = "https://zh.wikipedia.org/w/api.php"
AGENT = "ime-bench/0.1"


def call(**params):
    data = urllib.parse.urlencode({"format": "json", "formatversion": 2, "maxlag": 5, **params}).encode()
    for wait in (2, 10, 30, 60, 60):
        try:
            with urllib.request.urlopen(urllib.request.Request(API, data, {"User-Agent": AGENT}), timeout=60) as r:
                d = json.load(r)
            if "error" not in d:
                return d
        except urllib.error.HTTPError as e:
            # Too many requests: they say how long to stay away.
            wait = max(wait, int(e.headers.get("Retry-After") or 0)) if e.code in (429, 503) else wait
        except OSError:
            pass
        time.sleep(min(wait, 120))
    raise SystemExit("Wikipedia does not answer")


def created_since(day, before=None):
    """Articles made since `day`, newest first: no redirects, no bots, not tiny."""
    out, more = [], {"rcstart": f"{before}T00:00:00Z"} if before else {}
    while True:
        d = call(action="query", list="recentchanges", rctype="new", rcnamespace=0, rcshow="!redirect|!bot", rclimit=500,
                 rcprop="title|ids|timestamp|sizes", rcend=f"{day}T00:00:00Z", **more)
        out += [r for r in d["query"]["recentchanges"] if r["newlen"] >= 1500]
        if "continue" not in d:
            return out
        more = {**more, **d["continue"]}


def plain(wiki):
    """The paragraphs of an article without markup."""
    t = re.sub(r"<!--.*?-->|<(ref|math|gallery|table|code)\b[^>/]*>.*?</\1>|<ref\b[^>]*/>", "", wiki, flags=re.S)
    for pair in (r"\{\{[^{}]*\}\}", r"\{\|(?:(?!\{\||\|\}).)*\|\}"):  # templates and tables, from the inside out
        while (s := re.sub(pair, "", t, flags=re.S)) != t:
            t = s
    t = re.sub(r"\[\[(?:File|Image|Category|文件|档案|檔案|分类|分類|图像|圖像):(?:[^\[\]]|\[\[[^\]]*\]\])*\]\]", "", t, flags=re.I)
    t = re.sub(r"\[\[(?:[^\]|]*\|)?([^\]|]*)\]\]", r"\1", t)
    t = re.sub(r"\[https?://\S+ ?([^\]]*)\]", r"\1", t)
    t = html.unescape(re.sub(r"<[^>]+>|'{2,}", "", t))
    # Headings, lists, and anything that still has markup, are no sentences.
    lines = [l.strip() for l in t.split("\n")]
    return "\n".join(l for l in lines if len(l) >= 20 and l[0] not in "=*#:;|!{" and not re.search(r"[{}|\[\]]|-\{", l) and l[-1] in "。！？”）")


if __name__ == "__main__":
    day, out = sys.argv[1], pathlib.Path(sys.argv[2])
    pages = {p["pageid"]: p for p in created_since(day, *sys.argv[3:4])}
    simple = {l[0] for l in (ROOT / "third_party/rime-ice/cn_dicts/8105.dict.yaml").read_text("utf-8").splitlines() if "\t" in l and l[0] != "#"}
    got, other, ids = [], 0, list(pages)
    for i in range(0, len(ids), 50):
        d = call(action="query", prop="revisions", rvprop="ids|content", rvslots="main", pageids="|".join(map(str, ids[i:i + 50])))
        for p in d["query"]["pages"]:
            if "revisions" not in p:
                continue
            text = plain(p["revisions"][0]["slots"]["main"]["content"])
            han = re.findall(r"[\u4e00-\u9fff]", text)
            if len(han) < 60:
                continue
            if sum(c not in simple for c in han) > 0.01 * len(han):
                other += 1
                continue
            got.append({"title": p["title"], "pageid": p["pageid"], "revid": p["revisions"][0]["revid"], "created": pages[p["pageid"]]["timestamp"], "text": text})
        time.sleep(1)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text("".join(json.dumps(a, ensure_ascii=False) + "\n" for a in got), "utf-8", newline="\n")
    print(f"{len(pages)} new articles since {day}: {len(got)} in simplified characters kept, {other} in traditional not; {sum(len(a['text']) for a in got)} characters -> {out}")
