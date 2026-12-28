//! Reading the document around the caret for the English word hint (typing in English mode).
//!
//! Only the current line before the caret is read, at most BACK characters, and it goes to the
//! server only to make one guess. Password, number, address and similar fields are not read.
use crate::tip::screen_rect;
use windows::core::*;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::HiDpi::LogicalToPhysicalPointForPerMonitorDPI;
use windows::Win32::UI::Input::Ime::*;
use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows::Win32::UI::TextServices::*;
use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetForegroundWindow};

const BACK: i32 = 300;
/// The most that is translated at once, in characters.
const LINE: usize = 1000;

pub struct Around {
    /// The line before the caret (or its last BACK characters).
    pub text: String,
    /// `text` begins at the start of the line or document.
    pub start: bool,
    /// Letters of the word being typed, at the end of `text`.
    pub typed: usize,
    /// On screen: the word being typed, or just after the last character if none.
    /// With `exact` false, the caret instead.
    pub rect: RECT,
    /// Chromium tells where text is only inside a composition, and otherwise only where the
    /// caret is; right after an edit that is still the place before it.
    pub exact: bool,
}

/// Where the word being typed starts, for programs that only tell where the caret is. Worked out
/// once per word and then kept, so the hint does not shift with every letter.
#[derive(Clone, PartialEq, Debug)]
pub struct Anchor {
    pub before: String,
    pub at: RECT,
}

/// The anchor for a word of `typed` letters after `before`, with the caret at `caret`, and the
/// place of the word so far.
pub fn anchor(old: Option<Anchor>, before: &str, typed: usize, caret: RECT) -> (Anchor, RECT) {
    // WeChat gives its caret a height of 1.
    let height = (caret.bottom - caret.top).max(20);
    let n = typed as i32;
    let kept = old.filter(|a| {
        // Still this word, on this line, and the caret no further on than its letters can reach.
        a.before == before && (a.at.top, a.at.bottom) == (caret.top, caret.bottom) && (0..=n * height).contains(&(caret.left - a.at.left))
    });
    // A letter is about two fifths as wide as the line is high.
    let a = kept.unwrap_or_else(|| Anchor { before: before.to_string(), at: RECT { left: caret.left - n * height * 2 / 5, ..caret } });
    let rect = RECT { right: caret.right, ..a.at };
    (a, rect)
}

/// What was typed in the current line, kept by ourselves for programs that take text the old way
/// (IMM: Qt, so WeChat) and do not let us read the document, and to know that there is Chinese to
/// translate. In memory only, and forgotten when the focus moves, the mouse is clicked, or the
/// caret is moved with a key.
pub struct Line {
    text: String,
    start: bool,
    /// The key message seen last: TSF may show us the same one twice.
    last: (u16, i32),
    /// Length of `text` and place of the caret at the last look, and whether typing moved it.
    seen: Option<(usize, RECT, bool)>,
    /// The message has lines above this one (Shift+Enter).
    above: bool,
}

impl Default for Line {
    fn default() -> Line {
        Line { text: String::new(), start: true, last: (0, 0), seen: None, above: false }
    }
}

impl Line {
    pub fn reset(&mut self, start: bool) {
        self.text.clear();
        self.start = start;
        self.seen = None;
    }

    /// Enter: the message is sent, or with a modifier goes on in a new line.
    pub fn enter(&mut self, goes_on: bool) {
        self.reset(true);
        self.above = goes_on;
    }

    /// A key went down at `time`; `ch` is what it types, if anything.
    pub fn key(&mut self, vk: u16, ch: Option<char>, time: i32) {
        if std::mem::replace(&mut self.last, (vk, time)) == (vk, time) {
            return;
        }
        match (vk, ch) {
            // Backspace into text we have not seen: what is before the caret is unknown.
            (0x08, _) => {
                if self.text.pop().is_none() {
                    self.start = false;
                }
            }
            (0x0D, _) => self.enter(false),
            (0x1B, _) => {}
            (_, Some(c)) if !c.is_control() => self.push(&c.to_string()),
            _ => self.reset(false),
        }
    }

