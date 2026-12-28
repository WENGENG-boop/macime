"""English lines from the OPUS OpenSubtitles en-zh_cn archive, for training and as a second test.

    python tools/en_subs.py [lines]

Writes data/en/subs_train.txt (at most `lines` lines, default 6 million) and data/en/subs_test.txt
(about 1 in 500 distinct lines, at most 3000). Lines are kept only once; very short ones (one word)
are dropped.
"""
import hashlib
import sys
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ZIP = ROOT / 'third_party/opensubtitles-en/en-zh_cn.txt.zip'
OUT = ROOT / 'data/en'


def main():
    limit = int(sys.argv[1]) if len(sys.argv) > 1 else 6_000_000
    z = zipfile.ZipFile(ZIP)
    name = next(n for n in z.namelist() if n.endswith('.en'))
    seen = set()
    train, test = [], []
    with z.open(name) as f:
        for raw in f:
            s = raw.decode('utf8', 'replace').strip().lstrip('-').strip()
            if len(s.split()) < 2 or s in seen:
                continue
            seen.add(s)
            if hashlib.md5(s.encode()).digest()[0] == 0 and hashlib.md5(s.encode()).digest()[1] < 128:
                if len(test) < 3000:
                    test.append(s)
                continue
            train.append(s)
            if len(train) >= limit:
                break
    OUT.mkdir(parents=True, exist_ok=True)
    (OUT / 'subs_train.txt').write_text('\n'.join(train), encoding='utf8')
    (OUT / 'subs_test.txt').write_text('\n'.join(test), encoding='utf8')
    print('train', len(train), 'test', len(test))


if __name__ == '__main__':
    main()
