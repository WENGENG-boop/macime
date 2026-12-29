pub mod beam;
pub mod decode;
pub mod detect;
pub mod english;
pub mod gram;
pub mod llama;
pub mod picks;
pub mod predict;
pub mod rime;
mod simd;
pub mod stats;

use detect::Detector;
use llama::Llama;
use decode::{Features, Weights};
use gram::{Gram, Words};
use std::collections::HashMap;
use english::English;
use rime::{Rime, SessionId};
use std::path::{Path, PathBuf};

pub const QUANPIN: &str = "mi_quanpin";
pub const PAGE: usize = 9;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Quanpin,
    Shuangpin,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    Char(char),
    Space,
    Enter,
    Backspace,
    Escape,
    Left,
    Right,
    PageUp,
    PageDown,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Source {
    /// Position in the rime candidate list of that scheme's session.
    Rime(Mode, usize),
    English,
    /// Chinese with an English word inside, already converted.
    Mixed,
    /// A whole sentence from the engine's own decoder, for all of the input.
    Decoded,
}

#[derive(Clone, Debug)]
pub struct Candidate {
    pub text: String,
    source: Source,
}

#[derive(Default, Debug)]
pub struct Response {
    /// false: the application should receive the key itself.
    pub handled: bool,
    pub commit: String,
}

pub struct Paths {
    pub dll: PathBuf,
    pub shared: PathBuf,
    pub user: PathBuf,
    /// Compiled dictionaries and schemas.
    pub build: PathBuf,
    /// The character model; optional.
    pub lm: PathBuf,
}

/// Was this put here by the installer? Then the dictionaries come compiled, in a folder that only an
/// administrator can change, and the user's own files are elsewhere.
pub fn installed(root: &Path) -> bool {
    root.join("data/build").is_dir()
}

/// The user's own files: words learned, settings, keys. MACIME_USER is for tests.
pub fn user_dir(root: &Path) -> PathBuf {
    match (std::env::var_os("MACIME_USER"), std::env::var_os("APPDATA")) {
        (Some(d), _) => d.into(),
        (_, Some(d)) if installed(root) => Path::new(&d).join("macime"),
        _ => root.join("data/user"),
    }
}

impl Paths {
    /// `root` is the project folder or an installed copy. MACIME_DATA points benchmarks at freshly
    /// built data without touching the live copy.
    pub fn project(root: &Path) -> Paths {
        let next = std::env::var_os("MACIME_DATA").map(PathBuf::from);
        let (dll, build) = if installed(root) { ("rime.dll", "data/build") } else { ("third_party/librime/dist/lib/rime.dll", "data/user/build") };
        Paths {
            dll: root.join(dll),
            shared: next.as_ref().map_or(root.join("data/shared"), |n| n.join("shared")),
            user: user_dir(root),
            build: next.as_ref().map_or(root.join(build), |n| n.join("build")),
            // MACIME_LM: another one, for comparisons.
            lm: std::env::var_os("MACIME_LM").map_or(root.join("data/lm/evil-1.q8_0.gguf"), PathBuf::from),
        }
    }
}

/// How the letters typed so far are best read. Scores are log probabilities.
#[derive(Clone, Debug)]
pub struct Reading {
    pub mode: Mode,
    /// Quanpin over shuangpin.
    pub odds: f64,
    pub chinese: f64,
    /// The whole input as one English word (or the start of one).
    pub english: f64,
    pub is_word: bool,
    /// Score and byte range of an English word surrounded by pinyin.
    pub mixed: Option<(f64, usize, usize)>,
}

impl Reading {
    pub fn english_wins(&self) -> bool {
        self.english > self.chinese && self.english >= self.mixed_score()
    }
    pub fn mixed_wins(&self) -> bool {
        self.mixed_score() > self.chinese && self.mixed_score() > self.english
    }
    fn mixed_score(&self) -> f64 {
        self.mixed.map_or(f64::NEG_INFINITY, |m| m.0)
    }
}

/// Language knowledge without any session state.
pub struct Reader {
    pub detector: Detector,
    pub english: English,
    /// None: quanpin only.
    shuang_schema: Option<String>,
}

impl Reader {
    pub fn load(shared: &Path, shuangpin: Option<&str>) -> Result<Reader, String> {
        Ok(Reader {
            detector: Detector::load(&shared.join("syllable_model.txt"))?,
            english: English::load(&shared.join("english.tsv"))?,
            shuang_schema: shuangpin.map(|s| format!("mi_sp_{s}")),
        })
    }

    fn schema(&self, m: Mode) -> &str {
        match m {
            Mode::Quanpin => QUANPIN,
            Mode::Shuangpin => self.shuang_schema.as_deref().unwrap_or(QUANPIN),
        }
    }

    pub fn read(&self, input: &str, habit: &Habit) -> Reading {
        let q = self.detector.forward(QUANPIN, input);
        let s = match &self.shuang_schema {
            Some(id) => self.detector.forward(id, input),
            None => detect::Forward { total: 0.0, complete: vec![0.0; input.len() + 1] },
        };
        // Without shuangpin this is +infinity: always quanpin.
        let odds = habit.scheme + q.total.ln() - s.total.ln();
        let mode = if odds >= 0.0 { Mode::Quanpin } else { Mode::Shuangpin };
        let wq = if self.shuang_schema.is_some() { 1.0 / (1.0 + (-habit.scheme).exp()) } else { 1.0 };
        let chinese = (wq * q.total + (1.0 - wq) * s.total).ln();
        let mut r = Reading { mode, odds, chinese, english: f64::NEG_INFINITY, is_word: false, mixed: None };
        if input.len() < 2 || !input.bytes().all(|b| b.is_ascii_lowercase()) {
            return r;
        }
        r.is_word = self.english.exact(input).is_some();
        // Two or three letters start far too many words to mean anything.
        if r.is_word || input.len() >= 4 {
            r.english = habit.english + self.english.starting(input, 0).0.ln();
        }
        let (weight, complete) = match mode {
            Mode::Quanpin => (wq, &q.complete),
            Mode::Shuangpin => (1.0 - wq, &s.complete),
        };
        let n = input.len();
        for i in 0..n {
            let before = if i == 0 { 1.0 } else { complete[i] };
            if before <= 0.0 {
                continue;
            }
            for j in i + 2..=n {
                if (i == 0 && j == n) || (j < n && j - i < 3) {
                    continue;
                }
                let Some((_, p)) = self.english.exact(&input[i..j]) else { continue };
                let after = if j == n { 1.0 } else { self.detector.forward(self.schema(mode), &input[j..]).total };
                let score = habit.english + (weight * before * p * after).ln();
                if r.mixed.is_none_or(|m| score > m.0) {
                    r.mixed = Some((score, i, j));
                }
            }
        }
        r
    }
}

/// What the user tends to do. Two numbers, no text: safe to keep on disk.
#[derive(Clone, Copy, Debug)]
pub struct Habit {
    /// Log odds for quanpin over shuangpin.
    pub scheme: f64,
    /// Log probability that the next word is English.
    pub english: f64,
}

impl Default for Habit {
    fn default() -> Habit {
        // Start out expecting quanpin: it is the commoner scheme, and a few clear
        // shuangpin words are enough to swing this the other way.
        Habit { scheme: 2.0, english: -3.0 }
    }
}

