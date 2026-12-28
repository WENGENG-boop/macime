//! Speech to text: record from the microphone, and have an OpenAI-compatible service
//! (POST {base}/audio/transcriptions) or OpenRouter write it down. Nothing is recorded or sent
//! unless the user holds the key, or tries it in the settings window; the recording is only ever
//! in memory.
//!
//! The services take whole recordings only. For text that comes while one speaks, `Live` sends the
//! sentence so far again and again, and starts a new recording at each pause.
//!
//! The services are in data/user/voice.txt as `name value` lines, keys encrypted (see net.rs).
use crate::hotkey::Hotkey;
use crate::net::{lock, one_line, send, target, unlock, BUSY};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

pub const OPENROUTER: &str = "https://openrouter.ai/api/v1";
const CALL: &str = "audio/transcriptions";
/// Said in Chinese only: steers models that would otherwise write traditional characters.
const PROMPT: &str = "以下是普通话的句子，用简体中文和标点。";

pub const RATE: u32 = 16000;
/// Samples per level, and so per picture of the sound: 40 ms.
pub const BLOCK: usize = 640;
/// Services stop answering after about a minute of work, and one utterance is never this long.
pub const LONGEST: f32 = 180.0;
/// "你好，明天见。" in a computer's voice, to test a service with: 16 kHz, 16 bits, one channel.
const HELLO: &[u8] = include_bytes!("hello.pcm");
/// Below this level all along, nobody spoke.
const SILENT: f32 = 0.16;

/// Language names in the settings, and what the service is told.
pub const LANGUAGES: [(&str, &str); 3] = [("自动", ""), ("中文", "zh"), ("英文", "en")];

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Service {
    pub url: String,
    pub key: String,
    pub model: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Voice {
    /// The key to hold while speaking.
    pub hotkey: Hotkey,
    /// OpenRouter, or else the user's own service.
    pub router: bool,
    /// Position in LANGUAGES.
    pub language: usize,
    /// OpenRouter first, then the user's own. The address of the first is fixed.
    pub services: [Service; 2],
}

impl Default for Voice {
    fn default() -> Voice {
        let router = Service { url: OPENROUTER.into(), key: String::new(), model: "openai/gpt-4o-mini-transcribe".into() };
        Voice { hotkey: Hotkey::default(), router: true, language: 0, services: [router, Service::default()] }
    }
}

pub fn file(root: &Path) -> PathBuf {
    root.join("data/user/voice.txt")
}

impl Voice {
    pub fn load(file: &Path) -> Voice {
        let mut v = Voice::default();
        for line in std::fs::read_to_string(file).unwrap_or_default().lines() {
            let Some((name, value)) = line.split_once(' ') else { continue };
            let value = value.trim();
            let n = value.parse::<usize>().ok();
            match name {
                "hotkey" => v.hotkey = Hotkey::parse(value).unwrap_or(v.hotkey),
                "router" => v.router = n != Some(0),
                "language" => v.language = n.filter(|n| *n < LANGUAGES.len()).unwrap_or(0),
                "router_key" => v.services[0].key = unlock(value).unwrap_or_default(),
                "router_model" => v.services[0].model = value.into(),
                "url" => v.services[1].url = value.into(),
                "key" => v.services[1].key = unlock(value).unwrap_or_default(),
                "model" => v.services[1].model = value.into(),
                _ => {}
            }
        }
        v
    }

    pub fn save(&self, file: &Path) -> std::io::Result<()> {
        let hide = |key: &str| {
            let key = one_line(key);
            if key.is_empty() { Ok(key) } else { lock(&key).ok_or(std::io::Error::from(std::io::ErrorKind::Other)) }
        };
        let [r, own] = &self.services;
        let text = format!(
            "hotkey {}\nrouter {}\nlanguage {}\nrouter_key {}\nrouter_model {}\nurl {}\nkey {}\nmodel {}\n",
            self.hotkey.text(),
            self.router as u8,
            self.language,
            hide(&r.key)?,
            one_line(&r.model),
            one_line(&own.url),
            hide(&own.key)?,
            one_line(&own.model)
        );
        let tmp = file.with_extension("tmp3");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, file)
    }

    pub fn service(&self) -> &Service {
        &self.services[!self.router as usize]
    }

    /// What is still missing, to show to the user. A service of one's own may need no key.
    pub fn missing(&self) -> Option<&'static str> {
        let s = self.service();
        if self.router && s.key.trim().is_empty() {
            Some("还没有填密钥")
        } else if target(&s.url, CALL).is_none() {
            Some("还没有填接口地址，或地址不对")
        } else if s.model.trim().is_empty() {
            Some("还没有填模型")
        } else {
            None
        }
    }

    /// What was said, as one line (empty if nothing), or what went wrong. Blocks for as long as it
    /// takes.
    pub fn write_down(&self, samples: &[i16]) -> Result<String, String> {
        self.ask(samples, 75)
    }

    /// Does the service work? Sends it a short recording that comes with macime.
    pub fn try_out(&self) -> Result<String, String> {
        let hello: Vec<i16> = HELLO.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        let text = self.ask(&hello, 30)?;
        if text.is_empty() { Err("服务有回答，但没听出字".into()) } else { Ok(text) }
    }

    fn ask(&self, samples: &[i16], wait: i32) -> Result<String, String> {
        if let Some(m) = self.missing() {
            return Err(m.into());
        }
        let s = self.service();
        let to = target(&s.url, CALL).ok_or("接口地址不对")?;
        let language = LANGUAGES[self.language].1;
        let mut fields = vec![("model", one_line(&s.model)), ("response_format", "json".into())];
        if !language.is_empty() {
            fields.push(("language", language.into()));
        }
        if language == "zh" {
            fields.push(("prompt", PROMPT.into()));
        }
        let (kind, body) = form(&fields, &wav(samples));
        let reply = send(&to, &one_line(&s.key), Some((&kind, &body)), wait)?;
        let v: serde_json::Value = serde_json::from_slice(&reply).map_err(|_| "看不懂服务的回答")?;
        Ok(tidy(&unmarked(v["text"].as_str().ok_or("看不懂服务的回答")?)))
    }
}

