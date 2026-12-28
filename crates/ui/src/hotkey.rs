//! The key to hold while speaking: any key or combination the user presses in the settings, also a
//! right Alt or Ctrl by itself. Windows' own hotkeys can do neither that nor tell when the key is
//! let go, and while text is typed for the user the key must not reach the program. So a keyboard
//! hook on a thread of its own watches for it. After speaking, Tab translates what was said, in any
//! program; for that the hook also notes that something else was typed, but never what.
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering::Relaxed};
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const CTRL: u8 = 1;
pub const ALT: u8 = 2;
pub const SHIFT: u8 = 4;
pub const WIN: u8 = 8;

/// `vk` 0: none.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hotkey {
    pub mods: u8,
    pub vk: u16,
}

impl Default for Hotkey {
    /// Alt+`
    fn default() -> Hotkey {
        Hotkey { mods: ALT, vk: VK_OEM_3.0 }
    }
}

/// Which modifier a key is, 0 for other keys.
pub fn modifier(vk: u16) -> u8 {
    match vk {
        0x11 | 0xA2 | 0xA3 => CTRL,
        0x12 | 0xA4 | 0xA5 => ALT,
        0x10 | 0xA0 | 0xA1 => SHIFT,
        0x5B | 0x5C => WIN,
        _ => 0,
    }
}

impl Hotkey {
    pub const OFF: Hotkey = Hotkey { mods: 0, vk: 0 };

    pub fn text(self) -> String {
        format!("{} {}", self.mods, self.vk)
    }

    pub fn parse(s: &str) -> Option<Hotkey> {
        let (mods, vk) = s.split_once(' ')?;
        let k = Hotkey { mods: mods.parse().ok()?, vk: vk.parse().ok()? };
        (k == Hotkey::OFF || k.refused().is_none()).then_some(k)
    }

    /// Why this key cannot be used, to show to the user.
    pub fn refused(self) -> Option<&'static str> {
        let typing = matches!(self.vk, 0x08 | 0x09 | 0x0D | 0x20..=0x28 | 0x2E | 0x30..=0x5A | 0x60..=0x6F | 0xBA..=0xE2 | 0xE5);
        match self.vk {
            0 | 1..=6 | 0x1B => Some("这个键不能用，换一个"),
            v if modifier(v) != 0 => None,
            _ if typing && self.mods & (CTRL | ALT | WIN) == 0 => Some("这个键打字要用，请加上 Ctrl 或 Alt"),
            _ => None,
        }
    }

    /// Made of Ctrl, Alt, Shift or Win alone, which people press all the time for other things: it has
    /// to be held for a moment, and the programs get to see it. Right Ctrl and right Alt by
    /// themselves are free enough to act at once.
    pub fn slow(self) -> bool {
        modifier(self.vk) != 0 && !(self.mods == 0 && matches!(self.vk, 0xA3 | 0xA5))
    }

    pub fn name(self) -> String {
        let mut s = String::new();
        for (bit, name) in [(CTRL, "Ctrl+"), (ALT, "Alt+"), (SHIFT, "Shift+"), (WIN, "Win+")] {
            if self.mods & bit != 0 {
                s += name;
            }
        }
        s + &match self.vk {
            0 => "关".into(),
            0xA3 => "右 Ctrl".into(),
            0xA5 => "右 Alt".into(),
            // With others the side does not matter much: Ctrl+Win.
            v if modifier(v) != 0 => {
                let (name, right) = match v {
                    0xA2 => ("Ctrl", false),
                    0xA4 => ("Alt", false),
                    0xA0 | 0xA1 => ("Shift", v == 0xA1),
                    _ => ("Win", v == 0x5C),
                };
                if self.mods != 0 { name.into() } else { format!("{} {name}", if right { "右" } else { "左" }) }
            }
            0x20 => "空格".into(),
            0x08 => "退格".into(),
            0x0D => "回车".into(),
            0x09 => "Tab".into(),
            0x13 => "Pause".into(),
            0x14 => "CapsLock".into(),
            0x2D => "Insert".into(),
            0x2E => "Delete".into(),
            0x70..=0x87 => format!("F{}", self.vk - 0x6F),
            vk => unsafe {
                // Letters, digits and signs by what they type; others by the name Windows has.
                match char::from_u32(MapVirtualKeyW(vk as u32, MAPVK_VK_TO_CHAR) & 0xFFFF).filter(|c| !c.is_control()) {
                    Some(c) => c.to_uppercase().collect(),
                    None => {
                        let scan = MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC_EX);
                        let mut b = [0u16; 40];
                        let n = GetKeyNameTextW(((scan & 0xFF) << 16 | (scan >> 8 & 1) << 24) as i32, &mut b);
                        if n > 0 { String::from_utf16_lossy(&b[..n as usize]) } else { format!("键 {vk}") }
                    }
                }
            },
        }
    }
}

