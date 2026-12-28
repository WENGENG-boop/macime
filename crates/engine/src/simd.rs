//! The loops the character models spend their time in, for processors with AVX2 (all since about
//! 2013) and plainly for others.
use rayon::prelude::*;

/// Numbers quantized together.
const BLOCK: usize = 32;

/// Runs the AVX2 version where the processor has it, else the plain one.
macro_rules! fast {
    ($avx:expr, $plain:expr) => {{
        #[cfg(target_arch = "x86_64")]
        {
            static FAST: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            if *FAST.get_or_init(|| is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma")) {
                // SAFETY: the CPU was checked for both features just above.
                return unsafe { $avx };
            }
        }
        $plain
    }};
}

pub fn dot(a: &[f32], b: &[f32]) -> f32 {
    fast!(avx::dot(a, b), {
        // Sixteen running sums so the compiler can keep them in vector registers.
        let mut acc = [0f32; 16];
        let (ca, cb) = (a.chunks_exact(16), b.chunks_exact(16));
        let tail: f32 = ca.remainder().iter().zip(cb.remainder()).map(|(x, y)| x * y).sum();
        for (x, y) in ca.zip(cb) {
            for i in 0..16 {
                acc[i] += x[i] * y[i];
            }
        }
        acc.iter().sum::<f32>() + tail
    })
}

/// Vectors of `n` numbers as whole numbers times a scale of each. A few of the numbers are far
/// larger than the rest, so the scale fits all but the BIG blocks with the largest: those have a
/// second byte.
pub struct Quant {
    pub n: usize,
    /// The low bytes, with 128 added: the processor's instruction wants them without sign.
    low: Vec<u8>,
    scale: Vec<f32>,
    /// For each vector the blocks that need more, and their high bytes, the same way.
    big: Vec<Vec<High>>,
}

/// Scores of ten characters differ from the exact ones by 0.12, 0.11, 0.09, 0.08 for 1, 2, 4, 6.
const BIG: usize = 2;
/// Which block, and its high bytes.
type High = (usize, [u8; BLOCK]);

impl Quant {
    pub fn new(x: &[f32], n: usize) -> Quant {
        assert!(n % BLOCK == 0 && x.len() % n == 0);
        let mut low = vec![0u8; x.len()];
        let (scale, big) = low.par_chunks_mut(n).zip(x.par_chunks(n)).map(|(low, x)| split(x, low)).unzip();
        Quant { n, low, scale, big }
    }

    pub fn len(&self) -> usize {
        self.scale.len()
    }

    /// Only the j-th vector.
    pub fn only(&self, j: usize) -> Quant {
        Quant { n: self.n, low: self.low[j * self.n..(j + 1) * self.n].to_vec(), scale: vec![self.scale[j]], big: vec![self.big[j].clone()] }
    }
}

/// See Quant: fills `low`, returns the scale and the high bytes.
fn split(x: &[f32], low: &mut [u8]) -> (f32, Vec<High>) {
    let most: Vec<f32> = x.chunks_exact(BLOCK).map(top).collect();
    // The BIG + 1 largest, in order.
    let mut first = [0f32; BIG + 1];
    for &m in &most {
        if let Some(at) = first.iter().position(|f| m > *f) {
            first[at..].rotate_right(1);
            first[at] = m;
        }
    }
    let (max, fits) = (first[0], first[BIG]);
    // Two bytes reach 32639.
    let scale = (fits / 127.0).max(max / 32000.0);
    if scale <= 0.0 || !scale.is_finite() {
        low.fill(128);
        return (0.0, vec![]);
    }
    let mut big = vec![];
    for (b, ((x, low), m)) in x.chunks_exact(BLOCK).zip(low.chunks_exact_mut(BLOCK)).zip(&most).enumerate() {
        if *m <= fits {
            bytes(x, 1.0 / scale, low);
        } else {
            let mut high = [0u8; BLOCK];
            for i in 0..BLOCK {
                // Rounded by cutting off, from a number that is never below zero.
                let v = (x[i] / scale + 32768.5) as i32 - 32640;
                low[i] = v as u8;
                high[i] = ((v >> 8) + 128) as u8;
            }
            big.push((b, high));
        }
    }
    (scale, big)
}

