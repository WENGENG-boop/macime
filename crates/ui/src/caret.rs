//! Where the text caret of the program in front is, asked from outside: works in any program, also
//! one that has not loaded our DLL. Programs can be slow to answer, so a thread of its own asks.
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{ClientToScreen, MonitorFromPoint, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::Com::*;
use windows::Win32::System::Ole::{SafeArrayAccessData, SafeArrayDestroy, SafeArrayGetUBound, SafeArrayUnaccessData};
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::*;

/// Looks for the caret until dropped.
pub struct Caret {
    at: Arc<Mutex<Option<RECT>>>,
    stop: Arc<AtomicBool>,
}

impl Caret {
    pub fn follow() -> Caret {
        let (at, stop) = (Arc::new(Mutex::new(None)), Arc::new(AtomicBool::new(false)));
        let (a, s) = (at.clone(), stop.clone());
        std::thread::spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let mut uia = None;
            while !s.load(Relaxed) {
                // One miss, while the program redraws, does not count.
                if let Some(r) = find(&mut uia) {
                    *a.lock().unwrap() = Some(r);
                }
                std::thread::sleep(Duration::from_millis(40));
            }
        });
        Caret { at, stop }
    }

    /// Screen pixels.
    pub fn at(&self) -> Option<RECT> {
        *self.at.lock().unwrap()
    }
}

impl Drop for Caret {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

unsafe fn find(uia: &mut Option<IUIAutomation>) -> Option<RECT> {
    let front = GetForegroundWindow();
    let mut info = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    let _ = GetGUIThreadInfo(GetWindowThreadProcessId(front, None), &mut info);
    let c = info.rcCaret;
    if !info.hwndCaret.is_invalid() && c.bottom > c.top {
        let mut p = POINT::default();
        if ClientToScreen(info.hwndCaret, &mut p).as_bool() {
            // Programs that know nothing of high resolution tell it in the pixels they believe in.
            let (mut dpi, mut dy) = (96, 96);
            let _ = GetDpiForMonitor(MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST), MDT_EFFECTIVE_DPI, &mut dpi, &mut dy);
            let k = dpi as f32 / GetDpiForWindow(info.hwndCaret).max(1) as f32;
            let px = |v: i32| (v as f32 * k).round() as i32;
            return Some(RECT { left: p.x + px(c.left), top: p.y + px(c.top), right: p.x + px(c.right), bottom: p.y + px(c.bottom) });
        }
    }
    // Browsers and everything built on them.
    let focus = if info.hwndFocus.is_invalid() { front } else { info.hwndFocus };
    let mut acc: Option<IAccessible> = None;
    if AccessibleObjectFromWindow(focus, OBJID_CARET.0 as u32, &IAccessible::IID, &mut acc as *mut _ as _).is_ok() {
        if let Some(a) = acc {
            let (mut x, mut y, mut w, mut h) = (0, 0, 0, 0);
            if a.accLocation(&mut x, &mut y, &mut w, &mut h, &VARIANT::from(0i32)).is_ok() && h > 0 {
                return Some(RECT { left: x, top: y, right: x + w, bottom: y + h });
            }
        }
    }
    if uia.is_none() {
        *uia = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok();
    }
    let e = uia.as_ref()?.GetFocusedElement().ok()?;
    if let Some(r) = in_text(&e) {
        return Some(r);
    }
    // At least the box: its lower right corner.
    let r = e.CurrentBoundingRectangle().ok()?;
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    (w > 0 && h > 0 && h < 600).then(|| RECT { left: r.right - w.min(90), top: r.bottom - h.min(40), right: r.right - w.min(90), bottom: r.bottom })
}

/// UI Automation: the character before the caret ends where the caret is; else the one after it
/// starts there.
unsafe fn in_text(e: &IUIAutomationElement) -> Option<RECT> {
    let caret = match e.GetCurrentPatternAs::<IUIAutomationTextPattern2>(UIA_TextPattern2Id) {
        Ok(t) => t.GetCaretRange(&mut BOOL::default()).ok()?,
        Err(_) => e.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId).ok()?.GetSelection().ok()?.GetElement(0).ok()?,
    };
    if let Some(r) = rects(&caret) {
        return Some(RECT { left: r.right, ..r });
    }
    let before = caret.Clone().ok()?;
    if before.MoveEndpointByUnit(TextPatternRangeEndpoint_Start, TextUnit_Character, -1).ok()? != 0 {
        if let Some(r) = rects(&before) {
            return Some(RECT { left: r.right, ..r });
        }
    }
    let after = caret.Clone().ok()?;
    after.ExpandToEnclosingUnit(TextUnit_Character).ok()?;
    rects(&after).map(|r| RECT { right: r.left, ..r })
}

/// The last rectangle of a range.
unsafe fn rects(r: &IUIAutomationTextRange) -> Option<RECT> {
    let a = r.GetBoundingRectangles().ok()?;
    if a.is_null() {
        return None;
    }
    let n = SafeArrayGetUBound(a, 1).unwrap_or(-1) + 1;
    let mut p = std::ptr::null_mut();
    let mut got = None;
    if n >= 4 && SafeArrayAccessData(a, &mut p).is_ok() {
        let v = std::slice::from_raw_parts((p as *const f64).add(n as usize - 4), 4);
        if v[3] > 0.0 {
            got = Some(RECT { left: v[0] as i32, top: v[1] as i32, right: (v[0] + v[2]) as i32, bottom: (v[1] + v[3]) as i32 });
        }
        let _ = SafeArrayUnaccessData(a);
    }
    let _ = SafeArrayDestroy(a);
    got
}