/// OpenRouter's public list of speech models: id and name, free ones first. Needs no key.
pub fn models() -> Result<Vec<(String, String)>, String> {
    let mut to = target(OPENROUTER, "models").ok_or("接口地址不对")?;
    // The list under audio/transcriptions leaves out the free ones.
    to.path += "?output_modalities=transcription";
    let list = model_list(&send(&to, "", None, 20)?);
    if list.is_empty() { Err("看不懂模型列表".into()) } else { Ok(list) }
}

fn model_list(reply: &[u8]) -> Vec<(String, String)> {
    let v: serde_json::Value = serde_json::from_slice(reply).unwrap_or_default();
    let list = v["data"].as_array().cloned().unwrap_or_default();
    let mut list: Vec<_> = list
        .iter()
        .filter_map(|m| {
            let id = one_line(m["id"].as_str()?);
            let name = m["name"].as_str().map_or(id.clone(), one_line);
            // Batch models answer hours later.
            (!id.is_empty() && !id.ends_with(":batch")).then_some((id, name))
        })
        .collect();
    list.sort_by_key(|m| !m.0.ends_with(":free"));
    list
}

/// Without the marks some models put in: who speaks, <|speaker:0|>, and with it the mood, [平静].
fn unmarked(s: &str) -> String {
    let cut = |s: &str, open: &str, close: &str, longest: usize| {
        let (mut out, mut rest) = (String::new(), s);
        while let Some((before, after)) = rest.split_once(open) {
            out += before;
            match after.split_once(close) {
                Some((mark, on)) if mark.chars().count() <= longest => rest = on,
                _ => {
                    out += open;
                    rest = after;
                }
            }
        }
        out + rest
    };
    let plain = cut(s, "<|", "|>", 40);
    // Brackets may have been said, unless the model is one that makes marks.
    if plain == s { plain } else { cut(&plain, "[", "]", 12) }
}

