//! macOS-style candidate bar: drawn with Direct2D into a bitmap, shown as a layered window.
pub mod caret;
pub mod hotkey;
pub mod net;
pub mod settings;
pub mod translate;
pub mod update;
pub mod voice;

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Every visual constant lives here (points at 100% scale) so matching a reference
/// screenshot only means editing this table.
#[derive(Clone)]
pub struct Theme {
    pub background: u32,
    pub border: u32,
    /// Bright inner edge of the glass.
    pub rim: u32,
    pub text: u32,
    pub label: u32,
    pub accent: u32,
    pub accent_text: u32,
    pub accent_label: u32,
    pub shadow: f32,
    pub font_size: f32,
    pub label_size: f32,
    pub height: f32,
    pub radius: f32,
    /// Gap between the bar edge and the highlight.
    pub inset: f32,
    pub cell_radius: f32,
    pub cell_pad: f32,
    pub label_gap: f32,
    pub margin: f32,
    /// The little key cap in the English hint.
    pub key: u32,
}

// Colours are 0xAARRGGBB. macOS 26 (Tahoe). Accent: #3478F6 sampled from Display P3
// screenshots of the reference Mac, which is #007AFF in sRGB. Panel radius and rim follow
// the Tahoe menu in Apple's design guide. Bar height, text sizes and paddings are still
// estimates until there is a screenshot of the candidate bar itself.
impl Theme {
    pub fn light() -> Theme {
        Theme {
            background: 0xF2F9F9FA,
            border: 0x1F000000,
            rim: 0xE6FFFFFF,
            text: 0xE6000000,
            label: 0x80000000,
            accent: 0xFF007AFF,
            accent_text: 0xFFFFFFFF,
            accent_label: 0xD9FFFFFF,
            shadow: 0.16,
            font_size: 16.0,
            label_size: 11.0,
            height: 34.0,
            radius: 13.0,
            inset: 4.0,
            cell_radius: 9.0,
            cell_pad: 9.0,
            label_gap: 5.0,
            margin: 18.0,
            key: 0x0F000000,
        }
    }

    pub fn dark() -> Theme {
        Theme {
            background: 0xF228282A,
            border: 0x66000000,
            rim: 0x38FFFFFF,
            text: 0xE6FFFFFF,
            label: 0x80FFFFFF,
            accent: 0xFF0A84FF,
            shadow: 0.34,
            key: 0x1AFFFFFF,
            ..Theme::light()
        }
    }

    /// Follow the Windows app colour setting.
    pub fn system() -> Theme {
        let mut v = 1u32;
        let mut n = 4u32;
        unsafe {
            let _ = RegGetValueW(
                HKEY_CURRENT_USER,
                w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
                w!("AppsUseLightTheme"),
                RRF_RT_REG_DWORD,
                None,
                Some(&mut v as *mut u32 as *mut _),
                Some(&mut n),
            );
        }
        if v == 0 {
            Theme::dark()
        } else {
            Theme::light()
        }
    }
}

pub fn color(argb: u32) -> D2D1_COLOR_F {
    let c = |s: u32| ((argb >> s) & 255) as f32 / 255.0;
    D2D1_COLOR_F { a: c(24), r: c(16), g: c(8), b: c(0) }
}

pub struct Image {
    pub width: u32,
    pub height: u32,
    /// Premultiplied BGRA.
    pub pixels: Vec<u8>,
    /// Transparent space around the bar, in pixels.
    pub margin: i32,
    /// Horizontal extent of each candidate, in pixels.
    pub cells: Vec<(f32, f32)>,
}

pub struct Renderer {
    pub d2d: ID2D1Factory,
    pub dwrite: IDWriteFactory,
    pub wic: IWICImagingFactory,
    pub font: HSTRING,
}

