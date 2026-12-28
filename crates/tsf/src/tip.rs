//! The text input processor: key handling and the composition in the document.
//!
//! COM calls arrive on the application's UI thread, one at a time, but TSF calls back into us
//! from inside our own calls (a synchronous edit session runs inside RequestEditSession). So no
//! RefCell borrow is ever held across a call into TSF, and every entry point catches panics:
//! a panic must never take the application down with it.
use crate::mode::ModeButton;
use crate::pipe::Pipe;
use ipc::{Reply, Request};
use std::cell::{Cell, RefCell};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::{Duration, Instant};
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::UI::HiDpi::LogicalToPhysicalPointForPerMonitorDPI;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::TextServices::*;
use windows::Win32::UI::WindowsAndMessaging::GetMessageTime;

/// The English word hint on screen, typing in English mode.
struct Hint {
    /// The whole word, as it would be written.
    word: String,
    /// The end of the text before the typed letters: Esc hides hints until it changes.
    tail: String,
    /// Made from the line we keep, not from the document.
    by_line: bool,
    /// The key that takes it.
    key: VIRTUAL_KEY,
}

#[implement(ITfTextInputProcessorEx, ITfKeyEventSink, ITfCompositionSink, ITfThreadMgrEventSink, ITfTextEditSink)]
pub struct Tip {
    thread_mgr: RefCell<Option<ITfThreadMgr>>,
    client: Cell<u32>,
    sink_cookie: Cell<u32>,
    composition: RefCell<Option<ITfComposition>>,
    /// The server's view after the last reply.
    composing: Cell<bool>,
    /// Shift tapped alone switches to typing plain letters, and back.
    ascii: Cell<bool>,
    shift_alone: Cell<bool>,
    pipe: RefCell<Pipe>,
    button: RefCell<Option<ComObject<ModeButton>>>,
    hint: RefCell<Option<Hint>>,
    /// `tail` of a hint dismissed with Esc.
    dismissed: RefCell<Option<String>>,
    /// Where the word being typed starts, in programs that only tell where the caret is.
    anchor: RefCell<Option<crate::hint::Anchor>>,
    /// What was typed in English, for programs that do not let us read it.
    line: RefCell<crate::hint::Line>,
    /// The left mouse button was down when last looked at.
    button_down: Cell<bool>,
    /// A line was given to be translated and no key has gone down since.
    translating: Cell<bool>,
    /// When a key that types was last released in English mode: edits soon after it are typing.
    typed_at: Cell<Option<Instant>>,
    /// The focused document, told to report its edits to us.
    edits: RefCell<Option<(ITfSource, u32)>>,
}

pub fn guard<T>(fallback: T, f: impl FnOnce() -> Result<T>) -> Result<T> {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(r) => r,
        Err(_) => Ok(fallback),
    }
}

fn down(vk: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(vk.0 as i32) < 0 }
}

/// Is Shift pressed along with Ctrl, Alt or Win? Windows keeps the S of Win+Shift+S (a screenshot) to
/// itself, so that Shift would look as if it had been tapped alone.
fn with_shift() -> bool {
    [VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN].into_iter().any(down)
}

/// Keys that type punctuation on a US layout.
fn is_punct(vk: u16) -> bool {
    matches!(vk, 0xBA..=0xC0 | 0xDB..=0xDF | 0xE2)
}

/// For the trace, which must not tell what is typed.
fn kind(vk: u16) -> &'static str {
    match vk {
        0x20 | 0x30..=0x39 | 0x41..=0x5A => "typing",
        _ if is_punct(vk) => "typing",
        0x08 => "backspace",
        0x09 => "tab",
        0x10 | 0xA0 | 0xA1 => "shift",
        _ => "other",
    }
}

fn typed_char(vk: u16, lparam: LPARAM) -> u32 {
    unsafe {
        let mut state = [0u8; 256];
        if GetKeyboardState(&mut state).is_err() {
            return 0;
        }
        let scan = ((lparam.0 >> 16) & 0xFF) as u32;
        let mut buf = [0u16; 4];
        // Flag 4: do not disturb the keyboard state (dead keys) of the application.
        let n = ToUnicodeEx(vk as u32, scan, &state, &mut buf, 4, GetKeyboardLayout(0));
        if n == 1 {
            buf[0] as u32
        } else {
            0
        }
    }
}

/// Password fields and contexts with no real document turn the keyboard service off.
fn disabled(ctx: &ITfContext) -> bool {
    let Ok(mgr) = ctx.cast::<ITfCompartmentMgr>() else { return false };
    for id in [GUID_COMPARTMENT_KEYBOARD_DISABLED, GUID_COMPARTMENT_EMPTYCONTEXT] {
        if let Ok(c) = unsafe { mgr.GetCompartment(&id) } {
            if let Ok(v) = unsafe { c.GetValue() } {
                if i32::try_from(&v).unwrap_or(0) != 0 {
                    return true;
                }
            }
        }
    }
    false
}

#[implement(ITfEditSession)]
struct Session(RefCell<Option<Box<dyn FnOnce(u32) -> Result<()>>>>);

impl ITfEditSession_Impl for Session_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        let f = self.0.borrow_mut().take();
        match f {
            Some(f) => catch_unwind(AssertUnwindSafe(|| f(ec))).unwrap_or(Ok(())),
            None => Ok(()),
        }
    }
}

