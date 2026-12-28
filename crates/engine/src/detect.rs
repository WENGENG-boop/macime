//! Decides whether a run of letters is quanpin (full pinyin) or shuangpin (double pinyin).
//!
//! Both schemes encode the same stream of syllables, so one syllable bigram model gives
//! P(letters | scheme) for each of them: the probability that an encoded syllable stream
//! starts with exactly these letters. The two numbers are directly comparable.
use std::collections::HashMap;
use std::path::Path;

/// Probability that a quanpin user types only the initial of a syllable ("nh" for 你好).
pub const ABBREV: f64 = 0.1;

#[derive(Default)]
struct Codes {
    /// code -> (syllable, weight)
    full: HashMap<Vec<u8>, Vec<(usize, f64)>>,
    /// proper prefix of a code -> (syllable, weight)
    prefix: HashMap<Vec<u8>, Vec<(usize, f64)>>,
    longest: usize,
}

/// Result of reading letters under one scheme.
pub struct Forward {
    /// P(a syllable stream starts with these letters).
    pub total: f64,
    /// complete[i]: P(the first i letters are exactly some whole syllables).
    pub complete: Vec<f64>,
}

pub struct Detector {
    start: Vec<f64>,
    end: Vec<f64>,
    pair: HashMap<(u16, u16), f64>,
    codes: HashMap<String, Codes>,
}

impl Detector {
    pub fn load(path: &Path) -> Result<Detector, String> {
        Detector::load_with(path, ABBREV)
    }

    pub fn load_with(path: &Path, abbrev: f64) -> Result<Detector, String> {
        let raw = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut d = Detector { start: vec![], end: vec![], pair: HashMap::new(), codes: HashMap::new() };
        let mut lines = raw.lines();
        if lines.next() != Some("macime-syllable-model 1") {
            return Err("bad syllable model".into());
        }
        let mut scheme = String::new();
        let num = |s: &str| s.parse::<f64>().map_err(|e| e.to_string());
        let int = |s: &str| s.parse::<usize>().map_err(|e| e.to_string());
        for l in lines {
            let f: Vec<&str> = l.split('\t').collect();
            match f[0] {
                "S" => {
                    d.start.push(num(f[2])?);
                    d.end.push(num(f[3])?);
                }
                "B" => {
                    d.pair.insert((int(f[1])? as u16, int(f[2])? as u16), num(f[3])?);
                }
                "C" => scheme = f[1].to_string(),
                "K" => {
                    let (syl, code, w) = (int(f[1])?, f[2].as_bytes(), if f[3] == "1" { abbrev } else { 1.0 });
                    let c = d.codes.entry(scheme.clone()).or_default();
                    c.longest = c.longest.max(code.len());
                    c.full.entry(code.to_vec()).or_default().push((syl, w));
                    for n in 1..code.len() {
                        let v = c.prefix.entry(code[..n].to_vec()).or_default();
                        // Alternative spellings of one syllable must not count a prefix twice.
                        if v.last().map(|x| x.0) != Some(syl) {
                            v.push((syl, w));
                        }
                    }
                }
                _ => return Err(format!("bad line: {l}")),
            }
        }
        Ok(d)
    }

    fn next(&self, from: &[(usize, f64)], bos: bool, to: usize) -> f64 {
        if bos {
            return self.start[to];
        }
        from.iter()
            .map(|&(s, p)| {
                p * (self.pair.get(&(s as u16, to as u16)).copied().unwrap_or(0.0) + self.end[s] * self.start[to])
            })
            .sum()
    }

    /// An apostrophe is a forced syllable boundary.
    pub fn forward(&self, scheme: &str, input: &str) -> Forward {
        let c = &self.codes[scheme];
        let mut letters = Vec::new();
        let mut cut = vec![false];
        for b in input.bytes() {
            if b == b'\'' {
                *cut.last_mut().unwrap() = true;
            } else {
                letters.push(b);
                cut.push(false);
            }
        }
        let n = letters.len();
        let mut states: Vec<HashMap<usize, f64>> = vec![HashMap::new(); n + 1];
        let mut total = 0.0;
        for i in 0..n {
            let from: Vec<(usize, f64)> = states[i].iter().map(|(&s, &p)| (s, p)).collect();
            if i > 0 && from.is_empty() {
                continue;
            }
            for j in i + 1..=n.min(i + c.longest) {
                if cut[i + 1..j].iter().any(|&x| x) {
                    break;
                }
                if let Some(v) = c.full.get(&letters[i..j]) {
                    for &(s, w) in v {
                        *states[j].entry(s).or_default() += w * self.next(&from, i == 0, s);
                    }
                }
                if j == n && !cut[n] {
                    if let Some(v) = c.prefix.get(&letters[i..j]) {
                        total += v.iter().map(|&(s, w)| w * self.next(&from, i == 0, s)).sum::<f64>();
                    }
                }
            }
        }
        total += states[n].values().sum::<f64>();
        // Floor: random letters. Keeps typos from producing an infinitely confident answer.
        let floor = 1e-3 * (1.0f64 / 40.0).powi(n as i32);
        Forward { total: total + floor, complete: states.iter().map(|s| s.values().sum()).collect() }
    }

    /// Log odds for quanpin over shuangpin. Positive means quanpin.
    pub fn log_odds(&self, quanpin: &str, shuangpin: &str, input: &str) -> f64 {
        self.forward(quanpin, input).total.ln() - self.forward(shuangpin, input).total.ln()
    }
}