/// One line: a line end would send a chat message half way. No space between Chinese characters.
fn tidy(s: &str) -> String {
    let mut out = String::new();
    for part in s.split(|c: char| c.is_whitespace() || c.is_control()).filter(|p| !p.is_empty()) {
        if out.chars().last().is_some_and(|c| c.is_ascii()) || (!out.is_empty() && part.starts_with(|c: char| c.is_ascii_alphanumeric())) {
            out.push(' ');
        }
        out += part;
    }
    out
}

fn wav(samples: &[i16]) -> Vec<u8> {
    let bytes = samples.len() as u32 * 2;
    let mut w = Vec::with_capacity(44 + bytes as usize);
    w.extend(b"RIFF");
    w.extend((36 + bytes).to_le_bytes());
    w.extend(b"WAVEfmt ");
    w.extend(16u32.to_le_bytes());
    w.extend(1u16.to_le_bytes()); // PCM
    w.extend(1u16.to_le_bytes()); // one channel
    w.extend(RATE.to_le_bytes());
    w.extend((RATE * 2).to_le_bytes());
    w.extend(2u16.to_le_bytes());
    w.extend(16u16.to_le_bytes());
    w.extend(b"data");
    w.extend(bytes.to_le_bytes());
    samples.iter().for_each(|s| w.extend(s.to_le_bytes()));
    w
}

/// multipart/form-data: the type to announce, and the body.
fn form(fields: &[(&str, String)], audio: &[u8]) -> (String, Vec<u8>) {
    let mut mark = String::from("macime-7d1f0c52b9e84a36");
    while audio.windows(mark.len()).any(|w| w == mark.as_bytes()) {
        mark.push('x');
    }
    let mut b = vec![];
    for (name, value) in fields {
        b.extend(format!("--{mark}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").bytes());
    }
    b.extend(format!("--{mark}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"speech.wav\"\r\nContent-Type: audio/wav\r\n\r\n").bytes());
    b.extend(audio);
    b.extend(format!("\r\n--{mark}--\r\n").bytes());
    (format!("multipart/form-data; boundary={mark}"), b)
}

/// How loud a block sounds, 0 to 1: from a quiet room to speaking up close.
pub fn level(block: &[i16]) -> f32 {
    let sum: f64 = block.iter().map(|s| (*s as f64).powi(2)).sum();
    let db = 10.0 * (sum / block.len().max(1) as f64 / 32768f64.powi(2)).max(1e-10).log10();
    ((db as f32 + 55.0) / 40.0).clamp(0.0, 1.0)
}

#[derive(Default)]
struct Heard {
    samples: Vec<i16>,
    levels: Vec<f32>,
    /// When the first of them came.
    began: Option<Instant>,
    failed: bool,
}

impl Heard {
    fn add(&mut self, block: &[i16]) {
        self.samples.extend_from_slice(block);
        self.levels.push(level(block));
        self.began.get_or_insert_with(Instant::now);
    }
}

/// The microphone, from start() until this is dropped.
pub struct Recorder {
    heard: Arc<Mutex<Heard>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    pub since: Instant,
}

