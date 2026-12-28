//! Whole sentences built from dictionary words, searched with the grammar model and word
//! frequencies. Rime makes at most a handful of sentences and often misses the one meant (with
//! initials it has it 39% of the time); words looked up for every stretch of the letters and
//! joined by this search have it far more often, and the engine then lets every model choose.
use crate::gram::{Gram, Words};

/// Sentences kept at each letter position while searching.
pub const BEAM: usize = 24;
/// Sentences handed on to be chosen from: 32 rather than 16 finds the one meant more often
/// (with initials 57.2% -> 59.5% of decoded rows, odd half) and is chosen a little more.
pub const KEEP: usize = 32;
/// How the search scores a word: dict * ln weight + gram * grammar + per_word (negative, so
/// fewer, longer words are preferred).
#[derive(Clone, Copy, Debug)]
pub struct Search {
    pub dict: f64,
    pub gram: f64,
    pub per_word: f64,
}

pub const SEARCH: Search = Search { dict: 1.0, gram: 1.0, per_word: -4.0 };

/// Best sentences for `letters`, given the text before them. `words_for(i, j)` lists the
/// dictionary's words that spell letters[i..j] exactly.
#[allow(clippy::too_many_arguments)]
pub fn sentences(
    gram: &Gram,
    words: &Words,
    context: &str,
    letters: &str,
    mut words_for: impl FnMut(usize, usize) -> Vec<String>,
    longest: usize,
    beam: usize,
    keep: usize,
    sw: Search,
) -> Vec<(f64, String)> {
    let n = letters.len();
    let mut beams: Vec<Vec<(f64, String)>> = vec![vec![]; n + 1];
    beams[0].push((0.0, String::new()));
    for i in 0..n {
        let mut here = std::mem::take(&mut beams[i]);
        if here.is_empty() {
            continue;
        }
        best_unique(&mut here, beam);
        let spans: Vec<(usize, Vec<String>)> = (i + 1..=(i + longest).min(n)).map(|j| (j, words_for(i, j))).collect();
        for (s, text) in &here {
            let left = format!("{context}{text}");
            for (j, ws) in &spans {
                for w in ws {
                    let lw = words.get(w).unwrap_or(words.floor) as f64;
                    let score = s + sw.dict * lw + sw.gram * gram.query(&left, w, *j == n) + sw.per_word;
                    beams[*j].push((score, format!("{text}{w}")));
                }
            }
        }
    }
    let mut end = std::mem::take(&mut beams[n]);
    best_unique(&mut end, keep);
    end
}

/// Sort best first and keep the best score of each text, at most `k` of them.
fn best_unique(v: &mut Vec<(f64, String)>, k: usize) {
    v.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut seen = std::collections::HashSet::new();
    v.retain(|(_, t)| seen.insert(t.clone()));
    v.truncate(k);
}

/// How much each signal counts when choosing among rime's sentences and the decoder's.
#[derive(Clone, Copy, Debug)]
pub struct Weights {
    /// Character model log probability.
    pub lm: f32,
    /// Grammar model, summed over the best split into words.
    pub gram: f32,
    /// Word frequencies over the same split.
    pub dict: f32,
    /// Times ln(1 + position) in rime's list.
    pub rime_rank: f32,
    /// For a sentence rime did not offer.
    pub not_rime: f32,
    /// Times ln(1 + position) among the decoder's sentences.
    pub dec_rank: f32,
    /// For a sentence the decoder did not find.
    pub not_dec: f32,
    /// For the one the character model likes best: its scores are trusted more as a choice than
    /// as a margin.
    pub lm_top: f32,
    /// Character model log probability per character.
    pub lm_char: f32,
    /// Word frequencies per character.
    pub dict_char: f32,
}

impl Weights {
    pub const NONE: Weights = Weights {
        lm: 0.0,
        gram: 0.0,
        dict: 0.0,
        rime_rank: 0.0,
        not_rime: 0.0,
        dec_rank: 0.0,
        not_dec: 0.0,
        lm_top: 0.0,
        lm_char: 0.0,
        dict_char: 0.0,
    };

    /// `chars`: the candidate's length; `lm_best`: the best character model score among those compared.
    pub fn key(&self, f: &Features, chars: usize, lm_best: f32) -> f32 {
        let r = f.rime.map_or(self.not_rime, |i| self.rime_rank * (1.0 + i as f32).ln());
        let d = f.dec.map_or(self.not_dec, |i| self.dec_rank * (1.0 + i as f32).ln());
        let n = chars.max(1) as f32;
        let top = if f.lm >= lm_best { self.lm_top } else { 0.0 };
        self.lm * f.lm + self.gram * f.gram + self.dict * f.dict - r - d + top + self.lm_char * f.lm / n + self.dict_char * f.dict / n
    }
}

#[derive(Clone, Debug)]
pub struct Features {
    pub lm: f32,
    pub gram: f32,
    pub dict: f32,
    pub rime: Option<usize>,
    pub dec: Option<usize>,
}
