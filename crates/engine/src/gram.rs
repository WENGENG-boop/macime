//! Whole-sentence knowledge read straight from files, without rime: the Wanxiang grammar model
//! (a librime-octagram `.gram` file) and the dictionary's word frequencies (`word_weights.bin`,
//! written by tools/gen_data.py). Both are memory-mapped and only read.
use memmap2::Mmap;
use std::fs::File;
use std::path::Path;

const SCALE: f64 = 10000.0;
/// Octagram settings, as in our schemas (collocation_max_length 5, min 2) and its defaults.
const CONTEXT_MAX: usize = 4;
const COLLOCATION_MIN: usize = 2;
const COLLOCATION: f64 = -12.0;
const NON_COLLOCATION: f64 = -12.0;
const WEAK_COLLOCATION: f64 = -24.0;
const REAR: f64 = -18.0;

fn map(path: &Path) -> Result<Mmap, String> {
    let f = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    // SAFETY: the file is opened read-only and the program never writes to it.
    unsafe { Mmap::map(&f) }.map_err(|e| format!("{}: {e}", path.display()))
}

/// The octagram key encoding: ASCII as is, most CJK in two bytes, the rest tagged.
fn encode(text: &str, out: &mut Vec<u8>, lens: &mut Vec<usize>) {
    for ch in text.chars() {
        let start = out.len();
        let mut u = ch as u32;
        if u < 0x80 {
            out.push(if u == 0 { 0xE0 } else { u as u8 });
        } else if (0x4000..0xA000).contains(&u) {
            if u & 0xFF == 0 {
                out.extend([0xE1, ((u >> 8) + 0x40) as u8]);
            } else {
                out.extend([((u >> 8) + 0x40) as u8, (u & 0xFF) as u8]);
            }
        } else {
            let mut bits = 32;
            while bits > 0 && (u & 0xFE00_0000) == 0 {
                bits -= 7;
                u <<= 7;
            }
            let mut n = (bits + 6) / 7;
            out.push(0xE0 | n as u8);
            while n > 0 {
                n -= 1;
                out.push((((u >> 25) & 0x7F) | 0x80) as u8);
                u <<= 7;
            }
        }
        lens.push(out.len() - start);
    }
}

pub struct Gram {
    map: Mmap,
    start: usize,
    units: usize,
}

impl Gram {
    pub fn load(path: &Path) -> Result<Gram, String> {
        let map = map(path)?;
        if map.len() < 48 || !map.starts_with(b"Rime::Grammar/") {
            return Err(format!("{}: not a grammar file", path.display()));
        }
        let units = u32::from_le_bytes(map[36..40].try_into().unwrap()) as usize;
        // An offset from the field's own position.
        let off = i32::from_le_bytes(map[40..44].try_into().unwrap()) as isize;
        let start = (40 + off) as usize;
        if start % 4 != 0 || start + units * 4 > map.len() {
            return Err(format!("{}: damaged grammar file", path.display()));
        }
        Ok(Gram { map, start, units })
    }

    fn unit(&self, i: usize) -> u32 {
        if i >= self.units {
            return 0;
        }
        let at = self.start + 4 * i;
        u32::from_le_bytes(self.map[at..at + 4].try_into().unwrap())
    }

    fn offset(u: u32) -> usize {
        ((u >> 10) << ((u & (1 << 9)) >> 6)) as usize
    }

    fn label(u: u32) -> u32 {
        u & ((1 << 31) | 0xFF)
    }

    /// Node after reading key from the root (darts-clone traverse).
    fn traverse(&self, key: &[u8]) -> Option<usize> {
        let mut node = 0usize;
        let mut unit = self.unit(0);
        for &c in key {
            let id = node ^ Self::offset(unit) ^ c as usize;
            unit = self.unit(id);
            if Self::label(unit) != c as u32 {
                return None;
            }
            node = id;
        }
        Some(node)
    }

    /// (value, bytes) for every prefix of key stored after node (commonPrefixSearch, at most 8).
    fn prefixes(&self, node: usize, key: &[u8], out: &mut Vec<(u32, usize)>) {
        out.clear();
        let mut unit = self.unit(node);
        let mut pos = node ^ Self::offset(unit);
        for (i, &c) in key.iter().enumerate() {
            pos ^= c as usize;
            unit = self.unit(pos);
            if Self::label(unit) != c as u32 {
                return;
            }
            pos ^= Self::offset(unit);
            if (unit >> 8) & 1 == 1 && out.len() < 8 {
                out.push((self.unit(pos) & 0x7FFF_FFFF, i + 1));
            }
        }
    }