impl Recorder {
    /// Opening the microphone can take a moment, so that too is done on the thread.
    pub fn start() -> Recorder {
        let (heard, stop) = (Arc::new(Mutex::new(Heard::default())), Arc::new(AtomicBool::new(false)));
        let (h, s) = (heard.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            let done = match std::env::var("MACIME_MIC") {
                Ok(wav) => play_in(&h, &s, &wav),
                Err(_) => unsafe { listen(&h, &s) },
            };
            if done.is_none() {
                h.lock().unwrap().failed = true;
            }
        });
        Recorder { heard, stop, thread: Some(thread), since: Instant::now() }
    }

    pub fn failed(&self) -> bool {
        self.heard.lock().unwrap().failed
    }

    /// The last `n` levels, oldest first, and the number of the first of them.
    pub fn levels(&self, n: usize) -> (usize, Vec<f32>) {
        let h = self.heard.lock().unwrap();
        let from = h.levels.len().saturating_sub(n);
        (from, h.levels[from..].to_vec())
    }

    /// How many levels ago, by the clock, the last level was: 0 to about 1.
    pub fn lag(&self) -> f32 {
        let h = self.heard.lock().unwrap();
        let time = h.began.map_or(0.0, |b| b.elapsed().as_secs_f32() * RATE as f32 / BLOCK as f32 + 1.0);
        (time - h.levels.len() as f32).clamp(0.0, 2.0)
    }

    /// Samples of these blocks; those after the last whole block too when `to` is the last.
    fn samples(&self, from: usize, to: usize) -> Vec<i16> {
        let h = self.heard.lock().unwrap();
        let end = if to >= h.levels.len() { h.samples.len() } else { (to * BLOCK).min(h.samples.len()) };
        h.samples[(from * BLOCK).min(end)..end].to_vec()
    }
    fn close(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.close();
    }
}

/// A stretch of speech between two pauses.
#[derive(Default)]
struct Part {
    text: String,
    /// Number of the request that `text` came from: answers can overtake each other.
    from: u64,
    /// The whole of it has been written down, or never will be.
    done: bool,
}

struct Answer {
    part: usize,
    number: u64,
    last: bool,
    got: Result<String, String>,
}

/// Speech that turns into text while it goes on. Call poll() often; text() is what is known so far,
/// and it can change up to the end.
pub struct Live {
    voice: Voice,
    pub rec: Recorder,
    parts: Vec<Part>,
    /// First block of the part now being spoken, and the end of what was sent of it.
    begin: usize,
    sent: usize,
    sent_at: Option<Instant>,
    number: u64,
    /// Requests on their way.
    out: usize,
    ended: bool,
    failures: usize,
    error: Option<String>,
    answers: (mpsc::Sender<Answer>, mpsc::Receiver<Answer>),
}

/// OpenRouter takes 20 requests a minute for its free models: when the last ones went out.
static SENT: Mutex<Vec<Instant>> = Mutex::new(Vec::new());

/// How long to leave between two looks at the unfinished sentence.
fn gap(free: bool, last_minute: usize) -> Duration {
    Duration::from_millis(match (free, last_minute) {
        (false, _) => 800,
        (true, 0..=8) => 1200,
        (true, 9..=14) => 4500,
        // Keep the rest for finished sentences.
        (true, _) => 60_000,
    })
}

/// Below this level is a pause: above the noise of the room, which is there all the time.
fn quiet(levels: &[f32]) -> f32 {
    let mut l = levels[levels.len().saturating_sub(250)..].to_vec();
    l.sort_by(f32::total_cmp);
    l.get(l.len() / 5).map_or(SILENT, |noise| noise + 0.12).clamp(SILENT, 0.45)
}

/// Where to end the part made of these levels: at a pause, or before it gets too long.
fn cut(levels: &[f32], quiet: f32) -> Option<usize> {
    let n = levels.len();
    let pause = levels.iter().rev().take_while(|l| **l <= quiet).count();
    if (n >= 100 && pause >= 22) || (n >= 500 && pause >= 6) {
        return Some(n - pause / 2);
    }
    // Nobody pauses: take the quietest moment of the last three seconds.
    (n >= 700).then(|| (n - 75..n).min_by(|a, b| levels[*a].total_cmp(&levels[*b])).unwrap_or(n))
}

impl Live {
    pub fn start(voice: &Voice) -> Live {
        Live::with(voice, Recorder::start())
    }

    fn with(voice: &Voice, rec: Recorder) -> Live {
        Live {
            voice: voice.clone(),
            rec,
            parts: vec![Part::default()],
            begin: 0,
            sent: 0,
            sent_at: None,
            number: 0,
            out: 0,
            ended: false,
            failures: 0,
            error: None,
            answers: mpsc::channel(),
        }
    }

