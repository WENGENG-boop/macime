#![windows_subsystem = "windows"]
//! The settings window, in the style of macOS System Settings. Every change is written at once;
//! macime-server picks it up before the next word is typed. A service is tested once it is filled in. Mouse, or Tab and Space.
use engine::stats::{Stats, LETTERS};
use std::cell::Cell;
use std::path::PathBuf;
use ui::settings::{self, Settings, PAGES};
use ui::translate::{self, Service};
use ui::hotkey::{self, Hotkey};
use ui::update::{self, News, Past, Ready, Release, VERSION};
use ui::voice::{self, Voice};
use ui::{color, Renderer, Theme};
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Controls::EM_LIMITTEXT;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::TextServices::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const WIDTH: f32 = 760.0;
const HEIGHT: f32 = 600.0;
const SIDE: f32 = 190.0;
const PAD: f32 = 24.0;
const ROW: f32 = 52.0;
const TABS: [&str; 8] = ["外观", "输入", "翻译", "语音", "统计", "关于", "上手", "更新"];
/// From the top of the window down.
const ORDER: [usize; 8] = [6, 0, 1, 2, 3, 4, 7, 5];
/// Opened by the installer: what to do first.
const START: usize = 6;
/// New versions, and what changed in each.
const UPDATE: usize = 7;
/// Which of them have text boxes.
const TRANSLATE: usize = 2;
const VOICE: usize = 3;
/// Top of the card with the text boxes, and the size of each.
const FIELDS: f32 = 184.0;
const FIELD_W: f32 = 320.0;
const FIELD_H: f32 = 32.0;
/// On the voice page: the box to try it in, and the card below.
const STAGE: (f32, f32) = (66.0, 98.0);
const VOICE_CARD: f32 = 176.0;
/// The box to try it in.
const TRY: usize = 6;
/// The same on the first page, in a card of its own.
const FIRST: usize = 7;
const FIRST_CARD: (f32, f32) = (234.0, 92.0);
/// The list of models: height of a row, and rows in view.
const MODEL_H: f32 = 42.0;
const MODELS: usize = 8;
const FIRST_URL: &str = "https://api.openai.com/v1";
/// What the test of the translation sends.
const SAMPLE: &str = "你好，明天见！";
/// A notice from a text box, handled once nothing else is going on.
const WM_FIELD: u32 = WM_APP + 1;
/// A test is over: a box with a Done in the LPARAM.
const WM_TESTED: u32 = WM_APP + 2;
/// Another start of this program wants this page.
const WM_PAGE: u32 = WM_APP + 3;
/// OpenRouter's models, as a box in the LPARAM.
const WM_MODELS: u32 = WM_APP + 4;
/// The user has stopped typing in a text box for a moment.
const SAVE_TIMER: usize = 1;
/// On the first page: how far has the user come?
const START_TIMER: usize = 2;
/// Whether there is a new version: a box with a Found in the LPARAM.
const WM_FOUND: u32 = WM_APP + 5;
/// Percent of it downloaded, in the WPARAM.
const WM_LOADING: u32 = WM_APP + 6;
/// All of it: a box with a Result<Ready, String>.
const WM_LOADED: u32 = WM_APP + 7;
/// The installer has ended and we are still here: a box with what to say.
const WM_ENDED: u32 = WM_APP + 8;
const PREVIEW: [&str; 9] = ["今天", "金天", "进天", "今", "金", "近", "进", "仅", "尽"];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Act {
    Tab(usize),
    Look(usize),
    Size(usize),
    Page(usize),
    Shift,
    Punct,
    Smart,
    Stats,
    Predict,
    Translate,
    Send,
    Field(usize),
    Test,
    Router(usize),
    Language(usize),
    Capture,
    KeyOff,
    Models,
    Model(usize),
    Clear,
    Folder,
    Auto,
    Update,
    /// The list of versions on GitHub, in the browser.
    Versions,
    /// To a page, from a button on another.
    Go(usize),
}

type Found = std::result::Result<update::Found, String>;

/// How far a new version has come.
enum Update {
    Idle,
    Asking,
    Latest,
    /// Just installed: the installer started us again.
    Done,
    Found(Release),
    Loading(Release, usize),
    Installing,
    Failed(String),
}

struct Palette {
    side: u32,
    back: u32,
    card: u32,
    line: u32,
    text: u32,
    soft: u32,
    well: u32,
    knob: u32,
    accent: u32,
    /// Behind a text box; opaque, because Windows draws the text.
    field: u32,
}

const LIGHT: Palette = Palette {
    side: 0xFFE9E9EC,
    back: 0xFFF5F5F7,
    card: 0xFFFFFFFF,
    line: 0x14000000,
    text: 0xE6000000,
    soft: 0x99000000,
    well: 0x14000000,
    knob: 0xFFFFFFFF,
    accent: 0xFF007AFF,
    field: 0xFFF0F0F2,
};
const DARK: Palette = Palette {
    side: 0xFF29292C,
    back: 0xFF1E1E20,
    card: 0xFF2B2B2E,
    line: 0x1FFFFFFF,
    text: 0xE6FFFFFF,
    soft: 0x99FFFFFF,
    well: 0x24FFFFFF,
    knob: 0xFF6A6A6E,
    accent: 0xFF0A84FF,
    field: 0xFF3A3A3E,
};
const GREEN: u32 = 0xFF34C759;
const RED: u32 = 0xFFE5342B;

struct App {
    hwnd: HWND,
    draw: Renderer,
    /// What the window shows, and the means to draw it.
    rt: Option<(IWICBitmap, ID2D1RenderTarget)>,
    file: PathBuf,
    user: PathBuf,
    s: Settings,
    tab: usize,
    /// What can be clicked, as of the last paint.
    hits: Vec<(D2D_RECT_F, Act)>,
    /// Keyboard focus; shown only once Tab has been used.
    focus: Option<Act>,
    /// The first press on "clear" asks, the second does it.
    sure: bool,
    /// What could not be written: the settings, the service for translating, the one for speech.
    failed: [bool; 3],
    /// When something was last written: hour and minute.
    saved: Option<(u16, u16)>,
    dpi: f32,
    service: Service,
    service_file: PathBuf,
    /// Text boxes: address, key, model; then the same for speech, the one to try that in, and the
    /// one on the first page.
    fields: [HWND; 8],
    field_font: HFONT,
    /// Of the service for translating, and the one for speech.
    checks: [Check; 2],
    voice: Voice,
    voice_file: PathBuf,
    /// Waiting for the user to press the new key; with what was wrong about the last one.
    capture: Option<Option<&'static str>>,
    /// The modifiers now held belong to a key that was refused: letting them go means nothing.
    spoiled: bool,
    /// Why there is no list of models.
    no_models: Option<String>,
    /// OpenRouter's models while the user picks one; None until they are there.
    models: Option<Option<Vec<(String, String)>>>,
    /// The first one in view.
    top: usize,
    root: PathBuf,
    update: Update,
    /// A newer version is known of: a dot in the list of pages.
    news: bool,
    /// Every version that is out, once GitHub has said.
    past: Vec<Past>,
    /// The installer started us after an update: worth saying even when GitHub has nothing newer.
    updated: bool,
    /// What the user has managed to do on the first page.
    steps: [bool; 3],
    /// Why the server does not run.
    trouble: Option<String>,
}

type Tested = std::result::Result<String, String>;
/// Which of the checks, its number, the result, and how many seconds it took.
type Done = (usize, usize, Tested, f32);

/// Whether a service works.
#[derive(Default)]
struct Check {
    /// Changed since the last test.
    dirty: bool,
    running: bool,
    /// Of the last test; the answers to older ones say nothing about what is filled in now.
    number: usize,
    result: Option<(Tested, f32)>,
}

impl Check {
    fn changed(&mut self) {
        *self = Check { dirty: true, number: self.number + 1, ..Default::default() };
    }
}

/// Is macime the input method in use now?
fn chosen() -> bool {
    unsafe {
        let mut p = TF_INPUTPROCESSORPROFILE::default();
        let m: Result<ITfInputProcessorProfileMgr> = CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER);
        m.and_then(|m| m.GetActiveProfile(&GUID_TFCAT_TIP_KEYBOARD, &mut p)).is_ok() && p.clsid.to_u128() == ipc::CLSID
    }
}

thread_local! {
    /// `proc` is using the App: anything Windows sends meanwhile gets the default treatment.
    static BUSY: Cell<bool> = const { Cell::new(false) };
    /// For the text boxes, which ask for their colours at any time.
    static FIELD_LOOK: Cell<(bool, HBRUSH)> = const { Cell::new((false, HBRUSH(std::ptr::null_mut()))) };
}

fn bgr(c: u32) -> COLORREF {
    COLORREF((c & 0xFF) << 16 | (c & 0xFF00) | (c >> 16 & 0xFF))
}

fn field_rect(i: usize) -> D2D_RECT_F {
    if i == TRY {
        return rect(SIDE + PAD + 16.0, STAGE.0 + 38.0, WIDTH - SIDE - PAD * 2.0 - 32.0, STAGE.1 - 50.0);
    }
    if i == FIRST {
        return rect(SIDE + PAD + 16.0, FIRST_CARD.0 + 36.0, WIDTH - SIDE - PAD * 2.0 - 32.0, FIRST_CARD.1 - 48.0);
    }
    // On the voice page the first row chooses the service.
    let (card, row) = if i < 3 { (FIELDS, i) } else { (VOICE_CARD, i - 2) };
    rect(WIDTH - PAD - 16.0 - FIELD_W, card + ROW * row as f32 + (ROW - FIELD_H) / 2.0, FIELD_W, FIELD_H)
}