/// On the keys we press ourselves, so that the hook lets them pass.
const MARK: usize = 0x6D61_6369;
/// Set on a window that is reading a new key from the user: then the present one is just a key.
pub const CAPTURE: PCWSTR = w!("macime.capture");
const WM_HOOK: u32 = WM_APP + 1;

/// What the WPARAM of the message to the server says.
pub const DOWN: usize = 1;
pub const UP: usize = 2;
pub const ESCAPE: usize = 3;
pub const ENTER: usize = 4;
/// The user typed something else.
pub const OTHER: usize = 5;
/// A slow key was let go after it had been held long enough.
pub const END: usize = 6;
/// A slow key was only tapped: listen until STOP.
pub const TAP: usize = 7;
/// One of the keys was pressed while listening after a tap.
pub const STOP: usize = 8;
/// Tab, while it is ours: translate what was said.
pub const TAB: usize = 9;
/// The user typed on while the translation was on its way.
pub const EDIT: usize = 10;
/// How long a slow key has to be held.
const HOLD_MS: u32 = 400;

static KEY: AtomicU32 = AtomicU32::new(0);
static BUSY: AtomicBool = AtomicBool::new(false);
/// Listening after a tap: any one of the keys stops it.
static OPEN: AtomicBool = AtomicBool::new(false);
/// What Tab means, see Tab.
static TABS: AtomicU32 = AtomicU32::new(0);
/// Backspaces since the end of the speech.
static BACKS: AtomicU32 = AtomicU32::new(0);
/// The window in which something was typed since the last Enter.
static TYPED: AtomicIsize = AtomicIsize::new(0);
static TO: AtomicIsize = AtomicIsize::new(0);
static MESSAGE: AtomicU32 = AtomicU32::new(0);
static THREAD: AtomicU32 = AtomicU32::new(0);
/// See shift_combined.
static COMBINED: AtomicBool = AtomicBool::new(false);
/// Modifiers the user still holds but which we let go for the programs.
static LIFTED: AtomicU32 = AtomicU32::new(0);

thread_local! {
    /// The key is down and the programs do not know.
    static HELD: Cell<bool> = const { Cell::new(false) };
    /// A slow key: held long enough. And the timer for that.
    static ENGAGED: Cell<bool> = const { Cell::new(false) };
    static TIMER: Cell<usize> = const { Cell::new(0) };
    /// It turned out to be part of a combination, such as right Ctrl+C.
    static PASSED: Cell<bool> = const { Cell::new(false) };
    /// The press that stopped the listening, until all the keys are up: it must not start it again.
    static STOPPED: Cell<bool> = const { Cell::new(false) };
    /// The main key of that press, which the programs do not know of.
    static EATEN: Cell<bool> = const { Cell::new(false) };
    /// Esc, Enter and Tab whose release is still to be kept back.
    static KEPT: Cell<[bool; 3]> = const { Cell::new([false; 3]) };
}

fn is_down(vk: u16) -> bool {
    unsafe { GetAsyncKeyState(vk as i32) < 0 }
}