fn edit(ctx: &ITfContext, client: u32, sync: bool, f: impl FnOnce(u32) -> Result<()> + 'static) -> Result<()> {
    let s: ITfEditSession = Session(RefCell::new(Some(Box::new(f)))).into();
    let flags = if sync { TF_ES_SYNC | TF_ES_READWRITE } else { TF_ES_ASYNCDONTCARE | TF_ES_READWRITE };
    unsafe { ctx.RequestEditSession(client, &s, flags)?.ok() }
}

/// Where `range` is on the screen, in physical pixels.
pub fn screen_rect(ctx: &ITfContext, ec: u32, range: &ITfRange) -> Option<RECT> {
    unsafe {
        let view = ctx.GetActiveView().ok()?;
        let (mut rc, mut clipped) = (RECT::default(), FALSE);
        view.GetTextExt(ec, range, &mut rc, &mut clipped).ok()?;
        if rc.bottom <= rc.top {
            return None;
        }
        if let Ok(hwnd) = view.GetWnd() {
            let mut a = POINT { x: rc.left, y: rc.top };
            let mut b = POINT { x: rc.right, y: rc.bottom };
            let _ = LogicalToPhysicalPointForPerMonitorDPI(hwnd, &mut a);
            let _ = LogicalToPhysicalPointForPerMonitorDPI(hwnd, &mut b);
            rc = RECT { left: a.x, top: a.y, right: b.x, bottom: b.y };
        }
        Some(rc)
    }
}

fn caret_at_end(ctx: &ITfContext, ec: u32, range: &ITfRange) -> Result<()> {
    unsafe {
        let r = range.Clone()?;
        r.Collapse(ec, TF_ANCHOR_END)?;
        let sel = TF_SELECTION {
            range: std::mem::ManuallyDrop::new(Some(r)),
            style: TF_SELECTIONSTYLE { ase: TF_AE_NONE, fInterimChar: FALSE },
        };
        let res = ctx.SetSelection(ec, &[sel.clone()]);
        drop(std::mem::ManuallyDrop::into_inner(sel.range));
        res
    }
}

impl Tip {
    pub fn new() -> Tip {
        Tip {
            thread_mgr: RefCell::new(None),
            client: Cell::new(0),
            sink_cookie: Cell::new(0),
            composition: RefCell::new(None),
            composing: Cell::new(false),
            ascii: Cell::new(false),
            shift_alone: Cell::new(false),
            pipe: RefCell::new(Pipe::new()),
            button: RefCell::new(None),
            hint: RefCell::new(None),
            dismissed: RefCell::new(None),
            anchor: RefCell::new(None),
            line: RefCell::default(),
            button_down: Cell::new(false),
            translating: Cell::new(false),
            typed_at: Cell::new(None),
            edits: RefCell::new(None),
        }
    }

    pub fn ascii(&self) -> bool {
        self.ascii.get()
    }
}

impl Tip_Impl {
    fn iface<I: Interface>(&self) -> I
    where
        Tip_Impl: ComObjectInterface<I>,
    {
        self.to_object().into_interface()
    }

    pub fn call(&self, req: Request) -> Option<Reply> {
        self.pipe.try_borrow_mut().ok()?.call(&req)
    }

    /// Would we take this key? Must not change anything: TSF may ask more than once.
    fn wants(&self, ctx: Option<&ITfContext>, vk: u16) -> bool {
        let Some(ctx) = ctx else { return false };
        if down(VK_CONTROL) || down(VK_MENU) || down(VK_LWIN) || down(VK_RWIN) {
            return false;
        }
        if self.ascii.get() {
            // Plain letters go to the application; only the hint's key is taken, while one shows.
            // Tab without one translates.
            return !down(VK_SHIFT) && !disabled(ctx) && (self.hint_takes(vk) || self.translates(vk));
        }
        if !self.pipe.try_borrow().is_ok_and(|p| p.usable()) || disabled(ctx) {
            return false;
        }
        if vk == VK_TAB.0 {
            return !down(VK_SHIFT) && self.translates(vk);
        }
        let letter = (0x41..=0x5A).contains(&vk);
        if self.composing.get() {
            letter
                || (0x30..=0x39).contains(&vk)
                || is_punct(vk)
                || matches!(vk, 0x08 | 0x0D | 0x1B | 0x20 | 0x21 | 0x22 | 0x25..=0x28)
        } else {
            // Chinese punctuation is typed through the engine too; digits and the rest are not.
            letter || is_punct(vk) || (down(VK_SHIFT) && (0x30..=0x39).contains(&vk))
        }
    }

    fn hint_takes(&self, vk: u16) -> bool {
        self.hint.try_borrow().is_ok_and(|h| h.as_ref().is_some_and(|h| h.key.0 == vk))
    }

    /// Is this Tab, after Chinese was typed here, with a translation service set up?
    fn translates(&self, vk: u16) -> bool {
        let typed = || self.composing.get() || self.line.try_borrow().is_ok_and(|l| l.has_chinese());
        vk == VK_TAB.0 && self.call(Request::CanTranslate).is_some_and(|r| r.handled && (typed() || crate::hint::has_chinese(&r.commit)))
    }