    /// The key is up: the next one is a new one, even within the same moment, as when a program
    /// types many characters at once.
    pub fn key_up(&mut self) {
        self.last = (0, 0);
    }

    pub fn push(&mut self, s: &str) {
        self.text.push_str(s);
        let n = self.text.chars().count();
        if n > LINE {
            self.text = self.text.chars().skip(n - LINE).collect();
            self.start = false;
        }
    }

    /// Did typing move the caret, as of the last look?
    pub fn proven(&self) -> bool {
        self.seen.is_some_and(|s| s.2)
    }

    /// Does typing move the caret? A password asked for in a terminal is not shown, and the caret
    /// stays; nothing else tells it from other text, and a hint would show its letters. So the
    /// first letter of a line gets no hint.
    pub fn echoed(&mut self, caret: RECT) -> bool {
        let n = self.text.len();
        let moved = match self.seen {
            Some((m, _, moved)) if m == n => moved,
            Some((_, at, _)) => at != caret,
            None => false,
        };
        self.seen = Some((n, caret, moved));
        moved
    }

    /// What we know to be before the caret in this line.
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn typed(&self) -> &str {
        &self.text[self.text.trim_end_matches(is_typed).len()..]
    }

    pub fn around(&self) -> Option<Around> {
        let n = self.text.chars().count();
        let cut = n.saturating_sub(BACK as usize);
        let text = self.text.chars().skip(cut).collect();
        (n > 0).then(|| Around { text, start: self.start && cut == 0, typed: self.typed().len(), rect: RECT::default(), exact: false })
    }
}

fn front_class() -> String {
    let mut buf = [0u16; 64];
    let n = unsafe { GetClassNameW(GetForegroundWindow(), &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n])
}

/// Is the window being typed into Windows Terminal or the old console?
pub fn terminal() -> bool {
    matches!(front_class().as_str(), "CASCADIA_HOSTING_WINDOW_CLASS" | "ConsoleWindowClass")
}

/// Or a terminal that knows only IMM: mintty, PuTTY, ConEmu, WezTerm, Alacritty (whose class name
/// other programs made with winit have too). Password boxes elsewhere turn the input method off;
/// a password asked for in a terminal does not.
pub fn imm_terminal() -> bool {
    matches!(front_class().as_str(), "mintty" | "PuTTY" | "VirtualConsoleClass" | "org.wezfurlong.wezterm" | "Window Class")
}
/// Does this document only pass on what is typed, telling neither its text nor the caret? Windows
/// makes such documents for programs that know only IMM, and marks them transitory. So do
/// Chromium and, in some versions, Windows Terminal with their own, but those tell more. Chromium
/// also says that it has no hidden text.
pub fn unreadable(ctx: &ITfContext) -> bool {
    unsafe { ctx.GetStatus() }.is_ok_and(|s| s.dwStaticFlags & (TS_SS_TRANSITORY | TS_SS_NOHIDDENTEXT) == TS_SS_TRANSITORY) && !terminal()
}
/// Chinese characters: worth translating.
pub fn has_chinese(s: &str) -> bool {
    s.chars().any(|c| matches!(c, '\u{3400}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}' | '\u{20000}'..='\u{3FFFF}'))
}

impl Line {
    pub fn has_chinese(&self) -> bool {
        has_chinese(&self.text)
    }
}

/// The line before the caret, to translate, and whether it is all of the message. The document's
/// own word is taken where it can be read (there may be more in the line than we saw typed), or
/// else what was typed.
pub fn to_translate(ctx: &ITfContext, ec: u32, line: &Line) -> Option<(String, bool)> {
    let at = caret(ctx, ec)?;
    if private(ctx, ec, &at) {
        return None;
    }
    let (r, moved) = back(&at, ec, LINE as i32)?;
    let raw = text(&r, ec, LINE);
    let (s, all) = if moved == 0 || raw.is_empty() { (line.text.clone(), line.start && !line.above) } else { last_line(&raw, moved < LINE as i32) };
    // Marks that take no Backspace of their own.
    let s: String = s.chars().filter(|c| !matches!(c, '\u{200B}' | '\u{FEFF}' | '\u{FE0F}')).collect();
    has_chinese(&s).then_some((s, all))
}

