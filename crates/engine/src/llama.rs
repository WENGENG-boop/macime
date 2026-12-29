//! A character-level Chinese Llama (Evil-1, a GGUF file with Q8_0 weights) run on the CPU, to say how
//! likely each candidate is after the text before it. Text given to it stays in memory.
//!
//! One pass over the weights serves many characters at once, so candidates are scored in layers:
//! all first characters together, then all second ones. What was computed for a prefix is kept.
use crate::simd::{add_scaled, dot, scale_rms, silu_mul, softmax, sum_exp, Mat, Quant};
use rayon::prelude::*;
use std::collections::HashMap;
use std::path::Path;

const CLS: usize = 2;
const UNK: usize = 1;
/// The end of a text, as it was trained.
const SEP: usize = 3;
/// Marks that close a clause.
const CLOSE: &str = "，。！？；…～,!?;~";
/// The score of a character it does not have: rarer than any it has.
const UNKNOWN: f32 = -18.0;
const BLOCK: usize = 32;
/// The longest text, as it was trained.
const PLACES: usize = 512;

struct Layer {
    norm1: Vec<f32>,
    q: Mat,
    k: Mat,
    v: Mat,
    o: Mat,
    norm2: Vec<f32>,
    gate: Mat,
    up: Mat,
    down: Mat,
}

pub struct Llama {
    index: HashMap<char, usize>,
    embd: Mat,
    norm: Vec<f32>,
    layers: Vec<Layer>,
    dim: usize,
    heads: usize,
    kv_heads: usize,
    head: usize,
    eps: f32,
    /// Cosine and sine of the angle for every place and pair of numbers.
    turns: Vec<(f32, f32)>,
    pool: rayon::ThreadPool,
}

/// What it predicts after some text.
#[derive(Clone)]
struct Next {
    y: std::sync::Arc<Quant>,
    /// Log of the softmax normaliser.
    lse: f32,
}

/// Keys and values of the characters read so far, and what comes next.
#[derive(Clone)]
pub struct State {
    kv: Vec<f32>,
    n: usize,
    next: Next,
}

/// The same for every prefix of candidates scored from one state: many share their first characters,
/// and typing on asks for most of them again.
pub struct Memo {
    kv: Vec<f32>,
    /// Characters of the text before; all prefixes see these.
    n: usize,
    /// Prefix -> (places in `kv` of its characters, what comes next).
    seen: HashMap<String, (Vec<usize>, Next)>,
}

impl Memo {
    pub fn len(&self) -> usize {
        self.seen.len()
    }

    pub fn is_empty(&self) -> bool {
        self.seen.is_empty()
    }
}

/// Reads a GGUF file front to back.
struct Reader<'a> {
    raw: &'a [u8],
    at: usize,
}

enum Value {
    Int(u64),
    Float(f64),
    Text(String),
    List(Vec<Value>),
}

impl Reader<'_> {
    fn bytes(&mut self, n: usize) -> Result<&[u8], String> {
        let end = self.at.checked_add(n).filter(|e| *e <= self.raw.len()).ok_or("truncated model file")?;
        let b = &self.raw[self.at..end];
        self.at = end;
        Ok(b)
    }

    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.bytes(4)?.try_into().unwrap()))
    }

    fn u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_le_bytes(self.bytes(8)?.try_into().unwrap()))
    }

    fn text(&mut self) -> Result<String, String> {
        let n = self.u64()? as usize;
        Ok(String::from_utf8_lossy(self.bytes(n)?).into_owned())
    }

    fn value(&mut self, kind: u32) -> Result<Value, String> {
        Ok(match kind {
            0 | 1 | 7 => Value::Int(self.bytes(1)?[0] as u64),
            2 | 3 => Value::Int(u16::from_le_bytes(self.bytes(2)?.try_into().unwrap()) as u64),
            4 | 5 => Value::Int(self.u32()? as u64),
            6 => Value::Float(f32::from_le_bytes(self.bytes(4)?.try_into().unwrap()) as f64),
            8 => Value::Text(self.text()?),
            9 => {
                let (of, n) = (self.u32()?, self.u64()?);
                if of == 9 || n > 1 << 24 {
                    return Err("unexpected list in model file".into());
                }
                Value::List((0..n).map(|_| self.value(of)).collect::<Result<_, _>>()?)
            }
            10 | 11 => Value::Int(self.u64()?),
            12 => Value::Float(f64::from_le_bytes(self.bytes(8)?.try_into().unwrap())),
            _ => return Err("unknown kind of value in model file".into()),
        })
    }
}