    fn ask(&mut self, to: usize, last: bool) {
        let samples = self.rec.samples(self.begin, to);
        self.number += 1;
        self.out += 1;
        self.sent = to;
        self.sent_at = Some(Instant::now());
        SENT.lock().unwrap().push(Instant::now());
        let (voice, tx, part, number) = (self.voice.clone(), self.answers.0.clone(), self.parts.len() - 1, self.number);
        std::thread::spawn(move || {
            let mut got = voice.write_down(&samples);
            // A finished part is worth waiting for.
            for wait in [3, 8, 20] {
                if !last || got != Err(BUSY.into()) {
                    break;
                }
                std::thread::sleep(Duration::from_secs(wait));
                got = voice.write_down(&samples);
            }
            let _ = tx.send(Answer { part, number, last, got });
        });
    }

    fn take(&mut self, a: Answer) {
        self.out -= 1;
        let p = &mut self.parts[a.part];
        p.done |= a.last;
        match a.got {
            Ok(text) => {
                self.failures = 0;
                if a.number > p.from && !text.is_empty() {
                    (p.from, p.text) = (a.number, text);
                }
            }
            Err(e) if a.last => self.error = Some(e),
            Err(e) if e == BUSY => {}
            Err(e) => {
                // A wrong key will not get better: say so while the user is still speaking.
                self.failures += 1;
                if self.failures > 1 {
                    self.error = Some(e);
                    self.end();
                }
            }
        }
    }

    pub fn poll(&mut self) {
        while let Ok(a) = self.answers.1.try_recv() {
            self.take(a);
        }
        if self.ended {
            return;
        }
        if self.rec.failed() {
            self.error = Some(NO_MICROPHONE.into());
            return self.end();
        }
        let (_, all) = self.rec.levels(usize::MAX);
        let quiet = quiet(&all);
        let loud = |l: &[f32]| l.iter().filter(|l| **l > quiet).count();
        let now = &all[self.begin..];
        if loud(now) < 3 {
            // Nothing said yet: leave the silence out.
            if now.len() > 50 {
                self.begin = all.len() - 10;
                self.sent = self.begin;
            }
            return;
        }
        if let Some(n) = cut(now, quiet) {
            self.ask(self.begin + n, true);
            self.begin += n;
            self.parts.push(Part::default());
            return;
        }
        let fresh = loud(&all[self.sent..]);
        let pausing = all.iter().rev().take_while(|l| **l <= quiet).count() >= 10;
        let enough = if self.sent == self.begin { 12 } else { 5 };
        if self.out < 3 && (fresh >= enough || (fresh > 0 && pausing)) {
            let mut sent = SENT.lock().unwrap();
            sent.retain(|t| t.elapsed().as_secs() < 60);
            let gap = gap(self.voice.service().model.ends_with(":free"), sent.len());
            drop(sent);
            if self.sent_at.is_none_or(|t| t.elapsed() >= gap) {
                self.ask(all.len(), false);
            }
        }
    }

    /// Stop listening; what is still missing of the text comes a little later.
    pub fn end(&mut self) {
        if std::mem::replace(&mut self.ended, true) {
            return;
        }
        self.rec.close();
        let (_, all) = self.rec.levels(usize::MAX);
        let quiet = quiet(&all);
        let spoken = all[self.begin.min(all.len())..].iter().filter(|l| **l > quiet).count() >= 3;
        if self.error.is_none() && spoken {
            self.ask(all.len(), true);
        } else {
            if self.error.is_none() && self.parts.len() == 1 {
                self.error = Some(if self.rec.since.elapsed().as_millis() < 700 { "太短了，按住说完再松开" } else { "没有听到声音，看看麦克风" }.into());
            }
            self.parts.last_mut().unwrap().done = true;
        }
    }

    /// Somebody spoke: something was sent.
    pub fn heard(&self) -> bool {
        self.number > 0
    }

    pub fn ended(&self) -> bool {
        self.ended
    }