/// The last line of `raw`, after any picture or mention in it, and whether that is all there is.
fn last_line(raw: &str, whole: bool) -> (String, bool) {
    match raw.rfind(['\n', '\r', '\u{b}', '\u{2028}', '\u{2029}', '\u{FFFC}']) {
        Some(i) => (raw[i..].chars().skip(1).collect(), false),
        None => (raw.to_string(), whole),
    }
}

/// Terminals take text through TSF but have none to read: a document marked transitory that is
/// blank before the caret though something was typed. (So are some web editors that empty their
/// input box after every key.) They do tell where the caret is.
pub fn blank_at(ctx: &ITfContext, ec: u32) -> Option<RECT> {
    let transitory = unsafe { ctx.GetStatus() }.is_ok_and(|s| s.dwStaticFlags & TS_SS_TRANSITORY != 0);
    let at = caret(ctx, ec).filter(|_| transitory)?;
    let (_, moved) = back(&at, ec, 1)?;
    if moved != 0 || private(ctx, ec, &at) {
        return None;
    }
    screen_rect(ctx, ec, &at)
}

/// Where a program that knows only IMM last put the windows of an input method, in physical
/// pixels: it says so only during a composition.
pub fn form_rect() -> Option<RECT> {
    unsafe {
        let hwnd = GetFocus();
        let imc = ImmGetContext(hwnd);
        if imc.is_invalid() {
            return None;
        }
        let (mut comp, mut cand) = (COMPOSITIONFORM::default(), CANDIDATEFORM::default());
        let has_comp = ImmGetCompositionWindow(imc, &mut comp).as_bool();
        let has_cand = ImmGetCandidateWindow(imc, 0, &mut cand).as_bool();
        let _ = ImmReleaseContext(hwnd, imc);
        crate::trace(format_args!("forms: comp {has_comp} {:?} {:?} cand {has_cand} {:?} {:?} {:?}", comp.dwStyle, comp.ptCurrentPos, cand.dwStyle, cand.ptCurrentPos, cand.rcArea));
        // Only an area to keep clear of has the height of the line.
        if !has_cand || cand.dwStyle != CFS_EXCLUDE || cand.rcArea.bottom <= cand.rcArea.top {
            return None;
        }
        let mut a = POINT { x: cand.rcArea.left, y: cand.rcArea.top };
        let mut b = POINT { x: cand.rcArea.left, y: cand.rcArea.bottom };
        let _ = ClientToScreen(hwnd, &mut a);
        let _ = ClientToScreen(hwnd, &mut b);
        let _ = LogicalToPhysicalPointForPerMonitorDPI(hwnd, &mut a);
        let _ = LogicalToPhysicalPointForPerMonitorDPI(hwnd, &mut b);
        Some(RECT { left: a.x, top: a.y, right: a.x, bottom: b.y })
    }
}

/// The selection, if it is one empty range (a caret).
pub fn caret(ctx: &ITfContext, ec: u32) -> Option<ITfRange> {
    unsafe {
        let mut sel = [TF_SELECTION::default()];
        let mut n = 0;
        let got = ctx.GetSelection(ec, TF_DEFAULT_SELECTION, &mut sel, &mut n);
        let [sel] = sel;
        let range = std::mem::ManuallyDrop::into_inner(sel.range);
        if got.is_err() || n != 1 {
            return None;
        }
        let r = range?;
        r.IsEmpty(ec).ok()?.as_bool().then_some(r)
    }
}

fn text(r: &ITfRange, ec: u32, max: usize) -> String {
    let mut buf = vec![0u16; max];
    let mut n = 0u32;
    if unsafe { r.GetText(ec, 0, &mut buf, &mut n) }.is_err() {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..(n as usize).min(max)])
}

/// `range` shifted back by `n` characters at its start.
fn back(at: &ITfRange, ec: u32, n: i32) -> Option<(ITfRange, i32)> {
    unsafe {
        let r = at.Clone().ok()?;
        let mut moved = 0;
        r.ShiftStart(ec, -n, &mut moved, std::ptr::null()).ok()?;
        Some((r, moved.abs()))
    }
}