pub fn input(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: MARK } } }
}

/// One key going down or up.
pub fn stroke(vk: u16, up: bool) -> INPUT {
    let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16;
    let far = if matches!(vk, 0xA3 | 0xA5 | 0x5B | 0x5C) { KEYEVENTF_EXTENDEDKEY } else { KEYBD_EVENT_FLAGS(0) };
    input(vk, scan, far | if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) })
}

pub fn send(keys: &[INPUT]) -> bool {
    unsafe { SendInput(keys, std::mem::size_of::<INPUT>() as i32) as usize == keys.len() }
}

/// Let go, for the programs, of the modifiers the user holds: text typed meanwhile would be commands.
pub fn lift() {
    let held: Vec<u16> = [0xA2, 0xA3, 0xA4, 0xA5, 0xA0, 0xA1, 0x5B, 0x5C].into_iter().filter(|k| is_down(*k)).collect();
    if held.is_empty() {
        return;
    }
    // Alt or Win let go with nothing else pressed would open a menu.
    let mut keys = vec![stroke(0xE8, false), stroke(0xE8, true)];
    for k in held {
        LIFTED.fetch_or(modifier(k) as u32, Relaxed);
        keys.push(stroke(k, true));
    }
    send(&keys);
}

/// Speaking or waiting for the text: Esc and Enter are ours.
pub fn busy(on: bool) {
    BUSY.store(on, Relaxed);
}

/// Listening after a tap: the next press of any of the keys stops it.
pub fn open(on: bool) {
    OPEN.store(on, Relaxed);
}

/// What pressing Tab does.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tab {
    /// Whatever it does in the program.
    Theirs = 0,
    /// It translates what was said. Any other key ends that, except Backspace, which is counted.
    Ours = 1,
    /// The translation is on its way: any key stops it.
    Waiting = 2,
}

pub fn set_tab(to: Tab) {
    if to == Tab::Ours {
        BACKS.store(0, Relaxed);
    }
    TABS.store(to as u32, Relaxed);
}

/// Has nothing but Backspace been typed since the speech? Then how often that.
pub fn untouched() -> Option<usize> {
    (TABS.load(Relaxed) == Tab::Ours as u32).then(|| BACKS.load(Relaxed) as usize)
}

/// Was something typed in this window since the last Enter there?
pub fn typed_in(window: HWND) -> bool {
    TYPED.load(Relaxed) == window.0 as isize
}

/// Something is in the text box of this window now; or with None: it was sent.
pub fn set_typed(window: Option<HWND>) {
    TYPED.store(window.map_or(0, |w| w.0 as isize), Relaxed);
}

/// Is Shift, or was it when last pressed, part of a combination, such as Win+Shift+S for a
/// screenshot? Programs do not see the S, and our DLL in them takes Shift for tapped alone.
pub fn shift_combined() -> bool {
    COMBINED.load(Relaxed) || mods_down() & !SHIFT != 0
}

/// `vk` goes down: keep shift_combined() up to date.
fn note_shift(vk: u16) {
    if modifier(vk) != SHIFT {
        if is_down(VK_SHIFT.0) {
            COMBINED.store(true, Relaxed);
        }
    } else if !is_down(vk) {
        COMBINED.store(mods_down() & !SHIFT != 0, Relaxed);
    }
}

/// The user pressed a key that is not ours.
fn note(vk: u16) {
    if !BUSY.load(Relaxed) {
        match TABS.load(Relaxed) {
            1 if vk == VK_BACK.0 && mods_down() == 0 => {
                BACKS.fetch_add(1, Relaxed);
            }
            1 => TABS.store(0, Relaxed),
            2 => {
                TABS.store(0, Relaxed);
                tell(EDIT);
            }
            _ => {}
        }
    }
    let sent = vk == VK_RETURN.0 && mods_down() == 0;
    TYPED.store(if sent { 0 } else { unsafe { GetForegroundWindow() }.0 as isize }, Relaxed);
}