/// The largest without its sign.
fn top(x: &[f32]) -> f32 {
    fast!(avx::top(x), x.iter().fold(0f32, |m, v| m.max(v.abs())))
}

/// x * k as whole numbers, plus 128.
fn bytes(x: &[f32], k: f32, q: &mut [u8]) {
    assert!(x.len() == BLOCK && q.len() == BLOCK);
    fast!(avx::bytes(x, k, q), {
        for (q, v) in q.iter_mut().zip(x) {
            *q = ((v * k).round() as i32 + 128) as u8;
        }
    })
}

/// A matrix in signed bytes (none of them -128), with a scale for each row.
pub struct Mat {
    pub cols: usize,
    pub rows: usize,
    w: Vec<i8>,
    scale: Vec<f32>,
    /// 128 times the sum of each row, and of each block: what adding 128 to the other side adds.
    off: Vec<i32>,
    block_off: Vec<i32>,
}

impl Mat {
    /// `row(r)` gives the numbers of a row.
    pub fn new(cols: usize, rows: usize, row: impl Fn(usize) -> Vec<f32> + Sync) -> Mat {
        assert!(cols % BLOCK == 0);
        let mut w = vec![0i8; cols * rows];
        let scale = w
            .par_chunks_mut(cols)
            .enumerate()
            .map(|(r, w)| {
                let x = row(r);
                assert!(x.len() == cols);
                let s = top(&x) / 127.0;
                let k = if s > 0.0 { 1.0 / s } else { 0.0 };
                for (w, v) in w.iter_mut().zip(x) {
                    // Rounded by cutting off, from a number that is never below zero.
                    *w = ((v * k + 128.5) as i32 - 128) as i8;
                }
                s
            })
            .collect();
        let block_off: Vec<i32> = w.par_chunks_exact(BLOCK).map(|b| 128 * b.iter().map(|v| *v as i32).sum::<i32>()).collect();
        let off = block_off.chunks_exact(cols / BLOCK).map(|b| b.iter().sum()).collect();
        Mat { cols, rows, w, scale, off, block_off }
    }

    pub fn row(&self, r: usize) -> impl Iterator<Item = f32> + '_ {
        let s = self.scale[r];
        self.w[r * self.cols..(r + 1) * self.cols].iter().map(move |v| *v as f32 * s)
    }

    /// Row `r` times the j-th vector.
    pub fn dot(&self, r: usize, x: &Quant, j: usize) -> f32 {
        self.dots(r, x, [j; 4])[0]
    }

    /// Row `r` times four vectors.
    fn dots(&self, r: usize, x: &Quant, j: [usize; 4]) -> [f32; 4] {
        let n = self.cols;
        assert!(x.n == n);
        let w = &self.w[r * n..(r + 1) * n];
        let off = &self.block_off[r * n / BLOCK..(r + 1) * n / BLOCK];
        let (low, high) = sums(w, j.map(|j| &x.low[j * n..(j + 1) * n]), j.map(|j| &x.big[j][..]));
        std::array::from_fn(|i| {
            let high = high[i] - x.big[j[i]].iter().map(|b| off[b.0]).sum::<i32>();
            // Together they may be too much for 32 bits.
            ((low[i] - self.off[r]) as f32 + 256.0 * high as f32) * self.scale[r] * x.scale[j[i]]
        })
    }

    /// All vectors times this, one after the other. Runs on the pool it is called in.
    pub fn times(&self, x: &Quant) -> Vec<f32> {
        let t = x.len();
        // Row after row of the weights, each for all vectors: the weights are read once.
        let mut by_row = vec![0f32; self.rows * t];
        let at_once = (self.rows / 32).clamp(8, 128);
        by_row.par_chunks_mut(t * at_once).enumerate().for_each(|(c, out)| {
            for (i, out) in out.chunks_exact_mut(t).enumerate() {
                for (j, out) in out.chunks_mut(4).enumerate() {
                    let d = self.dots(c * at_once + i, x, std::array::from_fn(|k| (4 * j + k).min(t - 1)));
                    out.copy_from_slice(&d[..out.len()]);
                }
            }
        });
        if t == 1 {
            return by_row;
        }
        let mut out = vec![0f32; self.rows * t];
        out.par_chunks_mut(self.rows).enumerate().for_each(|(j, out)| {
            for (o, row) in out.iter_mut().zip(by_row.chunks_exact(t)) {
                *o = row[j];
            }
        });
        out
    }
}

