#![windows_subsystem = "windows"]
//! A plain text window wired straight to the engine, to try typing without installing anything.
use engine::{Engine, Key, Paths};
use std::cell::RefCell;
use std::path::PathBuf;
use ui::{color, Popup, Renderer, Theme};
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::Ime::ImmAssociateContext;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

struct App {
    engine: Engine,
    text: String,
    draw: Renderer,
    popup: Popup,
    target: Option<ID2D1HwndRenderTarget>,
}

thread_local!(static APP: RefCell<Option<App>> = const { RefCell::new(None) });

const HINT: &str = "直接打字试试：全拼、首字母、英文都可以混着打。空格上屏，数字选词，- = 翻页。";

impl App {
    fn paint(&mut self, h: HWND) -> Result<()> {
        unsafe {
            let scale = GetDpiForWindow(h) as f32 / 96.0;
            let mut rc = RECT::default();
            GetClientRect(h, &mut rc)?;
            let size = D2D_SIZE_U { width: rc.right as u32, height: rc.bottom as u32 };
            if self.target.is_none() {
                let props = D2D1_RENDER_TARGET_PROPERTIES { dpiX: 96.0, dpiY: 96.0, ..Default::default() };
                let hp = D2D1_HWND_RENDER_TARGET_PROPERTIES { hwnd: h, pixelSize: size, ..Default::default() };
                self.target = Some(self.draw.d2d.CreateHwndRenderTarget(&props, &hp)?);
            }
            let rt = self.target.clone().unwrap();
            rt.Resize(&size)?;
            let pad = 24.0 * scale;
            let (pre, _) = self.engine.preedit();
            let start = self.text.encode_utf16().count() as u32;
            let empty = self.text.is_empty() && pre.is_empty();
            let shown = if empty { HINT.to_string() } else { format!("{}{}", self.text, pre) };
            let w: Vec<u16> = shown.encode_utf16().collect();
            let f = self.draw.format(18.0 * scale)?;
            let l = self.draw.dwrite.CreateTextLayout(&w, &f, rc.right as f32 - pad * 2.0, 1e5)?;
            let end = if empty { 0 } else { w.len() as u32 };
            // Marked text is underlined inline, as on macOS.
            l.SetUnderline(true, DWRITE_TEXT_RANGE { startPosition: start, length: end.saturating_sub(start) })?;
            let caret = |pos: u32| -> Result<(f32, f32, f32)> {
                let (mut x, mut y, mut m) = (0.0, 0.0, DWRITE_HIT_TEST_METRICS::default());
                l.HitTestTextPosition(pos, false, &mut x, &mut y, &mut m)?;
                Ok((x + pad, y + pad, m.height))
            };
            rt.BeginDraw();
            rt.Clear(Some(&color(0xFFFFFFFF)));
            let ink = rt.CreateSolidColorBrush(&color(if empty { 0x66000000 } else { 0xE6000000 }), None)?;
            rt.DrawTextLayout(D2D_POINT_2F { x: pad, y: pad }, &l, &ink, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
            let (x, y, ch) = caret(end)?;
            let blue = rt.CreateSolidColorBrush(&color(0xFF007AFF), None)?;
            rt.FillRectangle(&D2D_RECT_F { left: x, top: y, right: x + 2.0 * scale, bottom: y + ch }, &blue);
            if rt.EndDraw(None, None).is_err() {
                self.target = None;
            }

            let (page, on) = self.engine.page();
            if self.engine.composing() && !page.is_empty() {
                let items: Vec<String> = page.iter().map(|c| c.text.clone()).collect();
                let img = self.draw.draw(&items, on, &Theme::system(), scale)?;
                let (x, y, ch) = caret(start)?;
                let mut p = POINT { x: x as i32, y: y as i32 };
                let _ = ClientToScreen(h, &mut p);
                self.popup.show(&img, RECT { left: p.x, top: p.y, right: p.x, bottom: p.y + ch as i32 })?;
            } else {
                self.popup.hide();
            }
        }
        Ok(())
    }

    fn press(&mut self, key: Key) {
        let r = self.engine.key(key);
        self.text += &r.commit;
        if !r.handled {
            match key {
                Key::Space => self.text.push(' '),
                Key::Char(c) => self.text.push(c),
                Key::Enter => self.text.push('\n'),
                Key::Backspace => {
                    self.text.pop();
                }
                _ => {}
            }
        }
    }
}

fn with(f: impl FnOnce(&mut App)) {
    APP.with(|a| {
        // try_borrow: popup calls can pump a message back into this window.
        if let Ok(mut a) = a.try_borrow_mut() {
            if let Some(a) = a.as_mut() {
                f(a);
            }
        }
    });
}

unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(h, &mut ps);
            with(|a| {
                let _ = a.paint(h);
            });
            let _ = EndPaint(h, &ps);
            return LRESULT(0);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_CHAR => {
            if let Some(c) = char::from_u32(w.0 as u32).filter(|c| !c.is_control()) {
                with(|a| a.press(if c == ' ' { Key::Space } else { Key::Char(c) }));
                let _ = InvalidateRect(h, None, false);
            }
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            let key = match VIRTUAL_KEY(w.0 as u16) {
                VK_BACK => Key::Backspace,
                VK_RETURN => Key::Enter,
                VK_ESCAPE => Key::Escape,
                VK_LEFT => Key::Left,
                VK_RIGHT => Key::Right,
                VK_UP | VK_PRIOR => Key::PageUp,
                VK_DOWN | VK_NEXT => Key::PageDown,
                _ => return DefWindowProcW(h, m, w, l),
            };
            with(|a| a.press(key));
            let _ = InvalidateRect(h, None, false);
            return LRESULT(0);
        }
        WM_KILLFOCUS => with(|a| a.popup.hide()),
        WM_SIZE | WM_MOVE | WM_SETFOCUS => {
            let _ = InvalidateRect(h, None, false);
        }
        WM_DPICHANGED => {
            let r = &*(l.0 as *const RECT);
            let _ = SetWindowPos(h, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER);
        }
        WM_DESTROY => PostQuitMessage(0),
        _ => {}
    }
    DefWindowProcW(h, m, w, l)
}

fn run() -> std::result::Result<(), String> {
    let root = std::env::var_os("MACIME_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap().to_path_buf());
    let scheme = std::env::args().nth(1);
    let e = |e: Error| e.to_string();
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().map_err(e)?;
        let app = App {
            engine: Engine::new(&Paths::project(&root), scheme.as_deref())?,
            text: String::new(),
            draw: Renderer::new().map_err(e)?,
            popup: Popup::new().map_err(e)?,
            target: None,
        };
        APP.with(|a| *a.borrow_mut() = Some(app));
        let inst = GetModuleHandleW(None).map_err(e)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: inst.into(),
            lpszClassName: w!("macime.trial"),
            hCursor: LoadCursorW(None, IDC_IBEAM).map_err(e)?,
            ..Default::default()
        };
        RegisterClassW(&class);
        let s = GetDpiForSystem() as i32;
        let h = CreateWindowExW(
            Default::default(),
            w!("macime.trial"),
            w!("macime 试打"),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            760 * s / 96,
            420 * s / 96,
            None,
            None,
            inst,
            None,
        )
        .map_err(e)?;
        // Keep the system input method out of this window: keys must reach our engine raw.
        ImmAssociateContext(h, None);
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        // Drop the engine before exit so learned words are flushed to disk.
        APP.with(|a| a.borrow_mut().take());
    }
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        unsafe {
            MessageBoxW(None, &HSTRING::from(e), w!("macime"), MB_OK | MB_ICONERROR);
        }
    }
}
