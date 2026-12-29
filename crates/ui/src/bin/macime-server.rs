#![windows_subsystem = "windows"]
//! macime-server: the one process that holds the dictionary, the model and the user's data, and
//! draws the candidate bar. The text service DLL inside each application talks to it over a
//! named pipe that only this user (and sandboxed apps of this user) can open.
//!
//!   macime-server            run (exits at once if one is already running)
//!   macime-server --enable   add macime to this user's input methods, and start at sign-in
//!   macime-server --disable  undo that
//!   macime-server --quit     close the server and the settings window, and wait until they are gone
use engine::predict::Predictor;
use engine::{Engine, Key, Paths};
use ipc::{Reply, Request};
use std::cell::RefCell;
use std::path::PathBuf;
use std::time::SystemTime;
use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use ui::caret::Caret;
use ui::hotkey::{self, input, send, stroke, Tab};
use ui::settings::{self, Settings};
use ui::translate::{self, Service};
use ui::update::{self, News};
use ui::voice::{self, Live, Voice};
use ui::{Ink, Place, Popup, Renderer};
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Security::Authorization::*;
use windows::Win32::Security::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Pipes::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_JOB: u32 = WM_APP + 1;
const BADGE_TIMER: usize = 1;
const BADGE_MS: u32 = 1000;
/// A translation came back from its thread.
const WM_TRANSLATED: u32 = WM_APP + 2;
/// Waiting for the user to let go of Shift, Ctrl and the like before typing for them.
const TYPE_TIMER: usize = 2;
const ENTER_TIMER: usize = 3;
const NOTE_TIMER: usize = 4;
const NOTE_MS: u32 = 4000;
/// The key for speaking, or another one while speaking: see hotkey.rs.
const WM_VOICE: u32 = WM_APP + 3;
/// Listens, types and draws while speaking.
const VOICE_TIMER: usize = 5;
const VOICE_MS: u32 = 30;
/// Looks whether the voice settings have changed: the key has to work in any program at once.
const LOOK_TIMER: usize = 6;
const LOOK_MS: u32 = 1500;
/// A new word is shown once the program has said where it is, or without that after a moment.
const PLACE_TIMER: usize = 8;
const PLACE_MS: u32 = 60;
/// Looks whether the user clicked or went elsewhere after speaking: then Tab is theirs again.
const TAB_TIMER: usize = 7;
const TAB_MS: u32 = 40;
/// And so it is after a while.
const TAB_FOR: Duration = Duration::from_secs(120);
/// Requests came in while this window was busy with something else: look again soon.
const JOB_TIMER: usize = 9;
const JOB_MS: u32 = 10;
/// Whether there is a new version, as a boxed Found in the LPARAM.
const WM_NEWS: u32 = WM_APP + 4;
/// The user did something with the notice about it.
const WM_NOTICE: u32 = WM_APP + 5;
/// Not right after signing in; and when GitHub did not answer, not at once again.
const FIRST_LOOK: Duration = Duration::from_secs(120);
const LOOK_AGAIN: Duration = Duration::from_secs(3600);
type Found = std::result::Result<update::Found, String>;
/// Let go sooner than this, the key was tapped: it goes on until the next press.
const TAP: Duration = Duration::from_millis(350);

/// Speaking, from the press of the key to the last correction of the text.
struct Speech {
    live: Live,
    /// What of it stands before the caret now.
    shown: String,
    /// The window it is typed in: nothing is typed into another.
    window: HWND,
    tapped: bool,
    since: Instant,
    /// Since when we wait for the last words.
    waiting: Option<Instant>,
    /// The user typed, clicked or went elsewhere: what is before the caret is no longer ours.
    loose: bool,
    /// Enter was pressed: it comes after the last words.
    enter: bool,
    /// Tab was pressed: all is translated after the last words.
    translate: bool,
    /// Said just before and still there: translated along with this.
    before: String,
    /// Tab may translate this without the program's help.
    ours: bool,
    caret: Caret,
    /// Where the ink is drawn; it glides after the caret.
    ink: Option<(f32, f32)>,
}
/// Between the translation and Enter, for programs that take in text a moment later.
const ENTER_MS: u32 = 150;

/// A line on its way to English.
struct Translation {
    id: u64,
    /// The window it was typed in: nothing is typed into another.
    window: HWND,
    /// Characters before the caret to replace.
    count: usize,
    send: bool,
    english: Option<String>,
    /// What was said, if that is what is translated.
    said: Option<String>,
}

struct Job {
    conn: u64,
    req: Request,
    reply: mpsc::Sender<Reply>,
    /// When the request came in.
    at: Instant,
    /// Not a request: the application closed the pipe (it gave up waiting, or it is gone).
    gone: bool,
}

/// A key that waited this long for its turn is not waited for any more: the application gives up
/// after 400 ms (tsf pipe.rs), types the letter itself and leaves its composition. One that is
/// answered later than that but came sooner is caught when the application closes the pipe.
const STALE: Duration = Duration::from_millis(400);

struct Server {
    engine: Engine,
    draw: Renderer,
    popup: Popup,
    /// Where the bar is for the word being typed.
    place: Option<Place>,
    /// A new word has begun and `caret` is still that of the last one.
    unplaced: bool,
    /// How wide the bar usually gets, and for which page size and scale that is.
    usual: (usize, f32, i32),
    /// 中 or 英, shown for a moment after switching.
    badge: Popup,
    /// The English word hint, typing in English mode.
    hint: Popup,
    english: Option<Predictor>,
    /// What the hint on screen was made for, and what it says (typed letters, whole word).
    hint_for: Option<(bool, String, RECT)>,
    hint_said: Option<(String, String)>,
    /// Says how translating goes.
    note: Popup,
    service: Service,
    service_file: PathBuf,
    service_stamp: Option<SystemTime>,
    translation: Option<Translation>,
    translations: u64,
    translated: (mpsc::Sender<(u64, std::result::Result<String, String>)>, mpsc::Receiver<(u64, std::result::Result<String, String>)>),
    voice: Voice,
    voice_file: PathBuf,
    voice_stamp: Option<Option<SystemTime>>,
    ink: Popup,
    speech: Option<Speech>,
    /// What voice input typed last, where, and when.
    dictated: Option<(HWND, String, Instant)>,
    jobs: mpsc::Receiver<Job>,
    /// Which pipe connection (application thread) spoke last.
    last: u64,
    /// For tests, with a pipe of their own (MACIME_PIPE): stay busy this long after each key
    /// (MACIME_TEST_BUSY_MS), as on a computer with no time to spare.
    busy: Option<Duration>,
    caret: Option<RECT>,
    settings: Settings,
    settings_file: PathBuf,
    /// When the settings file was last written, as of the last look.
    stamp: Option<SystemTime>,
    root: PathBuf,
    user: PathBuf,
    /// When to ask for a new version; never in the project folder.
    look: Option<Instant>,
}

