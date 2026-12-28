//! What the user chose for the letters they typed, kept on this computer only.
//!
//! The file holds one line per choice, `letters<TAB>text`, appended as the user types; reading it
//! back replays them in order. Next time the same letters are typed, the last choice comes first.
//! Delete the file to forget everything. An empty line is a pause between choices.
//!
//! A choice taken by mistake shows in what follows: "weix" gave 危险, and at once "weixin" is typed
//! for 微信. Then 微信 was meant for "weix" too, and the wrong choice is forgotten.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Typed again within this time, the choice before may have been a mistake.
const AGAIN: Duration = Duration::from_secs(20);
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
    /// How often each word was chosen, for whatever letters, and all of these together.
    words: HashMap<String, u32>,
    total: u32,
    /// The last choice, until a pause.
    last: Option<(String, String)>,
    at: Option<Instant>,
}

impl Picks {
    /// Nothing is read or written: for benchmarks, which must start from a fresh install.
    pub fn off() -> Picks {
        Picks { file: None, map: HashMap::new(), tick: 0, words: HashMap::new(), total: 0, last: None, at: None }
    }

    pub fn load(file: &Path) -> Picks {
        let mut p = Picks::off();
        let lines = std::fs::read_to_string(file).unwrap_or_default();
        let mut n = 0;
        for l in lines.lines() {
            if let Some((letters, text)) = l.split_once('\t') {
                p.add(letters, text);
                n += 1;
            } else {
                p.last = None;
            }
        }
        p.last = None;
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
        if let Some((before, wrong)) = self.last.replace((letters.to_string(), text.to_string())) {
            let n = text.chars().count();
            if n >= 2 && n == wrong.chars().count() && text != wrong && letters.len() > before.len() && letters.starts_with(&before) {
                self.take_back(&before, &wrong);
                self.put(&before, text);
            }
        }
        self.put(letters, text);
        *self.words.entry(text.to_string()).or_default() += 1;
        self.total += 1;
        if self.map.len() > MAX_INPUTS + MAX_INPUTS / 10 {
            let mut ages: Vec<u64> = self.map.values().map(|v| v.1).collect();
            ages.sort_unstable();
            let cut = ages[self.map.len() - MAX_INPUTS];
            self.map.retain(|_, v| v.1 >= cut);
        }
    }

    /// `text` becomes the last choice for `letters`.
    fn put(&mut self, letters: &str, text: &str) {
        self.tick += 1;
        let (list, last) = self.map.entry(letters.to_string()).or_default();
        *last = self.tick;
        let count = match list.iter().position(|p| p.text == text) {
            Some(i) => list.remove(i).count + 1,
            None => 1,
        };
        list.insert(0, Pick { text: text.to_string(), count });
        list.truncate(PER_INPUT);
    }

    /// `text` was not meant for `letters`, however often it was taken: it came first by itself.
    fn take_back(&mut self, letters: &str, text: &str) {
        let Some((list, _)) = self.map.get_mut(letters) else { return };
        let Some(i) = list.iter().position(|p| p.text == text) else { return };
        let n = list.remove(i).count;
        if list.is_empty() {
            self.map.remove(letters);
        }
        self.total = self.total.saturating_sub(n);
        if let Some(c) = self.words.get_mut(text) {
            *c = c.saturating_sub(n);
            if *c == 0 {
                self.words.remove(text);
            }
        }
    }

    /// The part of all choices that were this word, as if `start` others had come before.
    pub fn share(&self, text: &str, start: f32) -> f32 {
        self.words.get(text).map_or(0.0, |&n| n as f32 / (self.total as f32 + start))
    }

    /// The user committed `text` for `letters`.
    pub fn record(&mut self, letters: &str, text: &str) {
        let Some(file) = self.file.clone() else { return };
        if !Picks::usable(letters, text) {
            return;
        }
        let now = Instant::now();
        let paused = self.at.replace(now).is_none_or(|t| now - t > AGAIN);
        if paused {
            self.last = None;
        }
        self.add(letters, text);
        // Losing a line only costs one choice.
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&file) {
            let _ = write!(f, "{}{letters}\t{text}\n", if paused { "\n" } else { "" });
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
            // These did not follow each other.
            out.push('\n');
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

#[cfg(test)]
mod tests {
    use super::*;

    fn picks(lines: &str) -> Picks {
        let f = std::env::temp_dir().join(format!("macime-picks-{}-{:?}.txt", std::process::id(), std::thread::current().id()));
        std::fs::write(&f, lines).unwrap();
        let p = Picks::load(&f);
        std::fs::remove_file(&f).unwrap();
        p
    }

    fn first(p: &Picks, letters: &str) -> Option<String> {
        p.get(letters).first().map(|x| x.0.to_string())
    }

    #[test]
    fn a_mistake_is_taken_back() {
        let p = picks("weix\t危险\nweixin\t微信\nweix\t危险\nweixin\t微信\n");
        assert_eq!(first(&p, "weix").as_deref(), Some("微信"));
        assert_eq!(p.get("weix").len(), 1);
        assert_eq!(p.share("危险", 0.0), 0.0);
        assert!(p.share("微信", 0.0) > 0.99);
    }

    #[test]
    fn other_choices_stay() {
        // A pause between, another length, a single character, or simply another word.
        let p = picks("weix\t危险\n\nweixin\t微信\nde\t的\ndeng\t等\nwo\t我\nwom\t我们\ntam\t他们\nshij\t时间\n");
        for (l, t) in [("weix", "危险"), ("weixin", "微信"), ("de", "的"), ("wo", "我"), ("tam", "他们")] {
            assert_eq!(first(&p, l).as_deref(), Some(t));
        }
    }

    #[test]
    fn compacting_changes_nothing() {
        let f = std::env::temp_dir().join(format!("macime-compact-{}.txt", std::process::id()));
        std::fs::write(&f, "gongs\t公司\n\ngongshi\t公式\ngongs\t公司\n").unwrap();
        let p = Picks::load(&f);
        p.compact();
        let q = Picks::load(&f);
        std::fs::remove_file(&f).unwrap();
        assert_eq!((first(&q, "gongs"), first(&q, "gongshi")), (first(&p, "gongs"), first(&p, "gongshi")));
        assert_eq!(q.share("公司", 0.0), p.share("公司", 0.0));
    }
}