//! Draw the icons and write them as .ico files:  make-icons <folder>
//!   app.ico               the input method and its programs
//!   zh/en-black/white.ico  the 中/英 mark on a light or dark taskbar
use ui::{color, Renderer};
use windows::core::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;

const SIZES: [u32; 7] = [16, 20, 24, 32, 40, 48, 64];

/// Straight (not premultiplied) BGRA, top row first.
fn glyph(r: &Renderer, ch: &str, size: u32, ink: u32, plate: Option<u32>) -> Result<Vec<u8>> {
    unsafe {
        let s = size as f32;
        let bmp = r.wic.CreateBitmap(size, size, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnDemand)?;
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        let rt = r.d2d.CreateWicBitmapRenderTarget(&bmp, &props)?;
        rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        rt.BeginDraw();
        rt.Clear(Some(&D2D1_COLOR_F::default()));
        if let Some(c) = plate {
            let m = s * 0.04;
            let rect = D2D_RECT_F { left: m, top: m, right: s - m, bottom: s - m };
            let b = rt.CreateSolidColorBrush(&color(c), None)?;
            rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect, radiusX: s * 0.24, radiusY: s * 0.24 }, &b);
        }
        let em = if plate.is_some() { s * 0.64 } else { s * 0.92 };
        let weight = if plate.is_some() { DWRITE_FONT_WEIGHT_MEDIUM } else { DWRITE_FONT_WEIGHT_NORMAL };
        let f = r.dwrite.CreateTextFormat(&r.font, None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, em, w!("zh-CN"))?;
        let text: Vec<u16> = ch.encode_utf16().collect();
        let l = r.dwrite.CreateTextLayout(&text, &f, 4.0 * s, 4.0 * s)?;
        // Centre the ink itself, not the line box, which leaves room for descenders.
        let (mut m, mut o) = (DWRITE_TEXT_METRICS::default(), DWRITE_OVERHANG_METRICS::default());
        l.GetMetrics(&mut m)?;
        o = l.GetOverhangMetrics().unwrap_or(o);
        let (left, top) = (-o.left, -o.top);
        let (right, bottom) = (4.0 * s + o.right, 4.0 * s + o.bottom);
        let at = D2D_POINT_2F { x: s / 2.0 - (left + right) / 2.0, y: s / 2.0 - (top + bottom) / 2.0 };
        rt.DrawTextLayout(at, &l, &rt.CreateSolidColorBrush(&color(ink), None)?, D2D1_DRAW_TEXT_OPTIONS_NONE);
        rt.EndDraw(None, None)?;
        let mut px = vec![0u8; (size * size * 4) as usize];
        bmp.CopyPixels(std::ptr::null(), size * 4, &mut px)?;
        for p in px.chunks_exact_mut(4) {
            let a = p[3] as u32;
            if a > 0 {
                for c in &mut p[..3] {
                    *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
        Ok(px)
    }
}

/// Classic 32-bit bitmap entries, which every part of Windows can read.
fn ico(images: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut out = vec![0, 0, 1, 0, images.len() as u8, 0];
    let mut body = vec![];
    for (n, px) in images {
        let start = 6 + 16 * images.len() + body.len();
        let before = body.len();
        body.extend(40u32.to_le_bytes());
        body.extend(n.to_le_bytes());
        body.extend((n * 2).to_le_bytes());
        body.extend([1, 0, 32, 0]);
        body.extend([0u8; 24]);
        for row in px.chunks_exact((n * 4) as usize).rev() {
            body.extend(row);
        }
        // The 1-bit mask, unused when there is alpha.
        body.extend(vec![0u8; (n.div_ceil(32) * 4 * n) as usize]);
        out.extend([*n as u8, *n as u8, 0, 0, 1, 0, 32, 0]);
        out.extend(((body.len() - before) as u32).to_le_bytes());
        out.extend((start as u32).to_le_bytes());
    }
    out.extend(body);
    out
}

fn main() -> Result<()> {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).expect("folder"));
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
    let r = Renderer::new()?;
    for (name, ch, ink, plate) in [
        ("app", "拼", 0xFFFFFFFF, Some(0xFF007AFF)),
        ("zh-black", "中", 0xFF1A1A1A, None),
        ("en-black", "英", 0xFF1A1A1A, None),
        ("zh-white", "中", 0xFFFFFFFF, None),
        ("en-white", "英", 0xFFFFFFFF, None),
    ] {
        let images = SIZES.iter().map(|&n| Ok((n, glyph(&r, ch, n, ink, plate)?))).collect::<Result<Vec<_>>>()?;
        std::fs::write(dir.join(format!("{name}.ico")), ico(&images)).expect("write icon");
    }
    Ok(())
}
