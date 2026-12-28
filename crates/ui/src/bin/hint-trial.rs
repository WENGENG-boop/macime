//! End-to-end check of the English hint with the installed text service, in a window of our own:
//! a RichEdit box with TSF turned on, macime activated for this process, keys fed through the
//! TSF keystroke manager the way an application's message loop would.
//!   hint-trial ["text to type"]
//! Types the text in English mode, presses Tab and prints what the box then holds.
use std::time::{Duration, Instant};
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::TextServices::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const EM_SETEDITSTYLE: u32 = WM_USER + 204;
const SES_USECTF: usize = 0x0001_0000;

fn pump(ms: u64) {
    let until = Instant::now() + Duration::from_millis(ms);
    unsafe {
        let mut m = MSG::default();
        while Instant::now() < until {
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&m);
                DispatchMessageW(&m);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

fn lparam(vk: u16, up: bool) -> LPARAM {
    let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as isize;
    LPARAM(1 | (scan << 16) | if up { (1 << 30) | (1 << 31) } else { 0 })
}

/// Down and up through TSF; a key the text service does not take is typed into the box as the
/// application would.
fn key(km: &ITfKeystrokeMgr, edit: HWND, vk: u16, ch: Option<char>) -> bool {
    unsafe {
        let (w, l) = (WPARAM(vk as usize), lparam(vk, false));
        let taken = km.TestKeyDown(w, l).map(|b| b.as_bool()).unwrap_or(false);
        if taken {
            let _ = km.KeyDown(w, l);
        } else if let Some(c) = ch {
            SendMessageW(edit, WM_CHAR, WPARAM(c as usize), l);
        }
        pump(20);
        let lu = lparam(vk, true);
        if !km.TestKeyUp(w, lu).map(|b| b.as_bool()).unwrap_or(false) {
            // Plain programs ask only this; the text service acts on it.
        }
        let _ = km.KeyUp(w, lu);
        pump(60);
        taken
    }
}

fn text(edit: HWND) -> String {
    let mut buf = [0u16; 512];
    let n = unsafe { GetWindowTextW(edit, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n])
}

fn main() -> Result<()> {
    let typed = std::env::args().nth(1).unwrap_or_else(|| "Call me tomo".into());
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        LoadLibraryW(w!("msftedit.dll"))?;
        let tm: ITfThreadMgr = CoCreateInstance(&CLSID_TF_ThreadMgr, None, CLSCTX_INPROC_SERVER)?;
        let _client = tm.Activate()?;
        let inst = GetModuleHandleW(None)?;
        let top = CreateWindowExW(Default::default(), w!("STATIC"), w!("macime hint trial"), WS_OVERLAPPEDWINDOW | WS_VISIBLE, 200, 200, 640, 200, None, None, inst, None)?;
        let edit = CreateWindowExW(Default::default(), w!("RICHEDIT50W"), None, WS_CHILD | WS_VISIBLE | WS_BORDER, 10, 10, 600, 120, top, None, inst, None)?;
        SendMessageW(edit, EM_SETEDITSTYLE, WPARAM(SES_USECTF), LPARAM(SES_USECTF as isize));
        // Windows lets a background process take the front only while attached to the one in front.
        let before = GetForegroundWindow();
        let theirs = GetWindowThreadProcessId(before, None);
        let mine = windows::Win32::System::Threading::GetCurrentThreadId();
        let _ = windows::Win32::System::Threading::AttachThreadInput(mine, theirs, true);
        let _ = SetForegroundWindow(top);
        let _ = BringWindowToTop(top);
        let _ = windows::Win32::System::Threading::AttachThreadInput(mine, theirs, false);
        let _ = SetFocus(edit);
        pump(200);

        let profiles: ITfInputProcessorProfileMgr = CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER)?;
        profiles.ActivateProfile(
            TF_PROFILETYPE_INPUTPROCESSOR,
            ipc::LANGID,
            &GUID::from_u128(ipc::CLSID),
            &GUID::from_u128(ipc::PROFILE),
            HKL::default(),
            TF_IPPMF_FORPROCESS | TF_IPPMF_DONTCARECURRENTINPUTLANGUAGE,
        )?;
        pump(300);
        let mut prof = TF_INPUTPROCESSORPROFILE::default();
        profiles.GetActiveProfile(&GUID_TFCAT_TIP_KEYBOARD, &mut prof)?;
        println!("active text service is macime: {}", prof.clsid == GUID::from_u128(ipc::CLSID));
        println!("TSF focus on a document: {}", tm.GetFocus().is_ok());
        println!("window in front: {}", GetForegroundWindow() == top);

        let km: ITfKeystrokeMgr = tm.cast()?;
        // Shift tapped alone: to English.
        key(&km, edit, VK_SHIFT.0, None);
        pump(200);
        // A letter now goes to the box, not to a composition.
        for c in typed.chars() {
            let vk = if c.is_ascii_alphabetic() { c.to_ascii_uppercase() as u16 } else if c == ' ' { VK_SPACE.0 } else { 0xDE };
            key(&km, edit, vk, Some(c));
        }
        pump(400);
        println!("typed: {:?}", text(edit));
        let tab = key(&km, edit, VK_TAB.0, Some('\t'));
        pump(300);
        println!("Tab taken by macime: {tab}");
        println!("after Tab: {:?}", text(edit));
        let _ = tm.Deactivate();
        let _ = DestroyWindow(top);
        let _ = SetForegroundWindow(before);
    }
    Ok(())
}