    /// Nothing more will come.
    pub fn done(&self) -> bool {
        self.ended && self.parts.iter().all(|p| p.done)
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn text(&self) -> String {
        let all: Vec<&str> = self
            .parts
            .iter()
            // The services end every recording with a full stop, also in the middle of a sentence.
            .map(|p| if p.done { p.text.as_str() } else { p.text.trim_end_matches(|c: char| "。，、？！….,?!".contains(c)) })
            .collect();
        tidy(&all.join("\n"))
    }
}

pub const NO_MICROPHONE: &str = "打不开麦克风，看看有没有接好、系统是否允许";

/// Samples of a recording as wav() writes it.
pub fn unwav(file: &str) -> Option<Vec<i16>> {
    let b = std::fs::read(file).ok()?;
    let at = b.windows(4).position(|w| w == b"data")? + 8;
    Some(b.get(at..)?.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect())
}

/// For tests: a recording (MACIME_MIC) in place of the microphone, then silence.
fn play_in(heard: &Mutex<Heard>, stop: &AtomicBool, wav: &str) -> Option<()> {
    let sound = unwav(wav)?;
    let (began, mut n) = (Instant::now(), 0);
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(std::time::Duration::from_millis(5));
        while began.elapsed().as_millis() as usize >= (n + 1) * 40 {
            let mut block = sound.iter().copied().skip(n * BLOCK).take(BLOCK).collect::<Vec<_>>();
            block.resize(BLOCK, 0);
            heard.lock().ok()?.add(&block);
            n += 1;
        }
    }
    Some(())
}

