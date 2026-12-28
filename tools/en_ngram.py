"""English word prediction: a word n-gram model (Kneser-Ney or Witten-Bell) and its evaluation.

    python tools/en_ngram.py build [subs=N]   count n-grams from Tatoeba English (+ N subtitle lines)
    python tools/en_ngram.py eval [theta...] [method=kn|wb] [web=s] [prune=n] [test=tatoeba|subs] [counts=file]
    python tools/en_ngram.py export ...       the model as JSON for the mockup page (data/en/model.json)

The test replays each held-out sentence letter by letter. At every point the model may show one
guess for the word being typed (or, right after a space, for the next word). The typist presses Tab
as soon as the guess is right. Reported: how often a guess is shown, how often a shown guess is
right, and what share of keystrokes Tab saves.
"""
import bz2
import hashlib
import math
import pickle
import re
import sys
from bisect import bisect_left
from collections import Counter, defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TATOEBA = ROOT / 'third_party/tatoeba-eng/eng_sentences.tsv.bz2'
NORVIG2 = ROOT / 'third_party/norvig/count_2w.txt'
ENGLISH = ROOT / 'data/shared/english.tsv'
OUT = ROOT / 'data/en'
ORDER = 4
NAMES = {'tom', 'mary', 'john', 'ken', 'jim', 'jack', 'bob', 'alice', 'sami', 'layla', 'muiriel'}
NAME = '<name>'
START = '<s>'
WORD = re.compile(r"[A-Za-z]+(?:'[A-Za-z]+)*")


def test_sentence(s):
    """About 1 in 200 distinct sentences is held out, by a hash of its text."""
    return hashlib.md5(s.encode()).digest()[0] < 2  # 2/256 ≈ 0.8%


def segments(s):
    """Lowercase words in stretches that a sentence-ending mark or a line break does not cut."""
    for part in re.split(r'[.!?;:"()\[\]]+', s):
        words = [w.lower() for w in WORD.findall(part)]
        if words:
            yield [NAME if w in NAMES else w for w in words]


def sentences():
    seen = set()
    with bz2.open(TATOEBA, 'rt', encoding='utf8') as f:
        for line in f:
            s = line.rstrip('\n').split('\t')[-1].strip()
            if s and s not in seen:
                seen.add(s)
                yield s


def subtitle_lines():
    """English subtitle lines from tools/en_subs.py, when `subs=N` asks for the first N of them."""
    n = int(dict(a.split('=') for a in sys.argv[2:] if '=' in a).get('subs', 0))
    f = OUT / 'subs_train.txt'
    if not n or not f.exists():
        return []
    with open(f, encoding='utf8') as fh:
        return [l.rstrip('\n') for _, l in zip(range(n), fh)]


def build():
    counts = [None] + [Counter() for _ in range(ORDER)]
    test = []
    def count(s):
        for seg in segments(s):
            toks = [START] + seg
            for i in range(1, len(toks)):
                for n in range(1, ORDER + 1):
                    if i - n + 1 < 0:
                        break
                    counts[n][tuple(toks[i - n + 1:i + 1])] += 1

    for s in sentences():
        if test_sentence(s):
            test.append(s)
        else:
            count(s)
    # Subtitle test lines were already set aside by en_subs.py.
    subs = subtitle_lines()
    print('subtitle lines', len(subs))
    for s in subs:
        count(s)
    # Tatoeba holds many sentences that differ only in a name or a mark; a test sentence whose
    # words also occur as a training sentence would only test memory.
    train_keys = set()
    for s in sentences():
        if not test_sentence(s):
            train_keys.add(' '.join(w for seg in segments(s) for w in seg))
    before = len(test)
    test = [s for s in test if ' '.join(w for seg in segments(s) for w in seg) not in train_keys]
    print('test sentences', before, '->', len(test), 'after dropping copies of training sentences')
    for n in range(1, ORDER + 1):
        print(n, 'grams', len(counts[n]))
    OUT.mkdir(parents=True, exist_ok=True)
    with open(OUT / ('counts-subs.pkl' if subs else 'counts.pkl'), 'wb') as f:
        pickle.dump(counts, f, protocol=pickle.HIGHEST_PROTOCOL)
    (OUT / 'test.txt').write_text('\n'.join(test), encoding='utf8')


def web_bigrams(scale):
    """Norvig's Google web bigram counts, scaled to sit beside the sentence counts."""
    out = Counter()
    for line in open(NORVIG2, encoding='utf8', errors='replace'):
        pair, _, c = line.rstrip('\n').rpartition('\t')
        a, _, b = pair.partition(' ')
        a, b = a.lower(), b.lower()
        if WORD.fullmatch(a) and WORD.fullmatch(b):
            if a in NAMES:
                a = NAME
            if b in NAMES:
                b = NAME
            out[(a, b)] += int(c) * scale
    return out