impl Renderer {
    /// COM must be initialised on the calling thread.
    pub fn new() -> Result<Renderer> {
        unsafe {
            let d2d = D2D1CreateFactory::<ID2D1Factory>(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let wic = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            // PingFang may not be redistributed, so it is used only if the user has it.
            let mut fonts = None;
            dwrite.GetSystemFontCollection(&mut fonts, false)?;
            let fonts = fonts.unwrap();
            let font = ["PingFang SC", "Noto Sans SC", "Microsoft YaHei UI"]
                .into_iter()
                .map(HSTRING::from)
                .find(|f| {
                    let (mut i, mut ok) = (0, BOOL(0));
                    fonts.FindFamilyName(f, &mut i, &mut ok).is_ok() && ok.as_bool()
                })
                .unwrap_or_else(|| HSTRING::from("Segoe UI"));
            Ok(Renderer { d2d, dwrite, wic, font })
        }
    }

    pub fn format(&self, size: f32) -> Result<IDWriteTextFormat> {
        unsafe {
            let f = self.dwrite.CreateTextFormat(
                &self.font,
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!("zh-CN"),
            )?;
            Ok(f)
        }
    }

    fn layout(&self, s: &str, f: &IDWriteTextFormat) -> Result<(IDWriteTextLayout, DWRITE_TEXT_METRICS)> {
        unsafe {
            let w: Vec<u16> = s.encode_utf16().collect();
            let l = self.dwrite.CreateTextLayout(&w, f, 4000.0, 400.0)?;
            let mut m = DWRITE_TEXT_METRICS::default();
            l.GetMetrics(&mut m)?;
            Ok((l, m))
        }
    }

    pub fn draw(&self, items: &[String], highlight: usize, t: &Theme, scale: f32) -> Result<Image> {
        let px = |v: f32| v * scale;
        let (tf, lf) = (self.format(px(t.font_size))?, self.format(px(t.label_size))?);
        let mut cells = vec![];
        let mut x = px(t.margin + t.inset);
        // One character takes as much room as two: the bar keeps its width, and the numbers their
        // places, while the candidates change with every letter.
        let (number, least) = (self.layout("8", &lf)?.1.width, px(t.font_size) * 2.0);
        for (i, s) in items.iter().enumerate() {
            let label = self.layout(&(i + 1).to_string(), &lf)?;
            let text = self.layout(s, &tf)?;
            let w = px(t.cell_pad * 2.0 + t.label_gap) + number + text.1.widthIncludingTrailingWhitespace.max(least);
            cells.push((x, w, label, text));
            x += w;
        }
        let bar_w = x + px(t.inset) - px(t.margin);
        let width = (bar_w + px(t.margin) * 2.0).ceil() as u32;
        let height = px(t.height + t.margin * 2.0).ceil() as u32;
        unsafe {
            let bmp = self.wic.CreateBitmap(width, height, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnDemand)?;
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let rt = self.d2d.CreateWicBitmapRenderTarget(&bmp, &props)?;
            let brush = |c: u32| rt.CreateSolidColorBrush(&color(c), None);
            // Grayscale smoothing: ClearType fringes look wrong on a translucent bar, and macOS has none.
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            rt.BeginDraw();
            rt.Clear(Some(&D2D1_COLOR_F::default()));
            let rounded = |grow: f32, dy: f32, r: f32| D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: px(t.margin) - grow,
                    top: px(t.margin) - grow + dy,
                    right: px(t.margin) + bar_w + grow,
                    bottom: px(t.margin + t.height) + grow + dy,
                },
                radiusX: r,
                radiusY: r,
            };
            // Soft shadow: stacked rounded rects approximate a Gaussian falloff.
            let steps = (px(t.margin - 5.0)) as i32;
            for i in 0..steps {
                let far = i as f32 / steps as f32;
                let g = steps as f32 * (1.0 - far);
                let a = t.shadow * 2.0 * far / steps as f32;
                let b = brush(((a * 255.0 * 4.0) as u32).min(255) << 24)?;
                b.SetOpacity(0.25);
                rt.FillRoundedRectangle(&rounded(g, px(4.0), px(t.radius) + g), &b);
            }
            // Punch the shadow out from under the translucent bar so it keeps its own colour.
            rt.PushAxisAlignedClip(
                &D2D_RECT_F {
                    left: px(t.margin + t.radius),
                    top: px(t.margin),
                    right: px(t.margin - t.radius) + bar_w,
                    bottom: px(t.margin + t.height),
                },
                D2D1_ANTIALIAS_MODE_ALIASED,
            );
            rt.Clear(Some(&D2D1_COLOR_F::default()));
            rt.PopAxisAlignedClip();
            rt.FillRoundedRectangle(&rounded(0.0, 0.0, px(t.radius)), &brush(t.background)?);
            rt.DrawRoundedRectangle(&rounded(0.5, 0.0, px(t.radius) + 0.5), &brush(t.border)?, 1.0, None);
            let line = px(0.5).max(1.0);
            rt.DrawRoundedRectangle(&rounded(-line / 2.0, 0.0, px(t.radius) - line / 2.0), &brush(t.rim)?, line, None);

            let mid = px(t.margin + t.height / 2.0);
            for (i, (x, w, label, text)) in cells.iter().enumerate() {
                let on = i == highlight;
                if on {
                    let cell = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: *x,
                            top: px(t.margin + t.inset),
                            right: x + w,
                            bottom: px(t.margin + t.height - t.inset),
                        },
                        radiusX: px(t.cell_radius),
                        radiusY: px(t.cell_radius),
                    };
                    rt.FillRoundedRectangle(&cell, &brush(t.accent)?);
                }
                let put = |l: &(IDWriteTextLayout, DWRITE_TEXT_METRICS), x: f32, c: u32| -> Result<()> {
                    let at = D2D_POINT_2F { x, y: (mid - l.1.height / 2.0).round() };
                    rt.DrawTextLayout(at, &l.0, &brush(c)?, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
                    Ok(())
                };
                let lx = x + px(t.cell_pad);
                put(label, lx, if on { t.accent_label } else { t.label })?;
                put(text, lx + number + px(t.label_gap), if on { t.accent_text } else { t.text })?;
            }
            rt.EndDraw(None, None)?;
            let mut pixels = vec![0u8; (width * height * 4) as usize];
            bmp.CopyPixels(std::ptr::null(), width * 4, &mut pixels)?;
            Ok(Image {
                width,
                height,
                pixels,
                margin: px(t.margin) as i32,
                cells: cells.iter().map(|c| (c.0, c.0 + c.1)).collect(),
            })
        }
    }

    /// The small 中/英 badge shown when the mode changes.
    pub fn badge(&self, text: &str, t: &Theme, scale: f32) -> Result<Image> {
        let px = |v: f32| v * scale;
        let (w, h, m) = (30.0, 26.0, 10.0);
        let f = self.format(px(15.0))?;
        let l = self.layout(text, &f)?;
        let (width, height) = (px(w + m * 2.0).ceil() as u32, px(h + m * 2.0).ceil() as u32);
        unsafe {
            let bmp = self.wic.CreateBitmap(width, height, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnDemand)?;
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let rt = self.d2d.CreateWicBitmapRenderTarget(&bmp, &props)?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            rt.BeginDraw();
            rt.Clear(Some(&D2D1_COLOR_F::default()));
            let plate = |grow: f32, dy: f32| D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F { left: px(m - grow), top: px(m - grow + dy), right: px(m + w + grow), bottom: px(m + h + grow + dy) },
                radiusX: px(8.0 + grow),
                radiusY: px(8.0 + grow),
            };
            for i in 1..=6 {
                let b = rt.CreateSolidColorBrush(&color(0xFF000000), None)?;
                b.SetOpacity(t.shadow / 6.0);
                rt.FillRoundedRectangle(&plate(i as f32, 2.0), &b);
            }
            rt.FillRoundedRectangle(&plate(0.0, 0.0), &rt.CreateSolidColorBrush(&color(t.accent), None)?);
            let at = D2D_POINT_2F { x: px(m + w / 2.0) - l.1.width / 2.0, y: px(m + h / 2.0) - l.1.height / 2.0 };
            rt.DrawTextLayout(at, &l.0, &rt.CreateSolidColorBrush(&color(t.accent_text), None)?, D2D1_DRAW_TEXT_OPTIONS_NONE);
            rt.EndDraw(None, None)?;
            let mut pixels = vec![0u8; (width * height * 4) as usize];
            bmp.CopyPixels(std::ptr::null(), width * 4, &mut pixels)?;
            Ok(Image { width, height, pixels, margin: px(m) as i32, cells: vec![] })
        }
    }

    /// Left padding of the English hint: its letters line up with the word in the document when
    /// it is placed this far (points) left of the word.
    pub const HINT_PAD: f32 = 9.0;

    /// The English hint under the caret: the letters typed (dim), the rest of the word, and
    /// a cap with the `key` that takes it (none if empty). Also used for short notes.
    pub fn hint(&self, typed: &str, rest: &str, key: &str, t: &Theme, scale: f32) -> Result<Image> {
        let px = |v: f32| v * scale;
        let (h, m, r) = (28.0, 12.0, 9.0);
        let latin = |size: f32, weight: DWRITE_FONT_WEIGHT| unsafe {
            self.dwrite.CreateTextFormat(w!("Segoe UI"), None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-US"))
        };
        let (light, bold, cap) =
            (latin(px(15.0), DWRITE_FONT_WEIGHT_NORMAL)?, latin(px(15.0), DWRITE_FONT_WEIGHT_MEDIUM)?, latin(px(10.5), DWRITE_FONT_WEIGHT_SEMI_BOLD)?);
        let a = self.layout(typed, &light)?;
        // Notes are in Chinese, which needs the font of the candidate bar.
        let b = if key.is_empty() { self.layout(rest, &self.format(px(14.0))?)? } else { self.layout(rest, &bold)? };
        let k = self.layout(key, &cap)?;
        let (kw, kh) = (k.1.width + px(10.0), k.1.height + px(8.0));
        let text_w = a.1.widthIncludingTrailingWhitespace + b.1.widthIncludingTrailingWhitespace;
        let plate_w = px(Self::HINT_PAD) + text_w + if key.is_empty() { px(Self::HINT_PAD) } else { px(8.0) + kw + px(6.0) };
        let (width, height) = ((plate_w + px(m * 2.0)).ceil() as u32, px(h + m * 2.0).ceil() as u32);
        unsafe {
            let bmp = self.wic.CreateBitmap(width, height, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnDemand)?;
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let rt = self.d2d.CreateWicBitmapRenderTarget(&bmp, &props)?;
            let brush = |c: u32| rt.CreateSolidColorBrush(&color(c), None);
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            rt.BeginDraw();
            rt.Clear(Some(&D2D1_COLOR_F::default()));
            let plate = |grow: f32, dy: f32| D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F { left: px(m) - grow, top: px(m) - grow + dy, right: px(m) + plate_w + grow, bottom: px(m + h) + grow + dy },
                radiusX: px(r) + grow,
                radiusY: px(r) + grow,
            };
            for i in 1..=8 {
                let s = brush(0xFF000000)?;
                s.SetOpacity(t.shadow / 10.0);
                rt.FillRoundedRectangle(&plate(px(i as f32), px(3.0)), &s);
            }
            // Keep the shadow from showing through the translucent plate.
            rt.PushAxisAlignedClip(
                &D2D_RECT_F { left: px(m + r), top: px(m), right: px(m - r) + plate_w, bottom: px(m + h) },
                D2D1_ANTIALIAS_MODE_ALIASED,
            );
            rt.Clear(Some(&D2D1_COLOR_F::default()));
            rt.PopAxisAlignedClip();
            rt.FillRoundedRectangle(&plate(0.0, 0.0), &brush(t.background)?);
            rt.DrawRoundedRectangle(&plate(0.5, 0.0), &brush(t.border)?, 1.0, None);
            let line = px(0.5).max(1.0);
            rt.DrawRoundedRectangle(&plate(-line / 2.0, 0.0), &brush(t.rim)?, line, None);
            let mid = px(m + h / 2.0);
            let mut x = px(m + Self::HINT_PAD);
            let put = |l: &(IDWriteTextLayout, DWRITE_TEXT_METRICS), x: f32, c: u32| -> Result<()> {
                rt.DrawTextLayout(D2D_POINT_2F { x, y: (mid - l.1.height / 2.0).round() }, &l.0, &brush(c)?, D2D1_DRAW_TEXT_OPTIONS_NONE);
                Ok(())
            };
            put(&a, x, t.label)?;
            x += a.1.widthIncludingTrailingWhitespace;
            put(&b, x, t.text)?;
            x += b.1.widthIncludingTrailingWhitespace + px(8.0);
            let key_cap = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F { left: x, top: mid - kh / 2.0, right: x + kw, bottom: mid + kh / 2.0 },
                radiusX: px(5.0),
                radiusY: px(5.0),
            };
            if !key.is_empty() {
                rt.FillRoundedRectangle(&key_cap, &brush(t.key)?);
                put(&k, x + px(5.0), t.label)?;
            }
            rt.EndDraw(None, None)?;
            let mut pixels = vec![0u8; (width * height * 4) as usize];
            bmp.CopyPixels(std::ptr::null(), width * 4, &mut pixels)?;
            Ok(Image { width, height, pixels, margin: px(m) as i32, cells: vec![] })
        }
    }

    /// The little plate that goes along behind the last word while one speaks.
    pub fn voice(&self, ink: &Ink, t: &Theme, scale: f32) -> Result<Image> {
        let px = |v: f32| v * scale;
        let (w, h, m) = (54.0, 24.0, 10.0);
        let (width, height) = (px(w + m * 2.0).ceil() as u32, px(h + m * 2.0).ceil() as u32);
        unsafe {
            let bmp = self.wic.CreateBitmap(width, height, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnDemand)?;
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let rt = self.d2d.CreateWicBitmapRenderTarget(&bmp, &props)?;
            rt.BeginDraw();
            rt.Clear(Some(&D2D1_COLOR_F::default()));
            let plate = |grow: f32, dy: f32| D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F { left: px(m) - grow, top: px(m) - grow + dy, right: px(m + w) + grow, bottom: px(m + h) + grow + dy },
                radiusX: px(h / 2.0) + grow,
                radiusY: px(h / 2.0) + grow,
            };
            for i in 1..=7 {
                let s = rt.CreateSolidColorBrush(&color(0xFF000000), None)?;
                s.SetOpacity(t.shadow / 9.0);
                rt.FillRoundedRectangle(&plate(px(i as f32), px(2.0)), &s);
            }
            // Opaque: it lies over the text of any program.
            rt.FillRoundedRectangle(&plate(0.0, 0.0), &rt.CreateSolidColorBrush(&color(t.background | 0xFF000000), None)?);
            rt.DrawRoundedRectangle(&plate(0.5, 0.0), &rt.CreateSolidColorBrush(&color(t.border), None)?, 1.0, None);
            ink.draw(&self.d2d, &rt, D2D_RECT_F { left: px(m + 6.0), top: px(m + 1.5), right: px(m + w - 7.0), bottom: px(m + h - 1.5) }, t.accent)?;
            rt.EndDraw(None, None)?;
            let mut pixels = vec![0u8; (width * height * 4) as usize];
            bmp.CopyPixels(std::ptr::null(), width * 4, &mut pixels)?;
            Ok(Image { width, height, pixels, margin: px(m) as i32, cells: vec![] })
        }
    }
    pub fn save_png(&self, img: &Image, path: &str) -> Result<()> {
        unsafe {
            let s = self.wic.CreateStream()?;
            s.InitializeFromFilename(&HSTRING::from(path), GENERIC_WRITE.0)?;
            let enc = self.wic.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
            enc.Initialize(&s, WICBitmapEncoderNoCache)?;
            let mut frame = None;
            enc.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
            let frame = frame.unwrap();
            frame.Initialize(None)?;
            frame.SetSize(img.width, img.height)?;
            let bmp = self.wic.CreateBitmapFromMemory(
                img.width,
                img.height,
                &GUID_WICPixelFormat32bppPBGRA,
                img.width * 4,
                &img.pixels,
            )?;
            frame.WriteSource(&bmp, std::ptr::null())?;
            frame.Commit()?;
            enc.Commit()
        }
    }
}

