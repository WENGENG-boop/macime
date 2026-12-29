//! Sentences the character model makes by itself, without a dictionary: a beam search over the
//! letters in which every character that can be read so fits. It finds names and phrases that no
//! dictionary has, where the decoder (decode.rs) can only join words. PinyinGPT searches like this
//! (Tan et al., ACL 2022), but on letters that were cut into syllables for it.
use crate::llama::{Llama, Memo, State};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Characters by reading, and by the letters that a reading may be cut down to.
pub struct Chars {
    full: HashMap<String, Vec<char>>,
    initial: HashMap<String, Vec<char>>,
}

impl Chars {
    /// From a rime dictionary of single characters: "字<TAB>zi<TAB>weight".
    pub fn load(dict: &Path) -> Result<Chars, String> {
        let raw = std::fs::read_to_string(dict).map_err(|e| format!("{}: {e}", dict.display()))?;
        let (mut full, mut initial) = (HashMap::<String, Vec<char>>::new(), HashMap::<String, Vec<char>>::new());
        let put = |m: &mut HashMap<String, Vec<char>>, k: &str, c: char| {
            let v = m.entry(k.to_string()).or_default();
            if !v.contains(&c) {
                v.push(c);
            }
        };
        for l in raw.lines().filter(|l| !l.starts_with('#')) {
            let f: Vec<&str> = l.split('\t').collect();
            let [c, reading, ..] = f[..] else { continue };
            let mut c = c.chars();
            let (Some(c), None) = (c.next(), c.next()) else { continue };
            put(&mut full, reading, c);
            // 略 is spelled lve or lue.
            if let Some(r) = reading.strip_suffix("ve") {
                put(&mut full, &format!("{r}ue"), c);
            }
            put(&mut initial, &reading[..1], c);
            if ["zh", "ch", "sh"].iter().any(|i| reading.starts_with(i)) {
                put(&mut initial, &reading[..2], c);
            }
        }
        // Readings in the dictionaries (现代汉语词典) that the table lacks: 那 nèi as in 那个 nèige,
        // 颤 zhàn as in 颤栗, 拚 pàn as in 拚命. Machines that write pinyin give 那 as nei too.
        for (c, reading) in [('那', "nei"), ('颤', "zhan"), ('拚', "pan")] {
            put(&mut full, reading, c);
        }
        Ok(Chars { full, initial })
    }

    /// The characters a stretch of letters can stand for: spelled out, and as a bare initial.
    fn read(&self, s: &str) -> [&[char]; 2] {
        [&self.full, &self.initial].map(|m| m.get(s).map_or(&[][..], |v| v))
    }
}

/// The best `keep` texts for `tokens` after `state`. One token: letters as typed, cut in every
/// possible way, where each bare initial costs `cut`. Several: the syllables are given.
/// `took` gets the milliseconds for each letter: what is found up to one does not depend on those
/// after it, so an input method would do this much when the letter is typed.
#[allow(clippy::too_many_arguments)]
pub fn search(lm: &Llama, chars: &Chars, state: &State, tokens: &[&str], beam: usize, cut: f32, keep: usize, took: &mut Vec<f64>) -> Vec<String> {
    let letters = tokens.concat();
    let given = tokens.len() > 1;
    let mut ends = HashMap::new();
    let mut at = 0;
    for t in tokens {
        ends.insert(at, at + t.len());
        at += t.len();
    }
    let mut memo = lm.memo(state);
    let mut beams: Vec<Vec<(f32, String)>> = vec![vec![]; letters.len() + 1];
    beams[0].push((0.0, String::new()));
    for i in 0..letters.len() {
        let clock = std::time::Instant::now();
        let mut here = std::mem::take(&mut beams[i]);
        best(&mut here, beam);
        if here.is_empty() {
            continue;
        }
        // Read all of these together; the character at the end only makes the model read what is before it.
        let ahead: Vec<String> = here.iter().map(|(_, t)| format!("{t}的")).collect();
        lm.score_memo(&mut memo, &ahead.iter().map(String::as_str).collect::<Vec<_>>());
        for j in i + 1..=(i + 6).min(letters.len()) {
            if given && ends.get(&i) != Some(&j) {
                continue;
            }
            let [full, initial] = chars.read(&letters[i..j]);
            for (list, cost) in [(full, 0.0), (initial, cut)] {
                // A given "a" is 啊, spelled out; only what has no such reading is an initial.
                if list.is_empty() || (given && cost > 0.0 && !full.is_empty()) {
                    continue;
                }
                let cost = if given { 0.0 } else { cost };
                for (s, t) in &here {
                    let mut next: Vec<(f32, char)> = lm.next_memo(&memo, t, list).into_iter().zip(list.iter().copied()).collect();
                    next.sort_by(|a, b| b.0.total_cmp(&a.0));
                    beams[j].extend(next.into_iter().take(beam).map(|(p, c)| (s + p - cost, format!("{t}{c}"))));
                }
            }
        }
        took.push(clock.elapsed().as_secs_f64() * 1e3);
    }
    let mut end = beams.pop().unwrap();
    best(&mut end, keep);
    end.into_iter().map(|x| x.1).collect()
}