    /// Hand the line before the caret to the server, which translates it and types the English
    /// over it. Pinyin not yet chosen becomes its first candidate, as with Space.
    fn translate(&self, ctx: &ITfContext) -> Result<BOOL> {
        if self.composing.get() {
            let _ = self.key_down(ctx, VK_SPACE.0, ' ' as u32)?;
            if self.composing.get() {
                // Only a part was chosen: there is more to choose first.
                return Ok(TRUE);
            }
        }
        let got = std::rc::Rc::new(RefCell::new(None));
        let (me, ctx2, slot) = (self.to_object(), ctx.clone(), got.clone());
        let read = edit(ctx, self.client.get(), true, move |ec| {
            if let Ok(line) = me.line.try_borrow() {
                *slot.borrow_mut() = crate::hint::to_translate(&ctx2, ec, &line);
            }
            Ok(())
        });
        let line = got.borrow_mut().take();
        crate::trace(format_args!("translate: read {}, line {:?}", read.is_ok(), line.as_ref().map(|l| l.1)));
        if let Some((text, all)) = line {
            // Enter in a terminal runs what is there: the user presses it.
            let send = all && !crate::hint::terminal() && !crate::hint::imm_terminal();
            self.translating.set(true);
            self.call(Request::Translate { send, text });
        }
        Ok(TRUE)
    }

    fn key_down(&self, ctx: &ITfContext, vk: u16, ch: u32) -> Result<BOOL> {
        if !self.composing.get() && (0x41..=0x5A).contains(&vk) {
            // A new word: which one is meant depends on what is before it ("158" and then 页).
            let text = self.line.try_borrow().map(|l| l.text().to_string());
            if let Ok(text) = text {
                self.call(Request::Before { text });
            }
        }
        let reply = self.call(Request::Key { vk, ch });
        let reply = match reply {
            Some(r) => r,
            // The server went away after we took the key: type it ourselves.
            None => Reply { handled: false, composing: false, commit: String::new(), preedit: String::new() },
        };
        let mut text = reply.commit.clone();
        if !reply.handled {
            if let Some(c) = char::from_u32(ch).filter(|c| !c.is_control() && *c != '\0') {
                text.push(c);
            }
        }
        self.composing.set(reply.composing);
        self.apply(ctx, text, reply.composing.then_some(reply.preedit))?;
        Ok(TRUE)
    }

    /// Shift released with no other key in between: switch between Chinese and plain letters.
    /// Called from both OnTestKeyUp and OnKeyUp, because plain Win32 programs only send the first
    /// for a key we do not take and Edge only sends the second. `shift_alone` is cleared by
    /// whichever comes first, so one tap switches once.
    fn key_up(&self, ctx: Option<&ITfContext>, vk: u16) {
        // Of any key: the Backspaces before a translation come all at once too.
        if let Ok(mut l) = self.line.try_borrow_mut() {
            l.key_up();
        }
        if !(vk == VK_SHIFT.0 || vk == VK_LSHIFT.0 || vk == VK_RSHIFT.0) || !self.shift_alone.replace(false) || with_shift() {
            if self.ascii.get() {
                self.english_key_up(ctx, vk);
            }
            return;
        }
        self.switch(ctx, Request::Shift);
    }

    /// Typing in English: after a key that types, look at the text again; after one that moves
    /// the caret or edits in other ways, hide the hint.
    fn english_key_up(&self, ctx: Option<&ITfContext>, vk: u16) {
        let modifier = matches!(vk, 0x10..=0x12 | 0x14 | 0x5B | 0x5C | 0xA0..=0xA5);
        if modifier || vk == VK_ESCAPE.0 {
            return;
        }
        crate::trace(format_args!("key up {} ascii", kind(vk)));
        let types = (0x41..=0x5A).contains(&vk) || (0x30..=0x39).contains(&vk) || is_punct(vk) || vk == VK_SPACE.0 || vk == VK_BACK.0;
        if types && !down(VK_CONTROL) && !down(VK_MENU) {
            self.typed_at.set(Some(Instant::now()));
            self.refresh(ctx);
        } else {
            self.typed_at.set(None);
            self.clear_hint();
        }
    }

    /// Esc hides the hint for the rest of this word. The key still goes to the application.
    fn english_key_down(&self, vk: u16) {
        if vk != VK_ESCAPE.0 || !self.ascii.get() {
            return;
        }
        let tail = self.hint.try_borrow().ok().and_then(|h| h.as_ref().map(|h| h.tail.clone()));
        if let Some(tail) = tail {
            if let Ok(mut d) = self.dismissed.try_borrow_mut() {
                *d = Some(tail);
            }
            self.clear_hint();
        }
    }