/// The screen at this point: all of it, and without the taskbar.
pub fn screen(at: POINT) -> (RECT, RECT) {
    unsafe {
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST), &mut mi);
        (mi.rcMonitor, mi.rcWork)
    }
}

/// Speech as one stroke of a brush: the sound comes in on the right and runs to the left, into the
/// text caret that this is shown beside, thick where it was loud and a hair line where it was quiet.
pub struct Ink {
    /// Loudness 0 to 1, oldest first, evenly spaced.
    pub levels: Vec<f32>,
    /// Number of the first level since the start: the stroke keeps its shape as it moves.
    pub first: usize,
    /// How far (in levels) the stroke has moved on since the last one came.
    pub shift: f32,
    pub strength: f32,
}

impl Ink {
    /// Levels that fit.
    pub const COUNT: usize = 26;

    /// While recording: the newest levels, moved on smoothly between one and the next.
    pub fn live(rec: &voice::Recorder) -> Ink {
        let (first, mut levels) = rec.levels(Ink::COUNT + 2);
        // Faint until the microphone hears: it can take most of a second to start.
        let strength = if levels.is_empty() { 0.35 } else { 1.0 };
        while levels.len() < Ink::COUNT + 2 {
            levels.insert(0, 0.0);
        }
        Ink { levels, first, shift: rec.lag(), strength }
    }