/// The products of a row with the low and with the high bytes of four vectors, 128 still added.
fn sums(w: &[i8], x: [&[u8]; 4], big: [&[High]; 4]) -> ([i32; 4], [i32; 4]) {
    assert!(w.len() % BLOCK == 0 && x.iter().all(|x| x.len() == w.len()) && big.iter().all(|b| b.iter().all(|b| b.0 < w.len() / BLOCK)));
    #[cfg(target_arch = "x86_64")]
    if vnni() {
        // SAFETY: the CPU was checked, all lengths are the same and the blocks are within them.
        return unsafe { avx::sums_vnni(w, x, big) };
    }
    fast!(avx::sums(w, x, big), sums_plain(w, x, big))
}

fn sums_plain(w: &[i8], x: [&[u8]; 4], big: [&[High]; 4]) -> ([i32; 4], [i32; 4]) {
    let sum = |w: &[i8], x: &[u8]| w.iter().zip(x).map(|(a, b)| *a as i32 * *b as i32).sum::<i32>();
    (x.map(|x| sum(w, x)), big.map(|b| b.iter().map(|(at, x)| sum(&w[at * BLOCK..(at + 1) * BLOCK], x)).sum()))
}
#[cfg(target_arch = "x86_64")]
fn vnni() -> bool {
    static VNNI: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *VNNI.get_or_init(|| is_x86_feature_detected!("avx2") && is_x86_feature_detected!("avxvnni"))
}
/// a += k * v
pub fn add_scaled(a: &mut [f32], k: f32, v: &[f32]) {
    fast!(avx::add_scaled(a, k, v), {
        for (a, v) in a.iter_mut().zip(v) {
            *a += k * v;
        }
    })
}

/// out = x * w / root mean square of x
pub fn scale_rms(x: &[f32], w: &[f32], eps: f32, out: &mut [f32]) {
    let k = 1.0 / (dot(x, x) / x.len() as f32 + eps).sqrt();
    for ((o, x), w) in out.iter_mut().zip(x).zip(w) {
        *o = x * k * w;
    }
}

/// g = g * sigmoid(g) * u
pub fn silu_mul(g: &mut [f32], u: &[f32]) {
    assert!(g.len() == u.len());
    fast!(avx::silu_mul(g, u), {
        for (g, u) in g.iter_mut().zip(u) {
            *g = *g / (1.0 + (-*g).exp()) * u;
        }
    })
}

/// ln of the sum of e^x
pub fn sum_exp(x: &[f32]) -> f32 {
    let max = max(x);
    max + fast_sum(x, max).ln()
}

pub fn softmax(x: &mut [f32]) {
    let max = max(x);
    let mut sum = 0.0;
    for v in x.iter_mut() {
        *v = (*v - max).exp();
        sum += *v;
    }
    for v in x.iter_mut() {
        *v /= sum;
    }
}

fn max(x: &[f32]) -> f32 {
    fast!(avx::max(x), x.iter().copied().fold(f32::NEG_INFINITY, f32::max))
}

