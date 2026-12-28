//! snapshot <out-prefix> [scale] [speech.wav] : render the candidate bar, the English hint and,
//! with a recording (16 kHz, 16 bit, mono), the ink shown while speaking to PNG for visual checks.
use ui::{voice, Ink, Renderer, Theme};
use windows::Win32::System::Com::*;

fn main() -> windows::core::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let scale: f32 = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(2.0);
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
    let r = Renderer::new()?;
    println!("font: {}", r.font);
    let items: Vec<String> = ["你好", "拟好", "你", "尼", "泥", "逆", "拟", "腻", "倪"].map(String::from).to_vec();
    for (name, theme) in [("light", Theme::light()), ("dark", Theme::dark())] {
        let t = std::time::Instant::now();
        let img = r.draw(&items, 0, &theme, scale)?;
        println!("{name}: {}x{} drawn in {:.1}ms", img.width, img.height, t.elapsed().as_secs_f64() * 1e3);
        r.save_png(&img, &format!("{}-{name}.png", a[1]))?;
        let img = r.hint("tomo", "rrow", "→", &theme, scale)?;
        r.save_png(&img, &format!("{}-hint-{name}.png", a[1]))?;
        if let Some(sound) = a.get(3).and_then(|f| voice::unwav(f)) {
            let all: Vec<f32> = sound.chunks(voice::BLOCK).map(voice::level).collect();
            for (n, end) in [30, 48, 66, 84].into_iter().map(|e| all.len().min(e)).enumerate() {
                let first = end.saturating_sub(Ink::COUNT + 2);
                let live = Ink { levels: all[first..end].to_vec(), first, shift: 0.4, strength: 1.0 };
                let t = std::time::Instant::now();
                let img = r.voice(&live, &theme, scale)?;
                println!("voice {name}: drawn in {:.1}ms", t.elapsed().as_secs_f64() * 1e3);
                r.save_png(&img, &format!("{}-voice{n}-{name}.png", a[1]))?;
            }
            for n in 0..3 {
                r.save_png(&r.voice(&Ink::waiting(n as f32 * 0.35 + 0.1), &theme, scale)?, &format!("{}-wait{n}-{name}.png", a[1]))?;
            }
        }
    }
    Ok(())
}
