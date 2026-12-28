//! What the user chose for the letters they typed, kept on this computer only.
//!
//! The file holds one line per choice, `letters<TAB>text`, appended as the user types; reading it
//! back replays them in order. Next time the same letters are typed, the last choice comes first.
//! Delete the file to forget everything.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Choices remembered per spelling, newest first.
const PER_INPUT: usize = 3;
/// Spellings remembered in all; the least recently used go first.
const MAX_INPUTS: usize = 30_000;

#[derive(Clone)]
struct Pick {
    text: String,
    count: u32,
}

pub struct Picks {
    file: Option<PathBuf>,
    /// letters → choices (newest first), and when the letters were last chosen for.
    map: HashMap<String, (Vec<Pick>, u64)>,
    tick: u64,
}

impl Picks {
    /// Nothing is read or written: for benchmarks, which must start from a fresh install.
    pub fn off() -> Picks {
        Picks { file: None, map: HashMap::new(), tick: 0 }
    }

    pub fn load(file: &Path) -> Picks {
        let mut p = Picks { file: None, map: HashMap::new(), tick: 0 };
        let lines = std::fs::read_to_string(file).unwrap_or_default();
        let mut n = 0;
        for l in lines.lines() {
            if let Some((letters, text)) = l.split_once('\t') {
                p.add(letters, text);
                n += 1;
            }
        }
        p.file = Some(file.to_path_buf());
        // Rewrite a file that has grown much longer than what it says.
        if n > 2 * p.map.len() + 1000 {
            p.compact();
        }
        p
    }

    /// Valid letters to remember: plain lowercase pinyin, nothing that could hold other text.
    fn usable(letters: &str, text: &str) -> bool {
        !letters.is_empty()
            && letters.len() <= 64
            && letters.bytes().all(|b| b.is_ascii_lowercase() || b == b'\'')
            && !text.is_empty()
            && !text.contains(['\t', '\n', '\r'])
    }

    fn add(&mut self, letters: &str, text: &str) {
        if !Picks::usable(letters, text) {
            return;
        }
        self.tick += 1;
        let (list, last) = self.map.entry(letters.to_string()).or_default();
        *last = self.tick;
        let count = match list.iter().position(|p| p.text == text) {
            Some(i) => list.remove(i).count + 1,
            None => 1,
        };
        list.insert(0, Pick { text: text.to_string(), count });
        list.truncate(PER_INPUT);
        if self.map.len() > MAX_INPUTS + MAX_INPUTS / 10 {
            let mut ages: Vec<u64> = self.map.values().map(|v| v.1).collect();
            ages.sort_unstable();
            let cut = ages[self.map.len() - MAX_INPUTS];
            self.map.retain(|_, v| v.1 >= cut);
        }
    }

    /// The user committed `text` for `letters`.
    pub fn record(&mut self, letters: &str, text: &str) {
        let Some(file) = self.file.clone() else { return };
        if !Picks::usable(letters, text) {
            return;
        }
        self.add(letters, text);
        // Losing a line only costs one choice.
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&file) {
            let _ = writeln!(f, "{letters}\t{text}");
        }
    }

    /// Choices for these letters, newest first, with how often each was chosen.
    pub fn get(&self, letters: &str) -> Vec<(&str, u32)> {
        self.map.get(letters).map(|(l, _)| l.iter().map(|p| (p.text.as_str(), p.count)).collect()).unwrap_or_default()
    }

    fn compact(&self) {
        let Some(file) = &self.file else { return };
        let mut keys: Vec<(&String, &(Vec<Pick>, u64))> = self.map.iter().collect();
        keys.sort_by_key(|(_, v)| v.1);
        let mut out = String::new();
        for (letters, (list, _)) in keys {
            // Oldest first, each repeated as often as it was chosen (bounded), so replay gives the same state.
            for p in list.iter().rev() {
                for _ in 0..p.count.min(8) {
                    out.push_str(&format!("{letters}\t{}\n", p.text));
                }
            }
        }
        let tmp = file.with_extension("tmp");
        if std::fs::write(&tmp, out).is_ok() {
            let _ = std::fs::rename(&tmp, file);
        }
    }
}