/// Watch for this key from now on, and tell `window` with `message`.
pub fn watch(key: Hotkey, window: HWND, message: u32) {
    KEY.store((key.mods as u32) << 16 | key.vk as u32, Relaxed);
    TO.store(window.0 as isize, Relaxed);
    MESSAGE.store(message, Relaxed);
    let thread = THREAD.load(Relaxed);
    if thread != 0 {
        unsafe {
            let _ = PostThreadMessageW(thread, WM_HOOK, WPARAM(0), LPARAM(0));
        }
    } else if key.vk != 0 {
        std::thread::spawn(|| unsafe { run() });
    }
}

unsafe fn run() {
    let mut m = MSG::default();
    // Makes the message queue, for watch() to post to.
    let _ = PeekMessageW(&mut m, None, 0, 0, PM_NOREMOVE);
    THREAD.store(GetCurrentThreadId(), Relaxed);
    // Windows drops a hook without a word if it was once too slow, as when the computer wakes up.
    SetTimer(None, 0, 60_000, None);
    let inst = GetModuleHandleW(None).unwrap_or_default();
    let mut hook = HHOOK::default();
    loop {
        if !HELD.get() {
            let old = hook;
            hook = if KEY.load(Relaxed) & 0xFFFF == 0 { HHOOK::default() } else { SetWindowsHookExW(WH_KEYBOARD_LL, Some(proc), inst, 0).unwrap_or_default() };
            if !old.is_invalid() {
                let _ = UnhookWindowsHookEx(old);
            }
        }
        if !GetMessageW(&mut m, None, 0, 0).as_bool() {
            return;
        }
        if m.message == WM_TIMER && m.wParam.0 == TIMER.get() {
            stop_timer();
            if HELD.get() && slow_key_down(0) {
                ENGAGED.set(true);
                tell(DOWN);
            } else {
                HELD.set(false);
            }
        }
    }
}

unsafe extern "system" fn proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let k = &*(l.0 as *const KBDLLHOOKSTRUCT);
        if k.dwExtraInfo != MARK && k.flags.0 & LLKHF_UP.0 == 0 {
            note_shift(k.vkCode as u16);
        }
        if k.dwExtraInfo != MARK && keep(k.vkCode as u16, k.flags.0 & LLKHF_UP.0 == 0) {
            return LRESULT(1);
        }
    }
    CallNextHookEx(None, code, w, l)
}

fn tell(what: usize) {
    unsafe {
        let _ = PostMessageW(HWND(TO.load(Relaxed) as _), MESSAGE.load(Relaxed), WPARAM(what), LPARAM(0));
    }
}

fn stop_timer() {
    let id = TIMER.replace(0);
    if id != 0 {
        unsafe {
            let _ = KillTimer(None, id);
        }
    }
}

/// The modifiers down now, for the user: also those let go only for the programs.
fn mods_down() -> u8 {
    [(CTRL, 0x11), (ALT, 0x12), (SHIFT, 0x10), (WIN, 0x5B), (WIN, 0x5C)].iter().filter(|(_, k)| is_down(*k)).fold(LIFTED.load(Relaxed) as u8, |m, (b, _)| m | b)
}

/// Is the slow key complete, and nothing else, with `vk` that is just going down?
fn slow_key_down(vk: u16) -> bool {
    let key = KEY.load(Relaxed);
    let (mods, main) = ((key >> 16) as u8, key as u16);
    (vk == main || is_down(main)) && mods_down() | modifier(vk) == mods | modifier(main)
}