/// The button at the right end of the box for the model.
fn models_rect() -> D2D_RECT_F {
    let r = field_rect(5);
    rect(r.right - 66.0, r.top, 66.0, FIELD_H)
}

fn text_of(e: HWND) -> String {
    unsafe {
        let mut b = vec![0u16; GetWindowTextLengthW(e) as usize + 1];
        let n = GetWindowTextW(e, &mut b) as usize;
        String::from_utf16_lossy(&b[..n]).trim().to_string()
    }
}

/// Send the result of `work`, done on a thread of its own, to the window in a box.
fn later<T: Send + 'static>(h: HWND, m: u32, work: impl FnOnce() -> T + Send + 'static) {
    let h = h.0 as isize;
    std::thread::spawn(move || {
        let p = Box::into_raw(Box::new(work()));
        unsafe {
            if PostMessageW(HWND(h as _), m, WPARAM(0), LPARAM(p as isize)).is_err() {
                drop(Box::from_raw(p));
            }
        }
    });
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }
}

/// One frame being drawn.
struct Frame<'a> {
    rt: &'a ID2D1RenderTarget,
    draw: &'a Renderer,
    p: &'static Palette,
    focus: Option<Act>,
    hits: Vec<(D2D_RECT_F, Act)>,
}

impl Frame<'_> {
    fn fill(&self, r: D2D_RECT_F, radius: f32, c: u32) -> Result<()> {
        unsafe {
            let b = self.rt.CreateSolidColorBrush(&color(c), None)?;
            self.rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius }, &b);
        }
        Ok(())
    }

    fn stroke(&self, r: D2D_RECT_F, radius: f32, c: u32, w: f32) -> Result<()> {
        unsafe {
            let b = self.rt.CreateSolidColorBrush(&color(c), None)?;
            self.rt.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius }, &b, w, None);
        }
        Ok(())
    }

    /// `align`: 0 left, 1 centre, 2 right. Always centred vertically in `r`.
    fn text(&self, s: &str, r: D2D_RECT_F, size: f32, bold: bool, c: u32, align: u8) -> Result<()> {
        unsafe {
            let weight = if bold { DWRITE_FONT_WEIGHT_SEMI_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
            let f = self.draw.dwrite.CreateTextFormat(
                &self.draw.font,
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!("zh-CN"),
            )?;
            f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            f.SetTextAlignment([DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_TRAILING][align as usize])?;
            let b = self.rt.CreateSolidColorBrush(&color(c), None)?;
            let w: Vec<u16> = s.encode_utf16().collect();
            self.rt.DrawText(&w, &f, &r, &b, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
        }
        Ok(())
    }

    fn hit(&mut self, r: D2D_RECT_F, a: Act, radius: f32) -> Result<()> {
        if self.focus == Some(a) {
            let o = D2D_RECT_F { left: r.left - 2.0, top: r.top - 2.0, right: r.right + 2.0, bottom: r.bottom + 2.0 };
            self.stroke(o, radius + 2.0, (self.p.accent & 0xFFFFFF) | 0xB3000000, 2.5)?;
        }
        self.hits.push((r, a));
        Ok(())
    }

    /// Text over several lines, centred vertically in `r`.
    fn lines(&self, s: &str, r: D2D_RECT_F, size: f32, c: u32) -> Result<()> {
        unsafe {
            let f = self.draw.format(size)?;
            f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            let b = self.rt.CreateSolidColorBrush(&color(c), None)?;
            let w: Vec<u16> = s.encode_utf16().collect();
            self.rt.DrawText(&w, &f, &r, &b, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
        }
        Ok(())
    }

    fn card(&self, y: f32, rows: usize, h: f32) -> Result<D2D_RECT_F> {
        let r = rect(SIDE + PAD, y, WIDTH - SIDE - PAD * 2.0, h * rows as f32);
        self.fill(r, 12.0, self.p.card)?;
        self.stroke(r, 12.0, self.p.line, 1.0)?;
        for i in 1..rows {
            self.fill(rect(r.left + 16.0, y + h * i as f32, r.right - r.left - 32.0, 1.0), 0.0, self.p.line)?;
        }
        Ok(r)
    }

    fn label(&self, card: D2D_RECT_F, row: usize, name: &str, note: &str) -> Result<()> {
        let y = card.top + ROW * row as f32;
        // Clear of the control at the right end of the row.
        let w = card.right - card.left - 32.0 - 110.0;
        if note.is_empty() {
            return self.text(name, rect(card.left + 16.0, y, w, ROW), 14.0, false, self.p.text, 0);
        }
        self.text(name, rect(card.left + 16.0, y + 6.0, w, 21.0), 14.0, false, self.p.text, 0)?;
        self.text(note, rect(card.left + 16.0, y + 27.0, w, 18.0), 12.0, false, self.p.soft, 0)
    }

    fn switch(&mut self, card: D2D_RECT_F, row: usize, on: bool, a: Act) -> Result<()> {
        let r = rect(card.right - 16.0 - 42.0, card.top + ROW * row as f32 + (ROW - 24.0) / 2.0, 42.0, 24.0);
        self.fill(r, 12.0, if on { GREEN } else { self.p.well })?;
        let x = if on { r.right - 22.0 } else { r.left + 2.0 };
        self.fill(rect(x, r.top + 2.0, 20.0, 20.0), 10.0, 0xFFFFFFFF)?;
        self.stroke(rect(x, r.top + 2.0, 20.0, 20.0), 10.0, 0x1A000000, 0.5)?;
        self.hit(r, a, 12.0)
    }

    fn choices(&mut self, card: D2D_RECT_F, row: usize, names: &[String], on: usize, each: f32, a: fn(usize) -> Act) -> Result<()> {
        let w = each * names.len() as f32;
        let r = rect(card.right - 16.0 - w, card.top + ROW * row as f32 + (ROW - 30.0) / 2.0, w, 30.0);
        self.fill(r, 8.0, self.p.well)?;
        for (i, n) in names.iter().enumerate() {
            let c = rect(r.left + each * i as f32 + 2.0, r.top + 2.0, each - 4.0, 26.0);
            if i == on {
                self.fill(c, 6.5, self.p.knob)?;
                self.stroke(c, 6.5, 0x14000000, 0.5)?;
            }
            self.text(n, c, 13.0, i == on, self.p.text, 1)?;
            self.hit(c, a(i), 6.5)?;
        }
        Ok(())
    }

    fn button(&mut self, r: D2D_RECT_F, name: &str, danger: bool, a: Act) -> Result<()> {
        self.fill(r, 8.0, if danger { RED } else { self.p.well })?;
        self.text(name, r, 13.0, danger, if danger { 0xFFFFFFFF } else { self.p.text }, 1)?;
        self.hit(r, a, 8.0)
    }
}

fn percent(n: u64, of: u64) -> String {
    if of == 0 {
        "–".into()
    } else {
        format!("{:.0}%", 100.0 * n as f64 / of as f64)
    }
}

impl App {
    fn dark(&self) -> bool {
        // The two themes differ in their text colour.
        self.s.theme().text == Theme::dark().text
    }

    /// Into a picture in memory, and that to the window, as the candidate bar does. Direct2D can also
    /// draw to a window itself, but has been seen to show nothing at all and report no error.
    fn paint(&mut self, dc: HDC) -> Result<()> {
        unsafe {
            if self.rt.is_none() {
                let mut c = RECT::default();
                GetClientRect(self.hwnd, &mut c)?;
                let props = D2D1_RENDER_TARGET_PROPERTIES {
                    pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                    dpiX: self.dpi,
                    dpiY: self.dpi,
                    ..Default::default()
                };
                let bmp = self.draw.wic.CreateBitmap(c.right.max(1) as u32, c.bottom.max(1) as u32, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnDemand)?;
                let rt = self.draw.d2d.CreateWicBitmapRenderTarget(&bmp, &props)?;
                self.rt = Some((bmp, rt));
            }
            let (bmp, rt) = self.rt.clone().unwrap();
            let mut f = Frame { rt: &rt, draw: &self.draw, p: if self.dark() { &DARK } else { &LIGHT }, focus: self.focus, hits: vec![] };
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            rt.BeginDraw();
            let drawn = self.contents(&mut f);
            let hits = std::mem::take(&mut f.hits);
            let ended = rt.EndDraw(None, None);
            self.hits = hits;
            if ended.is_err() {
                // Start afresh on the next paint.
                self.rt = None;
                return ended;
            }
            let (mut w, mut h) = (0, 0);
            bmp.GetSize(&mut w, &mut h)?;
            let mut pixels = vec![0u8; (w * h * 4) as usize];
            bmp.CopyPixels(std::ptr::null(), w * 4, &mut pixels)?;
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w as i32,
                    biHeight: -(h as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            SetDIBitsToDevice(dc, 0, 0, w, h, 0, 0, 0, h, pixels.as_ptr() as _, &info, DIB_RGB_COLORS);
            drawn
        }
    }
    fn contents(&self, f: &mut Frame) -> Result<()> {
        let p = f.p;
        unsafe { f.rt.Clear(Some(&color(p.back))) };
        f.fill(rect(0.0, 0.0, SIDE, HEIGHT), 0.0, p.side)?;
        for (at, i) in ORDER.into_iter().enumerate() {
            let name = TABS[i];
            let r = rect(12.0, 20.0 + 38.0 * at as f32, SIDE - 24.0, 32.0);
            if i == self.tab {
                f.fill(r, 8.0, p.accent)?;
            }
            let c = if i == self.tab { 0xFFFFFFFF } else { p.text };
            f.text(name, rect(r.left + 14.0, r.top, r.right - r.left - 14.0, 32.0), 14.0, i == self.tab, c, 0)?;
            if i == UPDATE && self.news {
                f.fill(rect(r.right - 20.0, r.top + 12.0, 8.0, 8.0), 4.0, if i == self.tab { 0xFFFFFFFF } else { RED })?;
            }
            f.hit(r, Act::Tab(i), 8.0)?;
        }
        f.text(TABS[self.tab], rect(SIDE + PAD, 18.0, 300.0, 32.0), 20.0, true, p.text, 0)?;
        let (says, colour) = match self.saved {
            _ if self.failed.contains(&true) => ("没能保存，请检查设置文件是否被占用".into(), RED),
            Some((h, m)) => (format!("✓ 已保存 {h}:{m:02}"), p.text),
            None => ("改动会自动保存".into(), p.soft),
        };
        f.text(&says, rect(SIDE + PAD, 18.0, WIDTH - SIDE - PAD * 2.0, 32.0), 13.0, false, colour, 2)?;
        match self.tab {
            0 => self.look(f),
            1 => self.typing(f),
            TRANSLATE => self.translating(f),
            VOICE if self.models.is_some() => self.model_list(f),
            VOICE => self.speaking(f),
            4 => self.numbers(f),
            START => self.start(f),
            UPDATE => self.updating(f),
            _ => self.about(f),
        }
    }

    /// The first page: each step is ticked off when it has really worked.
    fn start(&self, f: &mut Frame) -> Result<()> {
        let p = f.p;
        let c = f.card(66.0, 3, ROW)?;
        for (i, (name, note)) in [
            ("按 Win + 空格，换成 macime 拼音", "任务栏右下角出现“中”就对了"),
            ("在下面打 jintian，按空格", "拼音、首字母、英文可以混在一行里打"),
            ("按一下 Shift，打 tomo，按 Tab", "英文模式下会提示整个单词，Tab 补上"),
        ]
        .into_iter()
        .enumerate()
        {
            f.label(c, i, name, note)?;
            let r = rect(c.right - 16.0 - 24.0, c.top + ROW * i as f32 + (ROW - 24.0) / 2.0, 24.0, 24.0);
            let done = self.steps[i];
            f.fill(r, 12.0, if done { GREEN } else { p.well })?;
            f.text(if done { "✓" } else { ["1", "2", "3"][i] }, r, 13.0, true, if done { 0xFFFFFFFF } else { p.soft }, 1)?;
        }
        let c = f.card(FIRST_CARD.0, 1, FIRST_CARD.1)?;
        let (line, colour) = match &self.trouble {
            Some(_) => ("后台程序没有启动，现在打不了字。重新安装一次多半能好", RED),
            None if self.steps == [true; 3] => ("都会了。在别的程序里也是这样打。", p.text),
            None => ("在这里试", p.text),
        };
        f.text(line, rect(c.left + 16.0, c.top + 8.0, c.right - c.left - 32.0, 22.0), 13.0, true, colour, 0)?;
        f.fill(field_rect(FIRST), 7.0, p.field)?;
        f.hit(field_rect(FIRST), Act::Field(FIRST), 7.0)?;

        let c = f.card(342.0, 3, ROW)?;
        let y = |row: usize| c.top + ROW * row as f32 + (ROW - 30.0) / 2.0;
        f.label(c, 0, "翻译", "打完中文按 Tab 换成英文。要先填一个你自己的接口")?;
        f.button(rect(c.right - 16.0 - 84.0, y(0), 84.0, 30.0), if self.service.ready() { "已设置" } else { "去设置" }, false, Act::Go(TRANSLATE))?;
        let key = self.voice.hotkey;
        let how = if key == Hotkey::OFF { "说话出字，要先设快捷键".into() } else { format!("按住 {} 说话出字。也要先填接口", key.name()) };
        f.label(c, 1, "语音", &how)?;
        f.button(rect(c.right - 16.0 - 84.0, y(1), 84.0, 30.0), if self.voice.missing().is_none() { "已设置" } else { "去设置" }, false, Act::Go(VOICE))?;
        f.label(c, 2, "自动检查更新", "每天问一次 GitHub 有没有新版本，不发送打字内容")?;
        f.switch(c, 2, self.s.update, Act::Auto)?;
        if let Some(e) = &self.trouble {
            return f.lines(&format!("没有启动的原因：{e}"), rect(c.left, c.bottom + 8.0, c.right - c.left, 60.0), 12.0, p.soft);
        }
        f.text("以后右键点任务栏上的“中”，就能打开这个窗口。", rect(c.left, c.bottom + 14.0, c.right - c.left, 20.0), 12.5, false, p.soft, 0)
    }

    /// Look how far the user has come.
    fn follow_steps(&mut self) {
        let text = text_of(self.fields[FIRST]);
        let now = [chosen(), translate::has_chinese(&text), text.to_lowercase().contains("tomorrow")];
        let trouble = std::fs::read_to_string(settings::trouble(&self.user)).ok();
        let steps = [0, 1, 2].map(|i| self.steps[i] || now[i]);
        if (steps, &trouble) != (self.steps, &self.trouble) {
            (self.steps, self.trouble) = (steps, trouble);
            unsafe {
                let _ = InvalidateRect(self.hwnd, None, false);
            }
        }
    }

    /// Ask for a new version, or go on with the one found.
    fn go_on(&mut self) {
        let h = self.hwnd;
        match std::mem::replace(&mut self.update, Update::Asking) {
            // The project folder has its own way (tools/install.ps1): the installer would put a second
            // copy next to it, without the words learned here.
            Update::Found(r) if !engine::installed(&self.root) => {
                self.update = Update::Found(r);
                self.act(Act::Versions);
            }
            Update::Found(r) => {
                let (to, release) = (h.0 as isize, r.clone());
                self.update = Update::Loading(r, 0);
                later::<std::result::Result<Ready, String>>(h, WM_LOADED, move || {
                    let mut last = 0;
                    release.download(&mut |got| {
                        let part = (got * 100 / release.size.max(1)) as usize;
                        if part != last {
                            last = part;
                            unsafe {
                                let _ = PostMessageW(HWND(to as _), WM_LOADING, WPARAM(part), LPARAM(0));
                            }
                        }
                    })
                });
            }
            // On its way already.
            busy @ (Update::Asking | Update::Loading(..) | Update::Installing) => self.update = busy,
            _ => {
                let root = self.root.clone();
                later::<Found>(h, WM_FOUND, move || update::check(&root));
            }
        }
    }

    fn found(&mut self, found: Found) {
        let found = found.and_then(|f| {
            self.past = f.all;
            f.new
        });
        if let Ok(r) = &found {
            let mut news = News::load(&self.user);
            news.found(r);
            // Seen here: no notice about it any more.
            news.told = news.version.clone();
            news.save(&self.user);
            self.news = news.waiting();
        }
        self.update = match found {
            Ok(Some(r)) => Update::Found(r),
            Ok(None) if self.updated => Update::Done,
            Ok(None) => Update::Latest,
            Err(e) => Update::Failed(e),
        };
    }

    /// Start the installer, which closes this window; if it ends before that, nothing was installed.
    fn install(&mut self, ready: std::result::Result<Ready, String>) {
        self.update = match ready {
            Ok(ready) => {
                self.save_fields(false);
                // Not here: Windows looks through a program this large before it starts it.
                later::<String>(self.hwnd, WM_ENDED, move || match ready.install().map(|mut c| c.wait()) {
                    Ok(s) => format!("没有装上：安装被取消了（{}）", s.ok().and_then(|s| s.code()).unwrap_or(-1)),
                    Err(e) => e,
                });
                Update::Installing
            }
            Err(e) => Update::Failed(e),
        };
    }

    fn look(&self, f: &mut Frame) -> Result<()> {
        // The real candidate bar, drawn by the code that draws it while typing.
        let stage = f.card(66.0, 1, 150.0)?;
        let px = self.dpi / 96.0;
        let items: Vec<String> = PREVIEW[..self.s.page].iter().map(|s| s.to_string()).collect();
        let img = self.draw.draw(&items, 0, &self.s.theme(), px * self.s.scale())?;
        let (w, h) = (img.width as f32 / px, img.height as f32 / px);
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: self.dpi,
            dpiY: self.dpi,
        };
        let m = img.margin as f32 / px;
        // Left-aligned like the real one; a bar wider than the card is cut off at its edge.
        let x = (stage.left + (stage.right - stage.left - w) / 2.0).max(stage.left + 16.0 - m);
        let y = stage.top + 30.0 + (stage.bottom - stage.top - 30.0 - h) / 2.0;
        f.text("jin'tian", rect(x + m + 2.0, y + m - 32.0, 200.0, 24.0), 15.0, false, f.p.text, 0)?;
        unsafe {
            let bmp = f.rt.CreateBitmap(D2D_SIZE_U { width: img.width, height: img.height }, Some(img.pixels.as_ptr() as _), img.width * 4, &props)?;
            f.rt.PushAxisAlignedClip(&stage, D2D1_ANTIALIAS_MODE_ALIASED);
            f.rt.DrawBitmap(&bmp, Some(&rect(x, y, w, h)), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
            f.rt.PopAxisAlignedClip();
        }
        let c = f.card(232.0, 3, ROW)?;
        let own = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        f.label(c, 0, "颜色", "")?;
        f.choices(c, 0, &own(&["跟随系统", "浅色", "深色"]), self.s.look, 78.0, Act::Look)?;
        f.label(c, 1, "候选框大小", "")?;
        f.choices(c, 1, &own(&["小", "标准", "大", "特大"]), self.s.size, 58.5, Act::Size)?;
        f.label(c, 2, "每页候选个数", "")?;
        let pages: Vec<String> = PAGES.iter().map(|n| n.to_string()).collect();
        f.choices(c, 2, &pages, PAGES.iter().position(|n| *n == self.s.page).unwrap_or(4), 46.8, Act::Page)
    }

    fn typing(&self, f: &mut Frame) -> Result<()> {
        let c = f.card(66.0, 4, ROW)?;
        f.label(c, 0, "单按 Shift 切换中英文", "关闭后，只能点任务栏上的“中 / 英”来切换")?;
        f.switch(c, 0, self.s.shift, Act::Shift)?;
        f.label(c, 1, "中文标点", "关闭后，打中文时也直接输入英文标点")?;
        f.switch(c, 1, self.s.chinese_punct, Act::Punct)?;
        f.label(c, 2, "智能排序", "用本机的小模型，按前面刚打的字调整候选顺序")?;
        f.switch(c, 2, self.s.smart, Act::Smart)?;
        f.label(c, 3, "英文单词预测", "英文模式下在光标下面提示整个单词，按 Tab 补上")?;
        f.switch(c, 3, self.s.predict, Act::Predict)
    }

    fn translating(&self, f: &mut Frame) -> Result<()> {
        let p = f.p;
        let c = f.card(66.0, 2, ROW)?;
        f.label(c, 0, "按 Tab 翻译成英文", "打完或说完按 Tab 换成英文；有英文单词提示时仍是补全")?;
        f.switch(c, 0, self.s.translate, Act::Translate)?;
        f.label(c, 1, "翻译后自动发送", "替你按一次回车；多行内容和终端里不会自动按")?;
        f.switch(c, 1, self.s.translate_send, Act::Send)?;

        let c = f.card(FIELDS, 3, ROW)?;
        for (i, (name, note)) in [("接口地址", "兼容 OpenAI 的接口"), ("密钥", "加密后存在本机"), ("模型", "服务商给的模型名")].iter().enumerate() {
            f.label(c, i, name, note)?;
            f.fill(field_rect(i), 7.0, p.field)?;
            f.hit(field_rect(i), Act::Field(i), 7.0)?;
        }

        self.check_row(f, 0, c)?;
        for (i, line) in ["按 Tab 时，光标前的这一行或刚说的话会发到上面的接口，由对方按它的规则处理。", "打字时不联网。"].iter().enumerate() {
            f.text(line, rect(c.left, c.bottom + 60.0 + 21.0 * i as f32, c.right - c.left, 20.0), 12.5, false, p.soft, 0)?;
        }
        Ok(())
    }

    /// Below the card of a service: the button, and what came of the test.
    fn check_row(&self, f: &mut Frame, i: usize, card: D2D_RECT_F) -> Result<()> {
        let p = f.p;
        let y = card.bottom + 10.0;
        f.button(rect(card.left, y, 104.0, 30.0), "保存并测试", false, Act::Test)?;
        let missing = if i == 0 { self.service.missing() } else { self.voice.missing() };
        let c = &self.checks[i];
        let (says, colour) = match &c.result {
            _ if c.running => ("正在测试…".into(), p.accent),
            Some((Ok(text), s)) => {
                let well = if *s < 5.0 { "✓ 可以用" } else { "能用，但比较慢" };
                let text = if i == 0 { format!("{SAMPLE} → {text}") } else { format!("听到“{text}”") };
                (format!("{well}（{s:.1} 秒）：{text}"), p.text)
            }
            Some((Err(e), _)) => (format!("✗ 不能用：{e}"), RED),
            None if missing.is_some() => ("填好以后会自动测试".into(), p.soft),
            None if c.dirty => ("改过了，还没测试：按回车，或点左边".into(), p.soft),
            None if i == 0 => (format!("会把“{SAMPLE}”发给这个接口试一下"), p.soft),
            None => ("会发一小段自带的录音试一下，不用你说话".into(), p.soft),
        };
        f.text(&says, rect(card.left + 116.0, y, card.right - card.left - 116.0, 30.0), 12.5, false, colour, 0)
    }

    fn speaking(&self, f: &mut Frame) -> Result<()> {
        let p = f.p;
        // A box like any other: the words come into it the way they do everywhere.
        let c = f.card(STAGE.0, 1, STAGE.1)?;
        let key = self.voice.hotkey;
        let (line, colour) = match (&self.no_models, self.voice.missing()) {
            (Some(e), _) => (format!("没有取到模型列表：{e}"), RED),
            (_, Some(m)) => (format!("{m}，填好就能用"), RED),
            _ if key == Hotkey::OFF => ("先在下面设一个快捷键".into(), RED),
            _ => (format!("在这里试：点进框里，按住 {} 说话", key.name()), p.text),
        };
        f.text(&line, rect(c.left + 16.0, c.top + 9.0, c.right - c.left - 32.0, 22.0), 13.0, true, colour, 0)?;
        let r = field_rect(TRY);
        f.fill(r, 7.0, p.field)?;
        f.hit(r, Act::Field(TRY), 7.0)?;
        self.voice_rows(f)
    }
    fn voice_rows(&self, f: &mut Frame) -> Result<()> {
        let p = f.p;
        let own = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let c = f.card(VOICE_CARD, 6, ROW)?;
        f.label(c, 0, "识别服务", "")?;
        f.choices(c, 0, &own(&["OpenRouter", "自定义"]), !self.voice.router as usize, 110.0, Act::Router)?;
        let note = if self.voice.router { "" } else { "兼容 OpenAI 的接口" };
        for (i, (name, note)) in [("接口地址", note), ("密钥", "加密后存在本机"), ("模型", "")].iter().enumerate() {
            f.label(c, i + 1, name, note)?;
            let r = field_rect(i + 3);
            if i == 0 && self.voice.router {
                f.text("openrouter.ai/api/v1", r, 14.0, false, p.soft, 2)?;
                continue;
            }
            f.fill(r, 7.0, p.field)?;
            f.hit(r, Act::Field(i + 3), 7.0)?;
            if i == 2 && self.voice.router {
                // Before the box, which it is part of, so that a click finds the button first.
                let b = models_rect();
                f.text("选择", b, 13.0, true, p.accent, 1)?;
                f.hit(b, Act::Models, 7.0)?;
                let n = f.hits.len();
                f.hits.swap(n - 1, n - 2);
            }
        }
        f.label(c, 4, "说的语言", "选中文会要求写简体字")?;
        f.choices(c, 4, &own(&voice::LANGUAGES.map(|l| l.0)), self.voice.language, 73.3, Act::Language)?;
        f.label(c, 5, "快捷键", if self.capture.is_some() { "Esc 取消" } else { "点右边，再按键盘" })?;
        let y = c.top + ROW * 5.0 + (ROW - FIELD_H) / 2.0;
        let r = rect(c.right - 16.0 - FIELD_W, y, FIELD_W - 74.0, FIELD_H);
        f.fill(r, 7.0, p.field)?;
        let (says, colour, size) = match self.capture {
            Some(Some(no)) => (no.to_string(), RED, 12.0),
            Some(None) => ("请按下想用的键…".into(), p.accent, 14.0),
            None => (self.voice.hotkey.name(), p.text, 14.0),
        };
        if self.capture.is_some() {
            f.stroke(r, 7.0, p.accent, 1.5)?;
        }
        if size < 14.0 {
            f.lines(&says, rect(r.left + 10.0, r.top - 8.0, r.right - r.left - 20.0, FIELD_H + 16.0), 11.5, colour)?;
        } else {
            f.text(&says, r, size, self.capture.is_none(), colour, 1)?;
        }
        f.hit(r, Act::Capture, 7.0)?;
        f.button(rect(r.right + 8.0, y, 66.0, FIELD_H), if self.voice.hotkey == Hotkey::OFF { "默认" } else { "关闭" }, false, Act::KeyOff)?;

        self.check_row(f, 1, c)?;
        let key = self.voice.hotkey;
        let how = if key.slow() && key.mods == 0 && hotkey::modifier(key.vk) == hotkey::SHIFT {
            "按住约半秒开始听，松开停。单按 Shift 要用来切换中英文，所以不能按一下连续说。"
        } else if key.slow() || key.mods != 0 {
            "按住说，松开停；或者按一下就松开，一直说，再按其中任意一个键停。"
        } else {
            "按住说，松开停；或者按一下就松开，一直说，再按一下停。"
        };
        let cost = if self.voice.service().model.ends_with(":free") {
            "免费模型每分钟限 20 次请求，说得久了，出字会变慢。"
        } else {
            "边说边出字会反复识别，费用约是只识别一遍的几倍。"
        };
        for (i, line) in [how, "Esc 撤回，回车写完就发送，Tab 译成英文。录音只发给上面的服务，不存盘。", cost].into_iter().enumerate() {
            f.text(line, rect(c.left, c.bottom + 47.0 + 18.0 * i as f32, c.right - c.left, 18.0), 12.0, false, p.soft, 0)?;
        }
        Ok(())
    }
    fn model_list(&self, f: &mut Frame) -> Result<()> {
        let p = f.p;
        let c = f.card(STAGE.0, MODELS, MODEL_H)?;
        let Some(list) = self.models.as_ref().and_then(|m| m.as_ref()) else {
            f.text("正在取 OpenRouter 的模型列表…", c, 14.0, false, p.soft, 1)?;
            return f.button(rect(c.left, c.bottom + 16.0, 96.0, 30.0), "返回", false, Act::Tab(VOICE));
        };
        for (row, (id, name)) in list.iter().enumerate().skip(self.top).take(MODELS) {
            let r = rect(c.left, c.top + MODEL_H * (row - self.top) as f32, c.right - c.left, MODEL_H);
            let on = *id == self.voice.services[0].model;
            f.text(name, rect(r.left + 16.0, r.top, 250.0, MODEL_H), 14.0, on, if on { p.accent } else { p.text }, 0)?;
            f.text(id, rect(r.left + 270.0, r.top, r.right - r.left - 294.0, MODEL_H), 12.0, false, p.soft, 2)?;
            f.hit(rect(r.left + 4.0, r.top + 3.0, r.right - r.left - 8.0, MODEL_H - 6.0), Act::Model(row), 7.0)?;
        }
        if list.len() > MODELS {
            let all = c.bottom - c.top - 16.0;
            let part = MODELS as f32 / list.len() as f32;
            let at = self.top as f32 / list.len() as f32;
            f.fill(rect(c.right - 8.0, c.top + 8.0 + all * at, 4.0, all * part), 2.0, p.well)?;
        }
        f.button(rect(c.left, c.bottom + 16.0, 96.0, 30.0), "返回", false, Act::Tab(VOICE))?;
        f.text(&format!("共 {} 个，滚轮翻看", list.len()), rect(c.left + 110.0, c.bottom + 16.0, 300.0, 30.0), 12.5, false, p.soft, 0)
    }

    /// Show the texts of the service now chosen.
    fn fill_voice(&self) {
        let s = self.voice.service();
        for (e, text) in self.fields[3..].iter().zip([&s.url, &s.key, &s.model]) {
            unsafe {
                let _ = SetWindowTextW(*e, &HSTRING::from(text));
            }
        }
    }

    fn save_voice(&mut self, new: Voice) {
        if new != self.voice || self.failed[2] {
            self.wrote(2, new.save(&self.voice_file));
            if new.router != self.voice.router || new.services != self.voice.services {
                self.checks[1].changed();
            }
            self.voice = new;
        }
    }

    /// Show that something was written, or was not.
    fn wrote(&mut self, i: usize, done: std::io::Result<()>) {
        self.failed[i] = done.is_err();
        if done.is_ok() {
            let now = unsafe { GetLocalTime() };
            self.saved = Some((now.wHour, now.wMinute));
        }
    }

    /// Read the next key the user presses, or stop doing so.
    fn set_capture(&mut self, to: Option<Option<&'static str>>) {
        self.capture = to;
        unsafe {
            // Tells the server that the present key is only a key meanwhile.
            if to.is_some() {
                let _ = SetPropW(self.hwnd, hotkey::CAPTURE, HANDLE(1 as _));
                let _ = SetFocus(self.hwnd);
            } else {
                let _ = RemovePropW(self.hwnd, hotkey::CAPTURE);
            }
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }

    /// A key went down or up while reading the new one.
    fn captured(&mut self, w: WPARAM, l: LPARAM, up: bool) {
        // Windows gives left and right the same number.
        let far = l.0 >> 24 & 1 != 0;
        let vk = match (w.0 as u16, far) {
            (0x11, _) => 0xA2 + far as u16,
            (0x12, _) => 0xA4 + far as u16,
            (0x10, _) => if l.0 >> 16 & 0xFF == 0x36 { 0xA1 } else { 0xA0 },
            (vk, _) => vk,
        };
        let alone = hotkey::modifier(vk) != 0;
        if vk == VK_ESCAPE.0 {
            return self.set_capture(None);
        }
        // Our own, from below.
        if vk == 0xE8 {
            return;
        }
        if alone && !up && l.0 >> 30 & 1 == 0 {
            self.spoiled = false;
            // Or else Win would open the Start menu when it is let go.
            hotkey::send(&[hotkey::stroke(0xE8, false), hotkey::stroke(0xE8, true)]);
        }
        if alone && self.spoiled {
            return;
        }
        // A modifier by itself counts when it is let go; other keys when they go down. Print Screen
        // only ever goes up.
        if alone != up && !(up && vk == VK_SNAPSHOT.0) {
            return;
        }
        let mut mods = 0;
        {
            for (bit, k) in [(hotkey::CTRL, VK_CONTROL), (hotkey::ALT, VK_MENU), (hotkey::SHIFT, VK_SHIFT), (hotkey::WIN, VK_LWIN), (hotkey::WIN, VK_RWIN)] {
                if unsafe { GetKeyState(k.0 as i32) } < 0 {
                    mods |= bit;
                }
            }
        }
        // Itself is no longer down; others with it make Ctrl+Win and the like.
        let key = Hotkey { mods: mods & !hotkey::modifier(vk), vk };
        match key.refused() {
            Some(no) => {
                self.spoiled = true;
                self.set_capture(Some(Some(no)));
            }
            None => {
                self.save_voice(Voice { hotkey: key, ..self.voice.clone() });
                self.set_capture(None);
            }
        }
    }
    /// Put the text boxes in their places, or away on the other pages.
    fn place_fields(&mut self) {
        let k = self.dpi / 96.0;
        unsafe {
            let old = std::mem::replace(
                &mut self.field_font,
                CreateFontW(-(14.0 * k).round() as i32, 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET.0 as u32, 0, 0, CLEARTYPE_QUALITY.0 as u32, 0, &self.draw.font),
            );
            // As tall as a line of text, so that it sits in the middle of the drawn box.
            let h = (20.0 * k).round() as i32;
            for (i, e) in self.fields.iter().enumerate() {
                let r = field_rect(i);
                let h = if i >= TRY { ((r.bottom - r.top - 10.0) * k).round() as i32 } else { h };
                let y = ((r.top + r.bottom) / 2.0 * k).round() as i32 - h / 2;
                SendMessageW(*e, WM_SETFONT, WPARAM(self.field_font.0 as usize), LPARAM(1));
                let button = if i == 5 && self.voice.router { 66.0 } else { 0.0 };
                let _ = MoveWindow(*e, ((r.left + 10.0) * k).round() as i32, y, ((r.right - r.left - 20.0 - button) * k).round() as i32, h, true);
                let shown = if i == FIRST { self.tab == START } else if i < 3 { self.tab == TRANSLATE } else { self.tab == VOICE && self.models.is_none() && !(i == 3 && self.voice.router) };
                let _ = ShowWindow(*e, if shown { SW_SHOWNA } else { SW_HIDE });
            }
            if !old.is_invalid() {
                let _ = DeleteObject(old);
            }
        }
    }

    /// Write what is in the text boxes, if it is new; or in any case those of this page, if `now`.
    fn save_fields(&mut self, now: bool) {
        self.failed[1] |= now && self.tab == TRANSLATE;
        self.failed[2] |= now && self.tab == VOICE;
        let [url, key, model, voice_url, voice_key, voice_model, ..] = self.fields.map(text_of);
        let new = Service { url, model, key };
        if new != self.service || self.failed[1] {
            self.wrote(1, new.save(&self.service_file));
            if new != self.service {
                self.checks[0].changed();
            }
            self.service = new;
        }
        let mut new = self.voice.clone();
        let own = !new.router as usize;
        let url = if new.router { voice::OPENROUTER.into() } else { voice_url };
        new.services[own] = voice::Service { url, key: voice_key, model: voice_model };
        self.save_voice(new);
    }

    /// Try the service for translating (0) or for speech (1).
    fn check(&mut self, i: usize) {
        let missing = if i == 0 { self.service.missing() } else { self.voice.missing() };
        let c = &mut self.checks[i];
        if c.running {
            return;
        }
        *c = Check { number: c.number + 1, running: missing.is_none(), ..Default::default() };
        if let Some(m) = missing {
            c.result = Some((Err(m.into()), 0.0));
            return;
        }
        let number = c.number;
        let (service, voice) = (self.service.clone(), self.voice.clone());
        later::<Done>(self.hwnd, WM_TESTED, move || {
            let start = std::time::Instant::now();
            let result = if i == 0 { service.translate(SAMPLE) } else { voice.try_out() };
            (i, number, result, start.elapsed().as_secs_f32())
        });
    }

    /// Try what was changed, once the user is through with it. Not between two boxes, and not when
    /// they go to another window, perhaps to copy the key: the old key is not for the new address.
    fn check_changed(&mut self) {
        let (at, front) = unsafe { (GetFocus(), GetActiveWindow() == self.hwnd) };
        if !front || self.fields[..TRY].contains(&at) {
            return;
        }
        if self.checks[0].dirty && self.service.missing().is_none() {
            self.check(0);
        }
        if self.checks[1].dirty && self.voice.missing().is_none() {
            self.check(1);
        }
    }
    fn numbers(&self, f: &mut Frame) -> Result<()> {
        let p = f.p;
        let c = f.card(66.0, 1, ROW)?;
        f.label(c, 0, "记录选词位置", "只记次数和选了第几个，不记任何文字")?;
        f.switch(c, 0, self.s.stats, Act::Stats)?;

        let stats = Stats::load(&self.user.join("stats.txt"));
        let sum = |len: Option<&str>, top: u32| -> u64 {
            stats.counts().iter().filter(|((_, l, at), _)| *at <= top && len.is_none_or(|x| x == l)).map(|(_, n)| n).sum()
        };
        let total = sum(None, 99);
        let c = f.card(138.0, 1, 92.0)?;
        let w = (c.right - c.left) / 4.0;
        for (i, (value, name)) in [
            (percent(sum(None, 1), total), "第一个就对"),
            (percent(sum(None, 3), total), "在前三个里"),
            (percent(sum(None, 9), total), "在前九个里"),
            (total.to_string(), "总共选词"),
        ]
        .into_iter()
        .enumerate()
        {
            let x = c.left + w * i as f32;
            f.text(&value, rect(x, c.top + 16.0, w, 36.0), 26.0, true, p.text, 1)?;
            f.text(name, rect(x, c.top + 56.0, w, 18.0), 12.0, false, p.soft, 1)?;
        }

        let c = f.card(246.0, 1, 196.0)?;
        f.text("按输入长度看“第一个就对”", rect(c.left + 16.0, c.top + 10.0, 300.0, 22.0), 13.0, true, p.text, 0)?;
        for (i, len) in LETTERS.iter().enumerate() {
            let y = c.top + 40.0 + 29.0 * i as f32;
            let (n, all) = (sum(Some(len), 1), sum(Some(len), 99));
            f.text(&format!("{len} 个字母"), rect(c.left + 16.0, y, 96.0, 22.0), 12.0, false, p.soft, 0)?;
            let bar = rect(c.left + 116.0, y + 7.0, c.right - c.left - 116.0 - 130.0, 8.0);
            f.fill(bar, 4.0, p.well)?;
            if n > 0 {
                let w = ((bar.right - bar.left) * n as f32 / all as f32).max(8.0);
                f.fill(rect(bar.left, bar.top, w, 8.0), 4.0, p.accent)?;
            }
            let note = if all == 0 { "还没有数据".into() } else { format!("{}  共 {all} 次", percent(n, all)) };
            f.text(&note, rect(c.right - 126.0, y, 110.0, 22.0), 12.0, false, p.soft, 2)?;
        }
        if total > 0 {
            let (name, w) = if self.sure { ("确定清空？不能恢复", 160.0) } else { ("清空统计", 96.0) };
            f.button(rect(c.right - w, 456.0, w, 30.0), name, self.sure, Act::Clear)?;
        }
        Ok(())
    }

    /// The icon of macime in a card, and two lines beside it.
    fn heading(&self, f: &Frame, c: D2D_RECT_F, title: &str, says: &str, colour: u32) -> Result<()> {
        f.fill(rect(c.left + 16.0, c.top + 18.0, 48.0, 48.0), 11.5, f.p.accent)?;
        f.text("拼", rect(c.left + 16.0, c.top + 17.0, 48.0, 48.0), 30.0, true, 0xFFFFFFFF, 1)?;
        f.text(title, rect(c.left + 80.0, c.top + 19.0, 260.0, 24.0), 16.0, true, f.p.text, 0)?;
        f.text(says, rect(c.left + 80.0, c.top + 44.0, c.right - c.left - 80.0 - 148.0, 20.0), 12.5, false, colour, 0)
    }

    fn updating(&self, f: &mut Frame) -> Result<()> {
        let p = f.p;
        let own = engine::installed(&self.root);
        let c = f.card(66.0, 1, 84.0)?;
        let mb = |n: u64| (n + (1 << 20) - 1) >> 20;
        let (says, colour, button): (String, u32, &str) = match &self.update {
            Update::Idle => ("新版本从 GitHub 来".into(), p.soft, "检查更新"),
            Update::Asking => ("正在问 GitHub…".into(), p.soft, "检查更新"),
            Update::Latest => ("已经是最新的".into(), p.soft, "检查更新"),
            Update::Done => ("更新好了，已经是最新的".into(), p.text, "检查更新"),
            Update::Found(r) if own => (format!("可以更新到 {}，要下载 {} MB", r.version, mb(r.size)), p.text, "下载并安装"),
            Update::Found(r) => (format!("{} 已发布。这是开发版，不会自动装", r.version), p.text, "看新版本"),
            Update::Loading(r, part) => (format!("正在下载 {}：{} / {} MB", r.version, mb(r.size * *part as u64 / 100), mb(r.size)), p.soft, "正在下载…"),
            Update::Installing => ("请在弹出的窗口里点“是”，装好会自己回来".into(), p.text, "正在安装…"),
            Update::Failed(e) => (e.clone(), RED, "再试一次"),
        };
        self.heading(f, c, &format!("macime {VERSION}"), &says, colour)?;
        let b = rect(c.right - 16.0 - 120.0, c.top + 27.0, 120.0, 30.0);
        if matches!(self.update, Update::Found(_)) {
            // The one thing to do here.
            f.fill(b, 8.0, p.accent)?;
            f.text(button, b, 13.0, true, 0xFFFFFFFF, 1)?;
            f.hit(b, Act::Update, 8.0)?;
        } else {
            f.button(b, button, false, Act::Update)?;
        }
        if let Update::Loading(_, part) = &self.update {
            let bar = rect(c.left + 80.0, c.top + 70.0, c.right - c.left - 80.0 - 152.0, 4.0);
            f.fill(bar, 2.0, p.well)?;
            f.fill(rect(bar.left, bar.top, ((bar.right - bar.left) * *part as f32 / 100.0).max(4.0), 4.0), 2.0, p.accent)?;
        }

        let c = f.card(166.0, 1, ROW)?;
        f.label(c, 0, "自动检查更新", "每天问一次 GitHub，有新版本只提醒一次，不会自己安装")?;
        f.switch(c, 0, self.s.update, Act::Auto)?;

        // As many versions as there is room for; the rest is on GitHub.
        let (top, end) = (234.0, HEIGHT - 58.0);
        let height = |v: &Past| 44.0 + 21.0 * v.notes.len() as f32;
        let mut all = 36.0;
        let mut shown = 0;
        for v in &self.past {
            if top + all + height(v) > end {
                break;
            }
            all += height(v);
            shown += 1;
        }
        let c = f.card(top, 1, if shown > 0 { all } else { 84.0 })?;
        f.text("每个版本的变化", rect(c.left + 16.0, c.top + 10.0, 300.0, 22.0), 13.0, true, p.text, 0)?;
        if shown == 0 {
            f.text("连上 GitHub 以后，这里会列出来。", rect(c.left + 16.0, c.top + 42.0, c.right - c.left - 32.0, 20.0), 12.5, false, p.soft, 0)?;
        }
        let mut y = c.top + 36.0;
        for (i, v) in self.past[..shown].iter().enumerate() {
            if i > 0 {
                f.fill(rect(c.left + 16.0, y, c.right - c.left - 32.0, 1.0), 0.0, p.line)?;
            }
            f.text(&v.version, rect(c.left + 16.0, y + 8.0, 80.0, 22.0), 14.0, true, p.text, 0)?;
            let (tag, colour) = if update::newer(&v.version, VERSION) { ("新版本", p.accent) } else if v.version == VERSION { ("现在用的", p.soft) } else { ("", p.soft) };
            f.text(tag, rect(c.left + 80.0, y + 8.0, 120.0, 22.0), 12.0, true, colour, 0)?;
            f.text(&v.date, rect(c.right - 136.0, y + 8.0, 120.0, 22.0), 12.0, false, p.soft, 2)?;
            for (n, line) in v.notes.iter().enumerate() {
                f.text(&format!("• {line}"), rect(c.left + 16.0, y + 32.0 + 21.0 * n as f32, c.right - c.left - 32.0, 20.0), 12.5, false, p.soft, 0)?;
            }
            y += height(v);
        }
        f.button(rect(c.left, c.bottom + 12.0, 152.0, 30.0), "在 GitHub 上看全部", false, Act::Versions)
    }

    fn about(&self, f: &mut Frame) -> Result<()> {
        let p = f.p;
        let c = f.card(66.0, 1, 84.0)?;
        self.heading(f, c, ipc::NAME, &format!("版本 {VERSION}"), p.soft)?;
        f.button(rect(c.right - 16.0 - 120.0, c.top + 27.0, 120.0, 30.0), if self.news { "有新版本" } else { "更新" }, false, Act::Go(UPDATE))?;

        let c = f.card(166.0, 1, 136.0)?;
        f.text("打字不联网", rect(c.left + 16.0, c.top + 12.0, 400.0, 24.0), 14.0, true, p.text, 0)?;
        for (i, line) in [
            "• 词库、模型和计算都在本机。只有翻译、语音和检查更新会联网。",
            "• 选过的词会记在本机的用户词典里，这样下次能排得更靠前。",
            "• 打字的上文只放在内存里，用来排序和预测英文单词，不写进文件。",
            "• 遇到密码框时不接管按键。",
        ]
        .iter()
        .enumerate()
        {
            f.text(line, rect(c.left + 16.0, c.top + 40.0 + 21.0 * i as f32, c.right - c.left - 32.0, 20.0), 12.5, false, p.soft, 0)?;
        }

        let c = f.card(318.0, 1, ROW)?;
        f.label(c, 0, "我的数据", &self.user.display().to_string())?;
        f.button(rect(c.right - 16.0 - 96.0, c.top + 11.0, 96.0, 30.0), "打开文件夹", false, Act::Folder)
    }
    fn act(&mut self, a: Act) {
        let before = self.s.clone();
        let asked = std::mem::take(&mut self.sure);
        if self.capture.is_some() {
            self.set_capture(None);
        }
        match a {
            Act::Tab(i) | Act::Go(i) => {
                self.save_fields(false);
                self.models = None;
                self.no_models = None;
                self.tab = i;
                self.place_fields();
                if i == START {
                    self.follow_steps();
                    unsafe {
                        SetTimer(self.hwnd, START_TIMER, 400, None);
                    }
                }
                // The user came because of it.
                self.news = News::load(&self.user).waiting();
                // And with the daily question allowed, this one is too: the list of versions comes with it.
                let ask = self.news || (self.s.update && self.past.is_empty());
                if i == UPDATE && ask && matches!(self.update, Update::Idle | Update::Latest | Update::Done | Update::Failed(_)) {
                    self.go_on();
                }
            }
            Act::Auto => self.s.update ^= true,
            Act::Update => self.go_on(),
            Act::Versions => unsafe {
                ShellExecuteW(None, w!("open"), &HSTRING::from(update::PAGE), None, None, SW_SHOWNORMAL);
            },
            Act::Translate => self.s.translate ^= true,
            Act::Send => self.s.translate_send ^= true,
            Act::Field(i) => unsafe {
                let _ = SetFocus(self.fields[i]);
            },
            Act::Test => {
                self.save_fields(true);
                self.check((self.tab == VOICE) as usize);
            }
            Act::Router(i) => {
                self.save_fields(false);
                self.save_voice(Voice { router: i == 0, ..self.voice.clone() });
                self.fill_voice();
                self.place_fields();
                self.check_changed();
            }
            Act::Language(i) => self.save_voice(Voice { language: i, ..self.voice.clone() }),
            Act::Capture => {
                self.save_fields(false);
                self.set_capture(Some(None));
            }
            Act::KeyOff => {
                let hotkey = if self.voice.hotkey == Hotkey::OFF { Hotkey::default() } else { Hotkey::OFF };
                self.save_voice(Voice { hotkey, ..self.voice.clone() });
            }
            Act::Models => {
                self.save_fields(false);
                (self.models, self.no_models, self.top) = (Some(None), None, 0);
                self.place_fields();
                later(self.hwnd, WM_MODELS, voice::models);
            }
            Act::Model(i) => {
                if let Some((id, _)) = self.models.take().flatten().and_then(|l| l.get(i).cloned()) {
                    let mut new = self.voice.clone();
                    new.services[0].model = id;
                    self.save_voice(new);
                    self.fill_voice();
                }
                self.place_fields();
                self.check_changed();
            }
            Act::Look(i) => self.s.look = i,
            Act::Size(i) => self.s.size = i,
            Act::Page(i) => self.s.page = PAGES[i],
            Act::Shift => self.s.shift ^= true,
            Act::Punct => self.s.chinese_punct ^= true,
            Act::Smart => self.s.smart ^= true,
            Act::Stats => self.s.stats ^= true,
            Act::Predict => self.s.predict ^= true,
            Act::Clear if asked => {
                // The server starts from zero when it finds the file gone.
                self.wrote(0, std::fs::remove_file(self.user.join("stats.txt")));
            }
            Act::Clear => self.sure = true,
            Act::Folder => unsafe {
                ShellExecuteW(None, w!("explore"), &HSTRING::from(self.user.as_os_str()), None, None, SW_SHOWNORMAL);
            },
        }
        if self.s != before {
            self.wrote(0, self.s.save(&self.file));
            if self.failed[0] {
                self.s = before;
            }
            self.caption();
        }
        unsafe {
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }

    /// Title bar in the colour of the window.
    fn caption(&self) {
        let dark = BOOL::from(self.dark());
        let p = if self.dark() { &DARK } else { &LIGHT };
        let bar = bgr(p.back);
        unsafe {
            let (_, old) = FIELD_LOOK.replace((self.dark(), CreateSolidBrush(bgr(p.field))));
            if !old.is_invalid() {
                let _ = DeleteObject(old);
            }
            for e in self.fields {
                let _ = InvalidateRect(e, None, true);
            }
            let _ = DwmSetWindowAttribute(self.hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as _, 4);
            let _ = DwmSetWindowAttribute(self.hwnd, DWMWA_CAPTION_COLOR, &bar as *const _ as _, 4);
        }
    }

    fn at(&self, l: LPARAM) -> Option<Act> {
        let k = 96.0 / self.dpi;
        let (x, y) = ((l.0 as i16) as f32 * k, ((l.0 >> 16) as i16) as f32 * k);
        self.hits.iter().find(|(r, _)| x >= r.left && x < r.right && y >= r.top && y < r.bottom).map(|h| h.1)
    }

    fn step(&mut self, back: bool) {
        let n = self.hits.len();
        if n == 0 {
            return;
        }
        let now = self.focus.and_then(|a| self.hits.iter().position(|h| h.1 == a));
        let next = match (now, back) {
            (None, false) => 0,
            (None, true) => n - 1,
            (Some(i), false) => (i + 1) % n,
            (Some(i), true) => (i + n - 1) % n,
        };
        self.focus = Some(self.hits[next].1);
        unsafe {
            let _ = SetFocus(if let Some(Act::Field(i)) = self.focus { self.fields[i] } else { self.hwnd });
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }
}

fn frame_size(dpi: u32) -> (i32, i32) {
    let k = dpi as f32 / 96.0;
    let mut r = RECT { left: 0, top: 0, right: (WIDTH * k).round() as i32, bottom: (HEIGHT * k).round() as i32 };
    unsafe {
        let _ = AdjustWindowRectExForDpi(&mut r, STYLE, false, WINDOW_EX_STYLE(0), dpi);
    }
    (r.right - r.left, r.bottom - r.top)
}

const STYLE: WINDOW_STYLE = WINDOW_STYLE(WS_OVERLAPPED.0 | WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0 | WS_CLIPCHILDREN.0);

unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let app = GetWindowLongPtrW(h, GWLP_USERDATA) as *mut App;
    match m {
        WM_CTLCOLOREDIT => {
            let (dark, brush) = FIELD_LOOK.get();
            let dc = HDC(w.0 as _);
            SetTextColor(dc, if dark { COLORREF(0xF0F0F0) } else { COLORREF(0x1A1A1A) });
            SetBkColor(dc, bgr(if dark { DARK.field } else { LIGHT.field }));
            return LRESULT(brush.0 as isize);
        }
        // Sent in the middle of other things: look at it later.
        WM_COMMAND if !app.is_null() => {
            let _ = PostMessageW(h, WM_FIELD, w, l);
            return LRESULT(0);
        }
        _ => {}
    }
    // Every call arrives on this one thread, and BUSY keeps a second one away from `app`.
    if app.is_null() || BUSY.replace(true) {
        return DefWindowProcW(h, m, w, l);
    }
    let done = handle(&mut *app, h, m, w, l);
    BUSY.set(false);
    done.unwrap_or_else(|| DefWindowProcW(h, m, w, l))
}

/// None: Windows should do what it usually does.
unsafe fn handle(app: &mut App, h: HWND, m: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
    match m {
        WM_FIELD => {
            let i = (w.0 & 0xFFFF).wrapping_sub(1);
            match (w.0 >> 16) as u32 {
                EN_CHANGE => {
                    SetTimer(h, SAVE_TIMER, 500, None);
                }
                EN_SETFOCUS => app.focus = Some(Act::Field(i)),
                EN_KILLFOCUS => {
                    if app.focus == Some(Act::Field(i)) {
                        app.focus = None;
                    }
                    app.save_fields(false);
                    app.check_changed();
                }
                _ => {}
            }
            let _ = InvalidateRect(h, None, false);
        }
        WM_MODELS => {
            let got = *Box::from_raw(l.0 as *mut std::result::Result<Vec<(String, String)>, String>);
            if app.models.is_some() {
                match got {
                    Ok(list) => {
                        let on = list.iter().position(|m| m.0 == app.voice.services[0].model).unwrap_or(0);
                        app.top = on.saturating_sub(MODELS / 2).min(list.len().saturating_sub(MODELS));
                        app.models = Some(Some(list));
                    }
                    Err(e) => {
                        app.models = None;
                        app.no_models = Some(e);
                        app.place_fields();
                    }
                }
            }
            let _ = InvalidateRect(h, None, false);
        }
        WM_MOUSEWHEEL => {
            if let Some(Some(list)) = &app.models {
                let by = -((w.0 >> 16) as i16 as i32) / 40;
                app.top = (app.top as i32 + by).clamp(0, list.len().saturating_sub(MODELS) as i32) as usize;
                let _ = InvalidateRect(h, None, false);
            }
        }
        WM_TIMER if w.0 == START_TIMER => {
            if app.tab == START {
                app.follow_steps();
            } else {
                let _ = KillTimer(h, START_TIMER);
            }
        }
        WM_FOUND => {
            app.found(*Box::from_raw(l.0 as *mut Found));
            let _ = InvalidateRect(h, None, false);
        }
        WM_LOADING => {
            if let Update::Loading(_, part) = &mut app.update {
                *part = w.0.min(100);
                let _ = InvalidateRect(h, None, false);
            }
        }
        WM_LOADED => {
            app.install(*Box::from_raw(l.0 as *mut std::result::Result<Ready, String>));
            let _ = InvalidateRect(h, None, false);
        }
        WM_ENDED => {
            app.update = Update::Failed(*Box::from_raw(l.0 as *mut String));
            let _ = InvalidateRect(h, None, false);
        }
        WM_TIMER => {
            let _ = KillTimer(h, w.0);
            app.save_fields(false);
            let _ = InvalidateRect(h, None, false);
        }
        WM_TESTED => {
            let (i, number, result, seconds) = *Box::from_raw(l.0 as *mut Done);
            let c = &mut app.checks[i];
            if c.number == number {
                (c.running, c.result) = (false, Some((result, seconds)));
            }
            let _ = InvalidateRect(h, None, false);
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(h, &mut ps);
            let _ = app.paint(dc);
            let _ = EndPaint(h, &ps);
        }
        WM_ERASEBKGND => return Some(LRESULT(1)),
        WM_LBUTTONDOWN => {
            if app.capture.is_some() {
                app.set_capture(None);
            }
            app.focus = None;
            let _ = SetFocus(h);
            if let Some(a) = app.at(l) {
                app.act(a);
            } else {
                app.sure = false;
                let _ = InvalidateRect(h, None, false);
            }
        }
        WM_KEYDOWN | WM_SYSKEYDOWN if app.capture.is_some() => app.captured(w, l, false),
        WM_KEYUP | WM_SYSKEYUP if app.capture.is_some() => app.captured(w, l, true),
        WM_PAGE => app.act(Act::Tab(w.0.min(TABS.len() - 1))),
        WM_KEYDOWN => match VIRTUAL_KEY(w.0 as u16) {
            VK_TAB => app.step(GetKeyState(VK_SHIFT.0 as i32) < 0),
            // Enter in the box of a service: done with it.
            VK_RETURN if matches!(app.focus, Some(Act::Field(i)) if i < TRY) => app.act(Act::Test),
            VK_SPACE | VK_RETURN => {
                if let Some(a) = app.focus {
                    app.act(a);
                }
            }
            VK_ESCAPE => {
                let _ = PostMessageW(h, WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            _ => {}
        },
        // Fresh numbers when the user comes back from typing; system colours may have changed.
        WM_ACTIVATE | WM_SETTINGCHANGE => {
            if m == WM_SETTINGCHANGE {
                app.caption();
            } else if w.0 & 0xFFFF != 0 {
                let _ = SetFocus(h);
            } else if app.capture.is_some() {
                app.set_capture(None);
            }
            let _ = InvalidateRect(h, None, false);
        }
        WM_DPICHANGED => {
            app.dpi = (w.0 & 0xFFFF) as f32;
            app.rt = None;
            let r = *(l.0 as *const RECT);
            let (cx, cy) = frame_size(app.dpi as u32);
            let _ = SetWindowPos(h, None, r.left, r.top, cx, cy, SWP_NOZORDER | SWP_NOACTIVATE);
            app.place_fields();
            let _ = InvalidateRect(h, None, false);
        }
        WM_DESTROY => {
            app.save_fields(false);
            SetWindowLongPtrW(h, GWLP_USERDATA, 0);
            PostQuitMessage(0);
        }
        _ => return None,
    }
    Some(LRESULT(0))
}

/// Also when the user was working in another program and only pressed a key there.
unsafe fn to_front(h: HWND) {
    let _ = SetForegroundWindow(h);
    if GetForegroundWindow() != h {
        // Windows lets the program come forward that made the last key press.
        hotkey::send(&[hotkey::stroke(0xE8, false), hotkey::stroke(0xE8, true)]);
        let _ = SetForegroundWindow(h);
    }
    if GetForegroundWindow() != h {
        SwitchToThisWindow(h, true);
    }
}

/// macime-settings [voice | start | update | updated]
fn main() -> Result<()> {
    let arg = std::env::args().nth(1);
    let page = match arg.as_deref() {
        Some("voice") => VOICE,
        Some("start") => START,
        Some("update" | "updated") => UPDATE,
        _ => 0,
    };
    let class_name = HSTRING::from(ipc::class("macime.settings"));
    // A test stays out of the user's sight.
    let test = std::env::var_os("MACIME_PIPE").is_some();
    unsafe {
        if let Ok(open) = FindWindowW(&class_name, None) {
            if IsIconic(open).as_bool() {
                let _ = ShowWindow(open, SW_RESTORE);
            }
            if page > 0 {
                let _ = PostMessageW(open, WM_PAGE, WPARAM(page), LPARAM(0));
            }
            to_front(open);
            return Ok(());
        }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let inst: HINSTANCE = GetModuleHandleW(None)?.into();
        let icon = LoadIconW(inst, PCWSTR(1 as _)).unwrap_or_default();
        let class = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: PCWSTR(class_name.as_ptr()), hCursor: LoadCursorW(None, IDC_ARROW)?, hIcon: icon, ..Default::default() };
        RegisterClassW(&class);

        // Open in the middle of the screen the pointer is on.
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        let mon = MonitorFromPoint(at, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let (mut dpi, mut dy) = (96, 96);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dpi, &mut dy);
        let (cx, cy) = frame_size(dpi);
        let work = mi.rcWork;
        let (x, y) = if test { (-4000, -4000) } else { ((work.left + work.right - cx) / 2, ((work.top + work.bottom - cy) / 2).max(work.top)) };
        let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), &class_name, w!("macime 设置"), STYLE, x, y, cx, cy, None, None, inst, None)?;

        let root = settings::root();
        let user = settings::user(&root);
        let file = settings::file(&user);
        let service_file = translate::file(&user);
        let service = Service::load(&service_file);
        let voice_file = voice::file(&user);
        let voice = Voice::load(&voice_file);
        let mut fields = [HWND::default(); 8];
        let url = if service.url.is_empty() { FIRST_URL } else { &service.url };
        let v = voice.service();
        for (i, text) in [url, &service.key, &service.model, &v.url, &v.key, &v.model, "", ""].into_iter().enumerate() {
            let hidden = if i < TRY && i % 3 == 1 { ES_PASSWORD } else { 0 };
            let kind = if i >= TRY { ES_MULTILINE | ES_AUTOVSCROLL } else { ES_AUTOHSCROLL | hidden };
            let style = WINDOW_STYLE(WS_CHILD.0 | kind as u32);
            fields[i] = CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), &HSTRING::from(text), style, 0, 0, 0, 0, hwnd, HMENU((i + 1) as _), inst, None)?;
            SendMessageW(fields[i], EM_LIMITTEXT, WPARAM(1000), LPARAM(0));
        }
        let mut app = Box::new(App {
            hwnd,
            draw: Renderer::new()?,
            rt: None,
            s: Settings::load(&file),
            file,
            news: News::load(&user).waiting(),
            user,
            tab: page,
            hits: vec![],
            focus: None,
            sure: false,
            failed: [false; 3],
            saved: None,
            dpi: GetDpiForWindow(hwnd) as f32,
            service,
            service_file,
            fields,
            field_font: HFONT::default(),
            checks: Default::default(),
            voice,
            voice_file,
            capture: None,
            spoiled: false,
            no_models: None,
            models: None,
            top: 0,
            root,
            update: if arg.as_deref() == Some("updated") { Update::Done } else { Update::Idle },
            past: vec![],
            updated: arg.as_deref() == Some("updated"),
            steps: [false; 3],
            trouble: None,
        });
        app.caption();
        app.place_fields();
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, &mut *app as *mut App as isize);
        if page > 0 {
            app.act(Act::Tab(page));
        }
        let _ = ShowWindow(hwnd, if test { SW_SHOWNOACTIVATE } else { SW_SHOW });
        if !test {
            to_front(hwnd);
            if page == START {
                let _ = SetFocus(fields[FIRST]);
            }
        }
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            // Tab, Enter and Esc mean the same in a text box as anywhere in the window.
            if m.message == WM_KEYDOWN && fields.contains(&m.hwnd) && [VK_TAB, VK_RETURN, VK_ESCAPE].contains(&VIRTUAL_KEY(m.wParam.0 as u16)) {
                m.hwnd = hwnd;
                DispatchMessageW(&m);
                continue;
            }
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        drop(app);
    }
    Ok(())
}