    /// Keep the line typed so far, where the program does not let us read it.
    fn note_key(&self, ctx: Option<&ITfContext>, vk: u16, lparam: LPARAM) {
        let modifier = matches!(vk, 0x10..=0x12 | 0x14 | 0x5B | 0x5C | 0xA0..=0xA5);
        let Some(ctx) = ctx.filter(|_| !modifier) else { return };
        // Typing on, or the keys of the translation itself; Tab again only asks again.
        // Enter also sends what voice input typed.
        if vk != VK_TAB.0 && (self.translating.replace(false) || (vk == VK_RETURN.0 && !self.composing.get())) {
            self.call(Request::StopTranslate);
        }
        let command = down(VK_CONTROL) || down(VK_MENU) || down(VK_LWIN) || down(VK_RWIN);
        // Pressed since the last look: the caret may be anywhere. Only the press counts, because
        // Windows can go on saying that the button is down long after it was let go.
        let button = unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } as u16;
        let held = button & 0x8000 != 0;
        let clicked = button & 1 != 0 || (held && !self.button_down.get());
        self.button_down.set(held);
        if clicked {
            if let Ok(mut l) = self.line.try_borrow_mut() {
                l.reset(true);
            }
        }
        // Keys we take do not type by themselves; accept() and apply() add what they put in.
        if self.wants(Some(ctx), vk) {
            return;
        }
        // Also tells the characters that a program types (voice input, the translation).
        let ch = char::from_u32(typed_char(vk, lparam)).filter(|c| *c != '\0');
        let Ok(mut line) = self.line.try_borrow_mut() else { return };
        if vk == VK_RETURN.0 && (command || down(VK_SHIFT)) {
            line.enter(true);
        } else if command || disabled(ctx) {
            line.reset(false);
        } else {
            line.key(vk, ch, unsafe { GetMessageTime() });
        }
        // A new line may be anywhere, though the text before its first word is the same: none.
        if line.around().is_none() {
            if let Ok(mut a) = self.anchor.try_borrow_mut() {
                *a = None;
            }
        }
    }

    fn forget_line(&self) {
        if let Ok(mut l) = self.line.try_borrow_mut() {
            l.enter(false);
        }
        if self.translating.replace(false) {
            self.call(Request::StopTranslate);
        }
        if let Ok(mut a) = self.anchor.try_borrow_mut() {
            *a = None;
        }
    }

    /// Where the caret is in a program that tells only during a composition: start one, look, and
    /// end it, each in an edit session of its own, because the program hears of the composition
    /// only when a session is over. It has to hold something, or the program is not told at all: a
    /// space, gone again before anything is drawn.
    fn locate(&self, ctx: &ITfContext) -> Option<RECT> {
        if self.composing.get() || self.composition.try_borrow().map_or(true, |c| c.is_some()) {
            return None;
        }
        let client = self.client.get();
        let sink: ITfCompositionSink = self.iface();
        let comp: std::rc::Rc<RefCell<Option<ITfComposition>>> = Default::default();
        let place: std::rc::Rc<Cell<Option<RECT>>> = Default::default();
        let (c, ctx2) = (comp.clone(), ctx.clone());
        let a = edit(ctx, client, false, move |ec| unsafe {
            let at = ctx2.cast::<ITfInsertAtSelection>()?.InsertTextAtSelection(ec, TF_IAS_QUERYONLY, &[])?;
            let new = ctx2.cast::<ITfContextComposition>()?.StartComposition(ec, &at, &sink)?;
            // Kept first: whatever happens next, it will be ended.
            *c.borrow_mut() = Some(new.clone());
            new.GetRange()?.SetText(ec, 0, &[b' ' as u16])
        });
        let during = crate::hint::form_rect();
        let (c, p, ctx2) = (comp.clone(), place.clone(), ctx.clone());
        let b = edit(ctx, client, false, move |ec| unsafe {
            if let Some(c) = c.borrow().as_ref() {
                p.set(screen_rect(&ctx2, ec, &c.GetRange()?));
            }
            Ok(())
        });
        let c = comp.clone();
        let e = edit(ctx, client, false, move |ec| unsafe {
            let open = c.borrow_mut().take();
            if let Some(c) = open {
                let cleared = c.GetRange().and_then(|r| r.SetText(ec, 0, &[]));
                c.EndComposition(ec)?;
                cleared?;
            }
            Ok(())
        });
        let after = crate::hint::form_rect();
        crate::trace(format_args!("locate: {} {} {} open {} during {:?} {during:?} after {after:?}", a.is_ok(), b.is_ok(), e.is_ok(), comp.borrow().is_some(), place.get()));
        let during = place.get().or(during)?;
        // `during` is past the space. Without it the caret is a little to the left, if told.
        let near = |r: &RECT| r.top == during.top && (0..=(during.bottom - during.top).max(40)).contains(&(during.left - r.left));
        Some(after.filter(near).unwrap_or(during))
    }

    fn clear_hint(&self) {
        let had = self.hint.try_borrow_mut().ok().and_then(|mut h| h.take()).is_some();
        if had {
            self.call(Request::NoHint);
        }
    }

    /// Set the anchor for the word being typed where only locate() can tell its place: once per
    /// word, and in a terminal at the start of a line until typing is seen to move the caret.
    fn find_word(&self, ctx: &ITfContext) {
        let Some(a) = self.line.try_borrow().ok().and_then(|l| l.around()) else { return };
        let before = &a.text[..a.text.len() - a.typed];
        let known = self.anchor.try_borrow().is_ok_and(|x| x.as_ref().is_some_and(|x| x.before == before));
        let proven = !crate::hint::imm_terminal() || self.line.try_borrow().is_ok_and(|l| l.proven());
        if disabled(ctx) || (known && proven) {
            return;
        }
        let at = self.locate(ctx);
        if let (Some(at), false, Ok(mut l)) = (at, proven, self.line.try_borrow_mut()) {
            l.echoed(at);
        }
        if known {
            return;
        }
        let new = at.map(|at| crate::hint::anchor(None, before, a.typed, at).0);
        if let Ok(mut x) = self.anchor.try_borrow_mut() {
            *x = new;
        }
    }

    /// Read the text before the caret when the application lets us, and ask for a hint.
    fn refresh(&self, ctx: Option<&ITfContext>) {
        let Some(ctx) = ctx.cloned().or_else(|| self.focused_context()) else { return };
        let (me, ctx2) = (self.to_object(), ctx.clone());
        let look: ITfEditSession = Session(RefCell::new(Some(Box::new(move |ec| {
            me.refresh_in(&ctx2, ec, true);
            Ok(())
        }))))
        .into();
        if crate::hint::unreadable(&ctx) {
            self.find_word(&ctx);
        }
        unsafe {
            let r = ctx.RequestEditSession(self.client.get(), &look, TF_ES_ASYNCDONTCARE | TF_ES_READ);
            crate::trace(format_args!("refresh asked: {:?}", r.map(|h| h.0)));
        }
    }

    /// `settled`: some time after the edit (key up), not in the middle of it.
    fn refresh_in(&self, ctx: &ITfContext, ec: u32, settled: bool) {
        if !self.ascii.get() || disabled(ctx) {
            crate::trace(format_args!("refresh: not ascii or disabled"));
            return self.clear_hint();
        }
        // The document itself if it can be read, or else the line as we saw it typed.
        let imm = crate::hint::unreadable(ctx);
        let typed_any = self.line.try_borrow().is_ok_and(|l| l.around().is_some());
        let blank = if imm || !typed_any { None } else { crate::hint::blank_at(ctx, ec) };
        let by_line = imm || blank.is_some();
        let read = if let Some(rect) = blank {
            let line = self.line.try_borrow_mut().ok();
            let echoed = line.and_then(|mut l| (!settled || l.echoed(rect)).then(|| l.around()).flatten());
            crate::trace(format_args!("refresh: blank document, caret {rect:?}, echoed {}", echoed.is_some()));
            echoed.map(|a| crate::hint::Around { rect, ..a })
        } else if imm {
            let private = crate::hint::caret(ctx, ec).is_some_and(|at| crate::hint::private(ctx, ec, &at));
            self.line.try_borrow().ok().filter(|l| !private && (l.proven() || !crate::hint::imm_terminal())).and_then(|l| l.around())
        } else {
            crate::hint::read(ctx, ec)
        };
        let Some(a) = read else {
            crate::trace(format_args!("refresh: nothing read"));
            return self.clear_hint();
        };
        let before = &a.text[..a.text.len() - a.typed];
        let tail: String = before.chars().rev().take(40).collect::<Vec<_>>().into_iter().rev().collect();
        if !a.exact && !settled {
            // The caret's place is out of date until the key is up. Until then keep the hint only
            // if the letters typed still go along with it.
            let typed = &a.text[a.text.len() - a.typed..];
            let fits = self.hint.try_borrow().is_ok_and(|h| h.as_ref().is_some_and(|h| h.tail == tail && crate::hint::rest(&h.word, typed).is_some()));
            if !fits {
                self.clear_hint();
            }
            return;
        }
        let dismissed = self.dismissed.try_borrow().ok().and_then(|d| d.clone());
        if let Some(d) = dismissed {
            if d == tail {
                return self.clear_hint();
            }
            if let Ok(mut d) = self.dismissed.try_borrow_mut() {
                *d = None;
            }
        }
        let r = if a.exact {
            a.rect
        } else {
            let old = self.anchor.try_borrow_mut().ok().and_then(|mut x| x.take());
            // Asked for once per word; the anchor serves for the rest of it.
            let caret = if imm { old.as_ref().filter(|o| o.before == before).map(|o| o.at) } else { Some(a.rect) };
            let Some(caret) = caret else {
                crate::trace(format_args!("refresh: no place"));
                return self.clear_hint();
            };
            let (now, r) = crate::hint::anchor(old, before, a.typed, caret);
            if let Ok(mut x) = self.anchor.try_borrow_mut() {
                *x = Some(now);
            }
            r
        };
        // In a shell Tab completes commands and files: leave it that.
        let key = if crate::hint::terminal() || crate::hint::imm_terminal() { VK_RIGHT } else { VK_TAB };
        let reply = self.call(Request::Context { start: a.start, arrow: key == VK_RIGHT, left: r.left, top: r.top, right: r.right, bottom: r.bottom, text: a.text });
        crate::trace(format_args!("refresh: asked server, reply {:?}", reply.as_ref().map(|r| !r.commit.is_empty())));
        let hint = reply.filter(|r| !r.commit.is_empty()).map(|r| Hint { word: r.commit, tail, by_line, key });
        if let Ok(mut h) = self.hint.try_borrow_mut() {
            *h = hint;
        }
    }

    /// The hint's key with one showing: type the rest of the word.
    fn accept(&self, ctx: &ITfContext) -> Result<BOOL> {
        let Some(h) = self.hint.try_borrow_mut().ok().and_then(|mut h| h.take()) else { return Ok(FALSE) };
        self.call(Request::NoHint);
        let (me, ctx2) = (self.to_object(), ctx.clone());
        let session = std::rc::Rc::new(RefCell::new(Some(move |ec: u32| unsafe {
            let Some(at) = crate::hint::caret(&ctx2, ec) else { return Ok(()) };
            // The letters typed now, which may be more than when the hint was made.
            let typed = if h.by_line { me.line.try_borrow().map(|l| l.typed().to_string()).unwrap_or_default() } else { crate::hint::typed(&at, ec) };
            let Some(rest) = crate::hint::rest(&h.word, &typed) else { return Ok(()) };
            let ins: ITfInsertAtSelection = ctx2.cast()?;
            let text: Vec<u16> = rest.encode_utf16().collect();
            let r = ins.InsertTextAtSelection(ec, INSERT_TEXT_AT_SELECTION_FLAGS(0), &text)?;
            if let Ok(mut l) = me.line.try_borrow_mut() {
                l.push(&rest);
            }
            caret_at_end(&ctx2, ec, &r)
        })));
        let s2 = session.clone();
        let run = move |ec: u32| match s2.borrow_mut().take() {
            Some(f) => f(ec),
            None => Ok(()),
        };
        if let Err(e) = edit(ctx, self.client.get(), true, run.clone()) {
            if e.code() != TF_E_SYNCHRONOUS {
                return Err(e);
            }
            edit(ctx, self.client.get(), false, run)?;
        }
        Ok(TRUE)
    }

    /// Have the focused document report its edits, so the hint follows the text and the caret.
    fn watch(&self, dm: Option<&ITfDocumentMgr>) {
        let old = self.edits.try_borrow_mut().ok().and_then(|mut e| e.take());
        if let Some((src, cookie)) = old {
            unsafe {
                let _ = src.UnadviseSink(cookie);
            }
        }
        let Some(dm) = dm else { return };
        let Ok(src) = (unsafe { dm.GetTop() }).and_then(|c| c.cast::<ITfSource>()) else { return };
        let sink: ITfTextEditSink = self.iface();
        if let Ok(cookie) = unsafe { src.AdviseSink(&ITfTextEditSink::IID, &sink) } {
            if let Ok(mut e) = self.edits.try_borrow_mut() {
                *e = Some((src, cookie));
            }
        }
    }

    /// Chinese to plain letters or back. `req` is Shift, which the user may have turned off, or Toggle.
    pub fn switch(&self, ctx: Option<&ITfContext>, req: Request) {
        let shift = req == Request::Shift;
        let reply = self.call(req);
        crate::trace(format_args!("switch: reply {:?}", reply.as_ref().map(|r| r.handled)));
        // No answer: the server is away, and switching must still work.
        if shift && reply.as_ref().is_some_and(|r| !r.handled) {
            return;
        }
        self.ascii.set(!self.ascii.get());
        if let Ok(mut a) = self.anchor.try_borrow_mut() {
            *a = None;
        }
        // The server hides the hint itself on switching.
        if let Ok(mut h) = self.hint.try_borrow_mut() {
            *h = None;
        }
        let ctx = ctx.cloned().or_else(|| self.focused_context());
        if self.composing.replace(false) {
            // Leave what was typed as plain letters.
            if let Some(ctx) = &ctx {
                let _ = self.apply(ctx, reply.unwrap_or_default().commit, None);
            }
        }
        self.show_mode(ctx);
        let button = self.button.borrow().clone();
        if let Some(b) = button {
            b.changed();
        }
    }

    /// Have the server show 中 or 英 at the caret for a moment.
    fn show_mode(&self, ctx: Option<ITfContext>) {
        let send = |tip: &Tip_Impl, r: Option<RECT>| {
            let r = r.unwrap_or_default();
            tip.call(Request::Mode { ascii: tip.ascii.get(), left: r.left, top: r.top, right: r.right, bottom: r.bottom });
        };
        let Some(ctx) = ctx else { return send(self, None) };
        let (me, ctx2) = (self.to_object(), ctx.clone());
        let look: ITfEditSession = Session(RefCell::new(Some(Box::new(move |ec| unsafe {
            let mut sel = [TF_SELECTION::default()];
            let mut n = 0;
            let got = ctx2.GetSelection(ec, TF_DEFAULT_SELECTION, &mut sel, &mut n);
            let [sel] = sel;
            let range = std::mem::ManuallyDrop::into_inner(sel.range);
            let at = got.ok().and(range).and_then(|r| screen_rect(&ctx2, ec, &r));
            send(&me, at);
            Ok(())
        }))))
        .into();
        unsafe {
            let asked = ctx.RequestEditSession(self.client.get(), &look, TF_ES_ASYNCDONTCARE | TF_ES_READ);
            if !asked.is_ok_and(|r| r.is_ok()) {
                send(self, None);
            }
        }
    }

    /// Show the 中/英 mark. Typing works without it, so a failure is not reported.
    fn add_button(&self, tm: &ITfThreadMgr) -> Result<()> {
        let b = ComObject::new(ModeButton::new(self.to_object()));
        let item: ITfLangBarItemButton = b.to_interface();
        unsafe { tm.cast::<ITfLangBarItemMgr>()?.AddItem(&item)? };
        *self.button.borrow_mut() = Some(b);
        Ok(())
    }

    fn remove_button(&self, tm: &ITfThreadMgr) {
        let Some(b) = self.button.borrow_mut().take() else { return };
        let item: ITfLangBarItemButton = b.to_interface();
        if let Ok(m) = tm.cast::<ITfLangBarItemMgr>() {
            unsafe {
                let _ = m.RemoveItem(&item);
            }
        }
        let tip = b.tip.borrow_mut().take();
        drop(tip);
    }

    /// Put `commit` into the document, then show `preedit` as the composition (None: end it).
    fn apply(&self, ctx: &ITfContext, commit: String, preedit: Option<String>) -> Result<()> {
        if let Ok(mut l) = self.line.try_borrow_mut() {
            l.push(&commit);
        }
        let me = self.composition.borrow().clone();
        let sink: ITfCompositionSink = self.iface();
        let ctx2 = ctx.clone();
        let slot: std::rc::Rc<RefCell<Option<ITfComposition>>> = std::rc::Rc::new(RefCell::new(me));
        let slot2 = slot.clone();
        let rect: std::rc::Rc<Cell<Option<RECT>>> = std::rc::Rc::new(Cell::new(None));
        let rect2 = rect.clone();
        let session = move |ec: u32| unsafe {
            let ctx = ctx2;
            let mut comp = slot2.borrow_mut().take();
            if !commit.is_empty() || preedit.is_none() {
                let text: Vec<u16> = commit.encode_utf16().collect();
                match comp.take() {
                    Some(c) => {
                        let r = c.GetRange()?;
                        r.SetText(ec, 0, &text)?;
                        caret_at_end(&ctx, ec, &r)?;
                        c.EndComposition(ec)?;
                    }
                    None if !text.is_empty() => {
                        let ins: ITfInsertAtSelection = ctx.cast()?;
                        let r = ins.InsertTextAtSelection(ec, INSERT_TEXT_AT_SELECTION_FLAGS(0), &text)?;
                        caret_at_end(&ctx, ec, &r)?;
                    }
                    None => {}
                }
            }
            if let Some(pre) = preedit {
                if comp.is_none() {
                    let ins: ITfInsertAtSelection = ctx.cast()?;
                    let at = ins.InsertTextAtSelection(ec, TF_IAS_QUERYONLY, &[])?;
                    let cc: ITfContextComposition = ctx.cast()?;
                    comp = Some(cc.StartComposition(ec, &at, &sink)?);
                }
                if let Some(c) = &comp {
                    let r = c.GetRange()?;
                    let text: Vec<u16> = pre.encode_utf16().collect();
                    r.SetText(ec, TF_ST_CORRECTION, &text)?;
                    caret_at_end(&ctx, ec, &r)?;
                    // Where to put the candidate bar: under the start of the composition.
                    rect2.set(screen_rect(&ctx, ec, &r));
                }
            }
            *slot2.borrow_mut() = comp;
            Ok(())
        };
        // Some callbacks (key up) may not edit synchronously; then queue it. Only ending a
        // composition is done that way, so nothing needs to come back from the session.
        let session = std::rc::Rc::new(RefCell::new(Some(session)));
        let s2 = session.clone();
        let sync = edit(ctx, self.client.get(), true, move |ec| match s2.borrow_mut().take() {
            Some(f) => f(ec),
            None => Ok(()),
        });
        if let Err(e) = sync {
            if e.code() != TF_E_SYNCHRONOUS {
                return Err(e);
            }
            edit(ctx, self.client.get(), false, move |ec| match session.borrow_mut().take() {
                Some(f) => f(ec),
                None => Ok(()),
            })?;
            // The queued session takes the composition from `slot` when it runs.
            if let Ok(mut c) = self.composition.try_borrow_mut() {
                *c = None;
            }
            return Ok(());
        }
        let comp = slot.borrow_mut().take();
        if let Ok(mut c) = self.composition.try_borrow_mut() {
            *c = comp;
        }
        if let Some(rc) = rect.get() {
            self.call(Request::Caret { left: rc.left, top: rc.top, right: rc.right, bottom: rc.bottom });
        }
        Ok(())
    }


    /// Forget the composition without touching the document (it is gone or no longer ours).
    fn drop_composition(&self) {
        if let Ok(mut c) = self.composition.try_borrow_mut() {
            *c = None;
        }
        if self.composing.replace(false) {
            // Its letters may have stayed in the document: we do not know.
            if let Ok(mut l) = self.line.try_borrow_mut() {
                l.reset(false);
            }
            self.call(Request::Reset);
        }
    }

    fn focused_context(&self) -> Option<ITfContext> {
        let tm = self.thread_mgr.borrow().clone()?;
        unsafe { tm.GetFocus().ok()?.GetTop().ok() }
    }
}