/// The same as keep(), for a slow key.
fn keep_slow(vk: u16, down: bool, all: u8) -> bool {
    let ours = modifier(vk) & all != 0;
    if !HELD.get() {
        if down && ours && slow_key_down(vk) && !capturing() {
            HELD.set(true);
            ENGAGED.set(false);
            PASSED.set(false);
            clicked();
            stop_timer();
            TIMER.set(unsafe { SetTimer(None, 0, HOLD_MS, None) });
        }
        return false;
    }
    if ours {
        if down {
            // A held key repeats, and would undo lift().
            return ENGAGED.get() && !PASSED.get();
        }
        HELD.set(false);
        stop_timer();
        let passed = PASSED.replace(false);
        if ENGAGED.replace(false) {
            if !passed {
                tell(END);
            }
            return false;
        }
        // Shift by itself switches between Chinese and English; Ctrl with a click is just that.
        if all == SHIFT || clicked() {
            return false;
        }
        STOPPED.set(others_down(vk));
        tell(TAP);
        // Alt or Win tapped would open a menu, unless another key came in between.
        return send(&[stroke(0xE8, false), stroke(0xE8, true), stroke(vk, true)]);
    }
    if !down || vk == VK_PACKET.0 || PASSED.get() {
        return false;
    }
    if !ENGAGED.get() {
        // Ctrl+C and the like.
        HELD.set(false);
        stop_timer();
        return false;
    }
    PASSED.set(true);
    tell(OTHER);
    let lifted = LIFTED.load(Relaxed) as u8 & all;
    if lifted == 0 {
        return false;
    }
    let mut keys: Vec<INPUT> = [(CTRL, 0xA2), (ALT, 0xA4), (SHIFT, 0xA0), (WIN, 0x5B)].iter().filter(|(b, _)| b & lifted != 0).map(|(_, k)| stroke(*k, false)).collect();
    keys.push(stroke(vk, false));
    send(&keys)
}

/// A mouse button is down, or was since the last look.
fn clicked() -> bool {
    [1, 2, 4].into_iter().fold(false, |c, b| c | unsafe { GetAsyncKeyState(b) != 0 })
}

/// Is `vk` one of the keys to press?
fn part(vk: u16) -> bool {
    let key = KEY.load(Relaxed);
    let (mods, main) = ((key >> 16) as u8, key as u16);
    // By itself a modifier is meant with its side: right Alt.
    let either = if mods == 0 { 0 } else { mods | modifier(main) };
    main != 0 && (vk == main || modifier(vk) & either != 0)
}

fn others_down(vk: u16) -> bool {
    let main = KEY.load(Relaxed) as u16;
    [0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5, 0x5B, 0x5C, main].into_iter().any(|k| k != vk && part(k) && is_down(k))
}

/// The settings window is reading a new key.
fn capturing() -> bool {
    unsafe { !GetPropW(GetForegroundWindow(), CAPTURE).is_invalid() }
}