    /// Octagram::Query: how well `word` follows `context`, in rime's units (higher is better).
    pub fn query(&self, context: &str, word: &str, rear: bool) -> f64 {
        let mut result = NON_COLLOCATION;
        let ctx: Vec<char> = context.chars().collect();
        let ctx = &ctx[ctx.len().saturating_sub(CONTEXT_MAX)..];
        let wchars: Vec<char> = word.chars().take(CONTEXT_MAX).collect();
        let (mut wq, mut wlens) = (vec![], vec![]);
        encode(&wchars.iter().collect::<String>(), &mut wq, &mut wlens);
        let mut matches = vec![];
        if !ctx.is_empty() {
            let (mut cq, mut clens) = (vec![], vec![]);
            encode(&ctx.iter().collect::<String>(), &mut cq, &mut clens);
            let mut p = 0;
            for (ci, clen) in clens.iter().enumerate() {
                let context_len = ctx.len() - ci;
                if let Some(node) = self.traverse(&cq[p..]) {
                    self.prefixes(node, &wq, &mut matches);
                    for &(value, bytes) in &matches {
                        let (mut s, mut chars) = (0, 0);
                        while s < bytes {
                            s += wlens[chars];
                            chars += 1;
                        }
                        let whole = p == 0 && bytes == wq.len();
                        let penalty = if context_len + chars >= COLLOCATION_MIN || whole { COLLOCATION } else { WEAK_COLLOCATION };
                        result = result.max(value as f64 / SCALE + penalty);
                    }
                }
                p += clen;
            }
        }
        if rear && word.chars().count() <= CONTEXT_MAX {
            if let Some(node) = self.traverse(&wq) {
                self.prefixes(node, b"$", &mut matches);
                if let Some(&(value, _)) = matches.first() {
                    result = result.max(value as f64 / SCALE + REAR);
                }
            }
        }
        result
    }
}

/// Natural log of each dictionary word's share of all word frequency.
/// Layout: "MCWW1\0\0\0", n (u32), floor (f32), n+1 byte offsets (u32), n weights (f32), then
/// the words as UTF-8, sorted bytewise.
pub struct Words {
    map: Mmap,
    n: usize,
    pub floor: f32,
}

impl Words {
    pub fn load(path: &Path) -> Result<Words, String> {
        let map = map(path)?;
        if map.len() < 16 || &map[..8] != b"MCWW1\0\0\0" {
            return Err(format!("{}: not a word table", path.display()));
        }
        let n = u32::from_le_bytes(map[8..12].try_into().unwrap()) as usize;
        let floor = f32::from_le_bytes(map[12..16].try_into().unwrap());
        let words = Words { map, n, floor };
        if words.map.len() < 16 + 8 * n + 4 || words.map.len() != 16 + 8 * n + 4 + words.u32_at(16 + 4 * n) {
            return Err(format!("{}: damaged word table", path.display()));
        }
        Ok(words)
    }

    fn u32_at(&self, at: usize) -> usize {
        u32::from_le_bytes(self.map[at..at + 4].try_into().unwrap()) as usize
    }

    fn word(&self, i: usize) -> &[u8] {
        let base = 16 + 8 * self.n + 4;
        let (a, b) = (self.u32_at(16 + 4 * i), self.u32_at(16 + 4 * (i + 1)));
        &self.map[base + a..base + b]
    }

    /// The word's log weight, if the dictionary has it.
    pub fn get(&self, word: &str) -> Option<f32> {
        let key = word.as_bytes();
        let (mut lo, mut hi) = (0, self.n);
        while lo < hi {
            let mid = (lo + hi) / 2;
            match self.word(mid).cmp(key) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => {
                    let at = 16 + 4 * (self.n + 1) + 4 * mid;
                    return Some(f32::from_le_bytes(self.map[at..at + 4].try_into().unwrap()));
                }
            }
        }
        None
    }
}

/// Best split of a text into dictionary words, scored like rime's sentence maker:
/// returns (sum of word log weights, sum of grammar scores) of the best total.
pub fn segment(gram: &Gram, words: &Words, context: &str, text: &str) -> (f32, f32) {
    const LONGEST: usize = 8;
    const UNKNOWN_CHAR: f32 = -30.0;
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let mut best = vec![(f64::NEG_INFINITY, 0f32, 0f32); n + 1];
    best[0] = (0.0, 0.0, 0.0);
    for i in 0..n {
        if best[i].0 == f64::NEG_INFINITY {
            continue;
        }
        let left: String = context.chars().chain(chars[..i].iter().copied()).collect();
        for j in i + 1..=(i + LONGEST).min(n) {
            let word: String = chars[i..j].iter().collect();
            let lw = match words.get(&word) {
                Some(w) => w,
                None if j - i == 1 => UNKNOWN_CHAR,
                None => continue,
            };
            let g = gram.query(&left, &word, j == n);
            let total = best[i].0 + lw as f64 + g;
            if total > best[j].0 {
                best[j] = (total, best[i].1 + lw, best[i].2 + g as f32);
            }
        }
    }
    (best[n].1, best[n].2)
}