impl ITfTextInputProcessor_Impl for Tip_Impl {
    fn Activate(&self, tm: Option<&ITfThreadMgr>, client: u32) -> Result<()> {
        ITfTextInputProcessorEx_Impl::ActivateEx(self, tm, client, 0)
    }

    fn Deactivate(&self) -> Result<()> {
        guard((), || {
            let tm = self.thread_mgr.borrow_mut().take();
            if let Some(tm) = tm {
                self.watch(None);
                self.clear_hint();
                self.remove_button(&tm);
                unsafe {
                    if let Ok(k) = tm.cast::<ITfKeystrokeMgr>() {
                        let _ = k.UnadviseKeyEventSink(self.client.get());
                    }
                    if let Ok(src) = tm.cast::<ITfSource>() {
                        let _ = src.UnadviseSink(self.sink_cookie.get());
                    }
                }
            }
            self.drop_composition();
            Ok(())
        })
    }
}

impl ITfTextInputProcessorEx_Impl for Tip_Impl {
    fn ActivateEx(&self, tm: Option<&ITfThreadMgr>, client: u32, _flags: u32) -> Result<()> {
        guard((), || {
            crate::trace(format_args!("activate"));
            let tm = tm.ok_or(Error::from(E_INVALIDARG))?.clone();
            self.client.set(client);
            *self.thread_mgr.borrow_mut() = Some(tm.clone());
            let keys: ITfKeyEventSink = self.iface();
            let events: ITfThreadMgrEventSink = self.iface();
            unsafe {
                tm.cast::<ITfKeystrokeMgr>()?.AdviseKeyEventSink(client, &keys, TRUE)?;
                let cookie = tm.cast::<ITfSource>()?.AdviseSink(&ITfThreadMgrEventSink::IID, &events)?;
                self.sink_cookie.set(cookie);
            }
            let _ = self.add_button(&tm);
            let focus = unsafe { tm.GetFocus() }.ok();
            self.watch(focus.as_ref());
            Ok(())
        })
    }
}

