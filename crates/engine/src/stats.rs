//! Accuracy on the user's own typing, as counts only: how many letters were typed and which
//! position the chosen candidate held. No text of any kind is stored.
//!
//! File format (user/stats.txt), one line per counter: `<kind> <letters> <position> <count>`.
//!   kind: zh (Chinese, committed in one go), part (Chinese, chosen word by word), en, mix
//!   letters: 1-2, 3-4, 5-7, 8-12, 13+
//!   position: 1..9 on the first page, 10 for anything further
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub struct Stats {
    file: PathBuf,
    counts: BTreeMap<(String, String, u32), u64>,
    /// Off: record nothing.
    pub on: bool,
}

pub const LETTERS: [&str; 5] = ["1-2", "3-4", "5-7", "8-12", "13+"];

fn bucket(letters: usize) -> &'static str {
    match letters {
        0..=2 => LETTERS[0],
        3..=4 => LETTERS[1],
        5..=7 => LETTERS[2],
        8..=12 => LETTERS[3],
        _ => LETTERS[4],
    }
}

impl Stats {
    pub fn load(file: &Path) -> Stats {
        let mut counts = BTreeMap::new();
        if let Ok(text) = std::fs::read_to_string(file) {
            for line in text.lines() {
                let f: Vec<&str> = line.split(' ').collect();
                if let [kind, letters, pos, n] = f[..] {
                    if let (Ok(pos), Ok(n)) = (pos.parse(), n.parse()) {
                        counts.insert((kind.to_owned(), letters.to_owned(), pos), n);
                    }
                }
            }
        }
        Stats { file: file.to_owned(), counts, on: true }
    }

    /// `at` counts from 0 over the whole candidate list.
    pub fn record(&mut self, kind: &str, letters: usize, at: usize) {
        if !self.on {
            return;
        }
        // The settings window clears the counts by deleting the file.
        if !self.file.exists() {
            self.counts.clear();
        }
        let pos = (at + 1).min(10) as u32;
        *self.counts.entry((kind.to_owned(), bucket(letters).to_owned(), pos)).or_insert(0) += 1;
        let text: String = self.counts.iter().map(|((k, l, p), n)| format!("{k} {l} {p} {n}\n")).collect();
        // Losing a count is harmless; never let it get in the way of typing.
        let _ = std::fs::write(&self.file, text);
    }

    pub fn counts(&self) -> &BTreeMap<(String, String, u32), u64> {
        &self.counts
    }
}