    /// Waiting for the last words, `t` seconds by now: one small wave after the other runs into the text.
    pub fn waiting(t: f32) -> Ink {
        let n = Ink::COUNT as f32;
        let at = n * 1.25 * (1.0 - (t / 1.1).fract()) - n * 0.12;
        let levels = (0..Ink::COUNT).map(|i| 0.62 * (-((i as f32 - at) / 3.4).powi(2)).exp()).collect();
        Ink { levels, first: 0, shift: 0.0, strength: 1.0 }
    }

    pub fn draw(&self, d2d: &ID2D1Factory, rt: &ID2D1RenderTarget, at: D2D_RECT_F, ink: u32) -> Result<()> {
        let (w, h) = (at.right - at.left, at.bottom - at.top);
        let mid = (at.top + at.bottom) / 2.0;
        let step = w / (Ink::COUNT - 1) as f32;
        let n = self.levels.len();
        let smooth = |x: f32| {
            let x = x.clamp(0.0, 1.0);
            x * x * (3.0 - 2.0 * x)
        };
        let (mut over, mut under) = (vec![], vec![]);
        for i in 0..n {
            let back = ((n - 1 - i) as f32 + self.shift) * step;
            if back > w {
                continue;
            }
            // Even out neighbours: a brush does not jump.
            let near = &self.levels[i.saturating_sub(1)..(i + 2).min(n)];
            let l = near.iter().sum::<f32>() / near.len() as f32;
            let ends = smooth((w - back) / (w * 0.4)) * smooth(back / (step * 5.0));
            let half = h * 0.035 + l.powf(1.4) * h * 0.42 * ends;
            let k = (self.first + i) as f32;
            let sway = ((k * 0.61).sin() + 0.5 * (k * 0.37 + 1.0).sin()) * l * h * 0.11 * ends;
            let x = at.right - back;
            // Never symmetrical: the upper edge is a little stronger, as with a slanted brush.
            over.push(D2D_POINT_2F { x: x + half * 0.18, y: (mid + sway - half * 1.08).max(at.top) });
            under.push(D2D_POINT_2F { x: x - half * 0.18, y: (mid + sway + half * 0.92).min(at.bottom) });
        }
        if over.len() < 3 {
            return Ok(());
        }
        unsafe {
            let shape = d2d.CreatePathGeometry()?;
            let sink = shape.Open()?;
            let half_way = |a: D2D_POINT_2F, b: D2D_POINT_2F| D2D_POINT_2F { x: (a.x + b.x) / 2.0, y: (a.y + b.y) / 2.0 };
            let curve = |p: &[D2D_POINT_2F]| {
                for q in p.windows(2) {
                    sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT { point1: q[0], point2: half_way(q[0], q[1]) });
                }
                sink.AddLine(p[p.len() - 1]);
            };
            under.reverse();
            sink.SetFillMode(D2D1_FILL_MODE_WINDING);
            sink.BeginFigure(over[0], D2D1_FIGURE_BEGIN_FILLED);
            curve(&over);
            sink.AddLine(under[0]);
            curve(&under);
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            let fade = |position: f32, k: f32| D2D1_GRADIENT_STOP { position, color: D2D1_COLOR_F { a: color(ink).a * k * self.strength, ..color(ink) } };
            let stops = rt.CreateGradientStopCollection(&[fade(0.0, 0.0), fade(0.2, 0.35), fade(0.5, 0.85), fade(0.85, 1.0), fade(1.0, 0.0)], D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
            let line = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: D2D_POINT_2F { x: at.left, y: mid }, endPoint: D2D_POINT_2F { x: at.right, y: mid } };
            rt.FillGeometry(&shape, &rt.CreateLinearGradientBrush(&line, None, &stops)?, None);
        }
        Ok(())
    }
}