impl ITfKeyEventSink_Impl for Tip_Impl {
    fn OnSetFocus(&self, foreground: BOOL) -> Result<()> {
        guard((), || {
            if !foreground.as_bool() {
                self.clear_hint();
            }
            Ok(())
        })
    }

    fn OnTestKeyDown(&self, ctx: Option<&ITfContext>, wparam: WPARAM, lparam: LPARAM) -> Result<BOOL> {
        guard(FALSE, || {
            let vk = wparam.0 as u16;
            crate::trace(format_args!("test down {} ctx {} ascii {}", kind(vk), ctx.is_some(), self.ascii.get()));
            if vk == VK_SHIFT.0 || vk == VK_LSHIFT.0 || vk == VK_RSHIFT.0 {
                self.shift_alone.set(!with_shift());
                return Ok(FALSE);
            }
            self.shift_alone.set(false);
            self.english_key_down(vk);
            self.note_key(ctx, vk, lparam);
            Ok(self.wants(ctx, vk).into())
        })
    }

    fn OnKeyDown(&self, ctx: Option<&ITfContext>, wparam: WPARAM, lparam: LPARAM) -> Result<BOOL> {
        guard(FALSE, || {
            let vk = wparam.0 as u16;
            if vk == VK_SHIFT.0 || vk == VK_LSHIFT.0 || vk == VK_RSHIFT.0 {
                self.shift_alone.set(!with_shift());
                return Ok(FALSE);
            }
            self.shift_alone.set(false);
            self.english_key_down(vk);
            self.note_key(ctx, vk, lparam);
            if !self.wants(ctx, vk) {
                return Ok(FALSE);
            }
            if self.ascii.get() && self.hint_takes(vk) {
                return self.accept(ctx.unwrap());
            }
            if vk == VK_TAB.0 {
                return self.translate(ctx.unwrap());
            }
            self.key_down(ctx.unwrap(), vk, typed_char(vk, lparam))
        })
    }