thread_local!(static SERVER: RefCell<Option<Server>> = const { RefCell::new(None) });
static WINDOW: AtomicIsize = AtomicIsize::new(0);

impl Server {
    /// Take up changes from the settings window, but never in the middle of a word.
    fn follow_settings(&mut self) {
        if self.engine.composing() {
            return;
        }
        let stamp = std::fs::metadata(&self.settings_file).and_then(|m| m.modified()).ok();
        if stamp != self.stamp {
            self.stamp = stamp;
            self.settings = Settings::load(&self.settings_file);
            self.apply_settings();
        }
    }

    fn apply_settings(&mut self) {
        let s = &self.settings;
        self.engine.page_size = s.page;
        self.engine.ascii_punct = !s.chinese_punct;
        self.engine.set_lm(s.smart);
        self.engine.set_stats(s.stats);
    }

    fn handle(&mut self, job: Job) {
        // The application does not wait for this any more, or is gone: it left its composition,
        // so leave ours too. Otherwise the candidates of a composition that is no longer there stay
        // on the screen, and the next letters are added to it.
        let stale = matches!(job.req, Request::Key { .. }) && job.at.elapsed() > STALE;
        if job.gone || stale {
            let _ = job.reply.send(Reply::default());
            if job.conn == self.last {
                self.hide_hint();
                self.engine.reset();
                self.show();
            }
            return;
        }
        if job.conn != self.last {
            // Another application: what was half typed there does not carry over, nor does context.
            self.hide_hint();
            self.stop_translation();
            self.engine.reset();
            self.engine.forget();
            self.caret = None;
            self.last = job.conn;
        }
        self.follow_settings();
        let mut reply = Reply::default();
        let key = matches!(job.req, Request::Key { .. });
        match job.req {
            Request::Key { vk, ch } => {
                self.stop_translation();
                self.badge.hide();
                self.hide_hint();
                let before = self.engine.composing();
                if let Some(key) = key_of(vk, ch) {
                    let r = self.engine.key(key);
                    reply.handled = r.handled;
                    reply.commit = r.commit;
                }
                if !before && self.engine.composing() {
                    self.unplaced = true;
                    unsafe {
                        SetTimer(HWND(WINDOW.load(Ordering::Relaxed) as _), PLACE_TIMER, PLACE_MS, None);
                    }
                }
            }
            Request::Before { text } => {
                let _ = job.reply.send(reply);
                if !self.engine.composing() {
                    self.engine.set_context(&text);
                }
                return;
            }
            Request::Caret { left, top, right, bottom } => {
                self.caret = Some(RECT { left, top, right, bottom });
                self.unplaced = false;
            }
            Request::Toggle => {
                self.hide_hint();
                if self.engine.composing() {
                    reply.commit = self.engine.input();
                    reply.handled = true;
                }
                self.engine.reset();
            }
            Request::Shift => {
                reply.handled = self.settings.shift && !hotkey::shift_combined();
                if reply.handled {
                    self.hide_hint();
                }
                if reply.handled {
                    if self.engine.composing() {
                        reply.commit = self.engine.input();
                    }
                    self.engine.reset();
                }
            }
            Request::Settings => {
                // Next to this program; it brings itself to the front if already open.
                reply.handled = open_settings(&[]);
            }
            Request::Mode { ascii, left, top, right, bottom } => {
                let _ = job.reply.send(reply);
                self.show_mode(ascii, RECT { left, top, right, bottom });
                return;
            }
            Request::Reset => {
                self.engine.reset();
                self.caret = None;
            }
            Request::Context { start, arrow, left, top, right, bottom, text } => {
                if let Some((typed, word)) = self.english_hint(start, arrow, text, RECT { left, top, right, bottom }) {
                    reply.preedit = typed;
                    reply.commit = word;
                }
                let _ = job.reply.send(reply);
                return;
            }
            Request::NoHint => {
                self.hide_hint();
                let _ = job.reply.send(reply);
                return;
            }
            Request::CanTranslate => {
                self.follow_service();
                reply.handled = self.settings.translate && self.service.ready();
                let here = unsafe { GetForegroundWindow() };
                if let Some((_, text, _)) = self.dictated.as_ref().filter(|d| d.0 == here && d.2.elapsed() < Duration::from_secs(120)) {
                    reply.commit = text.clone();
                }
                let _ = job.reply.send(reply);
                return;
            }
            Request::Translate { send, text } => {
                self.follow_service();
                reply.handled = self.settings.translate && self.service.ready();
                let go = reply.handled;
                self.dictated = None;
                let _ = job.reply.send(reply);
                if go {
                    self.translate(send && self.settings.translate_send, text);
                }
                return;
            }
            Request::StopTranslate => {
                let _ = job.reply.send(reply);
                self.dictated = None;
                self.stop_translation();
                return;
            }
        }
        reply.composing = self.engine.composing();
        if reply.composing {
            reply.preedit = self.engine.preedit().0;
        }
        let _ = job.reply.send(reply);
        self.show();
        if let Some(d) = self.busy.filter(|_| key) {
            std::thread::sleep(d);
        }
    }

    /// Once a day, ask on a thread of its own whether there is a new version.
    fn look_for_news(&mut self) {
        if self.look.is_none_or(|t| Instant::now() < t) {
            return;
        }
        // The settings window may have asked meanwhile.
        let due = News::load(&self.user).due();
        if due > 0 {
            self.look = Some(Instant::now() + Duration::from_secs(due));
            return;
        }
        self.look = Some(Instant::now() + LOOK_AGAIN);
        if !Settings::load(&self.settings_file).update {
            return;
        }
        let (root, to) = (self.root.clone(), WINDOW.load(Ordering::Relaxed));
        std::thread::spawn(move || {
            let found: *mut Found = Box::into_raw(Box::new(update::check(&root)));
            unsafe {
                if PostMessageW(HWND(to as _), WM_NEWS, WPARAM(0), LPARAM(found as isize)).is_err() {
                    drop(Box::from_raw(found));
                }
            }
        });
    }

    /// Tell the user about a new version, once.
    fn take_news(&mut self, found: Found) {
        let Ok(found) = found.and_then(|f| f.new) else { return };
        let mut news = News::load(&self.user);
        news.found(&found);
        if let Some(r) = found.filter(|r| r.version != news.told) {
            news.told = r.version.clone();
            notice(Some(&r.version));
        }
        news.save(&self.user);
    }

