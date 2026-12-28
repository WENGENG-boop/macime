//! The character model trained by tools/train_lm.py: one GRU layer, run on the CPU.
//! Text given to it stays in memory; nothing is written anywhere.
use std::collections::HashMap;
use std::path::Path;

const BOS: usize = 0;
const UNK: usize = 1;

pub struct CharLM {
    index: HashMap<char, usize>,
    v: usize,
    e: usize,
    h: usize,
    emb: Vec<f32>,
    w_ih: Vec<f32>,
    w_hh: Vec<f32>,
    b_ih: Vec<f32>,
    b_hh: Vec<f32>,
    proj_w: Vec<f32>,
    proj_b: Vec<f32>,
    bias: Vec<f32>,
}

/// Hidden state after reading some text.
#[derive(Clone)]
pub struct State(Vec<f32>);

/// Hidden state and what it predicts, for every prefix of candidates scored from one starting
/// state. Kept by the engine while the composition grows: the sentences offered after each
/// new letter mostly extend the ones before, so most of them are already known.
pub struct Memo {
    /// Prefix -> (state after it, output projection, log of the softmax normaliser).
    seen: HashMap<String, (State, Vec<f32>, f32)>,
}

impl Memo {
    pub fn len(&self) -> usize {
        self.seen.len()
    }

    pub fn is_empty(&self) -> bool {
        self.seen.is_empty()
    }
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    #[cfg(target_arch = "x86_64")]
    {
        static FAST: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *FAST.get_or_init(|| is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma")) {
            // SAFETY: the CPU was checked for both features just above.
            return unsafe { dot_avx2(a, b) };
        }
    }
    dot_plain(a, b)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn dot_avx2(a: &[f32], b: &[f32]) -> f32 {
    use std::arch::x86_64::*;
    let n = a.len().min(b.len());
    let (pa, pb) = (a.as_ptr(), b.as_ptr());
    let mut acc = [_mm256_setzero_ps(); 4];
    let mut i = 0;
    while i + 32 <= n {
        for (k, s) in acc.iter_mut().enumerate() {
            *s = _mm256_fmadd_ps(_mm256_loadu_ps(pa.add(i + 8 * k)), _mm256_loadu_ps(pb.add(i + 8 * k)), *s);
        }
        i += 32;
    }
    while i + 8 <= n {
        acc[0] = _mm256_fmadd_ps(_mm256_loadu_ps(pa.add(i)), _mm256_loadu_ps(pb.add(i)), acc[0]);
        i += 8;
    }
    let s = _mm256_add_ps(_mm256_add_ps(acc[0], acc[1]), _mm256_add_ps(acc[2], acc[3]));
    let mut lanes = [0f32; 8];
    _mm256_storeu_ps(lanes.as_mut_ptr(), s);
    let mut total: f32 = lanes.iter().sum();
    while i < n {
        total += a[i] * b[i];
        i += 1;
    }
    total
}

/// Sixteen running sums so the compiler can keep them in vector registers.
fn dot_plain(a: &[f32], b: &[f32]) -> f32 {
    let mut acc = [0f32; 16];
    let (ca, cb) = (a.chunks_exact(16), b.chunks_exact(16));
    let tail: f32 = ca.remainder().iter().zip(cb.remainder()).map(|(x, y)| x * y).sum();
    for (x, y) in ca.zip(cb) {
        for i in 0..16 {
            acc[i] += x[i] * y[i];
        }
    }
    acc.iter().sum::<f32>() + tail
}

fn matvec(w: &[f32], x: &[f32], bias: &[f32], out: &mut [f32]) {
    for ((o, row), b) in out.iter_mut().zip(w.chunks_exact(x.len())).zip(bias) {
        *o = dot(row, x) + b;
    }
}

fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

impl CharLM {
    pub fn load(path: &Path) -> Result<CharLM, String> {
        let raw = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        if raw.len() < 24 || &raw[..8] != b"MCLM1\0\0\0" {
            return Err(format!("{}: not a model file", path.display()));
        }
        let u = |i: usize| u32::from_le_bytes(raw[8 + 4 * i..12 + 4 * i].try_into().unwrap()) as usize;
        let (v, e, h, tlen) = (u(0), u(1), u(2), u(3));
        let text = std::str::from_utf8(raw.get(24..24 + tlen).ok_or("truncated")?).map_err(|e| e.to_string())?;
        let mut index = HashMap::new();
        for (i, line) in text.split('\n').enumerate() {
            if let Some(c) = line.chars().next() {
                index.insert(c, i + 2);
            }
        }
        let mut at = 24 + tlen;
        let mut take = |n: usize| -> Result<Vec<f32>, String> {
            let bytes = raw.get(at..at + 4 * n).ok_or("truncated model file")?;
            at += 4 * n;
            Ok(bytes.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect())
        };
        let m = CharLM {
            index,
            v,
            e,
            h,
            emb: take(v * e)?,
            w_ih: take(3 * h * e)?,
            w_hh: take(3 * h * h)?,
            b_ih: take(3 * h)?,
            b_hh: take(3 * h)?,
            proj_w: take(e * h)?,
            proj_b: take(e)?,
            bias: take(v)?,
        };
        if at != raw.len() {
            return Err("model file has trailing bytes".into());
        }
        Ok(m)
    }