    fn OnTestKeyUp(&self, ctx: Option<&ITfContext>, wparam: WPARAM, _: LPARAM) -> Result<BOOL> {
        guard(FALSE, || {
            crate::trace(format_args!("test up {} ascii {}", kind(wparam.0 as u16), self.ascii.get()));
            self.key_up(ctx, wparam.0 as u16);
            Ok(FALSE)
        })
    }

    fn OnKeyUp(&self, ctx: Option<&ITfContext>, wparam: WPARAM, _: LPARAM) -> Result<BOOL> {
        guard(FALSE, || {
            crate::trace(format_args!("key up event {} ascii {}", kind(wparam.0 as u16), self.ascii.get()));
            self.key_up(ctx, wparam.0 as u16);
            Ok(FALSE)
        })
    }

    fn OnPreservedKey(&self, _: Option<&ITfContext>, _: *const GUID) -> Result<BOOL> {
        Ok(FALSE)
    }
}

impl ITfCompositionSink_Impl for Tip_Impl {
    fn OnCompositionTerminated(&self, _ec: u32, _c: Option<&ITfComposition>) -> Result<()> {
        guard((), || {
            self.drop_composition();
            Ok(())
        })
    }
}

impl ITfThreadMgrEventSink_Impl for Tip_Impl {
    fn OnInitDocumentMgr(&self, _: Option<&ITfDocumentMgr>) -> Result<()> {
        Ok(())
    }
    fn OnUninitDocumentMgr(&self, _: Option<&ITfDocumentMgr>) -> Result<()> {
        Ok(())
    }
    fn OnSetFocus(&self, focus: Option<&ITfDocumentMgr>, _: Option<&ITfDocumentMgr>) -> Result<()> {
        guard((), || {
            self.drop_composition();
            self.clear_hint();
            self.forget_line();
            self.watch(focus);
            Ok(())
        })
    }
    fn OnPushContext(&self, _: Option<&ITfContext>) -> Result<()> {
        Ok(())
    }
    fn OnPopContext(&self, _: Option<&ITfContext>) -> Result<()> {
        Ok(())
    }
}

impl ITfTextEditSink_Impl for Tip_Impl {
    /// The document changed. Typing in English, a hint follows the text while one shows or just
    /// after a key; the caret moved some other way (a click), it goes away.
    fn OnEndEdit(&self, ctx: Option<&ITfContext>, ec: u32, record: Option<&ITfEditRecord>) -> Result<()> {
        guard((), || {
            let (Some(ctx), Some(record)) = (ctx, record) else { return Ok(()) };
            if !self.ascii.get() {
                return Ok(());
            }
            let showing = self.hint.try_borrow().is_ok_and(|h| h.is_some());
            let recent = self.typed_at.get().is_some_and(|t| t.elapsed() < Duration::from_millis(1500));
            let changed = unsafe { record.GetTextAndPropertyUpdates(TF_GTP_INCL_TEXT, &[]) }.is_ok_and(|e| {
                let (mut one, mut n) = ([None], 0u32);
                unsafe { e.Next(&mut one, &mut n) }.is_ok() && n > 0
            });
            if changed && (showing || recent) {
                self.refresh_in(ctx, ec, false);
            } else if showing && unsafe { record.GetSelectionStatus() }.is_ok_and(|s| s.as_bool()) {
                self.clear_hint();
            }
            Ok(())
        })
    }
}