fn is_typed(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '\''
}

/// The letters right before the caret.
pub fn typed(at: &ITfRange, ec: u32) -> String {
    let Some((r, _)) = back(at, ec, 64) else { return String::new() };
    let t = text(&r, ec, 64);
    let keep = t.len() - t.trim_end_matches(is_typed).len();
    t[t.len() - keep..].to_string()
}

/// What Tab adds for `word` when `typed` is before the caret; None if the word does not go on from there.
pub fn rest(word: &str, typed: &str) -> Option<String> {
    let n = typed.chars().count();
    (word.chars().count() > n && word.to_lowercase().starts_with(&typed.to_lowercase())).then(|| word.chars().skip(n).collect())
}

/// Fields where guessing words makes no sense or must not happen.
pub fn private(ctx: &ITfContext, ec: u32, at: &ITfRange) -> bool {
    const NO: [InputScope; 11] = [
        IS_PASSWORD,
        IS_NUMBER,
        IS_DIGITS,
        IS_NUMBER_FULLWIDTH,
        IS_URL,
        IS_EMAIL_SMTPEMAILADDRESS,
        IS_EMAILNAME_OR_ADDRESS,
        IS_LOGINNAME,
        IS_ONECHAR,
        IS_TELEPHONE_FULLTELEPHONENUMBER,
        InputScope(35), // IS_TELEPHONE_LOCALNUMBER; 33 and 34 are its parts
    ];
    unsafe {
        let Ok(prop) = ctx.GetAppProperty(&GUID_PROP_INPUTSCOPE) else { return false };
        let Ok(v) = prop.GetValue(ec, at) else { return false };
        let Ok(unk) = IUnknown::try_from(&v) else { return false };
        let Ok(scope) = unk.cast::<ITfInputScope>() else { return false };
        let (mut list, mut n) = (std::ptr::null_mut(), 0u32);
        if scope.GetInputScopes(&mut list, &mut n).is_err() || list.is_null() {
            return false;
        }
        let found = std::slice::from_raw_parts(list, n as usize).iter().any(|s| NO.contains(s) || (33..=34).contains(&s.0));
        CoTaskMemFree(Some(list as _));
        found
    }
}