/// Where the candidate bar is while a word is typed. It gets wider and narrower with every letter,
/// and must not move about because of that when it is near the right edge of the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    /// Start of the word, as the bar takes it, and its line.
    left: i32,
    pub top: i32,
    pub bottom: i32,
    /// What the program reported last.
    seen: i32,
    /// Left edge of the bar.
    pub x: i32,
}

impl Place {
    /// For a bar `width` wide. `usual` is kept free from the start, for the letters to come. `old` is
    /// where the bar was for the same word, `scale` that of the screen.
    pub fn next(old: Option<Place>, caret: RECT, width: i32, usual: i32, work: RECT, scale: f32) -> Place {
        // WeChat gives its caret a height of 1 and puts it 10 points higher from the second letter on.
        // Less than a line up or down is no other line: the bar does not follow.
        let high = caret.bottom - caret.top;
        let line = if high as f32 > 4.0 * scale { high as f32 } else { 20.0 * scale };
        let same = old.filter(|p| ((p.top - caret.top).abs() as f32) < line * 0.6);
        // The bar stays although the program reports another place on the same line. To the left: the
        // text box scrolled, or the word now goes on in the next line and this is the start of that.
        // A little to the right with each letter: Qt, and so WeChat, tell where the caret is.
        // Only a leap to the right is a better answer than the one before.
        let letter = (caret.bottom - caret.top).max(20) * 3 / 2;
        let left = same.filter(|p| caret.left <= p.left.max(p.seen) + letter).map_or(caret.left, |p| p.left);
        let mut x = left.min(work.right - width.max(usual)).max(work.left);
        if let Some(p) = same.filter(|p| p.left == left || p.x < p.left) {
            // Once it had to go to the left it does not come back.
            x = x.min(p.x);
        }
        let (top, bottom) = same.map_or((caret.top, caret.bottom), |p| (p.top, p.bottom));
        Place { left, top, bottom, seen: caret.left, x }
    }
}