impl Habit {
    fn load(p: &Path) -> Habit {
        let raw = std::fs::read_to_string(p).unwrap_or_default();
        let v: Vec<f64> = raw.split_whitespace().filter_map(|x| x.parse().ok()).collect();
        match v[..] {
            [s, e] if s.is_finite() && e.is_finite() => Habit { scheme: s.clamp(-6.0, 6.0), english: e.clamp(-5.0, -1.0) },
            _ => Habit::default(),
        }
    }
}

/// Dictionary words for a stretch of letters, and how rime read it.
struct Span {
    words: Vec<String>,
    syllables: usize,
    /// Every syllable spelled out, no bare initial.
    spelled: bool,
}

/// Whether rime's reading (its preedit) has a bare initial among the syllables.
fn has_initial(pre: &str) -> bool {
    pre.split([' ', '\'']).filter(|t| !t.is_empty()).any(|t| (t.chars().count() == 1 && !matches!(t, "a" | "e" | "o")) || matches!(t, "zh" | "ch" | "sh"))
}

pub struct Engine {
    rime: Rime,
    reader: Reader,
    quan: SessionId,
    /// The same quanpin schema with the Wanxiang grammar model: better whole sentences when every
    /// syllable is spelled out, worse with initials, so it is used only for fully spelled input.
    gram: Option<SessionId>,
    /// The candidates in `list` came from `gram`.
    on_gram: bool,
    /// Abbreviated input of more syllables than this goes to the plain session.
    pub gram_abbrev_max: usize,
    /// Off: never use `gram` (for comparisons).
    pub gram_on: bool,
    schemas: (String, Option<String>),
    shuang: Option<SessionId>,
    /// Scratch sessions that convert the Chinese parts around an English word.
    side: [SessionId; 2],
    habit: Habit,
    habit_file: PathBuf,
    /// What the user chose for each spelling; the last choice comes first next time.
    picks: picks::Picks,
    stats: stats::Stats,
    /// Letters typed for the Chinese being chosen word by word, and the first choice's position.
    part: Option<(usize, usize)>,
    mode: Mode,
    /// Set once part of the composition is converted; every other reading is out of the race.
    locked: bool,
    reading: Option<Reading>,
    /// Holds the raw text once a capital letter shows this is not pinyin.
    latin: Option<String>,
    mixed: Option<(String, String)>,
    /// The last commit was a lone English word, so a following one needs a space.
    after_english: bool,
    list: Vec<Candidate>,
    highlight: usize,
    lm: Option<Llama>,
    /// What was typed lately, in memory only, and the model's state after reading it.
    history: String,
    lm_state: Option<llama::State>,
    /// Scored prefixes, valid while the history they continue is this one.
    lm_memo: Option<(String, llama::Memo)>,
    /// See OWN_WEIGHT.
    pub own_weight: f32,
    /// See PICK_CHAR; 0: the last choice comes first for characters as for words.
    pub pick_char: f32,
    pub pick_last: f32,
    /// Of rime's candidates, how many read all of the letters (the first ones).
    whole: usize,
    /// Leading candidates whose order already counts what was chosen before.
    weighed: usize,
    lm_on: bool,
    /// For benchmarks: only take the letters in, without looking for candidates.
    pub quiet: bool,
    /// How much the dictionary's own order counts against the model.
    pub rerank_weight: f32,
    /// How many leading candidates the model may reorder.
    pub rerank_max: usize,
    /// Candidates per page, 1 to 9.
    pub page_size: usize,
    /// The grammar model and word frequencies read directly, for the sentence decoder.
    grammar: Option<(Gram, Words)>,
    /// Dictionary words per stretch of letters, for this composition only.
    spans: HashMap<String, Span>,
    /// Words from other splits of a stretch (split_words), for this composition only.
    splits: HashMap<String, Vec<String>>,
    /// Inputs that read as fewer characters than this keep the plain reordering.
    pub pool_min_chars: usize,
    /// Work out Features::end also when no weight asks for it (for tune.py).
    pub ends_on: bool,
    /// Off: no decoder (for comparisons).
    pub pool_on: bool,
    /// Also for input without initials.
    pub pool_full: bool,
    /// Words from other splits of short input (add_splits).
    pub split_on: bool,
    /// ... and in the decoder's words for every stretch.
    pub split_decode: bool,
    /// Decoder: words kept per stretch of letters, and sentences kept per position.
    pub span_keep: usize,
    /// ... for a single spelled syllable.
    pub span_keep_char: usize,
    /// Sentences the decoder hands over.
    pub dec_keep: usize,
    /// How the decoder's search scores words.
    pub search: decode::Search,
    pub beam: usize,
    /// Characters by reading, for the model's own search (beam.rs), and that search: over whole
    /// syllables only, and with bare initials too.
    chars: Option<beam::Chars>,
    searches: [beam::Search; 2],
    /// Sentences it keeps per letter, [fully spelled, with initials]; 0: no such search.
    pub beam_width: [usize; 2],
    /// What a bare initial costs there.
    pub beam_cut: f32,
    /// For choosing among sentences: fully spelled, with initials, four characters with initials.
    pub sentence_weights: [Weights; 3],
    /// The last choice made among sentences, for benchmarks: text and features.
    pub last_pool: Vec<(String, Features)>,
    /// Type punctuation as it is on the keyboard instead of its Chinese form.
    pub ascii_punct: bool,
}