    fn follow_service(&mut self) {
        let stamp = std::fs::metadata(&self.service_file).and_then(|m| m.modified()).ok();
        if stamp != self.service_stamp {
            self.service_stamp = stamp;
            self.service = Service::load(&self.service_file);
        }
    }

    /// Ask the service on a thread of its own; WM_TRANSLATED brings the answer.
    fn translate(&mut self, send: bool, text: String) {
        // Tab held down or pressed again: already on it.
        if self.translation.is_some() {
            return;
        }
        self.hide_hint();
        self.translations += 1;
        let id = self.translations;
        self.translation = Some(Translation { id, window: unsafe { GetForegroundWindow() }, count: text.chars().count(), send, english: None, said: None });
        self.say("正在翻译…", false);
        let (service, tx, to) = (self.service.clone(), self.translated.0.clone(), WINDOW.load(Ordering::Relaxed));
        std::thread::spawn(move || {
            let _ = tx.send((id, service.translate(&text)));
            unsafe {
                let _ = PostMessageW(HWND(to as _), WM_TRANSLATED, WPARAM(0), LPARAM(0));
            }
        });
    }

    /// Unless the English is already being typed: our own keys come back here too.
    fn stop_translation(&mut self) {
        if self.translation.as_ref().is_some_and(|t| t.count > 0) {
            self.end_tab();
            self.translation = None;
            self.note.hide();
        }
    }

    /// A short note where the last word was typed.
    fn say(&mut self, what: &str, passing: bool) {
        let at = self.caret.unwrap_or_else(low_middle);
        let scale = scale_at(at) * self.settings.scale();
        if let Ok(img) = self.draw.hint("", what, "", &self.settings.theme(), scale) {
            let _ = self.note.show(&img, at);
        }
        unsafe {
            let h = HWND(WINDOW.load(Ordering::Relaxed) as _);
            let _ = KillTimer(h, NOTE_TIMER);
            if passing {
                SetTimer(h, NOTE_TIMER, NOTE_MS, None);
            }
        }
    }

    fn take_translations(&mut self) {
        while let Ok((id, got)) = self.translated.1.try_recv() {
            let Some(t) = self.translation.as_mut().filter(|t| t.id == id) else { continue };
            match got {
                Ok(english) => {
                    t.english = Some(english);
                    self.type_translation();
                }
                Err(e) => {
                    let failed = self.translation.take();
                    self.end_tab();
                    self.say(&format!("没有翻译：{e}"), true);
                    // Tab tries again.
                    if let Some((window, said)) = failed.and_then(|t| Some((t.window, t.said?))) {
                        self.keep_said(window, said);
                    }
                }
            }
        }
    }

    /// Type the English over the Chinese, the way the user would: Backspace, then the text.
    fn type_translation(&mut self) {
        let h = HWND(WINDOW.load(Ordering::Relaxed) as _);
        let Some(t) = self.translation.as_mut() else { return };
        let Some(english) = t.english.clone().filter(|_| t.count > 0) else { return };
        unsafe {
            if GetForegroundWindow() != t.window {
                self.translation = None;
                self.end_tab();
                self.note.hide();
                return;
            }
            // A held key would turn Backspace and Enter into something else.
            if modifier_down() {
                SetTimer(h, TYPE_TIMER, 40, None);
                return;
            }
            let mut keys = vec![];
            for _ in 0..t.count {
                keys.extend(press(VK_BACK));
            }
            keys.extend(typing(&english));
            t.count = 0;
            let send = t.send;
            let sent = hotkey::send(&keys);
            self.end_tab();
            // Nothing Chinese is left in there.
            hotkey::set_typed(None);
            self.note.hide();
            if sent && send {
                SetTimer(h, ENTER_TIMER, ENTER_MS, None);
            } else {
                self.translation = None;
                if !sent {
                    self.say("没有替换：这个程序不让输入法代打", true);
                }
            }
        }
    }

    fn send_translation(&mut self) {
        if let Some(t) = self.translation.take() {
            unsafe {
                if GetForegroundWindow() == t.window {
                    hotkey::send(&press(VK_RETURN));
                    hotkey::set_typed(None);
                }
            }
        }
    }

    /// `text` was said and stands before the caret in `window`: Tab translates it. This works in
    /// every program, also where our DLL is not or cannot see what we type.
    fn keep_said(&mut self, window: HWND, text: String) {
        if !translate::has_chinese(&text) || unsafe { GetForegroundWindow() } != window {
            return;
        }
        self.dictated = Some((window, text, Instant::now()));
        unsafe {
            // Forget clicks from before.
            GetAsyncKeyState(VK_LBUTTON.0 as i32);
            SetTimer(HWND(WINDOW.load(Ordering::Relaxed) as _), TAB_TIMER, TAB_MS, None);
        }
        hotkey::set_tab(Tab::Ours);
    }

    /// Tab belongs to the programs again.
    fn end_tab(&mut self) {
        hotkey::set_tab(Tab::Theirs);
        unsafe {
            let _ = KillTimer(HWND(WINDOW.load(Ordering::Relaxed) as _), TAB_TIMER);
        }
    }