fn fast_sum(x: &[f32], max: f32) -> f32 {
    fast!(avx::sum_exp(x, max), x.iter().map(|v| (v - max).exp()).sum())
}

#[cfg(target_arch = "x86_64")]
mod avx {
    use super::{High, BLOCK};
    use std::arch::x86_64::*;

    #[target_feature(enable = "avx2,fma")]
    unsafe fn total(v: __m256) -> f32 {
        let mut lanes = [0f32; 8];
        _mm256_storeu_ps(lanes.as_mut_ptr(), v);
        lanes.iter().sum()
    }

    /// e^x to about 1e-7 of its value: 2^n times a polynomial (Cephes).
    #[target_feature(enable = "avx2,fma")]
    unsafe fn exp(x: __m256) -> __m256 {
        let x = _mm256_max_ps(_mm256_min_ps(x, _mm256_set1_ps(88.0)), _mm256_set1_ps(-87.3));
        let n = _mm256_round_ps::<{ _MM_FROUND_TO_NEAREST_INT | _MM_FROUND_NO_EXC }>(_mm256_mul_ps(x, _mm256_set1_ps(std::f32::consts::LOG2_E)));
        let r = _mm256_fnmadd_ps(n, _mm256_set1_ps(0.693_359_4), x);
        let r = _mm256_fnmadd_ps(n, _mm256_set1_ps(-2.121_944_4e-4), r);
        let mut p = _mm256_set1_ps(1.987_569_1e-4);
        for c in [1.398_199_9e-3, 8.333_452e-3, 4.166_579_6e-2, 1.666_666_5e-1, 5.0e-1, 1.0, 1.0] {
            p = _mm256_fmadd_ps(p, r, _mm256_set1_ps(c));
        }
        let e = _mm256_slli_epi32::<23>(_mm256_add_epi32(_mm256_cvtps_epi32(n), _mm256_set1_epi32(127)));
        _mm256_mul_ps(p, _mm256_castsi256_ps(e))
    }

    #[target_feature(enable = "avx2,fma")]
    pub unsafe fn dot(a: &[f32], b: &[f32]) -> f32 {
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
        let mut sum = total(_mm256_add_ps(_mm256_add_ps(acc[0], acc[1]), _mm256_add_ps(acc[2], acc[3])));
        while i < n {
            sum += a[i] * b[i];
            i += 1;
        }
        sum
    }

    #[target_feature(enable = "avx2,fma")]
    pub unsafe fn top(x: &[f32]) -> f32 {
        let sign = _mm256_set1_ps(-0.0);
        let mut m = _mm256_setzero_ps();
        let c = x.chunks_exact(8);
        let rest = c.remainder().iter().fold(0f32, |m, v| m.max(v.abs()));
        for v in c {
            m = _mm256_max_ps(m, _mm256_andnot_ps(sign, _mm256_loadu_ps(v.as_ptr())));
        }
        let mut lanes = [0f32; 8];
        _mm256_storeu_ps(lanes.as_mut_ptr(), m);
        lanes.iter().copied().fold(rest, f32::max)
    }

    #[target_feature(enable = "avx2,fma")]
    pub unsafe fn bytes(x: &[f32], k: f32, q: &mut [u8]) {
        // Packing works within each half of a register: this puts the parts back in order.
        let order = _mm256_setr_epi32(0, 4, 1, 5, 2, 6, 3, 7);
        let k = _mm256_set1_ps(k);
        let i: [__m256i; 4] = std::array::from_fn(|i| _mm256_cvtps_epi32(_mm256_mul_ps(_mm256_loadu_ps(x.as_ptr().add(8 * i)), k)));
        let b = _mm256_packs_epi16(_mm256_packs_epi32(i[0], i[1]), _mm256_packs_epi32(i[2], i[3]));
        let b = _mm256_xor_si256(_mm256_permutevar8x32_epi32(b, order), _mm256_set1_epi8(-128));
        _mm256_storeu_si256(q.as_mut_ptr() as *mut __m256i, b);
    }