/// Below this |log odds| the runner-up scheme still gets one slot in the list.
const UNSURE: f64 = 3.0;
/// How far behind Chinese an English word may be and still get the second slot.
const ENGLISH_NEAR: f64 = 4.0;
/// ... and still be listed at the end of the first page.
const ENGLISH_FAR: f64 = 7.0;
/// Candidates the character model may reorder: rime's first pages hold more of the words meant
/// than its first page (words with initials, on page one: 9 -> 93.8%, 18 -> 95.0%, 36 -> 95.5%).
pub const RERANK_MAX: usize = 36;
const RERANK_WEIGHT: f32 = 2.0;
/// History kept for the model, in characters; trimmed to HISTORY_KEEP when it grows past HISTORY_MAX.
const HISTORY_MAX: usize = 64;
/// See `Engine::gram_abbrev_max`. Tuned on the even half (cli eflow, MACIME_COMMIT=1): words typed
/// with initials 79.0% at 0, 79.6% at 2, 79.5% at 3..; whole sentences with initials no different.
const GRAM_ABBREV_MAX: usize = 2;
const HISTORY_KEEP: usize = 32;
/// Weights for choosing among sentences, [fully spelled, with initials], fitted by maximum
/// likelihood on the tuning set (data/paper/tune.tsv, tools/paper/tune.py) from features the
/// engine dumped (MACIME_FEATS). The model decides; what the others add is that a sentence only
/// the model's own search found is less often meant. On held-out halves: spelled 74.4% -> 75.7%,
/// with initials 43.8% -> 44.3%.
const SENTENCE: Weights = Weights { gram: 0.04, dict: 0.0, rime_rank: 0.1, not_rime: 0.7, model_only: 1.15, end: 0.0 };
const SENTENCE_INITIALS: Weights = Weights { gram: 0.04, dict: 0.0, rime_rank: 0.0, not_rime: 0.2, model_only: 0.7, end: 0.0 };
/// Four characters with initials are as often a word (an idiom, a name) as a sentence: there rime's
/// order counts. Words 77.5% -> 90%, sentences 54% -> 51% (on Tatoeba's even half).
const SENTENCE_FOUR: Weights = Weights { gram: 0.0, dict: 0.375, rime_rank: 1.5, not_rime: 6.0, model_only: 0.0, end: 0.0 };
/// Words, [full spelling, with initials]: 93.6% and 75.2% of those there is a choice for.
const WORD: [Weights; 2] = [
    Weights { gram: 0.1, dict: 0.2, rime_rank: 0.8, not_rime: 4.8, model_only: 0.0, end: 0.0 },
    Weights { gram: 0.0, dict: 0.1, rime_rank: 0.5, not_rime: 0.0, model_only: 0.0, end: 0.0 },
];
/// Shortest first candidate the decoder runs for, with initials and fully spelled.
const POOL_MIN_CHARS: usize = 4;
const POOL_MIN_FULL: usize = 5;
/// Share of a word's probability that comes from how often this user chose it, and how many
/// choices of other words are assumed at the start, when little is known.
const OWN_WEIGHT: f32 = 0.2;
const OWN_START: f32 = 300.0;
/// For single characters, how much choices made before for the same letters count, per ln(1 + how
/// often). Which character is meant depends on the text before it more than on the last choice:
/// 豆 once must not put 都 second for good.
const PICK_CHAR: f32 = 1.6;
/// ... where the last choice counts as this many more.
const PICK_LAST: f32 = 3.0;
/// A single character right after digits is nearly always one of these ("158" and then 页), whatever
/// else the letters are mostly used for. Added to its score; choices made elsewhere do not count.
const AFTER_DIGITS: f32 = 5.0;
const MEASURES: &str = "年月日号点分秒时天周岁页个只条张本次位名元块毛角斤克吨米里级层楼栋间室章节集期届度倍台辆架把件套双对组班队排行列\
    段句字首篇封部场盘局股种类样份杯瓶碗袋盒箱包批寸尺亩颗粒根支枝幅匹头口家座棵朵束串滴片路站线项步门科题例关笔桶壶听通遍趟回代世折成万千百亿多";
/// Other splits of the letters (add_splits): only for input this short, read as at most this
/// many whole syllables; words per split, and in all.
const SPLIT_LETTERS: usize = 6;
const SPLIT_SYLLABLES: usize = 2;
const SPLIT_PER: usize = 3;
const SPLIT_KEEP: usize = 6;
/// A decoder sentence that rime did not make is listed only this near the top.
const DECODED_KEEP: usize = 4;
/// The model's own search (beam.rs): sentences kept per letter, [fully spelled, with initials], and
/// what a bare initial costs. On the tuning set, with initials (1200 rows each), 16 -> 32: half the
/// syllables cut 50.8% -> 52.1%, all 23.9% -> 25.3%, words cut 62.9% -> 63.2%; 8 loses 4 points.
/// Spelled out, 32 is worth less than half a point. Per key at 16 and 32: 90% within
/// 66 and 77 ms, 99% within 104 and 129 ms (with initials, Tatoeba sentences, one thread busy).
/// The cost was chosen on Tatoeba's even half; 0 to 6 make no difference that shows.
const BEAM_WIDTH: [usize; 2] = [16, 32];
const BEAM_CUT: f32 = 2.0;

impl Engine {
    pub fn new(paths: &Paths, shuangpin: Option<&str>) -> Result<Engine, String> {
        Engine::new_with(paths, shuangpin, QUANPIN)
    }

    /// `quanpin` names the schema to type with; benchmarks use one that does not learn.
    pub fn new_with(paths: &Paths, shuangpin: Option<&str>, quanpin: &str) -> Result<Engine, String> {
        let reader = Reader::load(&paths.shared, shuangpin)?;
        // rime opens a schema that is not there without a word, and then never has a candidate.
        if !paths.build.join(format!("{quanpin}.schema.yaml")).exists() {
            return Err(format!("缺少编译好的词库：{}", paths.build.display()));
        }
        let rime = Rime::load(&paths.dll, &paths.shared, &paths.user, &paths.build)?;
        let quan = rime.session(quanpin)?;
        // rime accepts any schema name, so look for the compiled one before opening it.
        let gram_id = format!("{quanpin}_gram");
        let gram = if paths.build.join(format!("{gram_id}.schema.yaml")).exists() { Some(rime.session(&gram_id)?) } else { None };
        let schemas = (quanpin.to_string(), reader.shuang_schema.clone());
        // Optional: without these files the engine just has no sentence decoder.
        let gram_file = paths.shared.join("wanxiang-lts-zh-hans.gram");
        let words_file = paths.shared.join("word_weights.bin");
        let grammar = match (gram_file.exists(), words_file.exists()) {
            (true, true) => Some((Gram::load(&gram_file)?, Words::load(&words_file)?)),
            _ => None,
        };
        let lm = if paths.lm.exists() { Some(Llama::load(&paths.lm)?) } else { None };
        // Single characters by reading, for the model's own search: in the project with the other
        // dictionaries, in an installed copy beside the programs (so that it is not part of the data,
        // and an update that only brings programs can bring it too).
        let chars_file = [paths.shared.join("cn_dicts/8105.dict.yaml"), paths.dll.with_file_name("8105.dict.yaml")].into_iter().find(|p| p.exists());
        let chars = match chars_file {
            Some(f) if lm.is_some() => Some(beam::Chars::load(&f)?),
            _ => None,
        };
        let shuang = reader.shuang_schema.as_ref().map(|id| rime.session(id)).transpose()?;
        let side = [rime.session(QUANPIN)?, rime.session(reader.schema(Mode::Shuangpin))?];
        let habit_file = paths.user.join("habit.txt");
        Ok(Engine {
            rime,
            reader,
            quan,
            gram,
            on_gram: false,
            gram_abbrev_max: GRAM_ABBREV_MAX,
            gram_on: true,
            schemas,
            shuang,
            side,
            habit: Habit::load(&habit_file),
            habit_file,
            // Benchmark schemas do not learn, and neither does this.
            picks: if quanpin == QUANPIN { picks::Picks::load(&paths.user.join("picks.txt")) } else { picks::Picks::off() },
            stats:stats::Stats::load(&paths.user.join("stats.txt")),
            part: None,
            mode: Mode::Quanpin,
            locked: false,
            reading: None,
            latin: None,
            mixed: None,
            after_english: false,
            list: vec![],
            highlight: 0,
            lm,
            history: String::new(),
            lm_state: None,
            lm_memo: None,
            own_weight: OWN_WEIGHT,
            pick_char: PICK_CHAR,
            pick_last: PICK_LAST,
            weighed: 0,
            whole: 0,
            lm_on: true,
            quiet: false,
            rerank_weight: RERANK_WEIGHT,
            rerank_max: RERANK_MAX,
            page_size: PAGE,
            ascii_punct: false,
            grammar,
            spans: HashMap::new(),
            splits: HashMap::new(),
            pool_min_chars: POOL_MIN_CHARS,
            ends_on: false,
            pool_on: true,
            pool_full: true,
            split_on: true,
            // In the decoder they crowd out better words: with initials 43.3% -> 42.9% (odd half).
            split_decode: false,
            // With 10, 40 and 64 (span_keep, beam, dec_keep) for 6, 24 and 32, sentences with initials
            // 54.4% -> 57.4% (even half), for 5 to 9 ms more after a letter.
            span_keep: 10,
            span_keep_char: 6,
            dec_keep: decode::KEEP,
            search: decode::SEARCH,
            beam: decode::BEAM,
            chars,
            searches: [beam::Search::new(true), beam::Search::new(false)],
            beam_width: BEAM_WIDTH,
            beam_cut: BEAM_CUT,
            sentence_weights: [SENTENCE, SENTENCE_INITIALS, SENTENCE_FOUR],
            last_pool: vec![],
        })
    }