    fn look_tab(&mut self) {
        if self.speech.is_some() {
            return;
        }
        let clicked = unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } != 0;
        let here = unsafe { GetForegroundWindow() };
        if self.translation.as_ref().is_some_and(|t| t.said.is_some()) {
            if clicked {
                self.stop_translation();
            }
        } else if clicked || hotkey::untouched().is_none() || !self.dictated.as_ref().is_some_and(|d| d.0 == here && d.2.elapsed() < TAB_FOR) {
            self.end_tab();
        }
    }

    /// What was said before and is still before the caret, less what was taken away with Backspace.
    fn said(&mut self) -> Option<(HWND, String)> {
        let back = hotkey::untouched()?;
        let (window, text, _) = self.dictated.take()?;
        let n = text.chars().count().checked_sub(back)?;
        Some((window, text.chars().take(n).collect()))
    }

    fn translate_said(&mut self) {
        let said = self.said();
        self.end_tab();
        let Some((window, text)) = said else { return };
        if unsafe { GetForegroundWindow() } != window || !translate::has_chinese(&text) || self.translation.is_some() {
            return;
        }
        self.follow_service();
        // Enter in a terminal runs what is there: the user presses it.
        self.translate(self.settings.translate_send && !terminal(window), text.clone());
        if let Some(t) = self.translation.as_mut() {
            t.said = Some(text);
        }
        unsafe {
            GetAsyncKeyState(VK_LBUTTON.0 as i32);
            SetTimer(HWND(WINDOW.load(Ordering::Relaxed) as _), TAB_TIMER, TAB_MS, None);
        }
        hotkey::set_tab(Tab::Waiting);
    }

    /// Take up the voice settings, and the key to hold.
    fn follow_voice(&mut self) {
        let stamp = std::fs::metadata(&self.voice_file).and_then(|m| m.modified()).ok();
        if self.voice_stamp == Some(stamp) || self.speech.is_some() {
            return;
        }
        self.voice_stamp = Some(stamp);
        self.voice = Voice::load(&self.voice_file);
        hotkey::watch(self.voice.hotkey, HWND(WINDOW.load(Ordering::Relaxed) as _), WM_VOICE);
    }

    fn voice_key(&mut self, what: usize) {
        let Some(s) = self.speech.as_mut() else {
            match what {
                hotkey::TAB => self.translate_said(),
                hotkey::EDIT => self.stop_translation(),
                _ => {}
            }
            if what == hotkey::DOWN || what == hotkey::TAP {
                self.start_voice();
                if let Some(s) = self.speech.as_mut() {
                    s.tapped = what == hotkey::TAP;
                }
            }
            return;
        };
        let slow = self.voice.hotkey.slow();
        match what {
            // Held for another reason, such as Ctrl for a click: nobody spoke.
            hotkey::OTHER if slow && s.shown.is_empty() && !s.live.heard() => return self.end_voice(),
            hotkey::END => {
                s.live.end();
                if !s.live.heard() {
                    return self.end_voice();
                }
            }
            // Ends what a tap began.
            hotkey::DOWN | hotkey::STOP => s.live.end(),
            hotkey::TAP => {}
            hotkey::UP if s.live.ended() || s.tapped => {}
            hotkey::UP if s.since.elapsed() < TAP => s.tapped = true,
            hotkey::UP => s.live.end(),
            hotkey::ENTER => {
                s.enter = true;
                s.live.end();
            }
            hotkey::TAB => {
                s.translate = true;
                s.live.end();
            }
            hotkey::EDIT => {}
            hotkey::ESCAPE => {
                // As if nothing had been said.
                let here = !s.loose && unsafe { GetForegroundWindow() } == s.window;
                let free = here && replace(&mut s.shown, "") && s.ours;
                let (window, before) = (s.window, std::mem::take(&mut s.before));
                self.end_voice();
                if free {
                    self.keep_said(window, before);
                }
                return;
            }
            // The key was the start of a combination, and nobody spoke.
            _ if s.shown.is_empty() && s.since.elapsed() < TAP * 2 => return self.end_voice(),
            _ => {
                s.loose = true;
                s.live.end();
            }
        }
        self.tick_voice();
    }

    fn start_voice(&mut self) {
        self.stop_translation();
        let window = unsafe { GetForegroundWindow() };
        let before = self.said().filter(|s| s.0 == window).map(|s| s.1);
        self.end_tab();
        self.hide_hint();
        self.follow_voice();
        self.dictated = None;
        // A slow key stays down for the programs until there is something to type: the user may only
        // want a click with it. This keeps it from opening a menu when it is let go.
        if self.voice.hotkey.slow() && !self.engine.composing() {
            send(&press(VIRTUAL_KEY(0xE8)));
        } else {
            hotkey::lift();
        }
        if self.voice.missing().is_some() {
            // Its voice page says what is missing.
            if !open_settings(&["voice"]) {
                self.say("语音还没有设置好", true);
            }
            return;
        }
        if self.engine.composing() {
            // Pinyin not yet chosen becomes its first candidate.
            send(&press(VK_SPACE));
        }
        unsafe {
            // Forget clicks from before.
            GetAsyncKeyState(VK_LBUTTON.0 as i32);
            let _ = KillTimer(HWND(WINDOW.load(Ordering::Relaxed) as _), NOTE_TIMER);
        }
        self.note.hide();
        self.follow_service();
        self.follow_settings();
        // After something typed the whole line is to be translated, which only our DLL in the program
        // can read. In a terminal nothing is sent, so what was said will do.
        let fresh = before.is_some() || terminal(window) || !hotkey::typed_in(window);
        let ours = fresh && self.settings.translate && self.service.ready();
        if ours {
            hotkey::set_tab(Tab::Ours);
        }
        hotkey::busy(true);
        self.speech = Some(Speech {
            live: Live::start(&self.voice),
            shown: String::new(),
            window,
            tapped: false,
            since: Instant::now(),
            waiting: None,
            loose: false,
            enter: false,
            translate: false,
            before: before.unwrap_or_default(),
            ours,
            caret: Caret::follow(),
            ink: None,
        });
        unsafe {
            SetTimer(HWND(WINDOW.load(Ordering::Relaxed) as _), VOICE_TIMER, VOICE_MS, None);
        }
    }

    fn end_voice(&mut self) {
        self.speech = None;
        self.ink.hide();
        hotkey::busy(false);
        hotkey::open(false);
        self.end_tab();
        unsafe {
            let _ = KillTimer(HWND(WINDOW.load(Ordering::Relaxed) as _), VOICE_TIMER);
        }
    }

    /// Many times a second while speaking: type what is new, and move the ink along.
    fn tick_voice(&mut self) {
        let Some(s) = self.speech.as_mut() else { return self.end_voice() };
        hotkey::open(s.tapped && !s.live.ended());
        let clicked = unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } != 0;
        let waiting = s.tapped && s.shown.is_empty() && !s.live.heard() && !s.live.ended();
        if waiting {
            // Tapped first, and then went to the place to write in.
            s.window = unsafe { GetForegroundWindow() };
        }
        let clicked = clicked && !waiting;
        if clicked && self.voice.hotkey.slow() && s.shown.is_empty() && !s.live.heard() {
            return self.end_voice();
        }
        if !s.loose && (clicked || unsafe { GetForegroundWindow() } != s.window) {
            s.loose = true;
            s.live.end();
        }
        if s.since.elapsed().as_secs_f32() > voice::LONGEST {
            s.live.end();
        }
        s.live.poll();
        if s.live.ended() {
            s.waiting.get_or_insert_with(Instant::now);
        }
        let text = s.live.text();
        if self.voice.hotkey.slow() && !s.tapped && !s.live.ended() && !s.loose && text != s.shown {
            hotkey::lift();
        }
        // Shift and the like pressed meanwhile would turn the letters into something else.
        let free = !modifier_down();
        let refused = !s.loose && free && text != s.shown && !replace(&mut s.shown, &text);
        if refused || (s.live.done() && (s.loose || free)) {
            return self.finish_voice(refused);
        }
        self.draw_voice();
    }

    /// All is written down. Nothing that was said gets lost: what could not be typed goes to the
    /// clipboard.
    fn finish_voice(&mut self, refused: bool) {
        let Some(s) = self.speech.take() else { return };
        self.end_voice();
        self.caret = s.caret.at().or(self.caret);
        let text = s.live.text();
        let letters = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).count();
        if (s.loose || refused) && letters(&text) > letters(&s.shown) + 1 {
            let why = if refused { "这个程序不让输入法代打" } else { "已离开输入的位置" };
            let kept = copy(&text).is_ok();
            return self.say(&if kept { format!("{why}，整段话已放进剪贴板") } else { format!("{why}，后面的话没有打进去") }, true);
        }
        if let Some(e) = s.live.error() {
            let e = if s.shown.is_empty() { e.to_string() } else { format!("后面的没有写下来：{e}") };
            return self.say(&e, true);
        }
        if !s.loose && !(s.shown.is_empty() && s.before.is_empty()) {
            hotkey::set_typed(Some(s.window));
            let all = s.before + &s.shown;
            if s.ours && !s.enter {
                self.keep_said(s.window, all);
                if s.translate {
                    return self.translate_said();
                }
            } else {
                self.dictated = Some((s.window, all, Instant::now()));
            }
        }
        if s.enter && !s.loose {
            // As after a translation: some programs take in text a moment later.
            self.translation = Some(Translation { id: 0, window: s.window, count: 0, send: true, english: None, said: None });
            unsafe {
                SetTimer(HWND(WINDOW.load(Ordering::Relaxed) as _), ENTER_TIMER, ENTER_MS, None);
            }
        }
    }

    /// The ink, right behind the caret and so behind the last word.
    fn draw_voice(&mut self) {
        let (theme, size) = (self.settings.theme(), self.settings.scale());
        let Some(s) = self.speech.as_mut() else { return };
        // Give the program a moment to say where its caret is before going to the usual place.
        let at = match s.caret.at() {
            Some(at) => at,
            None if s.since.elapsed() < Duration::from_millis(400) => return,
            None => low_middle(),
        };
        let scale = scale_at(at) * size;
        let ink = s.waiting.map_or_else(|| Ink::live(&s.live.rec), |w| Ink::waiting(w.elapsed().as_secs_f32()));
        let Ok(img) = self.draw.voice(&ink, &theme, scale) else { return };
        let (w, h) = (img.width as i32, img.height as i32);
        let gap = (5.0 * scale) as i32;
        let mut x = at.right + gap - img.margin;
        let mut y = (at.top + at.bottom - h) / 2;
        // No room to the right in this window: under the line, or above it at the bottom of the screen.
        let (_, work) = ui::screen(POINT { x: at.left, y: at.bottom });
        let mut window = work;
        unsafe {
            let _ = GetWindowRect(s.window, &mut window);
        }
        let right = work.right.min(window.right);
        if x + w - img.margin > right {
            x = right - w + img.margin - gap;
            y = at.bottom + gap - img.margin;
            if y + h - img.margin > work.bottom {
                y = at.top - gap - h + img.margin;
            }
        }
        // Glide along the line; jump to another one.
        let to = (x as f32, y as f32);
        let line = (at.bottom - at.top) as f32;
        let now = match s.ink {
            Some((x, y)) if (to.1 - y).abs() < line * 0.6 => (x + (to.0 - x) * 0.7, y + (to.1 - y) * 0.7),
            _ => to,
        };
        s.ink = Some(now);
        let _ = self.ink.put(&img, now.0.round() as i32, now.1.round() as i32);
    }
    fn hide_hint(&mut self) {
        if self.hint_for.take().is_some() {
            self.hint.hide();
        }
        self.hint_said = None;
    }

    /// Guess the word being typed in English and show it under the word; the same text at the
    /// same place again only repeats the answer.
    fn english_hint(&mut self, start: bool, arrow: bool, text: String, at: RECT) -> Option<(String, String)> {
        if self.hint_for.as_ref().is_some_and(|(s, t, r)| *s == start && *t == text && *r == at) {
            return self.hint_said.clone();
        }
        self.hide_hint();
        if !self.settings.predict || at.bottom <= at.top || self.speech.is_some() {
            return None;
        }
        let (typed, word) = self.english.as_mut()?.hint(&text, start)?;
        let rest: String = word.chars().skip(typed.chars().count()).collect();
        let scale = scale_at(at) * self.settings.scale();
        let img = self.draw.hint(&typed, &rest, if arrow { "→" } else { "Tab" }, &self.settings.theme(), scale).ok()?;
        let pad = (Renderer::HINT_PAD * scale).round() as i32;
        self.hint.show(&img, RECT { left: at.left - pad, ..at }).ok()?;
        self.hint_for = Some((start, text, at));
        self.hint_said = Some((typed, word));
        self.hint_said.clone()
    }

    fn show_mode(&mut self, ascii: bool, mut at: RECT) {
        unsafe {
            if at == RECT::default() {
                at = low_middle();
            }
            if let Ok(img) = self.draw.badge(if ascii { "英" } else { "中" }, &self.settings.theme(), scale_at(at) * self.settings.scale()) {
                let _ = self.badge.show(&img, at);
                SetTimer(HWND(WINDOW.load(Ordering::Relaxed) as _), BADGE_TIMER, BADGE_MS, None);
            }
        }
    }

    fn show(&mut self) {
        if !self.engine.composing() {
            self.place = None;
        }
        let (page, on) = self.engine.page();
        let Some(caret) = self.caret.filter(|_| self.engine.composing() && !page.is_empty() && !self.unplaced) else {
            self.popup.hide();
            return;
        };
        let items: Vec<String> = page.iter().map(|c| c.text.clone()).collect();
        let (theme, scale) = (self.settings.theme(), scale_at(caret) * self.settings.scale());
        if (self.usual.0, self.usual.1) != (self.settings.page, scale) {
            // Words of two characters, and first some longer ones.
            let words: Vec<_> = (0..self.settings.page).map(|i| (["今天明天", "大后天"][i.min(1)], i)).map(|(w, i)| if i < 5 { w } else { "今天" }.to_string()).collect();
            let width = self.draw.draw(&words, 0, &theme, scale).map_or(0, |i| i.width as i32 - 2 * i.margin);
            self.usual = (self.settings.page, scale, width);
        }
        if let Ok(img) = self.draw.draw(&items, on, &theme, scale) {
            let (_, mut work) = ui::screen(POINT { x: caret.left, y: caret.bottom });
            // Not right at the edge of the screen.
            work.right -= (8.0 * scale) as i32;
            let place = Place::next(self.place, caret, img.width as i32 - 2 * img.margin, self.usual.2, work, scale_at(caret));
            self.place = Some(place);
            let _ = self.popup.show_at(&img, RECT { top: place.top, bottom: place.bottom, ..caret }, place.x);
        }
    }
}