fn half(h: u16) -> f32 {
    let (sign, exp, frac) = ((h >> 15) as u32, (h >> 10 & 31) as u32, (h & 1023) as u32);
    let v = match exp {
        0 => frac as f32 * 2f32.powi(-24),
        31 => f32::INFINITY,
        _ => f32::from_bits((exp + 112) << 23 | frac << 13),
    };
    if sign == 1 { -v } else { v }
}

impl Llama {
    pub fn load(path: &Path) -> Result<Llama, String> {
        let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        // SAFETY: the file is opened read-only, and the program never writes to it.
        let raw = unsafe { memmap2::Mmap::map(&file) }.map_err(|e| format!("{}: {e}", path.display()))?;
        let mut r = Reader { raw: &raw, at: 0 };
        if r.u32()? != 0x4655_4747 {
            return Err(format!("{}: not a GGUF file", path.display()));
        }
        let (_version, tensors, values) = (r.u32()?, r.u64()?, r.u64()?);
        let mut meta = HashMap::new();
        for _ in 0..values {
            let (k, kind) = (r.text()?, r.u32()?);
            let v = r.value(kind)?;
            meta.insert(k, v);
        }
        let int = |k: &str| match meta.get(k) {
            Some(Value::Int(v)) => Ok(*v as usize),
            _ => Err(format!("model file lacks {k}")),
        };
        let float = |k: &str| match meta.get(k) {
            Some(Value::Float(v)) => Some(*v as f32),
            _ => None,
        };
        if !matches!(meta.get("general.architecture"), Some(Value::Text(a)) if a == "llama") {
            return Err("not a Llama model".into());
        }
        let (dim, heads, kv_heads, count) =
            (int("llama.embedding_length")?, int("llama.attention.head_count")?, int("llama.attention.head_count_kv")?, int("llama.block_count")?);
        if dim == 0 || heads == 0 || kv_heads == 0 || dim % heads != 0 || heads % kv_heads != 0 || dim % BLOCK != 0 {
            return Err("model with unexpected sizes".into());
        }
        let mut index = HashMap::new();
        let Some(Value::List(tokens)) = meta.get("tokenizer.ggml.tokens") else { return Err("model file lacks its characters".into()) };
        for (i, t) in tokens.iter().enumerate() {
            if let Value::Text(t) = t {
                let mut c = t.chars();
                if let (Some(c), None) = (c.next(), c.next()) {
                    index.insert(c, i);
                }
            }
        }
        let mut infos = HashMap::new();
        for _ in 0..tensors {
            let name = r.text()?;
            let n = r.u32()?;
            let dims = (0..n).map(|_| r.u64().map(|d| d as usize)).collect::<Result<Vec<_>, _>>()?;
            let (kind, off) = (r.u32()?, r.u64()? as usize);
            infos.insert(name, (dims, kind, off));
        }
        let align = int("general.alignment").unwrap_or(32);
        let base = r.at.div_ceil(align) * align;
        let part = |name: &str, kind: u32, bytes: &dyn Fn(usize) -> usize| -> Result<(Vec<usize>, &[u8]), String> {
            let (dims, k, off) = infos.get(name).ok_or_else(|| format!("model file lacks {name}"))?;
            if *k != kind {
                return Err(format!("{name}: unexpected kind {k}"));
            }
            let n = bytes(dims.iter().product());
            Ok((dims.clone(), raw.get(base + off..base + off + n).ok_or("truncated model file")?))
        };
        let vec = |name: String| -> Result<Vec<f32>, String> {
            let (_, b) = part(&name, 0, &|n| 4 * n)?;
            Ok(b.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect())
        };
        let mat = |name: String| -> Result<Mat, String> {
            let (dims, b) = part(&name, 8, &|n| n / BLOCK * (BLOCK + 2))?;
            let [cols, rows] = dims[..] else { return Err(format!("{name}: not a matrix")) };
            if cols % BLOCK != 0 {
                return Err(format!("{name}: unexpected size"));
            }
            let line = cols / BLOCK * (BLOCK + 2);
            Ok(Mat::new(cols, rows, |r| {
                let blocks = b[r * line..(r + 1) * line].chunks_exact(BLOCK + 2);
                blocks.flat_map(|b| b[2..].iter().map(|x| *x as i8 as f32 * half(u16::from_le_bytes([b[0], b[1]])))).collect()
            }))
        };
        let layers = (0..count)
            .map(|i| {
                let n = |s: &str| format!("blk.{i}.{s}.weight");
                Ok(Layer {
                    norm1: vec(n("attn_norm"))?,
                    q: mat(n("attn_q"))?,
                    k: mat(n("attn_k"))?,
                    v: mat(n("attn_v"))?,
                    o: mat(n("attn_output"))?,
                    norm2: vec(n("ffn_norm"))?,
                    gate: mat(n("ffn_gate"))?,
                    up: mat(n("ffn_up"))?,
                    down: mat(n("ffn_down"))?,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let head = dim / heads;
        let theta = float("llama.rope.freq_base").unwrap_or(10000.0);
        // Half the processor at most: the program being typed in needs it too.
        // MACIME_THREADS: for benchmarks that run many engines side by side.
        let set = std::env::var("MACIME_THREADS").ok().and_then(|v| v.parse().ok());
        let threads = set.unwrap_or(std::thread::available_parallelism().map_or(4, |n| n.get() / 2).clamp(1, 8));
        Ok(Llama {
            index,
            embd: mat("token_embd.weight".into())?,
            norm: vec("output_norm.weight".into())?,
            layers,
            dim,
            heads,
            kv_heads,
            head,
            eps: float("llama.attention.layer_norm_rms_epsilon").unwrap_or(1e-5),
            turns: (0..PLACES)
                .flat_map(|p| (0..head / 2).map(move |i| (p as f32 * theta.powf(-2.0 * i as f32 / head as f32)).sin_cos()))
                .map(|(s, c)| (c, s))
                .collect(),
            pool: rayon::ThreadPoolBuilder::new().num_threads(threads).build().map_err(|e| e.to_string())?,
        })
    }

    fn id(&self, c: char) -> usize {
        *self.index.get(&c).unwrap_or(&UNK)
    }

    /// Numbers kept per character: key and value in every layer.
    fn kept(&self) -> usize {
        self.layers.len() * 2 * self.kv_heads * self.head
    }

    fn scaled(&self, x: &[f32], w: &[f32]) -> Vec<f32> {
        let mut out = vec![0f32; x.len()];
        out.par_chunks_mut(self.dim).zip(x.par_chunks(self.dim)).for_each(|(out, x)| scale_rms(x, w, self.eps, out));
        out
    }

    /// Turn each pair of numbers by an angle that depends on the place in the text.
    fn turn(&self, x: &mut [f32], pos: usize) {
        let half = self.head / 2;
        let turns = &self.turns[pos.min(PLACES - 1) * half..][..half];
        for x in x.chunks_exact_mut(self.head) {
            for (p, &(c, s)) in x.chunks_exact_mut(2).zip(turns) {
                (p[0], p[1]) = (p[0] * c - p[1] * s, p[0] * s + p[1] * c);
            }
        }
    }

    /// Read characters together. Each sees the first `n` places of `kv` and those in its path, of
    /// which the last is its own; new places are added at the end of `kv`, one per character in order.
    fn read(&self, kv: &mut Vec<f32>, n: usize, batch: &[(usize, Vec<usize>)]) -> Vec<Next> {
        self.pool.install(|| {
            let (t, dim, kd) = (batch.len(), self.dim, self.kv_heads * self.head);
            let kept = self.kept();
            let first = kv.len() / kept;
            kv.resize(kv.len() + t * kept, 0.0);
            let mut x = Vec::with_capacity(t * dim);
            for (id, _) in batch {
                x.extend(self.embd.row(*id));
            }
            for (l, layer) in self.layers.iter().enumerate() {
                let h = Quant::new(&self.scaled(&x, &layer.norm1), dim);
                let mut q = layer.q.times(&h);
                let mut k = layer.k.times(&h);
                let v = layer.v.times(&h);
                for (j, (_, path)) in batch.iter().enumerate() {
                    let pos = n + path.len() - 1;
                    self.turn(&mut q[j * dim..(j + 1) * dim], pos);
                    self.turn(&mut k[j * kd..(j + 1) * kd], pos);
                    let at = (first + j) * kept + l * 2 * kd;
                    kv[at..at + kd].copy_from_slice(&k[j * kd..(j + 1) * kd]);
                    kv[at + kd..at + 2 * kd].copy_from_slice(&v[j * kd..(j + 1) * kd]);
                }
                let kv: &[f32] = kv;
                let mut a = vec![0f32; t * dim];
                a.par_chunks_mut(dim).zip(q.par_chunks(dim)).zip(batch.par_iter()).for_each(|((a, q), (_, path))| {
                    let mut p = vec![0f32; n + path.len()];
                    for (i, (a, q)) in a.chunks_exact_mut(self.head).zip(q.chunks_exact(self.head)).enumerate() {
                        let part = i * self.kv_heads / self.heads * self.head;
                        let at = |place: usize| place * kept + l * 2 * kd + part;
                        let scale = 1.0 / (self.head as f32).sqrt();
                        for (p, place) in p.iter_mut().zip((0..n).chain(path.iter().copied())) {
                            *p = dot(q, &kv[at(place)..at(place) + self.head]) * scale;
                        }
                        softmax(&mut p);
                        for (p, place) in p.iter().zip((0..n).chain(path.iter().copied())) {
                            add_scaled(a, *p, &kv[at(place) + kd..at(place) + kd + self.head]);
                        }
                    }
                });
                for (x, o) in x.iter_mut().zip(layer.o.times(&Quant::new(&a, dim))) {
                    *x += o;
                }
                let h = Quant::new(&self.scaled(&x, &layer.norm2), dim);
                let (mut g, u) = (layer.gate.times(&h), layer.up.times(&h));
                g.par_chunks_mut(layer.gate.rows).zip(u.par_chunks(layer.gate.rows)).for_each(|(g, u)| silu_mul(g, u));
                for (x, o) in x.iter_mut().zip(layer.down.times(&Quant::new(&g, layer.down.cols))) {
                    *x += o;
                }
            }
            let y = Quant::new(&self.scaled(&x, &self.norm), dim);
            let logits = self.embd.times(&y);
            logits.par_chunks(self.embd.rows).enumerate().map(|(j, logits)| Next { y: std::sync::Arc::new(y.only(j)), lse: sum_exp(logits) }).collect()
        })
    }

    fn logp(&self, next: &Next, id: usize) -> f32 {
        self.embd.dot(id, &next.y, 0) - next.lse
    }

    /// State at the start of a text.
    pub fn start(&self) -> State {
        let mut kv = vec![];
        let next = self.read(&mut kv, 0, &[(CLS, vec![0])]).remove(0);
        State { kv, n: 1, next }
    }

    pub fn feed(&self, s: &mut State, text: &str) {
        let batch: Vec<(usize, Vec<usize>)> = text.chars().enumerate().map(|(i, c)| (self.id(c), (s.n..=s.n + i).collect())).collect();
        if batch.is_empty() {
            return;
        }
        let n = batch.len();
        if let Some(next) = self.read(&mut s.kv, s.n, &batch).pop() {
            s.next = next;
        }
        s.n += n;
    }

    /// A memo for candidates continuing from `s`.
    pub fn memo(&self, s: &State) -> Memo {
        Memo { kv: s.kv.clone(), n: s.n, seen: HashMap::from([(String::new(), (vec![], s.next.clone()))]) }
    }

    /// log P(candidate | state) for each candidate.
    pub fn score(&self, s: &State, candidates: &[&str]) -> Vec<f32> {
        self.score_memo(&mut self.memo(s), candidates)
    }

    /// Like `score`, reusing and extending what the memo already knows.
    pub fn score_memo(&self, memo: &mut Memo, candidates: &[&str]) -> Vec<f32> {
        let longest = candidates.iter().map(|c| c.chars().count()).max().unwrap_or(0);
        for k in 1..longest {
            // Prefixes of this length that are followed by another character and still unknown.
            let mut new: Vec<&str> = vec![];
            let mut batch = vec![];
            for c in candidates {
                let Some((cut, _)) = c.char_indices().nth(k) else { continue };
                let prefix = &c[..cut];
                if memo.seen.contains_key(prefix) || new.contains(&prefix) {
                    continue;
                }
                let last = prefix.chars().next_back().unwrap();
                let mut path = memo.seen[&prefix[..cut - last.len_utf8()]].0.clone();
                path.push(memo.kv.len() / self.kept() + new.len());
                new.push(prefix);
                batch.push((self.id(last), path));
            }
            if new.is_empty() {
                continue;
            }
            let next = self.read(&mut memo.kv, memo.n, &batch);
            for ((p, (_, path)), next) in new.into_iter().zip(batch).zip(next) {
                memo.seen.insert(p.to_string(), (path, next));
            }
        }
        candidates
            .iter()
            .map(|c| c.char_indices().map(|(at, ch)| self.index.get(&ch).map_or(UNKNOWN, |&id| self.logp(&memo.seen[&c[..at]].1, id))).sum())
            .collect()
    }

    /// For each text, log P(it ends here | text before, text): first that [SEP] or a mark that
    /// closes a clause comes next, then [SEP] alone. Reads the texts whole into the memo
    /// (`score_memo` stops one character short).
    pub fn end_memo(&self, memo: &mut Memo, texts: &[&str]) -> Vec<(f32, f32)> {
        let longer: Vec<String> = texts.iter().map(|t| format!("{t}。")).collect();
        self.score_memo(memo, &longer.iter().map(|s| s.as_str()).collect::<Vec<_>>());
        let marks: Vec<usize> = std::iter::once(SEP).chain(CLOSE.chars().filter_map(|c| self.index.get(&c).copied())).collect();
        texts
            .iter()
            .map(|t| {
                let Some((_, next)) = memo.seen.get(*t) else { return (0.0, 0.0) };
                let p: Vec<f32> = marks.iter().map(|&id| self.logp(next, id)).collect();
                let top = p.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                (top + p.iter().map(|x| (x - top).exp()).sum::<f32>().ln(), p[0])
            })
            .collect()
    }

    /// log P(c | text before, prefix) for each of `chars`, for the model's own search (beam.rs).
    /// `score_memo` has read `prefix`.
    pub fn next_memo(&self, memo: &Memo, prefix: &str, chars: &[char]) -> Vec<f32> {
        let next = &memo.seen[prefix].1;
        chars.iter().map(|c| self.index.get(c).map_or(UNKNOWN, |&id| self.logp(next, id))).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves() {
        for (h, f) in [(0x3C00, 1.0), (0xC000, -2.0), (0x3555, 0.333_251_95), (0, 0.0), (1, 5.960_464_5e-8)] {
            assert_eq!(half(h), f);
        }
    }
}