    /// Dictionary words that spell exactly these letters, from a scratch session; cached.
    /// For diagnosis: the decoder's words for these letters.
    pub fn span_words(&mut self, letters: &str) -> Vec<String> {
        self.words_for(letters)
    }

    fn words_for(&mut self, letters: &str) -> Vec<String> {
        self.span(letters).words.clone()
    }

    fn span(&mut self, letters: &str) -> &Span {
        if !self.spans.contains_key(letters) {
            let s = self.side[0];
            self.rime.set_input(s, letters);
            // A candidate reads every letter when it has one character per syllable shown.
            let pre = self.rime.preedit(s).0;
            let syllables = pre.split([' ', '\'']).filter(|x| !x.is_empty()).count();
            // A spelled syllable has many characters, and they are cheap to keep.
            let keep = if syllables == 1 && !has_initial(&pre) { self.span_keep_char } else { self.span_keep };
            // "hizhe" has words for its h alone, "taiduan" has 态度: a sentence needs all the letters.
            let mut all = self.rime.candidates(s, 2 * keep);
            all.truncate(self.rime.whole(s, all.len()));
            let words: Vec<String> = all
                .into_iter()
                .filter(|w| w.chars().count() == syllables && w.chars().all(|c| !c.is_ascii()))
                .take(keep)
                .collect();
            self.rime.clear(s);
            self.spans.insert(letters.to_string(), Span { words, syllables, spelled: !has_initial(&pre) });
        }
        &self.spans[letters]
    }

    /// Letters typed with the first syllable spelled and the rest as initials ("ken" for 可能,
    /// "jiang" for 见过, "wan" for 我爱你) read to rime as whole syllables only, so the word meant
    /// is never among its words. These are the words from the other ways to split the letters,
    /// longer than rime's reading; empty for letters rime does not read so.
    fn split_words(&mut self, letters: &str) -> Vec<String> {
        if let Some(w) = self.splits.get(letters) {
            return w.clone();
        }
        let mut extra: Vec<String> = vec![];
        let span = self.span(letters);
        let (syllables, spelled) = (span.syllables, span.spelled);
        if letters.len() >= 2 && letters.len() <= SPLIT_LETTERS && spelled && (1..=SPLIT_SYLLABLES).contains(&syllables) {
            for p in 1..letters.len() {
                let split = format!("{}'{}", &letters[..p], &letters[p..]);
                for w in self.words_for(&split).into_iter().filter(|w| w.chars().count() > syllables).take(SPLIT_PER) {
                    if !extra.contains(&w) {
                        extra.push(w);
                    }
                }
            }
            extra.truncate(SPLIT_KEEP);
        }
        self.splits.insert(letters.to_string(), extra.clone());
        extra
    }

    /// The words of split_words for the whole input join the group the models reorder, behind
    /// rime's own (they carry `not_rime`).
    fn add_splits(&mut self) {
        if !self.split_on || !self.lm_on || self.locked || self.mode != Mode::Quanpin || self.grammar.is_none() || self.lm.is_none() {
            return;
        }
        let input = self.input();
        if !input.bytes().all(|b| b.is_ascii_lowercase()) {
            return;
        }
        let extra: Vec<String> = self.split_words(&input).into_iter().filter(|w| !self.list.iter().any(|c| &c.text == w)).collect();
        if extra.is_empty() {
            return;
        }
        let Some(first) = self.list.first() else { return };
        let n = first.text.chars().count();
        let run = self
            .list
            .iter()
            .take(self.rerank_max.min(self.whole))
            .take_while(|c| matches!(c.source, Source::Rime(..)) && c.text.chars().count() == n)
            .count();
        let add: Vec<Candidate> = extra.into_iter().map(|text| Candidate { text, source: Source::Decoded }).collect();
        self.list.splice(run..run, add);
    }

    /// Choose among rime's leading sentences and the decoder's with every model at once.
    /// Returns false when it does not apply, so the plain reordering runs instead.
    fn pool(&mut self) -> bool {
        self.last_pool.clear();
        if !self.pool_on || !self.lm_on || self.locked || self.mode != Mode::Quanpin || self.grammar.is_none() || self.lm.is_none() {
            return false;
        }
        let Some(first) = self.list.first() else { return false };
        let n = first.text.chars().count();
        if n < self.pool_min_chars {
            return false;
        }
        let run = self
            .list
            .iter()
            .take(self.rerank_max.min(self.whole))
            .take_while(|c| matches!(c.source, Source::Rime(..)) && c.text.chars().count() == n)
            .count();
        let input = self.input();
        if !input.bytes().all(|b| b.is_ascii_lowercase()) {
            return false;
        }
        let abbreviated = self.abbreviated_input() as usize;
        if abbreviated == 0 && (!self.pool_full || n < POOL_MIN_FULL) {
            return false;
        }
        let context = self.history.clone();
        let timing = std::env::var_os("MACIME_TIMING").is_some();
        let t0 = std::time::Instant::now();
        let lens = 12;
        let mut cache: HashMap<(usize, usize), Vec<String>> = HashMap::new();
        let mut need = vec![];
        for i in 0..input.len() {
            for j in i + 1..=(i + lens).min(input.len()) {
                need.push((i, j));
            }
        }
        for (i, j) in need {
            let span = self.span(&input[i..j]);
            // Everything spelled out: "zhang" is no z and hang (其中行床 for 七张床).
            let mut w = if abbreviated == 1 || span.spelled { span.words.clone() } else { vec![] };
            if self.split_on && self.split_decode {
                w.extend(self.split_words(&input[i..j]));
            }
            cache.insert((i, j), w);
        }
        let t1 = t0.elapsed();
        let (gram, words) = self.grammar.as_ref().unwrap();
        let decoded =
            decode::sentences(gram, words, &context, &input, |i, j| cache.get(&(i, j)).cloned().unwrap_or_default(), lens, self.beam, self.dec_keep, self.search);
        // Where each is in rime's list, the decoder's, and that of the model's own search.
        type Places = [Option<usize>; 3];
        let mut pool: Vec<(String, Places)> = self.list[..run].iter().enumerate().map(|(i, c)| (c.text.clone(), [Some(i), None, None])).collect();
        let mut add = |t: &str, by: usize, k: usize| match pool.iter_mut().find(|p| p.0 == t) {
            Some(p) => p.1[by] = Some(k),
            None => {
                let mut places = [None; 3];
                places[by] = Some(k);
                pool.push((t.to_string(), places));
            }
        };
        for (k, (_, t)) in decoded.iter().enumerate() {
            add(t, 1, k);
        }
        for (k, t) in self.model_sentences(&input, abbreviated).iter().enumerate() {
            add(t, 2, k);
        }
        if pool.len() < 2 {
            return false;
        }
        let (gram, words) = self.grammar.as_ref().unwrap();
        let four = abbreviated == 1 && n < 5;
        let segments: Vec<(f32, f32)> = pool.iter().map(|p| gram::segment(gram, words, &context, &p.0)).collect();
        let t2 = t0.elapsed();
        let texts: Vec<String> = pool.iter().map(|p| p.0.clone()).collect();
        let lp = self.lm_scores(&texts.iter().map(|s| s.as_str()).collect::<Vec<_>>());
        let t3 = t0.elapsed();
        let w = match (four, abbreviated) {
            (true, _) => self.sentence_weights[2],
            (false, 1) => self.sentence_weights[1],
            _ => self.sentence_weights[0],
        };
        let ends = match self.lm_memo.as_mut().zip(self.lm.as_ref()) {
            Some(((_, memo), lm)) if w.end != 0.0 || self.ends_on => lm.end_memo(memo, &texts.iter().map(|s| s.as_str()).collect::<Vec<_>>()),
            _ => vec![(0.0, 0.0); texts.len()],
        };
        let mut scored: Vec<(f32, usize)> = vec![];
        for (k, (text, [rime, dec, beam])) in pool.iter().enumerate() {
            let (dict, g) = segments[k];
            let f = Features { lm: lp[k], gram: g, dict, rime: *rime, dec: *dec, beam: *beam, end: ends[k].0, sep: ends[k].1 };
            scored.push((w.key(&f), k));
            self.last_pool.push((text.clone(), f));
        }
        scored.sort_by(|a, b| b.0.total_cmp(&a.0));
        if timing {
            eprintln!(
                "pool {} letters, {} candidates: words {:?} decode {:?} model {:?} grammar {:?}",
                input.len(),
                pool.len(),
                t1,
                t2 - t1,
                t3 - t2,
                t0.elapsed() - t3
            );
        }
        let mode = self.mode;
        let mut head = vec![];
        for (at, &(_, k)) in scored.iter().enumerate() {
            let (text, [rime, ..]) = &pool[k];
            match rime {
                Some(i) => head.push(Candidate { text: text.clone(), source: Source::Rime(mode, *i) }),
                // A sentence rime did not make only takes room near the top.
                None if at < DECODED_KEEP => head.push(Candidate { text: text.clone(), source: Source::Decoded }),
                None => {}
            }
        }
        self.list.splice(..run, head);
        true
    }