/// A Windows notification that there is a new version; None takes it away.
fn notice(version: Option<&str>) {
    fn put<const N: usize>(to: &mut [u16; N], s: &str) {
        for (t, c) in to[..N - 1].iter_mut().zip(s.encode_utf16()) {
            *t = c;
        }
    }
    unsafe {
        let mut d = NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: HWND(WINDOW.load(Ordering::Relaxed) as _), uID: 1, ..Default::default() };
        let Some(version) = version else {
            let _ = Shell_NotifyIconW(NIM_DELETE, &d);
            return;
        };
        d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_INFO;
        d.uCallbackMessage = WM_NOTICE;
        d.hIcon = GetModuleHandleW(None).ok().and_then(|m| LoadIconW(HINSTANCE::from(m), PCWSTR(1 as _)).ok()).unwrap_or_default();
        d.dwInfoFlags = NIIF_USER | NIIF_NOSOUND | NIIF_RESPECT_QUIET_TIME;
        put(&mut d.szTip, "macime 有新版本");
        put(&mut d.szInfoTitle, &format!("macime {version} 可以更新了"));
        put(&mut d.szInfo, "点这里看有什么变化。不更新也能照常用。");
        let _ = Shell_NotifyIconW(NIM_ADD, &d);
    }
}

/// For when the application would not say where the caret is: low in the middle of its screen.
fn low_middle() -> RECT {
    unsafe {
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY), &mut mi);
        let (x, y) = ((mi.rcWork.left + mi.rcWork.right) / 2, mi.rcWork.top + (mi.rcWork.bottom - mi.rcWork.top) * 4 / 5);
        RECT { left: x, top: y, right: x, bottom: y }
    }
}

