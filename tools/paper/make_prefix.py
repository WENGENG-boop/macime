"""data/paper/prefix.tsv: the tuning rows cut in the middle, at a character set by the row's hash, as
when the user stops typing before the end of a clause (full pinyin only). For checking that what
helps whole clauses does not hurt unfinished ones; derived from tune.tsv, so only for tuning.
"""
import hashlib
import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import make_set as m  # noqa: E402

EXTRA = {"那": {"nei"}, "颤": {"zhan"}, "拚": {"pan"}}


def readings(c):
    out = set(EXTRA.get(c, ()))
    for r in m.WORDS.get(c, ()):
        if " " not in r:
            out |= {r, r.replace("v", "u") if r[1:2] == "v" else r, r.replace("ve", "ue")}
    return out


def split(letters, text):
    """One syllable per character, as published, or None."""
    if not text:
        return [] if not letters else None
    for y in sorted(readings(text[0]), key=len, reverse=True):
        if letters.startswith(y):
            rest = split(letters[len(y):], text[1:])
            if rest is not None:
                return [y, *rest]
    return None


def main():
    lines = (m.OUT / "tune.tsv").read_text("utf-8").splitlines()
    out, skipped = [lines[0]], 0
    for line in lines[1:]:
        f = line.split("\t")
        text, full = f[3], f[4].replace(" ", "")
        s = split(full, text) if len(text) >= 4 else None
        if s is None:
            skipped += 1
            continue
        k = 2 + int(hashlib.sha256(f[0].encode()).hexdigest(), 16) % (len(text) - 3)
        out.append("\t".join([f[0], f[1], f[2], text[:k], "".join(s[:k]), "", "", ""]))
    (m.OUT / "prefix.tsv").write_text("\n".join(out) + "\n", "utf-8", newline="\n")
    print(f"{len(out) - 1} rows, {skipped} skipped")


if __name__ == "__main__":
    main()