    /// Whether the input has a bare initial among rime's syllables.
    pub fn abbreviated(&self) -> bool {
        self.abbreviated_input()
    }

    fn abbreviated_input(&self) -> bool {
        has_initial(&self.rime.preedit(self.quan).0)
    }

    /// Sentences for the letters that the model makes by itself, best first.
    fn model_sentences(&mut self, letters: &str, abbreviated: usize) -> Vec<String> {
        let width = self.beam_width[abbreviated];
        if width == 0 || self.chars.is_none() || self.lm.is_none() {
            return vec![];
        }
        // This also makes the memo, or starts it over.
        self.lm_scores(&[]);
        let (lm, chars, memo) = (self.lm.as_ref().unwrap(), self.chars.as_ref().unwrap(), &mut self.lm_memo.as_mut().unwrap().1);
        let found = self.searches[abbreviated].run(lm, chars, memo, letters, width, self.beam_cut);
        found.iter().map(|x| x.1.clone()).collect()
    }

    /// log P(text | history) for each text, reusing prefixes scored since the history last changed.
    fn lm_scores(&mut self, texts: &[&str]) -> Vec<f32> {
        /// About 17 KB each; past this the memo starts over.
        const MEMO_MAX: usize = 3000;
        let Some(lm) = self.lm.as_ref() else { return vec![0.0; texts.len()] };
        let history = &self.history;
        let state = self.lm_state.get_or_insert_with(|| {
            let mut s = lm.start();
            lm.feed(&mut s, history);
            s
        });
        let fresh = match &self.lm_memo {
            Some((h, m)) => h != history || m.len() > MEMO_MAX,
            None => true,
        };
        if fresh {
            self.lm_memo = Some((history.clone(), lm.memo(state)));
        }
        lm.score_memo(&mut self.lm_memo.as_mut().unwrap().1, texts)
    }

    /// Mixes into `lp`, the model scores of the leading candidates, how often this user chose each
    /// word before: anybody's own words come again. Single characters are weighed in `rerank`.
    fn mix_own(&self, lp: &mut [f32]) {
        for (c, l) in self.list.iter().zip(lp).filter(|(c, _)| c.text.chars().nth(1).is_some()) {
            let own = self.picks.share(&c.text, OWN_START);
            if own > 0.0 && self.own_weight > 0.0 {
                let (a, b) = (*l + (1.0 - self.own_weight).ln(), (self.own_weight * own).ln());
                *l = a.max(b) + (-(a - b).abs()).exp().ln_1p();
            }
        }
    }
    /// Model scores for the leading candidates that compete with each other: the same
    /// length, so they read the same letters. Empty when there is nothing to choose between.
    fn scored_group(&mut self) -> Vec<f32> {
        if self.lm.is_none() {
            return vec![];
        }
        let Some(first) = self.list.first() else { return vec![] };
        let n = first.text.chars().count();
        // Words from other splits of the letters (add_splits) compete too, whatever their length.
        let len = self
            .list
            .iter()
            .take(self.rerank_max)
            .take_while(|c| match c.source {
                Source::Rime(_, i) => i < self.whole && c.text.chars().count() == n,
                Source::Decoded => true,
                _ => false,
            })
            .count();
        if len < 2 {
            return vec![];
        }
        let texts: Vec<String> = self.list[..len].iter().map(|c| c.text.clone()).collect();
        self.lm_scores(&texts.iter().map(|s| s.as_str()).collect::<Vec<_>>())
    }

    fn rerank(&mut self) {
        if !self.lm_on || self.locked {
            return;
        }
        let mut lp = self.scored_group();
        if lp.len() < 2 {
            return;
        }
        if self.mode == Mode::Quanpin {
            self.mix_own(&mut lp);
        }
        // With the grammar files: grammar and word frequency count too, as in `pool`.
        let mut keys: Vec<f32> = (0..lp.len()).map(|i| lp[i] - self.rerank_weight * ((i + 1) as f32).ln()).collect();
        self.last_pool.clear();
        if let Some((gram, words)) = self.grammar.as_ref().filter(|_| self.mode == Mode::Quanpin) {
            let w = WORD[self.abbreviated_input() as usize];
            for (i, k) in keys.iter_mut().enumerate() {
                let (dict, g) = gram::segment(gram, words, &self.history, &self.list[i].text);
                let rime = matches!(self.list[i].source, Source::Rime(..)).then_some(i);
                let f = Features { lm: lp[i], gram: g, dict, rime, dec: None, beam: None, end: 0.0, sep: 0.0 };
                *k = w.key(&f);
                self.last_pool.push((self.list[i].text.clone(), f));
            }
        }
        let one = self.list[0].text.chars().nth(1).is_none();
        if one && self.history.ends_with(|c: char| c.is_ascii_digit()) {
            for (k, c) in keys.iter_mut().zip(&self.list) {
                if MEASURES.contains(c.text.as_str()) {
                    *k += AFTER_DIGITS;
                }
            }
            self.weighed = lp.len();
        } else if self.pick_char > 0.0 && one {
            for (i, (t, n)) in self.picks.get(&self.input()).into_iter().enumerate() {
                if let Some(at) = self.list[..lp.len()].iter().position(|c| c.text == t) {
                    let last = if i == 0 { self.pick_last } else { 0.0 };
                    keys[at] += self.pick_char * (n as f32 + last).ln_1p();
                }
            }
            self.weighed = lp.len();
        }
        let mut order: Vec<usize> = (0..lp.len()).collect();
        order.sort_by(|&a, &b| keys[b].total_cmp(&keys[a]));
        let head: Vec<Candidate> = order.iter().map(|&i| self.list[i].clone()).collect();
        self.list.splice(..lp.len(), head);
    }