#[cfg(test)]
mod place_tests {
    use super::*;

    const WORK: RECT = RECT { left: 0, top: 0, right: 2000, bottom: 1000 };

    /// Left edges of the bar for a word whose start is reported at `lefts` with these widths.
    fn edges(word: &[(i32, i32, i32)]) -> Vec<i32> {
        let mut old = None;
        word.iter()
            .map(|&(left, top, width)| {
                let p = Place::next(old, RECT { left, top, right: left + 9, bottom: top + 30 }, width, 600, WORK, 1.0);
                old = Some(p);
                p.x
            })
            .collect()
    }

    #[test]
    fn stays_while_a_word_is_typed() {
        // Room enough: under the word.
        assert_eq!(edges(&[(100, 5, 400), (100, 5, 700), (100, 5, 300)]), [100, 100, 100]);
        // Near the edge: one place, whatever the width.
        assert_eq!(edges(&[(1700, 5, 300), (1700, 5, 580), (1700, 5, 420)]), [1400, 1400, 1400]);
        // Wider than usual: makes room once.
        assert_eq!(edges(&[(1700, 5, 300), (1700, 5, 750), (1700, 5, 420)]), [1400, 1250, 1250]);
        // The program reports the start of the line, or its text box scrolls.
        assert_eq!(edges(&[(900, 5, 300), (20, 5, 300), (850, 5, 300)]), [900, 900, 900]);
        // The whole word moved to the next line: along with it.
        assert_eq!(edges(&[(1700, 5, 300), (20, 40, 300)]), [1400, 20]);
        // The program reports the caret, which moves on with each letter.
        assert_eq!(edges(&[(500, 5, 300), (520, 5, 300), (540, 5, 300), (580, 5, 300)]), [500; 4]);
        // A late, better answer of the program.
        assert_eq!(edges(&[(500, 5, 300), (560, 5, 300)]), [500, 560]);
        // Wider than the screen.
        assert_eq!(edges(&[(1700, 5, 2400)]), [0]);
    }