/// The text before the caret and where the word is, or None when no hint belongs here: a
/// selection, the caret inside a word, a private field, or a document that will not say.
pub fn read(ctx: &ITfContext, ec: u32) -> Option<Around> {
    let Some(at) = caret(ctx, ec) else {
        crate::trace(format_args!("read: no caret"));
        return None;
    };
    if private(ctx, ec, &at) {
        crate::trace(format_args!("read: private field"));
        return None;
    }
    unsafe {
        let after = at.Clone().ok()?;
        let mut moved = 0;
        if after.ShiftEnd(ec, 1, &mut moved, std::ptr::null()).is_ok() && text(&after, ec, 1).chars().next().is_some_and(char::is_alphanumeric) {
            return None;
        }
    }
    let (r, moved) = back(&at, ec, BACK)?;
    let raw = text(&r, ec, BACK as usize);
    crate::trace(format_args!("read: moved {moved}, got {} chars", raw.chars().count()));
    let (text, start) = match raw.rfind(['\n', '\r', '\u{b}', '\u{2028}', '\u{2029}']) {
        Some(i) => (raw[i..].chars().skip(1).collect::<String>(), true),
        None => (raw, moved < BACK),
    };
    if text.is_empty() {
        return None;
    }
    let typed = text.len() - text.trim_end_matches(is_typed).len();
    let rect = if typed > 0 {
        screen_rect(ctx, ec, &back(&at, ec, typed as i32)?.0)
    } else {
        screen_rect(ctx, ec, &back(&at, ec, 1)?.0).map(|rc| RECT { left: rc.right, ..rc })
    };
    crate::trace(format_args!("read: typed {typed}, rect {}", rect.is_some()));
    let exact = rect.is_some();
    let rect = rect.or_else(|| screen_rect(ctx, ec, &at))?;
    Some(Around { text, start, typed, rect, exact })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_backspaces_at_once() {
        let mut l = Line::default();
        l.push("我们明天下午见");
        for _ in 0..7 {
            // Each is told twice, all with the same time.
            l.key(0x08, None, 5);
            l.key(0x08, None, 5);
            l.key_up();
        }
        assert!(l.around().is_none());
        l.push("今天");
        assert_eq!(l.around().unwrap().text, "今天");
    }

    #[test]
    fn anchor_stays_with_the_word() {
        let caret = |left| RECT { left, top: 100, right: left, bottom: 170 };
        // After a space the caret is where the word will start; letters do not move it.
        let (a, r) = anchor(None, "call ", 0, caret(144));
        assert_eq!(r.left, 144);
        let (a, r) = anchor(Some(a), "call ", 1, caret(188));
        assert_eq!((r.left, r.right), (144, 188));
        // Another word, another line, or the window moved: worked out anew.
        assert_eq!(anchor(Some(a.clone()), "call me ", 0, caret(226)).1.left, 226);
        assert_eq!(anchor(Some(a.clone()), "call ", 1, RECT { top: 200, bottom: 270, ..caret(188) }).1.left, 160);
        assert_eq!(anchor(Some(a), "call ", 1, caret(100)).1.left, 72);
    }

    #[test]
    fn line_follows_keys() {
        let mut l = Line::default();
        let mut time = 0;
        let mut key = |l: &mut Line, vk: u16, c: Option<char>| {
            time += 1;
            // Seen twice, counted once.
            l.key(vk, c, time);
            l.key(vk, c, time);
        };
        for c in "Call tm".chars() {
            key(&mut l, c.to_ascii_uppercase() as u16, Some(c));
        }
        key(&mut l, 0x08, Some('\u{8}'));
        assert_eq!((l.text.as_str(), l.typed(), l.start), ("Call t", "t", true));
        l.push("omorrow");
        assert_eq!(l.typed(), "tomorrow");
        key(&mut l, 0x25, None);
        assert!(l.around().is_none() && !l.start);
        key(&mut l, 0x0D, Some('\r'));
        assert!(l.around().is_none() && l.start);
        key(&mut l, 0x08, Some('\u{8}'));
        assert!(!l.start);
    }

    #[test]
    fn lines_to_translate() {
        assert!(has_chinese("ok 好") && !has_chinese("ok, 。 é"));
        assert_eq!(last_line("你好", true), ("你好".into(), true));
        assert_eq!(last_line("第一行\n第二行", true), ("第二行".into(), false));
        assert_eq!(last_line("\u{FFFC} 你好", true), (" 你好".into(), false));
        let mut l = Line::default();
        l.push(&"好".repeat(1200));
        assert_eq!((l.text.chars().count(), l.start), (1000, false));
        assert_eq!(l.around().unwrap().text.chars().count(), 300);
        let mut two = Line::default();
        for _ in 0..2 {
            two.key(0xE7, Some('好'), 7);
            two.key(0xE7, Some('好'), 7);
            two.key_up();
        }
        assert_eq!(two.text, "好好");
        l.enter(true);
        assert!(l.above && !l.has_chinese());
        l.key(0x0D, None, 1);
        assert!(!l.above);
    }

    #[test]
    fn passwords_do_not_echo() {
        let caret = |left| RECT { left, top: 0, right: left, bottom: 20 };
        let mut l = Line::default();
        for (s, left, shown) in [("a", 10, false), ("b", 20, true), ("", 20, true), ("c", 30, true)] {
            l.push(s);
            assert_eq!(l.echoed(caret(left)), shown);
            assert_eq!(l.proven(), shown);
        }
        l.reset(true);
        assert!(!l.proven());
        for s in ["s", "e", "c"] {
            l.push(s);
            assert!(!l.echoed(caret(30)));
        }
    }

    #[test]
    fn rest_of_word() {
        assert_eq!(rest("tomorrow", "tomo").as_deref(), Some("rrow"));
        assert_eq!(rest("Tomorrow", "tom").as_deref(), Some("orrow"));
        assert_eq!(rest("you", "").as_deref(), Some("you"));
        assert_eq!(rest("you", "you"), None);
        assert_eq!(rest("tomorrow", "tea"), None);
    }
}