/// The longest syllable: zhuang.
const LONGEST: usize = 6;

/// A search that goes on from where it was when another letter is typed: what is found up to a
/// letter does not depend on those after it.
pub struct Search {
    /// Only whole syllables, no bare initials.
    pub spelled: bool,
    letters: String,
    /// Best first, for the first 0, 1, 2 ... letters.
    beams: Vec<Vec<(f32, String)>>,
}

impl Search {
    pub fn new(spelled: bool) -> Search {
        Search { spelled, letters: String::new(), beams: vec![] }
    }

    pub fn clear(&mut self) {
        self.letters.clear();
        self.beams.clear();
    }

    /// The best texts for `letters`, each with its score. `memo` is of the text before, the same
    /// for as long as this is not cleared. See `search` for `cut`.
    #[allow(clippy::too_many_arguments)]
    pub fn run(&mut self, lm: &Llama, chars: &Chars, memo: &mut Memo, letters: &str, width: usize, cut: f32) -> &[(f32, String)] {
        let same = self.letters.bytes().zip(letters.bytes()).take_while(|(a, b)| a == b).count();
        self.beams.truncate(same + 1);
        if self.beams.is_empty() {
            self.beams.push(vec![(0.0, String::new())]);
        }
        self.letters = letters.to_string();
        for j in self.beams.len()..=letters.len() {
            let mut from = vec![];
            for i in j.saturating_sub(LONGEST)..j {
                let [full, initial] = chars.read(&letters[i..j]);
                for (list, cost) in [(full, 0.0), (initial, cut)] {
                    if !list.is_empty() && !self.beams[i].is_empty() && !(self.spelled && cost > 0.0) {
                        from.push((i, list, cost));
                    }
                }
            }
            // Read together what these go on from; the character at the end only makes the model
            // read what is before it.
            let ahead: Vec<String> = from.iter().flat_map(|(i, ..)| &self.beams[*i]).map(|(_, t)| format!("{t}的")).collect();
            lm.score_memo(memo, &ahead.iter().map(String::as_str).collect::<Vec<_>>());
            let mut here = vec![];
            for (i, list, cost) in from {
                for (s, t) in &self.beams[i] {
                    let mut next: Vec<(f32, char)> = lm.next_memo(memo, t, list).into_iter().zip(list.iter().copied()).collect();
                    if next.len() > width {
                        next.select_nth_unstable_by(width, |a, b| b.0.total_cmp(&a.0));
                        next.truncate(width);
                    }
                    here.extend(next.into_iter().map(|(p, c)| (s + p - cost, format!("{t}{c}"))));
                }
            }
            best(&mut here, width);
            self.beams.push(here);
        }
        &self.beams[letters.len()]
    }
}

fn best(v: &mut Vec<(f32, String)>, k: usize) {
    v.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut seen = HashSet::new();
    v.retain(|(_, t)| seen.insert(t.clone()));
    v.truncate(k);
}
