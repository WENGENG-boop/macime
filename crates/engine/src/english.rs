//! English words with unigram probabilities, for lookup and completion.
use std::path::Path;

struct Word {
    key: String,
    shown: String,
    p: f64,
}

pub struct English {
    /// Sorted by key.
    words: Vec<Word>,
}

impl English {
    pub fn load(path: &Path) -> Result<English, String> {
        let raw = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut words = vec![];
        for l in raw.lines() {
            let mut f = l.split('\t');
            let (Some(key), Some(shown), Some(p)) = (f.next(), f.next(), f.next()) else {
                return Err(format!("bad line: {l}"));
            };
            words.push(Word { key: key.into(), shown: shown.into(), p: p.parse().map_err(|_| format!("bad line: {l}"))? });
        }
        words.sort_by(|a, b| a.key.cmp(&b.key));
        Ok(English { words })
    }

    /// Display form and probability of a complete word.
    pub fn exact(&self, w: &str) -> Option<(&str, f64)> {
        let i = self.words.binary_search_by(|x| x.key.as_str().cmp(w)).ok()?;
        Some((&self.words[i].shown, self.words[i].p))
    }

    /// Probability that a word starts with `w`, and its likeliest longer forms.
    pub fn starting(&self, w: &str, max: usize) -> (f64, Vec<&str>) {
        let from = self.words.partition_point(|x| x.key.as_str() < w);
        let hits: Vec<&Word> = self.words[from..].iter().take_while(|x| x.key.starts_with(w)).collect();
        let total = hits.iter().map(|x| x.p).sum();
        let mut longer: Vec<&&Word> = hits.iter().filter(|x| x.key.len() > w.len()).collect();
        longer.sort_by(|a, b| b.p.total_cmp(&a.p));
        (total, longer.into_iter().take(max).map(|x| x.shown.as_str()).collect())
    }
}