    /// The sum of each register.
    #[target_feature(enable = "avx2")]
    unsafe fn totals(a: [__m256i; 4]) -> [i32; 4] {
        let s = _mm256_hadd_epi32(_mm256_hadd_epi32(a[0], a[1]), _mm256_hadd_epi32(a[2], a[3]));
        let s = _mm_add_epi32(_mm256_castsi256_si128(s), _mm256_extracti128_si256::<1>(s));
        let mut out = [0i32; 4];
        _mm_storeu_si128(out.as_mut_ptr() as *mut __m128i, s);
        out
    }

    /// acc + the products of 32 bytes without sign and 32 with, four by four.
    #[target_feature(enable = "avx2")]
    unsafe fn add(acc: __m256i, v: __m256i, w: __m256i) -> __m256i {
        let (ones, low) = (_mm256_set1_epi16(1), _mm256_set1_epi8(127));
        // Two products of a whole byte may be too much for 16 bits: the top bit goes apart.
        let a = _mm256_maddubs_epi16(_mm256_and_si256(v, low), w);
        let c = _mm256_maddubs_epi16(_mm256_andnot_si256(low, v), w);
        _mm256_add_epi32(acc, _mm256_add_epi32(_mm256_madd_epi16(a, ones), _mm256_madd_epi16(c, ones)))
    }

    #[target_feature(enable = "avx2,avxvnni")]
    unsafe fn add_vnni(acc: __m256i, v: __m256i, w: __m256i) -> __m256i {
        _mm256_dpbusd_avx_epi32(acc, v, w)
    }

    macro_rules! sums {
        ($name:ident, $features:literal, $add:ident) => {
            #[target_feature(enable = $features)]
            pub unsafe fn $name(w: &[i8], x: [&[u8]; 4], big: [&[High]; 4]) -> ([i32; 4], [i32; 4]) {
                let load = |p: *const u8| _mm256_loadu_si256(p as *const __m256i);
                let (mut low, mut high) = ([_mm256_setzero_si256(); 4], [_mm256_setzero_si256(); 4]);
                let w = w.as_ptr() as *const u8;
                for b in (0..x[0].len()).step_by(BLOCK) {
                    let w = load(w.add(b));
                    for i in 0..4 {
                        low[i] = $add(low[i], load(x[i].as_ptr().add(b)), w);
                    }
                }
                for i in 0..4 {
                    for (b, x) in big[i] {
                        high[i] = $add(high[i], load(x.as_ptr()), load(w.add(b * BLOCK)));
                    }
                }
                (totals(low), totals(high))
            }
        };
    }
    sums!(sums, "avx2", add);
    sums!(sums_vnni, "avx2,avxvnni", add_vnni);
    #[target_feature(enable = "avx2,fma")]
    pub unsafe fn add_scaled(a: &mut [f32], k: f32, v: &[f32]) {
        for (a, v) in a.iter_mut().zip(v) {
            *a = v.mul_add(k, *a);
        }
    }

    #[target_feature(enable = "avx2,fma")]
    pub unsafe fn silu_mul(g: &mut [f32], u: &[f32]) {
        let one = _mm256_set1_ps(1.0);
        let whole = g.len() / 8 * 8;
        for i in (0..whole).step_by(8) {
            let p = g.as_mut_ptr().add(i);
            let v = _mm256_loadu_ps(p);
            let d = _mm256_add_ps(one, exp(_mm256_sub_ps(_mm256_setzero_ps(), v)));
            _mm256_storeu_ps(p, _mm256_mul_ps(_mm256_div_ps(v, d), _mm256_loadu_ps(u.as_ptr().add(i))));
        }
        for i in whole..g.len() {
            g[i] = g[i] / (1.0 + (-g[i]).exp()) * u[i];
        }
    }