fn press(vk: VIRTUAL_KEY) -> [INPUT; 2] {
    [stroke(vk.0, false), stroke(vk.0, true)]
}

fn typing(text: &str) -> Vec<INPUT> {
    let both = [KEYBD_EVENT_FLAGS(0), KEYEVENTF_KEYUP];
    text.encode_utf16().flat_map(|u| both.map(|up| input(0, u, KEYEVENTF_UNICODE | up))).collect()
}

/// How many characters to take away from the end of `old`, and what to add, to make it `new`.
fn change<'a>(old: &str, new: &'a str) -> (usize, &'a str) {
    let same: usize = old.chars().zip(new.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum();
    (old[same..].chars().count(), &new[same..])
}

/// Turn the text `old` before the caret into `new`, the way the user would. False: not allowed.
fn replace(old: &mut String, new: &str) -> bool {
    let (back, rest) = change(old, new);
    let mut keys: Vec<INPUT> = (0..back).flat_map(|_| press(VK_BACK)).collect();
    keys.extend(typing(rest));
    let sent = keys.is_empty() || send(&keys);
    if sent {
        *old = new.to_string();
    }
    sent
}

/// The settings window is a program next to this one; it brings itself to the front if already open.
fn open_settings(page: &[&str]) -> bool {
    std::env::current_exe().is_ok_and(|me| std::process::Command::new(me.with_file_name("macime-settings.exe")).args(page).spawn().is_ok())
}

/// Is this a terminal? (The DLL has the same list, in hint.rs.)
fn terminal(window: HWND) -> bool {
    let mut b = [0u16; 64];
    let n = unsafe { GetClassNameW(window, &mut b) } as usize;
    let class = String::from_utf16_lossy(&b[..n]);
    matches!(class.as_str(), "CASCADIA_HOSTING_WINDOW_CLASS" | "ConsoleWindowClass" | "mintty" | "PuTTY" | "VirtualConsoleClass" | "org.wezfurlong.wezterm" | "Window Class")
}

fn modifier_down() -> bool {
    [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN].iter().any(|k| unsafe { GetAsyncKeyState(k.0 as i32) } < 0)
}

fn copy(text: &str) -> Result<()> {
    let w: Vec<u16> = text.encode_utf16().chain([0]).collect();
    unsafe {
        OpenClipboard(HWND(WINDOW.load(Ordering::Relaxed) as _))?;
        let put = (|| {
            EmptyClipboard()?;
            let m = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2)?;
            std::ptr::copy_nonoverlapping(w.as_ptr(), GlobalLock(m) as *mut u16, w.len());
            let _ = GlobalUnlock(m);
            // The clipboard owns the memory from here on.
            SetClipboardData(CF_UNICODETEXT.0 as u32, HANDLE(m.0)).map(|_| ())
        })();
        let _ = CloseClipboard();
        put
    }
}

/// Of the screen this is on.
fn scale_at(at: RECT) -> f32 {
    unsafe {
        let mon = MonitorFromPoint(POINT { x: at.left, y: at.bottom }, MONITOR_DEFAULTTONEAREST);
        let (mut x, mut y) = (96, 96);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut x, &mut y);
        x as f32 / 96.0
    }
}

fn key_of(vk: u16, ch: u32) -> Option<Key> {
    Some(match vk {
        0x08 => Key::Backspace,
        0x0D => Key::Enter,
        0x1B => Key::Escape,
        0x20 => Key::Space,
        0x25 => Key::Left,
        0x27 => Key::Right,
        0x21 | 0x26 => Key::PageUp,
        0x22 | 0x28 => Key::PageDown,
        _ => Key::Char(char::from_u32(ch).filter(|c| *c != '\0' && !c.is_control())?),
    })
}

fn session() -> u32 {
    let mut s = 0;
    unsafe {
        let _ = ProcessIdToSessionId(GetCurrentProcessId(), &mut s);
    }
    s
}

struct Pipe(HANDLE);
// The handle is used by one thread at a time; it moves to the thread serving that client.
unsafe impl Send for Pipe {}

/// One pipe instance. `first` fails if another server already owns the name.
fn create_pipe(first: bool) -> HANDLE {
    static SD: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    // Owner (this user), SYSTEM and administrators; read/write for sandboxed apps (AC); low
    // integrity processes may connect. Remote clients are refused.
    let sd = *SD.get_or_init(|| {
        let sddl = w!("D:P(A;;GA;;;OW)(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;AC)S:(ML;;NW;;;LW)");
        let mut sd = PSECURITY_DESCRIPTOR::default();
        unsafe {
            let _ = ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl, SDDL_REVISION_1, &mut sd, None);
        }
        sd.0 as usize
    });
    if sd == 0 {
        return INVALID_HANDLE_VALUE;
    }
    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd as *mut _,
        bInheritHandle: FALSE,
    };
    let mode = if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { FILE_FLAGS_AND_ATTRIBUTES(0) };
    unsafe {
        CreateNamedPipeW(
            &HSTRING::from(ipc::pipe_name(session())),
            PIPE_ACCESS_DUPLEX | mode,
            PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            4096,
            4096,
            0,
            Some(&sa),
        )
    }
}

