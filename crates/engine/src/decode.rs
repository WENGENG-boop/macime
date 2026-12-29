//! Whole sentences built from dictionary words, searched with the grammar model and word
//! frequencies. Rime makes at most a handful of sentences and often misses the one meant (with
//! initials it has it 39% of the time); words looked up for every stretch of the letters and
//! joined by this search have it far more often, and the engine then lets every model choose.
use crate::gram::{Gram, Words};

/// Sentences kept at each letter position while searching.
pub const BEAM: usize = 40;
/// Sentences handed on to be chosen from; see `span_keep` in the engine for what more of them gives.
pub const KEEP: usize = 64;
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

/// How much each signal counts beside the character model's log probability when choosing among
/// candidates that read the same letters.
#[derive(Clone, Copy, Debug)]
pub struct Weights {
    /// Grammar model, summed over the best split into words.
    pub gram: f32,
    /// Word frequencies over the same split.
    pub dict: f32,
    /// Times ln(1 + position) in rime's list.
    pub rime_rank: f32,
    /// For one that rime did not offer.
    pub not_rime: f32,
    /// And more for one that only the model's own search found (beam.rs), not the decoder.
    pub model_only: f32,
    /// Times the model's log probability that the text ends after it (Features::end).
    pub end: f32,
}

impl Weights {
    pub fn key(&self, f: &Features) -> f32 {
        let r = f.rime.map_or(self.not_rime, |i| self.rime_rank * (1.0 + i as f32).ln());
        let only = if f.rime.is_none() && f.dec.is_none() { self.model_only } else { 0.0 };
        f.lm + self.gram * f.gram + self.dict * f.dict - r - only + self.end * f.end
    }
}
#[derive(Clone, Debug)]
pub struct Features {
    pub lm: f32,
    pub gram: f32,
    pub dict: f32,
    pub rime: Option<usize>,
    pub dec: Option<usize>,
    /// Place among the model's own sentences (beam.rs).
    pub beam: Option<usize>,
    /// log P(the text ends here: [SEP] or a mark that closes a clause comes next), 0 when not
    /// asked for; `sep` the same for [SEP] alone.
    pub end: f32,
    pub sep: f32,
}
