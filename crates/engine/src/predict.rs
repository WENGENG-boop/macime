//! English word prediction for typing in English mode: the word being typed, or the next word,
//! shown as a hint under the caret and taken with Tab.
//!
//! Two models, mixed half and half: a word 4-gram with interpolated Kneser-Ney and a word LSTM
//! with an adaptive softmax (int8 weights). Both are trained by tools/en_ngram.py and
//! tools/train_en_lm.py and written into data/en/predict.bin by tools/export_en_bin.py, whose
//! header describes the file. This is a port of the mockup page's script
//! (design/english-predict.html), which was measured against the Python models.
//!
//! The text given here is only used to make the guess and is never stored.
use std::collections::HashMap;
use std::path::Path;

/// A hint shows when its share of all words starting with the typed letters is at least this.
pub const THETA: f64 = 0.2;
/// Weight of the n-gram model; the LSTM has the rest.
const MIX: f64 = 0.5;
/// Mapped to `<name>` in training, so the models learned where names go, not which.
const NAMES: [&str; 11] = ["tom", "mary", "john", "ken", "jim", "jack", "bob", "alice", "sami", "layla", "muiriel"];
/// Recent contexts kept with their LSTM state (and distribution, when asked for).
const MEMO: usize = 120;

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let s = self.b.get(self.at..self.at + n).ok_or("predict.bin: truncated")?;
        self.at += n;
        Ok(s)
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn f32(&mut self) -> Result<f32, String> {
        Ok(f32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn f32s(&mut self, n: usize) -> Result<Vec<f32>, String> {
        Ok(self.take(n * 4)?.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect())
    }
    fn word(&mut self) -> Result<String, String> {
        let n = self.take(1)?[0] as usize;
        String::from_utf8(self.take(n)?.to_vec()).map_err(|_| "predict.bin: bad word".to_string())
    }
    fn mat(&mut self) -> Result<Mat, String> {
        let (rows, cols) = (self.u32()? as usize, self.u32()? as usize);
        let scale = self.f32s(rows)?;
        let q = self.take(rows * cols)?.iter().map(|&b| b as i8).collect();
        Ok(Mat { rows, cols, scale, q })
    }
    fn vec(&mut self) -> Result<Vec<f32>, String> {
        let n = self.u32()? as usize;
        self.f32s(n)
    }
}

/// int8 rows, each with its own scale.
struct Mat {
    rows: usize,
    cols: usize,
    scale: Vec<f32>,
    q: Vec<i8>,
}

impl Mat {
    fn mul(&self, x: &[f32], add: Option<&[f32]>) -> Vec<f32> {
        (0..self.rows)
            .map(|r| {
                let row = &self.q[r * self.cols..(r + 1) * self.cols];
                let acc: f32 = row.iter().zip(x).map(|(&q, &v)| q as f32 * v).sum();
                acc * self.scale[r] + add.map_or(0.0, |a| a[r])
            })
            .collect()
    }
}

struct Hist {
    z: f32,
    g: f32,
    /// Range in Ngram::follow_word / follow_a, words ascending.
    from: usize,
    to: usize,
}

struct Ngram {
    /// Sorted by bytes.
    words: Vec<String>,
    p1: Vec<f64>,
    /// cum[i] = sum of p1[..i].
    cum: Vec<f64>,
    display: HashMap<u32, String>,
    hist: HashMap<String, Hist>,
    follow_word: Vec<u32>,
    follow_a: Vec<f32>,
}

/// Words in `sorted` (ascending) that start with `prefix`, as an index range.
fn prefix_range<T: AsRef<str>>(sorted: &[T], prefix: &str) -> (usize, usize) {
    let lo = sorted.partition_point(|w| w.as_ref() < prefix);
    let end = format!("{prefix}\x7f");
    let hi = sorted.partition_point(|w| w.as_ref() < end.as_str());
    (lo, hi.max(lo))
}

impl Ngram {
    /// P(w | ctx) for the likely words in `lo..hi` (and `extra`), and the total of that range.
    fn scores(&self, ctx: &[String], (lo, hi): (usize, usize), extra: &[u32]) -> (Vec<(u32, f64)>, f64) {
        let hs: Vec<&Hist> = (1..=ctx.len().min(3)).rev().filter_map(|k| self.hist.get(&ctx[ctx.len() - k..].join(" "))).collect();
        let follow: Vec<(usize, usize)> = hs
            .iter()
            .map(|h| {
                let ws = &self.follow_word[h.from..h.to];
                let a = h.from + ws.partition_point(|&w| (w as usize) < lo);
                let b = h.from + ws.partition_point(|&w| (w as usize) < hi);
                (a, b)
            })
            .collect();
        let mut cand: Vec<u32> = vec![];
        for &(a, b) in &follow {
            cand.extend_from_slice(&self.follow_word[a..b]);
        }
        let mut top: Vec<u32> = (lo..hi.min(lo + 4000)).map(|i| i as u32).collect();
        top.sort_by(|&a, &b| self.p1[b as usize].total_cmp(&self.p1[a as usize]));
        cand.extend(top.into_iter().take(8));
        cand.extend(extra.iter().filter(|&&w| (lo..hi).contains(&(w as usize))));
        cand.sort_unstable();
        cand.dedup();
        let mut p: Vec<(u32, f64)> = cand.iter().map(|&w| (w, self.p1[w as usize])).collect();
        let mut mass = self.cum[hi] - self.cum[lo];
        for j in (0..hs.len()).rev() {
            let (h, (a, b)) = (hs[j], follow[j]);
            let (z, g) = (h.z as f64, h.g as f64);
            let ws = &self.follow_word[a..b];
            let cp: f64 = self.follow_a[a..b].iter().map(|&x| x as f64).sum();
            for (w, v) in p.iter_mut() {
                let got = ws.binary_search(w).map_or(0.0, |i| self.follow_a[a + i] as f64);
                *v = got / z + g * *v;
            }
            mass = cp / z + g * mass;
        }
        (p, mass)
    }
}

#[derive(Clone)]
struct State {
    h: Vec<f32>,
    c: Vec<f32>,
}

struct Lstm {
    words: Vec<String>,
    index: HashMap<String, u32>,
    /// Real words (not the special tokens) sorted by bytes.
    sorted: Vec<u32>,
    sorted_words: Vec<String>,
    emb: Mat,
    w_ih: Mat,
    w_hh: Mat,
    b: Vec<f32>,
    proj_w: Mat,
    proj_b: Vec<f32>,
    head: Mat,
    tails: Vec<(Mat, Mat)>,
    cut: Vec<usize>,
}

fn sig(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

fn log_softmax(v: &mut [f32]) {
    let m = v.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
    let l = m + v.iter().map(|x| (x - m).exp()).sum::<f32>().ln();
    v.iter_mut().for_each(|x| *x -= l);
}

impl Lstm {
    fn hidden(&self) -> usize {
        self.w_hh.cols
    }

    fn step(&self, s: &State, id: usize) -> State {
        let (e, h) = (self.emb.cols, self.hidden());
        let x: Vec<f32> = self.emb.q[id * e..(id + 1) * e].iter().map(|&q| q as f32 * self.emb.scale[id]).collect();
        let g = self.w_ih.mul(&x, Some(&self.b));
        let g2 = self.w_hh.mul(&s.h, None);
        let mut out = State { h: vec![0.0; h], c: vec![0.0; h] };
        for k in 0..h {
            let i = sig(g[k] + g2[k]);
            let f = sig(g[h + k] + g2[h + k]);
            let u = (g[2 * h + k] + g2[2 * h + k]).tanh();
            let o = sig(g[3 * h + k] + g2[3 * h + k]);
            out.c[k] = f * s.c[k] + i * u;
            out.h[k] = o * out.c[k].tanh();
        }
        out
    }

    /// The probability of every word in the vocabulary after the state's words.
    fn distribution(&self, s: &State) -> Vec<f32> {
        let e = self.proj_w.mul(&s.h, Some(&self.proj_b));
        let mut head = self.head.mul(&e, None);
        log_softmax(&mut head);
        let short = self.cut[0];
        let mut p = vec![0.0f32; self.words.len()];
        for i in 0..short {
            p[i] = head[i].exp();
        }
        for (t, (a, b)) in self.tails.iter().enumerate() {
            let mut lp = b.mul(&a.mul(&e, None), None);
            log_softmax(&mut lp);
            for (i, l) in lp.iter().enumerate() {
                if let Some(x) = p.get_mut(self.cut[t] + i) {
                    *x = (head[short + t] + l).exp();
                }
            }
        }
        p
    }
}

struct Memo {
    state: State,
    p: Option<Vec<f32>>,
}

pub struct Predictor {
    ng: Ngram,
    nn: Lstm,
    /// Word index in one model to the other's, u32::MAX if missing.
    ng_to_nn: Vec<u32>,
    nn_to_ng: Vec<u32>,
    memo: HashMap<String, Memo>,
}

/// The lowercase words before the caret in this sentence, as the models saw them in training.
fn context(before: &str) -> Vec<String> {
    let seg = before.rsplit(|c| ".!?;:\"()[]\n".contains(c)).next().unwrap_or("");
    let mut words = vec!["<s>".to_string()];
    let cs: Vec<char> = seg.chars().collect();
    let mut i = 0;
    while i < cs.len() {
        if !cs[i].is_ascii_alphabetic() {
            i += 1;
            continue;
        }
        let from = i;
        while i < cs.len() && cs[i].is_ascii_alphabetic() {
            i += 1;
        }
        while i + 1 < cs.len() && cs[i] == '\'' && cs[i + 1].is_ascii_alphabetic() {
            i += 1;
            while i < cs.len() && cs[i].is_ascii_alphabetic() {
                i += 1;
            }
        }
        let w: String = cs[from..i].iter().collect::<String>().to_lowercase();
        words.push(if NAMES.contains(&w.as_str()) { "<name>".into() } else { w });
    }
    words
}

impl Predictor {
    pub fn load(path: &Path) -> Result<Predictor, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut r = Reader { b: &bytes, at: 0 };
        if r.take(4)? != b"MENP" || r.u32()? != 1 {
            return Err(format!("{}: not a version 1 prediction file", path.display()));
        }
        let n = r.u32()? as usize;
        let words = (0..n).map(|_| r.word()).collect::<Result<Vec<_>, _>>()?;
        let p1: Vec<f64> = r.f32s(n)?.into_iter().map(|x| x as f64).collect();
        let mut cum = Vec::with_capacity(n + 1);
        cum.push(0.0);
        for p in &p1 {
            cum.push(cum.last().unwrap() + p);
        }
        let mut display = HashMap::new();
        for _ in 0..r.u32()? {
            let w = r.u32()?;
            display.insert(w, r.word()?);
        }
        let nh = r.u32()? as usize;
        let mut hist = HashMap::with_capacity(nh);
        let (mut follow_word, mut follow_a) = (vec![], vec![]);
        for _ in 0..nh {
            let key = r.word()?;
            let (z, g, k) = (r.f32()?, r.f32()?, r.u32()? as usize);
            let from = follow_word.len();
            for _ in 0..k {
                follow_word.push(r.u32()?);
                follow_a.push(r.f32()?);
            }
            hist.insert(key, Hist { z, g, from, to: follow_word.len() });
        }
        let ng = Ngram { words, p1, cum, display, hist, follow_word, follow_a };

        let v = r.u32()? as usize;
        let nn_words = (0..v).map(|_| r.word()).collect::<Result<Vec<_>, _>>()?;
        let (emb, w_ih, w_hh, b) = (r.mat()?, r.mat()?, r.mat()?, r.vec()?);
        let (proj_w, proj_b, head) = (r.mat()?, r.vec()?, r.mat()?);
        let tails = (0..r.u32()?).map(|_| Ok((r.mat()?, r.mat()?))).collect::<Result<Vec<_>, String>>()?;
        let cut = (0..r.u32()?).map(|_| r.u32().map(|c| c as usize)).collect::<Result<Vec<_>, _>>()?;
        if w_hh.rows != 4 * w_hh.cols || w_ih.cols != emb.cols || cut.len() != tails.len() + 1 || emb.rows != v {
            return Err(format!("{}: inconsistent LSTM shapes", path.display()));
        }
        let index: HashMap<String, u32> = nn_words.iter().enumerate().map(|(i, w)| (w.clone(), i as u32)).collect();
        let mut sorted: Vec<u32> = (4..v as u32).collect();
        sorted.sort_by(|&a, &b| nn_words[a as usize].cmp(&nn_words[b as usize]));
        let sorted_words = sorted.iter().map(|&i| nn_words[i as usize].clone()).collect();
        let nn = Lstm { words: nn_words, index, sorted, sorted_words, emb, w_ih, w_hh, b, proj_w, proj_b, head, tails, cut };

        let ng_index: HashMap<&str, u32> = ng.words.iter().enumerate().map(|(i, w)| (w.as_str(), i as u32)).collect();
        let ng_to_nn = ng.words.iter().map(|w| nn.index.get(w).copied().unwrap_or(u32::MAX)).collect();
        let nn_to_ng = nn.words.iter().map(|w| ng_index.get(w.as_str()).copied().unwrap_or(u32::MAX)).collect();
        Ok(Predictor { ng, nn, ng_to_nn, nn_to_ng, memo: HashMap::new() })
    }

    /// The LSTM's distribution after `ctx`, reusing the states of contexts seen recently, so a
    /// keystroke inside a word costs nothing and a new word one step.
    fn neural(&mut self, ctx: &[String]) -> &[f32] {
        let key = ctx.join(" ");
        if !self.memo.contains_key(&key) {
            let mut k = ctx.len() - 1;
            while k > 0 && !self.memo.contains_key(&ctx[..k].join(" ")) {
                k -= 1;
            }
            let h = self.nn.hidden();
            let mut state = if k > 0 { self.memo[&ctx[..k].join(" ")].state.clone() } else { State { h: vec![0.0; h], c: vec![0.0; h] } };
            if self.memo.len() > MEMO {
                self.memo.clear();
            }
            for i in k..ctx.len() {
                let id = self.nn.index.get(&ctx[i]).copied().unwrap_or(1) as usize;
                state = self.nn.step(&state, id);
                self.memo.insert(ctx[..=i].join(" "), Memo { state: state.clone(), p: None });
            }
        }
        let e = self.memo.get_mut(&key).unwrap();
        if e.p.is_none() {
            e.p = Some(self.nn.distribution(&e.state));
        }
        e.p.as_deref().unwrap()
    }

    /// The likeliest word starting with `prefix` after `ctx`, and its share of all words so starting.
    fn predict(&mut self, ctx: &[String], prefix: &str) -> Option<(u32, f64)> {
        let range = prefix_range(&self.ng.words, prefix);
        let (lo, hi) = prefix_range(&self.nn.sorted_words, prefix);
        if lo == hi {
            let (pg, mg) = self.ng.scores(ctx, range, &[]);
            let best = pg.iter().fold(None, |b: Option<(u32, f64)>, &(w, v)| if b.is_none_or(|b| v > b.1) { Some((w, v)) } else { b })?;
            return (mg > 0.0).then(|| (best.0, best.1 / mg));
        }
        let ids: Vec<u32> = self.nn.sorted[lo..hi].to_vec();
        let p = self.neural(ctx).to_vec();
        let mass_n: f64 = ids.iter().map(|&i| p[i as usize] as f64).sum();
        let mut top = ids;
        top.sort_by(|&a, &b| p[b as usize].total_cmp(&p[a as usize]));
        let extra: Vec<u32> = top.iter().take(20).map(|&i| self.nn_to_ng[i as usize]).filter(|&w| w != u32::MAX).collect();
        let (pg, mass_g) = self.ng.scores(ctx, range, &extra);
        let mut best: Option<(u32, f64)> = None;
        for (w, v) in pg {
            let ni = self.ng_to_nn[w as usize];
            let pw = MIX * v + (1.0 - MIX) * if ni == u32::MAX { 0.0 } else { p[ni as usize] as f64 };
            if best.is_none_or(|b| pw > b.1) {
                best = Some((w, pw));
            }
        }
        let total = MIX * mass_g + (1.0 - MIX) * mass_n;
        let best = best?;
        (total > 0.0).then(|| (best.0, best.1 / total))
    }

    /// Is one guess worth showing for the word being typed in `before + prefix`? The whole word,
    /// as it should be written, keeping the case of what was typed.
    fn guess(&mut self, before: &str, prefix: &str) -> Option<String> {
        if !prefix.chars().all(|c| c.is_ascii_alphabetic() || c == '\'') {
            return None;
        }
        let low = prefix.to_lowercase();
        let (w, share) = self.predict(&context(before), &low)?;
        let word = &self.ng.words[w as usize];
        if share < THETA {
            return None;
        }
        // Tab must save at least one key, and the letters typed must not already be the word.
        if *word == low || word.chars().count() < low.chars().count() + 2 {
            return None;
        }
        let shown = match self.ng.display.get(&w) {
            Some(d) => d.clone(),
            None if word == "i" || word.starts_with("i'") => format!("I{}", &word[1..]),
            None => word.clone(),
        };
        let first_upper = prefix.chars().next().is_some_and(|c| c.is_uppercase());
        let n = prefix.chars().count();
        Some(if first_upper {
            let mut cs = shown.chars();
            cs.next().map(|c| c.to_uppercase().chain(cs).collect()).unwrap_or_default()
        } else {
            prefix.chars().chain(shown.chars().skip(n)).collect()
        })
    }

    /// The hint for text that ends at the caret: the letters of the word typed so far (maybe none:
    /// right after a word and a space, the next word is guessed) and the whole word to show.
    /// `start` says the text begins at the start of a line or of the document; otherwise its first,
    /// perhaps cut, word is left out.
    pub fn hint(&mut self, text: &str, start: bool) -> Option<(String, String)> {
        let text = if start { text } else { text.split_once(char::is_whitespace).map_or("", |x| x.1) };
        let cut = text.trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '\'').len();
        let (before, word) = text.split_at(cut);
        if word.is_empty() {
            // After a word and a space only.
            let mut back = before.chars().rev();
            let (s, l) = (back.next(), back.next());
            if !(s.is_some_and(char::is_whitespace) && l.is_some_and(|c| c.is_ascii_alphabetic())) {
                return None;
            }
        }
        let g = self.guess(before, word)?;
        Some((word.to_string(), g))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_words() {
        assert_eq!(context("Hi. I don't think Tom "), ["<s>", "i", "don't", "think", "<name>"]);
        assert_eq!(context("a\nb c'd"), ["<s>", "b", "c'd"]);
    }

    /// Needs data/en/predict.bin: cargo test -p engine --release -- --ignored predict
    #[test]
    #[ignore]
    fn predict_examples() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/en/predict.bin");
        let mut p = Predictor::load(&root).unwrap();
        // The first is what the first page of the settings window has the user type.
        for (text, want) in [("tomo", "tomorrow"), ("今天 tomo", "tomorrow"), ("Call me tomo", "tomorrow"), ("Thank ", "you"), ("I don't ", "know"), ("Where are ", "you"), ("Oh my ", "god")] {
            let t = std::time::Instant::now();
            let got = p.hint(text, true);
            println!("{text:?} -> {got:?} in {:?}", t.elapsed());
            assert_eq!(got.map(|g| g.1).as_deref(), Some(want));
        }
        assert_eq!(p.hint("Do you want to ", true), None);
        // Mid-word: the typed letters come back with the guess, case kept.
        assert_eq!(p.hint("See you Tomo", true), Some(("Tomo".into(), "Tomorrow".into())));
        assert_eq!(p.hint("x", false), None);
    }
}