class Model:
    """Interpolated n-gram model. Each history h stores, for its followers w, a(h,w), a normaliser
    Z(h) and a back-off weight g(h), so that P(w|h) = a(h,w)/Z(h) + g(h)·P(w|shorter h).

    wb: Witten-Bell. a = c(h,w), Z = c(h) + T(h), g = T(h)/Z.
    kn: interpolated Kneser-Ney. a = max(c'(h,w) - D, 0), Z = c'(h), g = D·T(h)/Z, where c' is the
        raw count at the highest order and the number of distinct words before (h,w) below it.
    """

    def __init__(self, counts, web=0.0, prune=1, method='kn'):
        counts = list(counts)
        if web:
            counts[2] = Counter(counts[2])
            counts[2].update(web_bigrams(web))
        # The counts each order is estimated from.
        level = [None] * (ORDER + 1)
        level[ORDER] = counts[ORDER]
        for n in range(1, ORDER):
            if method == 'kn':
                cont = Counter()
                for g in counts[n + 1]:
                    cont[g[1:]] += 1
                # Nothing comes before the sentence start: there the raw count stands.
                level[n] = {g: (counts[n][g] if g[0] == START else cont.get(g, 0)) for g in counts[n]}
            else:
                level[n] = counts[n]
        # Words worth suggesting: the input method's English list plus words seen often enough.
        known = {l.split('\t')[0] for l in open(ENGLISH, encoding='utf8')}
        self.uni = Counter()
        for (w,), c in counts[1].items():
            if w not in (NAME, START) and (w in known or c >= 5):
                self.uni[w] = level[1].get((w,), 0)
        # Words never seen in the sentences still get a little weight from the general list.
        base = sum(self.uni.values())
        for l in open(ENGLISH, encoding='utf8'):
            k, _, p = l.rstrip('\n').split('\t')
            if WORD.fullmatch(k) and k not in NAMES:
                self.uni[k] += float(p) * base * 0.02
        total = sum(self.uni.values())
        self.words = sorted(self.uni)
        self.cum = [0.0]
        for w in self.words:
            self.cum.append(self.cum[-1] + self.uni[w] / total)
        self.p1 = {w: self.uni[w] / total for w in self.words}

        self.next = defaultdict(dict)
        self.hist = {}
        for n in range(2, ORDER + 1):
            ln = level[n]
            if method == 'kn':
                n1 = sum(1 for c in ln.values() if c == 1)
                n2 = sum(1 for c in ln.values() if c == 2)
                disc = n1 / (n1 + 2 * n2) if n1 + n2 else 0.5
            # Totals and follower counts come from all n-grams, so that dropping rare ones only
            # loses detail and does not make the model surer than it should be.
            full = defaultdict(lambda: [0, 0])
            for g, c in ln.items():
                if c <= 0:
                    continue
                t = full[g[:-1]]
                t[0] += c
                t[1] += 1
                if c > prune:
                    self.next[g[:-1]][g[-1]] = max(c - disc, 0) if method == 'kn' else c
            for h, (tot, types) in full.items():
                d = self.next.get(h)
                if not d:
                    continue
                if method == 'kn':
                    z, back = tot, disc * types / tot
                else:
                    z, back = tot + types, types / (tot + types)
                ws = sorted(d)
                cum = [0]
                for w in ws:
                    cum.append(cum[-1] + d[w])
                self.hist[h] = (z, back, ws, cum)

    def _uni_mass(self, prefix):
        i = bisect_left(self.words, prefix)
        j = bisect_left(self.words, prefix + '\x7f')
        return self.cum[j] - self.cum[i]

    def predict(self, context, prefix):
        """Best word starting with `prefix` after `context` (lowercase words), and its share of all
        words starting with `prefix`."""
        p, mass = self.scores(context, prefix)
        if not p:
            return None, 0.0
        best = max(p, key=p.get)
        return best, (p[best] / mass if mass > 0 else 0.0)

    def scores(self, context, prefix, extra=()):
        """P(w | context) for likely words w starting with `prefix` (and for `extra`), and the
        total probability of all words starting with `prefix`."""
        hs = [tuple(context[len(context) - k:]) for k in range(min(ORDER - 1, len(context)), 0, -1)]
        hs = [h for h in hs if h in self.hist]
        # Candidates: followers of the contexts, plus the most common words with this prefix.
        cand = set()
        for h in hs:
            ws = self.hist[h][2]
            i = bisect_left(ws, prefix)
            while i < len(ws) and ws[i].startswith(prefix):
                cand.add(ws[i])
                i += 1
        i = bisect_left(self.words, prefix)
        top = []
        while i < len(self.words) and self.words[i].startswith(prefix) and len(top) < 4000:
            top.append(self.words[i])
            i += 1
        cand.update(sorted(top, key=lambda w: -self.p1[w])[:8])
        cand.update(extra)
        cand = [w for w in cand if w in self.p1]
        if not cand:
            return {}, 0.0
        # From the shortest history up.
        p = {w: self.p1[w] for w in cand}
        mass = self._uni_mass(prefix)
        for h in reversed(hs):
            z, back, ws, cum = self.hist[h]
            d = self.next[h]
            i = bisect_left(ws, prefix)
            j = bisect_left(ws, prefix + '\x7f')
            for w in cand:
                p[w] = d.get(w, 0) / z + back * p[w]
            mass = (cum[j] - cum[i]) / z + back * mass
        return p, mass