    fn id(&self, c: char) -> usize {
        *self.index.get(&c).unwrap_or(&UNK)
    }

    /// State at the start of a message.
    pub fn start(&self) -> State {
        let mut s = State(vec![0.0; self.h]);
        self.step(&mut s, BOS);
        s
    }

    pub fn feed(&self, s: &mut State, text: &str) {
        for c in text.chars() {
            self.step(s, self.id(c));
        }
    }

    fn step(&self, s: &mut State, token: usize) {
        let h = self.h;
        let x = &self.emb[token * self.e..(token + 1) * self.e];
        let (mut gi, mut gh) = (vec![0.0; 3 * h], vec![0.0; 3 * h]);
        matvec(&self.w_ih, x, &self.b_ih, &mut gi);
        matvec(&self.w_hh, &s.0, &self.b_hh, &mut gh);
        for i in 0..h {
            let r = sigmoid(gi[i] + gh[i]);
            let z = sigmoid(gi[h + i] + gh[h + i]);
            let n = (gi[2 * h + i] + r * gh[2 * h + i]).tanh();
            s.0[i] = (1.0 - z) * n + z * s.0[i];
        }
    }

    /// The output projection and log normaliser: log P(c) = emb[c]·y + bias[c] - lse.
    fn next(&self, s: &State) -> (Vec<f32>, f32) {
        let mut y = vec![0.0; self.e];
        matvec(&self.proj_w, &s.0, &self.proj_b, &mut y);
        let mut logits = vec![0.0; self.v];
        matvec(&self.emb, &y, &self.bias, &mut logits);
        let max = logits.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
        let lse = max + logits.iter().map(|l| (l - max).exp()).sum::<f32>().ln();
        (y, lse)
    }

    fn logp(&self, y: &[f32], lse: f32, id: usize) -> f32 {
        dot(&self.emb[id * self.e..(id + 1) * self.e], y) + self.bias[id] - lse
    }

    /// A memo for candidates continuing from `s`.
    pub fn memo(&self, s: &State) -> Memo {
        let (y, lse) = self.next(s);
        let mut seen = HashMap::new();
        seen.insert(String::new(), (s.clone(), y, lse));
        Memo { seen }
    }

    /// log P(candidate | state) for each candidate. Shared beginnings are computed once.
    pub fn score(&self, s: &State, candidates: &[&str]) -> Vec<f32> {
        self.score_memo(&mut self.memo(s), candidates)
    }

    /// Like `score`, reusing and extending what the memo already knows.
    pub fn score_memo(&self, memo: &mut Memo, candidates: &[&str]) -> Vec<f32> {
        candidates
            .iter()
            .map(|cand| {
                let chars: Vec<char> = cand.chars().collect();
                let mut total = 0.0;
                let mut prefix = String::new();
                for (k, &c) in chars.iter().enumerate() {
                    let id = self.id(c);
                    let (_, y, lse) = &memo.seen[&prefix];
                    total += self.logp(y, *lse, id);
                    if k + 1 == chars.len() {
                        break;
                    }
                    let mut key = prefix.clone();
                    key.push(c);
                    if !memo.seen.contains_key(&key) {
                        let mut next = memo.seen[&prefix].0.clone();
                        self.step(&mut next, id);
                        let (y, lse) = self.next(&next);
                        memo.seen.insert(key.clone(), (next, y, lse));
                    }
                    prefix = key;
                }
                total
            })
            .collect()
    }
}