    /// The whole candidate list as the user would see it, page after page.
    pub fn list_texts(&self) -> Vec<String> {
        self.list.iter().map(|c| c.text.clone()).collect()
    }

    /// For benchmarks: the candidate list and the model scores of its leading group.
    pub fn candidates_scored(&mut self) -> (Vec<String>, Vec<f32>) {
        let lp = self.scored_group();
        (self.list.iter().map(|c| c.text.clone()).collect(), lp)
    }

    pub fn set_lm(&mut self, on: bool) {
        self.lm_on = on;
    }

    /// Count which candidate gets chosen (numbers only), or stop counting.
    pub fn set_stats(&mut self, on: bool) {
        self.stats.on = on;
    }

    pub fn has_lm(&self) -> bool {
        self.lm.is_some()
    }

    /// What the model reads before the candidates.
    pub fn history(&self) -> &str {
        &self.history
    }

    /// Text that now sits before the cursor.
    pub fn remember(&mut self, text: &str) {
        self.history.push_str(text);
        let n = self.history.chars().count();
        if n > HISTORY_MAX {
            self.history = self.history.chars().skip(n - HISTORY_KEEP).collect();
            self.lm_state = None;
        } else if let (Some(lm), Some(s)) = (self.lm.as_ref(), self.lm_state.as_mut()) {
            lm.feed(s, text);
        }
    }

    /// The cursor moved or a new line began: what came before no longer leads into what comes next.
    pub fn forget(&mut self) {
        self.history.clear();
        self.lm_state = None;
    }

    /// Make the history `ctx`, or its end if that is long, reading only what is new when the old one
    /// is part of it.
    pub fn set_context(&mut self, ctx: &str) {
        let known = match ctx.rfind(self.history.as_str()) {
            _ if self.history.is_empty() => None,
            Some(0) => Some(0),
            // The old history is the end of a longer text already.
            Some(at) if self.history.chars().count() >= HISTORY_KEEP => Some(at),
            _ => None,
        };
        match known {
            Some(at) => {
                let rest = ctx[at + self.history.len()..].to_owned();
                if !rest.is_empty() {
                    self.remember(&rest);
                }
            }
            None => {
                self.forget();
                self.remember(ctx);
            }
        }
    }

    fn session(&self, m: Mode) -> SessionId {
        match m {
            Mode::Quanpin if self.on_gram => self.gram.unwrap_or(self.quan),
            Mode::Quanpin => self.quan,
            Mode::Shuangpin => self.shuang.unwrap_or(self.quan),
        }
    }

    /// Whether the grammar session should answer: always for fully spelled input, and for
    /// abbreviated input (a bare initial among rime's syllables) only while it is short.
    fn wants_gram(&self) -> bool {
        if !self.gram_on || self.gram.is_none() || self.mode != Mode::Quanpin {
            return false;
        }
        let (pre, _) = self.rime.preedit(self.quan);
        let syllables: Vec<&str> = pre.split([' ', '\'']).filter(|t| !t.is_empty()).collect();
        let abbreviated = syllables
            .iter()
            .any(|t| (t.chars().count() == 1 && !matches!(*t, "a" | "e" | "o")) || matches!(*t, "zh" | "ch" | "sh"));
        !abbreviated || syllables.len() <= self.gram_abbrev_max
    }

    /// For benchmarks: choose the candidate with this text, as a user would, so the sessions see
    /// it as context; anything else just clears the composition.
    pub fn commit_text(&mut self, text: &str) -> String {
        let out = match self.list.iter().position(|c| c.text == text) {
            Some(i) => self.choose(i),
            None => String::new(),
        };
        self.reset();
        out
    }

    /// For benchmarks: fresh rime sessions, so nothing committed before is context any more.
    pub fn restart_sessions(&mut self) -> Result<(), String> {
        for s in [self.quan].into_iter().chain(self.gram).chain(self.shuang) {
            self.rime.destroy(s);
        }
        self.quan = self.rime.session(&self.schemas.0)?;
        if self.gram.is_some() {
            self.gram = Some(self.rime.session(&format!("{}_gram", self.schemas.0))?);
        }
        if let Some(id) = &self.schemas.1 {
            self.shuang = Some(self.rime.session(id)?);
        }
        self.reset();
        Ok(())
    }

    fn other(&self) -> Mode {
        match self.mode {
            Mode::Quanpin => Mode::Shuangpin,
            Mode::Shuangpin => Mode::Quanpin,
        }
    }

    pub fn input(&self) -> String {
        match &self.latin {
            Some(s) => s.clone(),
            None => self.rime.input(self.session(self.mode)),
        }
    }

    pub fn composing(&self) -> bool {
        !self.input().is_empty()
    }

    /// Short description of the current reading, for debugging and tests.
    pub fn describe(&self) -> String {
        let scheme = if self.mode == Mode::Quanpin { "全拼" } else { "双拼" };
        match (&self.latin, &self.reading) {
            (Some(_), _) => "英文".into(),
            (None, Some(r)) if r.english_wins() => format!("英文 {:+.1}", r.english - r.chinese),
            (None, Some(r)) if self.mixed.is_some() && r.mixed_wins() => format!("{scheme}+英文"),
            (None, Some(r)) if r.odds.is_finite() => format!("{scheme} {:+.1}", r.odds),
            _ => scheme.into(),
        }
    }

    pub fn preedit(&self) -> (String, usize) {
        let whole = |s: String| {
            let n = s.len();
            (s, n)
        };
        if self.latin.is_some() {
            return whole(self.input());
        }
        if let Some(r) = self.reading.as_ref().filter(|_| !self.locked) {
            if r.english_wins() {
                return whole(self.input());
            }
            if let Some((_, pre)) = self.mixed.as_ref().filter(|_| r.mixed_wins()) {
                return whole(pre.clone());
            }
        }
        self.rime.preedit(self.session(self.mode))
    }

    /// Candidates on the visible page and the highlighted position in it.
    pub fn page(&self) -> (&[Candidate], usize) {
        let p = self.page_no() * self.page_size;
        (&self.list[p.min(self.list.len())..(p + self.page_size).min(self.list.len())], self.highlight - p)
    }

    pub fn page_no(&self) -> usize {
        self.highlight / self.page_size
    }

    pub fn reset(&mut self) {
        self.rime.clear(self.quan);
        for s in self.gram.into_iter().chain(self.shuang) {
            self.rime.clear(s);
        }
        self.on_gram = false;
        self.spans.clear();
        self.splits.clear();
        for s in &mut self.searches {
            s.clear();
        }
        self.locked = false;
        self.latin = None;
        self.reading = None;
        self.mixed = None;
        self.list.clear();
        self.highlight = 0;
        self.part = None;
    }

