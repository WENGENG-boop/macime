"""Write english.tsv: lowercase word <TAB> display form <TAB> probability.

usage: python gen_english.py [output_dir]
Words come from rime-ice (its commented-out entries clash with pinyin and stay out);
frequencies come from Peter Norvig's count_1w.txt.
"""
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).parent.parent
# Words rime-ice added by hand (GitHub, ChatGPT...) are common for Chinese users but rare
# in an old web corpus, so they get a floor.
FLOOR = {"en": 1e-8, "en_ext": 3e-6}
# Everyday words in Chinese chat, far more frequent there than on English web pages.
CHAT = {"ok": 3e-3, "hi": 1e-3, "hello": 1e-3, "bye": 5e-4, "app": 1e-3, "bug": 5e-4, "wifi": 5e-4, "vip": 5e-4,
        "ppt": 5e-4, "pdf": 5e-4, "word": 5e-4, "excel": 3e-4, "email": 3e-4, "sorry": 5e-4, "github": 1e-4,
        "chatgpt": 1e-4, "iphone": 2e-4, "code": 2e-4, "demo": 2e-4, "offer": 2e-4, "deadline": 1e-4}
# Names (Denver, Sam) are listed capitalised; they rarely turn up among pinyin.
NAME = 0.01


def write(out):
    counts = {}
    raw = (ROOT / "third_party/norvig/count_1w.txt").read_text("utf-8")
    for line in raw[: raw.rfind("\n")].split("\n"):  # last line may be cut short
        w, n = line.split("\t")
        counts[w] = int(n)
    total = 1.0245e12  # corpus size given by the source
    words = {}
    for name, floor in FLOOR.items():
        body = False
        for line in (ROOT / f"third_party/rime-ice/en_dicts/{name}.dict.yaml").read_text("utf-8").splitlines():
            if not body:
                body = line == "..."
                continue
            if line.startswith("#") or "\t" not in line:
                continue
            shown = line.split("\t")[0].strip()
            if not re.fullmatch(r"[A-Za-z]{2,}", shown):
                continue
            key = shown.lower()
            p = max(counts.get(key, 0) / total, floor, CHAT.get(key, 0))
            if name == "en" and shown != key and key not in CHAT:
                p *= NAME
            old = words.get(key)
            # Prefer the plain lowercase spelling when both exist (us / US).
            if old is None or (shown == key and old[0] != key):
                words[key] = (shown, max(p, old[1] if old else 0))
            else:
                words[key] = (old[0], max(p, old[1]))
    with open(pathlib.Path(out) / "english.tsv", "w", encoding="utf-8", newline="\n") as fh:
        for k in sorted(words):
            fh.write(f"{k}\t{words[k][0]}\t{words[k][1]:.3e}\n")
    print("english words:", len(words))
    print({w: words.get(w) for w in ("ok", "hello", "github", "chatgpt", "iphone", "wo", "women", "can", "app", "bug", "wifi")})


if __name__ == "__main__":
    write(sys.argv[1] if len(sys.argv) > 1 else ROOT / "data/shared")