/// Accept clients for ever, starting with the instance created at startup.
fn accept(first: Pipe, tx: mpsc::Sender<Job>) {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let mut next = Some(first.0);
    loop {
        let h = match next.take() {
            Some(h) => h,
            None => create_pipe(false),
        };
        if h.is_invalid() {
            std::thread::sleep(Duration::from_millis(200));
            continue;
        }
        let ok = unsafe { ConnectNamedPipe(h, None) }.is_ok() || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
        if !ok {
            unsafe {
                let _ = CloseHandle(h);
            }
            continue;
        }
        let tx = tx.clone();
        let conn = NEXT.fetch_add(1, Ordering::Relaxed);
        let pipe = Pipe(h);
        std::thread::spawn(move || serve(pipe, conn, tx));
    }
}
fn serve(pipe: Pipe, conn: u64, tx: mpsc::Sender<Job>) {
    let h = pipe.0;
    let mut buf = vec![0u8; ipc::MESSAGE];
    loop {
        let mut n = 0u32;
        if unsafe { ReadFile(h, Some(&mut buf), Some(&mut n), None) }.is_err() {
            break;
        }
        let reply = match std::str::from_utf8(&buf[..n as usize]).ok().and_then(Request::decode) {
            Some(req) => {
                let (rtx, rrx) = mpsc::channel();
                if tx.send(Job { conn, req, reply: rtx, at: Instant::now(), gone: false }).is_err() {
                    break;
                }
                unsafe {
                    let _ = PostMessageW(HWND(WINDOW.load(Ordering::Relaxed) as _), WM_JOB, WPARAM(0), LPARAM(0));
                }
                rrx.recv_timeout(Duration::from_secs(2)).unwrap_or_default()
            }
            None => Reply::default(),
        };
        let out = reply.encode();
        let mut w = 0u32;
        if unsafe { WriteFile(h, Some(out.as_bytes()), Some(&mut w), None) }.is_err() {
            break;
        }
    }
    unsafe {
        let _ = DisconnectNamedPipe(h);
        let _ = CloseHandle(h);
    }
    // Whatever it was typing there is over.
    let (rtx, _) = mpsc::channel();
    if tx.send(Job { conn, req: Request::Reset, reply: rtx, at: Instant::now(), gone: true }).is_ok() {
        unsafe {
            let _ = PostMessageW(HWND(WINDOW.load(Ordering::Relaxed) as _), WM_JOB, WPARAM(0), LPARAM(0));
        }
    }
}

unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if m == WM_JOB || (m == WM_TIMER && w.0 == JOB_TIMER) {
        if m == WM_TIMER {
            let _ = KillTimer(h, JOB_TIMER);
        }
        SERVER.with(|s| {
            // try_borrow: drawing the popup can pump messages back into this window. Busy with a
            // job, the loop below takes this one too; busy with something else, it would wait for
            // the next key, so look again in a moment.
            match s.try_borrow_mut() {
                Ok(mut s) => {
                    if let Some(s) = s.as_mut() {
                        while let Ok(job) = s.jobs.try_recv() {
                            s.handle(job);
                        }
                    }
                }
                Err(_) => {
                    SetTimer(h, JOB_TIMER, JOB_MS, None);
                }
            }
        });
        return LRESULT(0);
    }
    if m == WM_TRANSLATED || (m == WM_TIMER && matches!(w.0, TYPE_TIMER | ENTER_TIMER | NOTE_TIMER)) {
        SERVER.with(|s| {
            // Busy: a timer fires again, and so does the message.
            let Ok(mut s) = s.try_borrow_mut() else {
                if m == WM_TRANSLATED {
                    let _ = PostMessageW(h, m, w, l);
                }
                return;
            };
            if m == WM_TIMER {
                let _ = KillTimer(h, w.0);
            }
            let Some(s) = s.as_mut() else { return };
            match (m, w.0) {
                (WM_TRANSLATED, _) => s.take_translations(),
                (_, TYPE_TIMER) => s.type_translation(),
                (_, ENTER_TIMER) => s.send_translation(),
                _ => s.note.hide(),
            }
        });
        return LRESULT(0);
    }
    if m == WM_VOICE || (m == WM_TIMER && matches!(w.0, VOICE_TIMER | LOOK_TIMER | TAB_TIMER | PLACE_TIMER)) {
        SERVER.with(|s| {
            let Ok(mut s) = s.try_borrow_mut() else {
                // Busy: the timers fire again.
                if m != WM_TIMER {
                    let _ = PostMessageW(h, m, w, l);
                }
                return;
            };
            let Some(s) = s.as_mut() else { return };
            match (m, w.0) {
                (WM_VOICE, what) => s.voice_key(what),
                (_, VOICE_TIMER) => s.tick_voice(),
                (_, TAB_TIMER) => s.look_tab(),
                (_, PLACE_TIMER) => {
                    let _ = KillTimer(h, PLACE_TIMER);
                    if std::mem::take(&mut s.unplaced) {
                        s.show();
                    }
                }
                _ => {
                    s.follow_voice();
                    s.look_for_news();
                }
            }
        });
        return LRESULT(0);
    }
    if m == WM_NEWS {
        SERVER.with(|s| match s.try_borrow_mut() {
            Ok(mut s) => {
                let found = *Box::from_raw(l.0 as *mut Found);
                if let Some(s) = s.as_mut() {
                    s.take_news(found);
                }
            }
            Err(_) => {
                let _ = PostMessageW(h, m, w, l);
            }
        });
        return LRESULT(0);
    }
    if m == WM_NOTICE {
        match l.0 as u32 & 0xFFFF {
            NIN_BALLOONUSERCLICK | WM_LBUTTONUP => {
                notice(None);
                open_settings(&["update"]);
            }
            NIN_BALLOONTIMEOUT | NIN_BALLOONHIDE => notice(None),
            _ => {}
        }
        return LRESULT(0);
    }
    if m == WM_DESTROY {
        // Closed by --quit.
        notice(None);
        PostQuitMessage(0);
        return LRESULT(0);
    }
    if m == WM_TIMER && w.0 == BADGE_TIMER {
        SERVER.with(|s| {
            // Busy: the timer fires again.
            if let Ok(s) = s.try_borrow() {
                let _ = KillTimer(h, BADGE_TIMER);
                if let Some(s) = s.as_ref() {
                    s.badge.hide();
                }
            }
        });
        return LRESULT(0);
    }
    DefWindowProcW(h, m, w, l)
}