    fn refresh(&mut self) {
        self.highlight = 0;
        self.mixed = None;
        self.reading = None;
        let input = self.input();
        if input.is_empty() {
            self.list.clear();
            return;
        }
        if !self.locked && self.latin.is_none() {
            let r = self.reader.read(&input, &self.habit);
            self.mode = r.mode;
            if let Some((score, i, j)) = r.mixed {
                if score > r.chinese - ENGLISH_NEAR {
                    self.mixed = self.convert_mixed(&input, i, j);
                }
            }
            self.reading = Some(r);
        }
        if !self.locked {
            self.on_gram = self.wants_gram();
        }
        self.fill((self.page_size * 2).max(self.rerank_max));
    }

    /// Text and preedit for pinyin around the English word input[i..j].
    fn convert_mixed(&self, input: &str, i: usize, j: usize) -> Option<(String, String)> {
        let s = self.side[(self.mode == Mode::Shuangpin) as usize];
        let part = |letters: &str| -> Option<(String, String)> {
            if letters.is_empty() {
                return Some(Default::default());
            }
            self.rime.clear(s);
            for b in letters.bytes() {
                self.rime.key(s, b as i32);
            }
            let text = self.rime.candidates(s, 1).pop();
            let pre = self.rime.preedit(s).0;
            self.rime.clear(s);
            Some((text?, pre))
        };
        let (a, b) = (part(&input[..i])?, part(&input[j..])?);
        let word = self.reader.english.exact(&input[i..j])?.0;
        let pre = [a.1.as_str(), &input[i..j], &b.1].iter().filter(|x| !x.is_empty()).copied().collect::<Vec<_>>().join(" ");
        Some((format!("{}{word}{}", a.0, b.0), pre))
    }

    fn fill(&mut self, max: usize) {
        if self.quiet {
            self.list = vec![];
            return;
        }
        if let Some(raw) = &self.latin {
            let key = raw.to_ascii_lowercase();
            let mut texts = vec![raw.clone()];
            if let Some((w, _)) = self.reader.english.exact(&key) {
                texts.push(w.into());
            }
            texts.extend(self.reader.english.starting(&key, 4).1.iter().map(|s| s.to_string()));
            self.list = vec![];
            for t in texts {
                self.offer(usize::MAX, t, Source::English);
            }
            return;
        }
        let mode = self.mode;
        self.list = self
            .rime
            .candidates(self.session(mode), max)
            .into_iter()
            .enumerate()
            .map(|(i, text)| Candidate { text, source: Source::Rime(mode, i) })
            .collect();
        if !self.locked {
            let s = self.session(mode);
            self.whole = match self.rime.whole(s, self.list.len().min(self.rerank_max)) {
                0 => usize::MAX,
                n => n,
            };
        }
        self.add_splits();
        self.weighed = 0;
        if !self.pool() {
            self.rerank();
        }
        if !self.locked {
            self.apply_picks();
        }
        let Some(r) = self.reading.clone().filter(|_| !self.locked) else { return };
        if r.odds.abs() < UNSURE {
            let alt = self.other();
            if let Some(text) = self.rime.candidates(self.session(alt), 1).pop() {
                self.offer(1, text, Source::Rime(alt, 0));
            }
        }
        if let Some((text, _)) = self.mixed.clone() {
            self.offer(if r.mixed_wins() { 0 } else { 1 }, text, Source::Mixed);
        }
        let input = self.input();
        let (_, longer) = self.reader.english.starting(&input, 2);
        let longer: Vec<String> = longer.iter().map(|s| s.to_string()).collect();
        let word = self.reader.english.exact(&input).map(|w| w.0.to_string());
        let behind = r.chinese - r.english;
        if r.english_wins() {
            // Top slot is what was typed (or its proper spelling): space never surprises.
            let mut texts = vec![word.unwrap_or(input.clone())];
            texts.extend(longer);
            for (at, t) in texts.into_iter().enumerate() {
                self.offer(at, t, Source::English);
            }
        } else if let Some(w) = word {
            if behind < ENGLISH_NEAR {
                self.offer(1, w, Source::English);
            } else if behind < ENGLISH_FAR && input.len() >= 3 {
                self.offer(self.page_size - 1, w, Source::English);
            }
        }
    }

    /// The word the user last chose for exactly these letters goes first; an older choice made more
    /// than once stays second. Characters that `rerank` has weighed already keep their place.
    fn apply_picks(&mut self) {
        let input = self.input();
        let weighed = &self.list[..self.weighed.min(self.list.len())];
        let done = |t: &str| t.chars().nth(1).is_none() && weighed.iter().any(|c| c.text == t);
        let picks: Vec<(String, u32)> = self.picks.get(&input).into_iter().filter(|p| !done(p.0)).map(|(t, c)| (t.to_string(), c)).collect();
        if let Some((t, _)) = picks.first() {
            self.offer(0, t.clone(), Source::Decoded);
        }
        if let Some((t, _)) = picks.get(1).filter(|p| p.1 >= 2) {
            self.offer(1, t.clone(), Source::Decoded);
        }
    }

    /// Insert a candidate at `at`, or move it up if it is already listed further down.
    fn offer(&mut self, at: usize, text: String, source: Source) {
        let at = at.min(self.list.len());
        match self.list.iter().position(|c| c.text == text) {
            Some(i) if i <= at => {}
            Some(i) => {
                let c = self.list.remove(i);
                self.list.insert(at, c);
            }
            None => self.list.insert(at, Candidate { text, source }),
        }
    }

    /// Choose a candidate by position in the whole list. Returns committed text, if any.
    fn choose(&mut self, at: usize) -> String {
        let Some(c) = self.list.get(at).cloned() else { return String::new() };
        let letters = self.input().len();
        if c.source == Source::Decoded {
            // All of the input at once; rime never made this sentence, so it does not learn it.
            self.stats.record("zh", letters, at);
            self.after_english = false;
            self.learn_english(false);
            let input = self.input();
            self.learn_scheme(&input);
            self.picks.record(&input, &c.text);
            self.reset();
            return c.text;
        }
        let Source::Rime(mode, index) = c.source else {
            self.stats.record(if c.source == Source::English { "en" } else { "mix" }, letters, at);
            let gap = std::mem::replace(&mut self.after_english, c.source == Source::English) && c.source == Source::English;
            self.learn_english(true);
            self.reset();
            return if gap { format!(" {}", c.text) } else { c.text };
        };
        let input = self.input();
        self.mode = mode;
        let s = self.session(mode);
        self.rime.select(s, index);
        match self.rime.take_commit(s) {
            Some(t) => {
                self.share_commit(s, &t);
                // Chosen word by word: count it once, by the first choice and the whole input.
                match self.part.take() {
                    Some((n, first)) => self.stats.record("part", n, first),
                    None => self.stats.record("zh", letters, at),
                }
                self.after_english = false;
                self.learn_english(false);
                self.learn_scheme(&input);
                self.picks.record(&input, &t);
                self.reset();
                t
            }
            None => {
                if self.shuang.is_some() {
                    self.rime.clear(self.session(self.other()));
                }
                self.part.get_or_insert((letters, at));
                self.locked = true;
                self.refresh();
                String::new()
            }
        }
    }