/// A key went down or up. True: the programs do not get to see it.
fn keep(vk: u16, down: bool) -> bool {
    let bit = modifier(vk);
    let lifted = LIFTED.load(Relaxed) as u8;
    if bit & lifted != 0 {
        if down && (HELD.get() || BUSY.load(Relaxed)) {
            // A held key repeats, and would undo lift().
            return true;
        }
        LIFTED.fetch_and(!(bit as u32), Relaxed);
    }
    let key = KEY.load(Relaxed);
    let (mods, main) = ((key >> 16) as u8, key as u16);
    let alone = modifier(main) != 0;
    let slow = Hotkey { mods, vk: main }.slow();
    if part(vk) {
        if vk == main && EATEN.get() {
            EATEN.set(down);
            STOPPED.set(down || others_down(vk));
            return true;
        }
        let first = down && !is_down(vk);
        if first && OPEN.swap(false, Relaxed) {
            STOPPED.set(true);
            tell(STOP);
            if vk == main && !slow {
                EATEN.set(true);
                return true;
            }
            // Let the programs have it, for Ctrl+C, but not open a menu with it alone. What is sent from
            // here arrives before the key itself, so the key is sent too, to keep the order.
            return send(&[stroke(vk, false), stroke(0xE8, false), stroke(0xE8, true)]);
        }
        if STOPPED.get() {
            if !others_down(vk) && (first || !down) {
                STOPPED.set(false);
            }
            if !down || STOPPED.get() {
                let eat = down && vk == main && !slow;
                EATEN.set(eat);
                return eat;
            }
        }
    }
    if down && bit == 0 && alone && EATEN.replace(false) {
        // Right Ctrl+C right after speaking.
        tell(OTHER);
        send(&[stroke(main, false), stroke(vk, false)]);
        return true;
    }
    if main != 0 && vk == main && !slow {
        if HELD.get() {
            if down {
                return !PASSED.get();
            }
            HELD.set(false);
            let passed = PASSED.replace(false);
            if !passed {
                tell(UP);
            }
            return !passed;
        }
        if !down || mods_down() != mods || capturing() {
            return false;
        }
        HELD.set(true);
        tell(DOWN);
        return true;
    }
    if let Some(i) = [0x1B, 0x0D, 0x09].iter().position(|k| *k == vk) {
        let mut kept = KEPT.get();
        let mine = if vk == 0x09 { TABS.load(Relaxed) == Tab::Ours as u32 && mods_down() == 0 } else { BUSY.load(Relaxed) };
        let ours = kept[i] || (down && mine);
        if ours {
            if down && !kept[i] {
                tell([ESCAPE, ENTER, TAB][i]);
            }
            kept[i] = down;
            KEPT.set(kept);
            return true;
        }
    }
    if down && bit == 0 {
        note(vk);
    }
    if slow && (HELD.get() || bit != 0) {
        return keep_slow(vk, down, mods | modifier(main));
    }
    if !down || bit != 0 || vk == VK_PACKET.0 {
        return false;
    }
    if BUSY.load(Relaxed) || HELD.get() {
        tell(OTHER);
    }
    if HELD.get() && alone && !PASSED.replace(true) {
        // The user meant right Ctrl+C: let the programs have both, in this order.
        send(&[stroke(main, false), stroke(vk, false)]);
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_the_user_may_choose() {
        let k = |mods, vk| Hotkey { mods, vk };
        for good in [Hotkey::default(), k(0, 0x77), k(0, 0xA5), k(0, 0xA3), k(CTRL | ALT, 0x20), k(0, 0x14), k(CTRL, 0x44), k(0, 0xA2), k(0, 0x5B), k(CTRL, 0x5B)] {
            assert_eq!(good.refused(), None, "{good:?}");
            assert_eq!(Hotkey::parse(&good.text()), Some(good));
        }
        // Would take typing away: A, Shift+A, Enter, `, Esc.
        for bad in [k(0, 0x41), k(SHIFT, 0x41), k(0, 0x0D), k(0, 0xC0), k(0, 0x1B)] {
            assert!(bad.refused().is_some(), "{bad:?}");
            assert_eq!(Hotkey::parse(&bad.text()), None);
        }
        assert_eq!(Hotkey::parse("0 0"), Some(Hotkey::OFF));
        assert_eq!(Hotkey::parse("1"), None);
    }

    #[test]
    fn names() {
        assert_eq!(Hotkey { mods: CTRL | ALT, vk: 0x20 }.name(), "Ctrl+Alt+空格");
        assert_eq!(Hotkey { mods: 0, vk: 0x77 }.name(), "F8");
        assert_eq!(Hotkey { mods: 0, vk: 0xA5 }.name(), "右 Alt");
        assert_eq!(Hotkey { mods: CTRL, vk: 0x44 }.name(), "Ctrl+D");
        assert_eq!(Hotkey { mods: 0, vk: 0xA2 }.name(), "左 Ctrl");
        assert_eq!(Hotkey { mods: CTRL, vk: 0x5B }.name(), "Ctrl+Win");
        let slow = |mods, vk| Hotkey { mods, vk }.slow();
        assert!(slow(0, 0xA2) && slow(CTRL, 0x5B) && slow(CTRL, 0xA5));
        assert!(!slow(0, 0xA5) && !slow(ALT, 0xC0) && !slow(0, 0x77));
    }
}