/// Add or remove macime in this user's list of input methods.
fn enable(on: bool) -> std::result::Result<(), String> {
    unsafe {
        let lib = LoadLibraryW(w!("input.dll")).map_err(|e| e.to_string())?;
        let f = GetProcAddress(lib, s!("InstallLayoutOrTip")).ok_or("InstallLayoutOrTip not found")?;
        let f: unsafe extern "system" fn(PCWSTR, u32) -> BOOL = std::mem::transmute(f);
        let id = HSTRING::from(ipc::tip_id());
        // Applications start the server too, but the key for speaking has to work before that.
        let run = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
        if on {
            let me = std::env::current_exe().map_err(|e| e.to_string())?;
            let line: Vec<u16> = format!("\"{}\"", me.display()).encode_utf16().chain([0]).collect();
            let _ = RegSetKeyValueW(HKEY_CURRENT_USER, run, w!("macime"), REG_SZ.0, Some(line.as_ptr() as _), line.len() as u32 * 2);
        } else {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, run, w!("macime"));
        }
        if f(PCWSTR(id.as_ptr()), if on { 0 } else { 1 }).as_bool() {
            Ok(())
        } else {
            Err(format!("InstallLayoutOrTip({id}) failed"))
        }
    }
}

/// Have the server and the settings window close, the first of which writes down what it learned.
fn quit() {
    unsafe {
        for (name, over) in [("macime.settings", HWND::default()), ("macime.server", HWND_MESSAGE)] {
            let class = HSTRING::from(ipc::class(name));
            while let Ok(h) = FindWindowExW(over, None, &class, None) {
                let mut id = 0;
                GetWindowThreadProcessId(h, Some(&mut id));
                let Ok(p) = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, FALSE, id) else { break };
                let _ = PostMessageW(h, WM_CLOSE, WPARAM(0), LPARAM(0));
                if WaitForSingleObject(p, 5000) != WAIT_OBJECT_0 {
                    let _ = TerminateProcess(p, 1);
                    WaitForSingleObject(p, 2000);
                }
                let _ = CloseHandle(p);
            }
        }
    }
}

fn run() -> std::result::Result<(), String> {
    match std::env::args().nth(1).as_deref() {
        Some("--enable") => return enable(true),
        Some("--disable") => {
            // Already taken off the list by hand: just as well.
            let _ = enable(false);
            return Ok(());
        }
        Some("--quit") => {
            quit();
            return Ok(());
        }
        _ => {}
    }
    let root = settings::root();
    let user = settings::user(&root);
    let e = |e: Error| e.to_string();
    // Claim the pipe before loading anything: a second server must not open the user's data.
    let first = create_pipe(true);
    if first.is_invalid() {
        return Ok(());
    }
    let first = Pipe(first);
    let (tx, rx) = mpsc::channel();
    unsafe {
        // Every key waits for us, and the application gives up after 400 ms: go before programs
        // that keep the processor busy (builds, tests), and do not let Windows slow us down as a
        // program without a window in front (efficiency mode).
        let me = GetCurrentProcess();
        let _ = SetPriorityClass(me, ABOVE_NORMAL_PRIORITY_CLASS);
        let fast = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            StateMask: 0,
        };
        let _ = SetProcessInformation(me, ProcessPowerThrottling, &fast as *const _ as _, std::mem::size_of_val(&fast) as u32);
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().map_err(e)?;
        let inst = GetModuleHandleW(None).map_err(e)?;
        let name = HSTRING::from(ipc::class("macime.server"));
        let class = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst.into(), lpszClassName: PCWSTR(name.as_ptr()), ..Default::default() };
        RegisterClassW(&class);
        let h = CreateWindowExW(Default::default(), &name, None, Default::default(), 0, 0, 0, 0, HWND_MESSAGE, None, inst, None)
            .map_err(e)?;
        WINDOW.store(h.0 as isize, Ordering::Relaxed);
    }
    let mut server = Server {
        engine: Engine::new(&Paths::project(&root), None)?,
        draw: Renderer::new().map_err(e)?,
        popup: Popup::new().map_err(e)?,
        place: None,
        unplaced: false,
        usual: (0, 0.0, 0),
        badge: Popup::new().map_err(e)?,
        hint: Popup::new().map_err(e)?,
        // Without the file there are simply no hints.
        english: Predictor::load(&root.join("data/en/predict.bin")).ok(),
        hint_for: None,
        hint_said: None,
        note: Popup::new().map_err(e)?,
        service: Service::default(),
        service_file: translate::file(&user),
        service_stamp: None,
        translation: None,
        translations: 0,
        translated: mpsc::channel(),
        voice: Voice::default(),
        voice_file: voice::file(&user),
        voice_stamp: None,
        ink: Popup::new().map_err(e)?,
        speech: None,
        dictated: None,
        jobs: rx,
        last: 0,
        busy: std::env::var("MACIME_TEST_BUSY_MS").ok().filter(|_| std::env::var_os("MACIME_PIPE").is_some()).and_then(|v| v.parse().ok()).map(Duration::from_millis),
        caret: None,
        settings: Settings::default(),
        settings_file: settings::file(&user),
        stamp: None,
        look: engine::installed(&root).then(|| Instant::now() + FIRST_LOOK),
        root,
        user: user.clone(),
    };
    let _ = std::fs::remove_file(settings::trouble(&user));
    server.apply_settings();
    server.follow_settings();
    server.follow_voice();
    unsafe {
        SetTimer(HWND(WINDOW.load(Ordering::Relaxed) as _), LOOK_TIMER, LOOK_MS, None);
    }
    SERVER.with(|s| *s.borrow_mut() = Some(server));
    std::thread::spawn(move || accept(first, tx));
    unsafe {
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
    // Drop the engine so learned words are flushed to disk.
    SERVER.with(|s| s.borrow_mut().take());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::change;

    #[test]
    fn corrects_only_what_changed() {
        assert_eq!(change("", "你好"), (0, "你好"));
        assert_eq!(change("你好明天", "你好，明天见"), (2, "，明天见"));
        assert_eq!(change("你好", "你好"), (0, ""));
        assert_eq!(change("I see 😀x", "I see"), (3, ""));
    }
}

fn main() {
    if let Err(e) = run() {
        // Only the setup commands are run by hand; the background server stays silent, and the
        // settings window says what is wrong.
        if std::env::args().nth(1).is_some() {
            unsafe {
                MessageBoxW(None, &HSTRING::from(e), w!("macime"), MB_OK | MB_ICONERROR);
            }
        } else {
            let _ = std::fs::write(settings::trouble(&settings::user(&settings::root())), e);
        }
    }
}