    /// The grammar session guesses from the words committed before, so it should see every commit,
    /// also those made in the plain session: commit the same text there when it is on offer.
    fn share_commit(&mut self, from: SessionId, text: &str) {
        let Some(g) = self.gram.filter(|&g| g != from && !self.locked) else { return };
        if let Some(i) = self.rime.candidates(g, PAGE * 2).iter().position(|c| c == text) {
            self.rime.select(g, i);
            self.rime.take_commit(g);
        }
    }

    /// Correct the English prior only when the first guess was wrong.
    fn learn_english(&mut self, chose: bool) {
        let Some(r) = &self.reading else { return };
        let guessed = r.english_wins() || r.mixed_wins();
        if chose != guessed {
            self.habit.english = (self.habit.english + if chose { 0.5 } else { -0.5 }).clamp(-5.0, -1.0);
            self.save_habit();
        }
    }

    /// Follow the user's habit. Ambiguous input barely moves it; clear input moves it more.
    fn learn_scheme(&mut self, input: &str) {
        let Some(id) = &self.reader.shuang_schema else { return };
        let e = self.reader.detector.log_odds(QUANPIN, id, input);
        let sign = if self.mode == Mode::Quanpin { 1.0 } else { -1.0 };
        // Only evidence that agrees with what was committed counts, plus a small nudge for the choice.
        let step = (e * sign).clamp(0.0, 3.0) * sign * 0.5 + 0.1 * sign;
        self.habit.scheme = (self.habit.scheme * 0.9 + step).clamp(-6.0, 6.0);
        self.save_habit();
    }

    fn save_habit(&self) {
        // Losing this file only costs a few keystrokes of re-learning.
        let _ = std::fs::write(&self.habit_file, format!("{:.3} {:.3}\n", self.habit.scheme, self.habit.english));
    }

    pub fn habit(&self) -> Habit {
        self.habit
    }

    pub fn set_habit(&mut self, h: Habit) {
        self.habit = h;
    }

    /// A key for the composition: every session while nothing is chosen yet, else only the one in use.
    fn both(&mut self, code: i32) {
        if self.locked {
            self.rime.key(self.session(self.mode), code);
            return;
        }
        for s in [self.quan].into_iter().chain(self.gram).chain(self.shuang) {
            self.rime.key(s, code);
        }
    }

    pub fn key(&mut self, key: Key) -> Response {
        let composing = self.composing();
        let r = self.key_inner(key);
        if !r.commit.is_empty() {
            let text = r.commit.clone();
            self.remember(&text);
        } else if !r.handled && !composing {
            match key {
                Key::Char(c) => self.remember(&c.to_string()),
                Key::Space => self.remember(" "),
                Key::Backspace => {
                    self.history.pop();
                    self.lm_state = None;
                }
                Key::Enter | Key::Left | Key::Right | Key::Escape | Key::PageUp | Key::PageDown => self.forget(),
            }
        }
        r
    }

    fn key_inner(&mut self, key: Key) -> Response {
        let composing = self.composing();
        let done = |commit: String| Response { handled: true, commit };
        if !composing && !matches!(key, Key::Char(c) if c.is_ascii_alphabetic()) {
            self.after_english = false;
        }
        match key {
            // A capital means Latin text. Not after a partial selection: that text would be lost.
            Key::Char(c) if c.is_ascii_uppercase() && !self.locked => {
                let mut raw = self.input();
                raw.push(c);
                self.reset();
                self.latin = Some(raw);
                self.refresh();
                done(String::new())
            }
            Key::Char(c) if self.latin.is_some() && c.is_ascii_alphanumeric() => {
                self.latin.as_mut().unwrap().push(c);
                self.refresh();
                done(String::new())
            }
            Key::Char(c) if c.is_ascii_lowercase() || (composing && c == '\'' && self.latin.is_none()) => {
                self.both(c as i32);
                self.refresh();
                done(String::new())
            }
            Key::Char(c) if composing && ('1'..='9').contains(&c) => {
                let i = c as usize - '1' as usize;
                if i >= self.page_size {
                    return done(String::new());
                }
                let at = self.page_no() * self.page_size + i;
                done(self.choose(at))
            }
            Key::Char('=') if composing => self.key(Key::PageDown),
            Key::Char('-') if composing => self.key(Key::PageUp),
            // Punctuation: finish the composition with the highlighted candidate first.
            Key::Char(c) if c.is_ascii_punctuation() => {
                let mut out = String::new();
                if composing {
                    out = self.choose(self.highlight);
                    if self.composing() {
                        let s = self.session(self.mode);
                        self.rime.commit_composition(s);
                        out += &self.rime.take_commit(s).unwrap_or_default();
                        self.reset();
                    }
                }
                self.after_english = false;
                if self.ascii_punct {
                    if out.is_empty() {
                        return Response::default();
                    }
                    out.push(c);
                    return done(out);
                }
                // One session owns punctuation so paired quotes stay in step.
                let handled = self.rime.key(self.quan, c as i32);
                match self.rime.take_commit(self.quan) {
                    Some(t) => out += &t,
                    None if !handled && !out.is_empty() => out.push(c),
                    None => {}
                }
                Response { handled: handled || !out.is_empty(), commit: out }
            }
            Key::Char(c) => {
                if !composing {
                    return Response::default();
                }
                let mut out = self.input();
                self.reset();
                out.push(c);
                done(out)
            }
            _ if !composing => Response::default(),
            Key::Space => done(self.choose(self.highlight)),
            Key::Enter => {
                let raw = self.input();
                self.reset();
                done(raw)
            }
            Key::Escape => {
                self.reset();
                done(String::new())
            }
            Key::Backspace => {
                if let Some(mut raw) = self.latin.take() {
                    raw.pop();
                    if raw.bytes().all(|b| b.is_ascii_lowercase()) {
                        // The capital is gone: this may be pinyin again.
                        for b in raw.bytes() {
                            self.both(b as i32);
                        }
                    } else {
                        self.latin = Some(raw);
                    }
                } else {
                    self.both(0xff08);
                }
                if self.composing() {
                    self.refresh();
                } else {
                    self.reset();
                }
                done(String::new())
            }
            Key::Right => {
                self.highlight = (self.highlight + 1).min(self.list.len().saturating_sub(1));
                self.grow();
                done(String::new())
            }
            Key::Left => {
                self.highlight = self.highlight.saturating_sub(1);
                done(String::new())
            }
            Key::PageDown => {
                self.grow();
                let next = (self.page_no() + 1) * self.page_size;
                if next < self.list.len() {
                    self.highlight = next;
                }
                self.grow();
                done(String::new())
            }
            Key::PageUp => {
                self.highlight = self.page_no().saturating_sub(1) * self.page_size;
                done(String::new())
            }
        }
    }

    /// Keep at least one page loaded beyond the visible one.
    fn grow(&mut self) {
        let want = (self.page_no() + 2) * self.page_size;
        if self.list.len() < want {
            let h = self.highlight;
            self.fill(want);
            self.highlight = h.min(self.list.len().saturating_sub(1));
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        for s in [self.quan, self.side[0], self.side[1]].into_iter().chain(self.gram).chain(self.shuang) {
            self.rime.destroy(s);
        }
    }
}