    #[target_feature(enable = "avx2,fma")]
    pub unsafe fn max(x: &[f32]) -> f32 {
        let mut top = _mm256_set1_ps(f32::NEG_INFINITY);
        let c = x.chunks_exact(8);
        let rest = c.remainder().iter().copied().fold(f32::NEG_INFINITY, f32::max);
        for v in c {
            top = _mm256_max_ps(top, _mm256_loadu_ps(v.as_ptr()));
        }
        let mut lanes = [0f32; 8];
        _mm256_storeu_ps(lanes.as_mut_ptr(), top);
        lanes.iter().copied().fold(rest, f32::max)
    }

    #[target_feature(enable = "avx2,fma")]
    pub unsafe fn sum_exp(x: &[f32], max: f32) -> f32 {
        let m = _mm256_set1_ps(max);
        let mut acc = _mm256_setzero_ps();
        let c = x.chunks_exact(8);
        let rest: f32 = c.remainder().iter().map(|v| (v - max).exp()).sum();
        for v in c {
            acc = _mm256_add_ps(acc, exp(_mm256_sub_ps(_mm256_loadu_ps(v.as_ptr()), m)));
        }
        total(acc) + rest
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wave(n: usize, step: f32, size: f32) -> Vec<f32> {
        (0..n).map(|i| (i as f32 * step).sin() * size).collect()
    }

    #[test]
    fn quantized_product() {
        // Six vectors, each with two numbers far larger than the rest.
        let mut x = wave(6 * 320, 0.7, 1.0);
        for j in 0..6 {
            x[j * 320 + 50 + j] = 60.0;
            x[j * 320 + 300] = -35.0;
        }
        let w = wave(5 * 320, 0.31, 0.2);
        let m = Mat::new(320, 5, |r| w[r * 320..(r + 1) * 320].to_vec());
        let q = Quant::new(&x, 320);
        let out = m.times(&q);
        for j in 0..6 {
            for r in 0..5 {
                let exact = dot(&x[j * 320..(j + 1) * 320], &w[r * 320..(r + 1) * 320]);
                assert!((out[j * 5 + r] - exact).abs() < 0.1, "{} {exact}", out[j * 5 + r]);
                assert_eq!(out[j * 5 + r], m.dot(r, &q, j));
                assert_eq!(out[j * 5 + r], m.dot(r, &q.only(j), 0));
            }
        }
    }

    #[test]
    fn whole_products() {
        // The largest bytes there are, where sums could run over.
        let w: Vec<i8> = (0..1792).map(|i| if i % 3 == 0 { -127 } else { 127 }).collect();
        let x: Vec<u8> = (0..1792).map(|i| if i % 5 == 0 { 0 } else { 255 }).collect();
        let big = [(0, [255; BLOCK]), (55, [3; BLOCK])];
        let plain = sums_plain(&w, [&x; 4], [&big; 4]);
        assert_eq!(sums(&w, [&x; 4], [&big; 4]), plain);
        #[cfg(target_arch = "x86_64")]
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            // SAFETY: just checked.
            assert_eq!(unsafe { avx::sums(&w, [&x; 4], [&big; 4]) }, plain);
        }
    }
    #[test]
    fn like_the_plain_ones() {
        let (x, u) = (wave(83, 0.9, 12.0), wave(83, 0.4, 2.0));
        let mut g = x.clone();
        silu_mul(&mut g, &u);
        for i in 0..83 {
            let plain = x[i] / (1.0 + (-x[i]).exp()) * u[i];
            assert!((g[i] - plain).abs() < 1e-5 * (1.0 + plain.abs()));
        }
        let plain = x.iter().map(|v| v.exp()).sum::<f32>().ln();
        assert!((sum_exp(&x) - plain).abs() < 1e-5);
        let mut p = x.clone();
        softmax(&mut p);
        assert!((p.iter().sum::<f32>() - 1.0).abs() < 1e-5);
    }
}