    /// Left edge and line of the bar for carets one pixel high, on a screen at `scale`.
    fn flat(scale: f32, word: &[(i32, i32)]) -> Vec<(i32, i32)> {
        let mut old = None;
        word.iter()
            .map(|&(left, top)| {
                let p = Place::next(old, RECT { left, top, right: left + 4, bottom: top + 1 }, 300, 600, RECT { right: 2880, bottom: 1800, ..WORK }, scale);
                old = Some(p);
                (p.x, p.bottom)
            })
            .collect()
    }

    #[test]
    fn does_not_jump_up_in_wechat() {
        // Measured in WeChat 4.2 at 200 %: the caret goes 20 pixels up with the second letter.
        assert_eq!(flat(2.0, &[(724, 1591), (742, 1571), (760, 1571)]), [(724, 1592); 3]);
        assert_eq!(flat(1.0, &[(362, 795), (371, 785)]), [(362, 796); 2]);
        // The next line, up or down, is followed.
        assert_eq!(flat(2.0, &[(2000, 1571), (700, 1615)]), [(2000, 1572), (700, 1616)]);
        assert_eq!(flat(2.0, &[(724, 1660), (742, 1571)]), [(724, 1661), (742, 1572)]);
    }
}

/// The floating candidate window. Never takes focus.
pub struct Popup {
    pub hwnd: HWND,
}