class Unigram:
    """What the mockup does now: word frequency only."""

    def __init__(self):
        self.p = {}
        for l in open(ENGLISH, encoding='utf8'):
            k, _, p = l.rstrip('\n').split('\t')
            self.p[k] = float(p)
        self.words = sorted(self.p)

    def predict(self, context, prefix):
        if not prefix:
            return None, 0.0
        i = bisect_left(self.words, prefix)
        m = []
        while i < len(self.words) and self.words[i].startswith(prefix):
            m.append(self.words[i])
            i += 1
        if not m:
            return None, 0.0
        tot = sum(self.p[w] for w in m)
        best = max(m, key=lambda w: self.p[w])
        return best, self.p[best] / tot


def evaluate(model, test, thetas, min_prefix=1, next_theta=None):
    """Replay typing; for each threshold: shown rate, precision, keystroke savings."""
    res = {t: Counter() for t in thetas}
    for s in test:
        for seg in segments(s):
            ctx = [START]
            for w in seg:
                if w == NAME:
                    ctx.append(w)
                    continue
                guesses = []
                for k in range(0, len(w)):
                    if 0 < k < min_prefix:
                        guesses.append((None, 0.0))
                        continue
                    g, share = model.predict(ctx, w[:k])
                    guesses.append((g, share))
                for t in thetas:
                    r = res[t]
                    r['keys'] += len(w) + 1
                    for k, (g, share) in enumerate(guesses):
                        need = next_theta if (k == 0 and next_theta is not None) else t
                        # Shown only when sure enough and when Tab would save at least one key.
                        show = g is not None and share >= need and len(g) - k >= 2 and g != w[:k]
                        r['states'] += 1
                        if not show:
                            continue
                        r['shown'] += 1
                        if g == w:
                            r['right'] += 1
                            r['saved'] += len(w) - k - 1
                            r['words_done'] += 1
                            break
                    r['words'] += 1
                ctx.append(w)
    for t in thetas:
        r = res[t]
        print(f"theta {t:.2f}: shown at {100 * r['shown'] / r['states']:.1f}% of keystrokes, "
              f"right {100 * r['right'] / max(1, r['shown']):.1f}% of the time, "
              f"words completed {100 * r['words_done'] / r['words']:.1f}%, keystrokes saved {100 * r['saved'] / r['keys']:.1f}%")
    return res


def export(m, path):
    """The model as compact JSON: sorted words with -8·ln p, and per history [Z, g, pairs], where
    pairs are (word index, round(10·a)), so that P(w|h) = a/Z + g·P(w|shorter h)."""
    import json
    index = {w: i for i, w in enumerate(m.words)}
    display = {}
    for l in open(ENGLISH, encoding='utf8'):
        k, d, _ = l.rstrip('\n').split('\t')
        if d != k:
            display[k] = d
    hist = {}
    for h, (z, back, ws, _) in m.hist.items():
        pairs = []
        for w in ws:
            a = round(10 * m.next[h][w])
            if w in index and a > 0:
                pairs += [index[w], a]
        if pairs:
            hist[' '.join(h)] = [round(10 * z, 1), round(back, 5), pairs]
    data = {
        'words': m.words,
        'p1': [round(-8 * math.log(m.p1[w])) for w in m.words],
        'display': {k: v for k, v in display.items() if k in index},
        'hist': hist,
    }
    path.write_text(json.dumps(data, separators=(',', ':')), encoding='utf8')
    print('wrote', path, path.stat().st_size, 'bytes')


def load_test(opts):
    """test=tatoeba (default) or test=subs, the first n= sentences."""
    name = {'tatoeba': 'test.txt', 'subs': 'subs_test.txt'}[opts.get('test', 'tatoeba')]
    test = (OUT / name).read_text(encoding='utf8').splitlines()
    return test[:int(opts.get('n', len(test)))]


def main():
    cmd = sys.argv[1] if len(sys.argv) > 1 else 'eval'
    if cmd == 'build':
        build()
        return
    opts = dict(a.split('=') for a in sys.argv[2:] if '=' in a)
    test = load_test(opts)
    thetas = [float(a) for a in sys.argv[2:] if '=' not in a] or [0.2, 0.3, 0.4, 0.5, 0.6]
    if cmd == 'eval-uni':
        print('unigram (mockup now), min prefix 2')
        evaluate(Unigram(), test, thetas, min_prefix=2)
        return
    with open(OUT / opts.get('counts', 'counts.pkl'), 'rb') as f:
        counts = pickle.load(f)
    web = float(opts.get('web', 0))
    prune = int(opts.get('prune', 1))
    method = opts.get('method', 'kn')
    m = Model(counts, web=web, prune=prune, method=method)
    print(f'n-gram order {ORDER} {method}, web bigram scale {web}, prune {prune}: '
          f'{len(m.hist)} histories, {sum(len(d) for d in m.next.values())} entries')
    if cmd == 'export':
        export(m, OUT / 'model.json')
        return
    evaluate(m, test, thetas, min_prefix=int(opts.get('minp', 1)))


if __name__ == '__main__':
    main()