/// Fill `heard` until told to stop. None: the microphone cannot be used.
unsafe fn listen(heard: &Mutex<Heard>, stop: &AtomicBool) -> Option<()> {
    let format = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: 1,
        nSamplesPerSec: RATE,
        nAvgBytesPerSec: RATE * 2,
        nBlockAlign: 2,
        wBitsPerSample: 16,
        cbSize: 0,
    };
    let ready: HANDLE = CreateEventW(None, false, false, None).ok()?;
    let mut mic = HWAVEIN::default();
    // The microphone chosen in Windows, at this rate whatever its own is.
    if waveInOpen(Some(&mut mic), WAVE_MAPPER, &format, ready.0 as usize, 0, CALLBACK_EVENT) != 0 {
        let _ = CloseHandle(ready);
        return None;
    }
    let size = std::mem::size_of::<WAVEHDR>() as u32;
    let mut sound = vec![[0i16; BLOCK]; 8];
    let mut parts: Vec<WAVEHDR> = sound
        .iter_mut()
        .map(|b| WAVEHDR { lpData: windows::core::PSTR(b.as_mut_ptr() as _), dwBufferLength: BLOCK as u32 * 2, ..Default::default() })
        .collect();
    let mut ok = true;
    for p in parts.iter_mut() {
        ok &= waveInPrepareHeader(mic, p, size) == 0 && waveInAddBuffer(mic, p, size) == 0;
    }
    ok &= waveInStart(mic) == 0;
    let (mut next, mut last) = (0, Instant::now());
    while ok && !stop.load(Ordering::Relaxed) {
        WaitForSingleObject(ready, 50);
        // The driver writes to the header behind our back.
        while std::ptr::read_volatile(&parts[next]).dwFlags & WHDR_DONE != 0 {
            let n = (parts[next].dwBytesRecorded as usize / 2).min(BLOCK);
            let block = std::slice::from_raw_parts(parts[next].lpData.0 as *const i16, n);
            if let Ok(mut h) = heard.lock() {
                h.add(block);
            }
            parts[next].dwBytesRecorded = 0;
            ok &= waveInAddBuffer(mic, &mut parts[next], size) == 0;
            next = (next + 1) % parts.len();
            last = Instant::now();
        }
        // Unplugged: nothing comes any more.
        ok &= last.elapsed().as_secs() < 3;
    }
    waveInReset(mic);
    if ok {
        // What was said up to the moment the key was let go is in blocks not yet full.
        for i in 0..parts.len() {
            let p = &parts[(next + i) % parts.len()];
            let n = (p.dwBytesRecorded as usize / 2).min(BLOCK);
            if n > 0 {
                heard.lock().ok()?.samples.extend_from_slice(std::slice::from_raw_parts(p.lpData.0 as *const i16, n));
            }
        }
    }
    for p in parts.iter_mut() {
        waveInUnprepareHeader(mic, p, size);
    }
    waveInClose(mic);
    let _ = CloseHandle(ready);
    ok.then_some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::tests::serve;

    fn tone(seconds: f32) -> Vec<i16> {
        (0..(seconds * RATE as f32) as usize).map(|i| ((i as f32 * 0.17).sin() * 8000.0) as i16).collect()
    }

    #[test]
    fn keys_are_not_stored_as_typed() {
        let f = std::env::temp_dir().join(format!("macime-voice-{}.txt", std::process::id()));
        let mut v = Voice { hotkey: Hotkey { mods: 3, vk: 0x20 }, router: false, language: 1, ..Default::default() };
        v.services[0].key = "sk-or-secret".into();
        v.services[1] = Service { url: "http://localhost:8000/v1".into(), key: "secret2".into(), model: "whisper-1".into() };
        v.save(&f).unwrap();
        let (text, back) = (std::fs::read_to_string(&f).unwrap(), Voice::load(&f));
        let _ = std::fs::remove_file(&f);
        assert!(!text.contains("secret"));
        assert_eq!(back, v);
        assert_eq!(back.service().model, "whisper-1");
    }

    #[test]
    fn says_what_is_missing() {
        let mut v = Voice::default();
        assert!(v.missing().unwrap().contains("密钥"));
        v.services[0].key = "k".into();
        assert_eq!(v.missing(), None);
        v.router = false;
        assert!(v.missing().unwrap().contains("地址"));
        v.services[1].url = "http://localhost:8000".into();
        assert!(v.missing().unwrap().contains("模型"));
        // Bad values and an unknown key number keep the defaults.
        let f = std::env::temp_dir().join(format!("macime-voice-bad-{}.txt", std::process::id()));
        std::fs::write(&f, "hotkey 9 x\nlanguage 7\nkey zz\nrouter 1\n").unwrap();
        let got = Voice::load(&f);
        let _ = std::fs::remove_file(&f);
        assert_eq!(got, Voice::default());
    }

    #[test]
    fn one_clean_line() {
        assert_eq!(tidy(" 你好。\n明天见 "), "你好。明天见");
        assert_eq!(tidy("see you\r\ntomorrow"), "see you tomorrow");
        assert_eq!(tidy("我用 Rust\n写的"), "我用 Rust 写的");
        assert_eq!(tidy(" \n"), "");
        let u = |s: &str| tidy(&unmarked(s));
        assert_eq!(u("<|speaker:0|> [平静]你好，[笑]三点见。"), "你好，三点见。");
        assert_eq!(unmarked("数组 a[0] 和 <| 保留"), "数组 a[0] 和 <| 保留");
    }

    /// Needs a microphone: cargo test -p ui --lib microphone -- --ignored --nocapture
    #[test]
    #[ignore]
    fn microphone_delay() {
        for _ in 0..3 {
            let r = Recorder::start();
            std::thread::sleep(std::time::Duration::from_millis(1800));
            let h = r.heard.lock().unwrap();
            println!("first sound after {:?}, {} blocks, failed {}", h.began.map(|b| b - r.since), h.levels.len(), h.failed);
        }
    }

    #[test]
    fn loudness() {
        assert_eq!(level(&[0; BLOCK]), 0.0);
        assert!(level(&tone(0.04)) > 0.8);
        assert!(level(&[20; BLOCK]) < SILENT);
    }

    #[test]
    fn cuts_at_pauses() {
        let said = |loud: usize, still: usize| [vec![0.6; loud], vec![0.05; still]].concat();
        assert_eq!(cut(&said(60, 22), SILENT), None, "too short to be worth it");
        assert_eq!(cut(&said(90, 10), SILENT), None, "only a breath");
        assert_eq!(cut(&said(90, 22), SILENT), Some(101));
        assert_eq!(cut(&said(500, 6), SILENT), Some(503));
        let mut on = vec![0.6; 700];
        on[660] = 0.4;
        assert_eq!(cut(&on, SILENT), Some(660));
        // A fan runs all the time, and is not speech.
        let room = [vec![0.3; 60], vec![0.7; 60]].concat();
        assert!(quiet(&room) > 0.3 && quiet(&room) < 0.7);
        assert_eq!(quiet(&[]), SILENT);
    }

    #[test]
    fn keeps_to_the_limit_of_free_models() {
        // Speaking for a minute without end: at most 15 looks, which leaves 5 for whole sentences.
        let (mut at, mut sent) = (0, vec![]);
        while at < 60_000 {
            sent.push(at);
            at += gap(true, sent.len()).as_millis() as u64;
        }
        assert!((10..=15).contains(&sent.len()), "{}", sent.len());
    }

    #[test]
    fn later_answers_win() {
        let v = Voice::default();
        let mut l = Live::with(&v, Recorder { heard: Default::default(), stop: Default::default(), thread: None, since: Instant::now() });
        l.parts.push(Part::default());
        l.out = 9;
        let mut say = |part, number, last, got: Result<&str, &str>| {
            l.take(Answer { part, number, last, got: got.map(String::from).map_err(String::from) });
            l.text()
        };
        assert_eq!(say(0, 1, false, Ok("你好。")), "你好");
        assert_eq!(say(0, 3, true, Ok("你好，明天见。")), "你好，明天见。");
        assert_eq!(say(0, 2, false, Ok("你好明")), "你好，明天见。");
        assert_eq!(say(1, 4, false, Ok("带上电脑。")), "你好，明天见。带上电脑");
        // Too many requests in between, and a last one that heard nothing: keep what there is.
        assert_eq!(say(1, 5, false, Err(BUSY)), "你好，明天见。带上电脑");
        assert_eq!(say(1, 6, true, Ok("")), "你好，明天见。带上电脑。");
        assert!(l.error().is_none());
    }

    #[test]
    fn lists_models() {
        let l = model_list(br#"{"data":[{"id":"a/b","name":"A: B"},{"id":"c"},{"name":"no id"},{"id":"d:batch"},{"id":"e:free"}]}"#);
        assert_eq!(l, [("e:free".to_string(), "e:free".to_string()), ("a/b".to_string(), "A: B".to_string()), ("c".into(), "c".into())]);
        assert!(model_list(b"<html>").is_empty());
    }

    #[test]
    fn talks_to_a_service() {
        let (url, t) = serve("200 OK", serde_json::json!({ "text": " 明天见。\n" }).to_string());
        let mut v = Voice { router: false, language: 1, ..Default::default() };
        v.services[1] = Service { url, key: "k1".into(), model: "m".into() };
        let said = tone(0.5);
        assert_eq!(v.write_down(&said).as_deref(), Ok("明天见。"));
        let got = t.join().unwrap();
        let text = String::from_utf8_lossy(&got);
        assert!(text.starts_with("POST /v1/audio/transcriptions HTTP/1.1\r\n"));
        assert!(text.contains("Authorization: Bearer k1\r\n"));
        assert!(text.contains("Content-Type: multipart/form-data; boundary="));
        for (name, value) in [("model", "m"), ("language", "zh"), ("response_format", "json"), ("prompt", PROMPT)] {
            assert!(text.contains(&format!("name=\"{name}\"\r\n\r\n{value}\r\n")), "{name}");
        }
        let at = got.windows(4).position(|w| w == b"RIFF").unwrap();
        assert_eq!(&got[at..at + 44 + said.len() * 2], &wav(&said)[..]);
    }
}