unsafe extern "system" fn popup_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => DefWindowProcW(h, m, w, l),
    }
}

impl Popup {
    pub fn new() -> Result<Popup> {
        unsafe {
            let inst = GetModuleHandleW(None)?;
            let class = WNDCLASSW {
                lpfnWndProc: Some(popup_proc),
                hInstance: inst.into(),
                lpszClassName: w!("macime.candidates"),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                ..Default::default()
            };
            RegisterClassW(&class);
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("macime.candidates"),
                None,
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                inst,
                None,
            )?;
            Ok(Popup { hwnd })
        }
    }

    /// Show under the caret rectangle (screen pixels), or above it when there is no room.
    pub fn show(&self, img: &Image, caret: RECT) -> Result<()> {
        let (_, work) = screen(POINT { x: caret.left, y: caret.bottom });
        self.show_at(img, caret, caret.left.min(work.right - img.width as i32 + img.margin).max(work.left))
    }

    /// The same, with the left edge at `x`.
    pub fn show_at(&self, img: &Image, caret: RECT, x: i32) -> Result<()> {
        let (_, work) = screen(POINT { x: caret.left, y: caret.bottom });
        let h = img.height as i32;
        let gap = 6;
        let mut y = caret.bottom + gap - img.margin;
        if y + h - img.margin > work.bottom {
            y = caret.top - gap - h + img.margin;
        }
        self.put(img, x - img.margin, y)
    }

    /// Show with the top left corner of the picture there.
    pub fn put(&self, img: &Image, x: i32, y: i32) -> Result<()> {
        unsafe {
            let (w, h) = (img.width as i32, img.height as i32);
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(screen);
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let dib = CreateDIBSection(screen, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            std::ptr::copy_nonoverlapping(img.pixels.as_ptr(), bits as *mut u8, img.pixels.len());
            let old = SelectObject(dc, dib);
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
                ..Default::default()
            };
            let r = UpdateLayeredWindow(
                self.hwnd,
                screen,
                Some(&POINT { x, y }),
                Some(&SIZE { cx: w, cy: h }),
                dc,
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            SelectObject(dc, old);
            let _ = DeleteObject(dib);
            let _ = DeleteDC(dc);
            ReleaseDC(None, screen);
            // To the top each time: the window being typed in may itself be "always on top".
            let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
            r
        }
    }

    pub fn hide(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }
}

impl Drop for Popup {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}
