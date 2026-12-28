//! macime text service: the small DLL Windows loads into every application that takes text.
//!
//! It holds no dictionary and no user data. Keys go over a pipe to macime-server; the reply says
//! what to commit and what to show as the composition. Anything unexpected (no server, a slow
//! reply, a password field) means: step aside and let the application have the key as typed.
#![allow(non_snake_case)]
mod hint;

/// Event trace for debugging, only when MACIME_TRACE names a file in this process's environment,
/// or a file trace.txt already lies next to the DLL when the program starts typing.
/// Records event names, places on screen and yes/no outcomes, never text or which letter.
pub(crate) fn trace(what: std::fmt::Arguments) {
    use std::io::Write;
    static FILE: std::sync::OnceLock<Option<std::sync::Mutex<std::fs::File>>> = std::sync::OnceLock::new();
    let f = FILE.get_or_init(|| {
        let mut open = std::fs::OpenOptions::new();
        let file = match std::env::var_os("MACIME_TRACE") {
            Some(p) => open.create(true).append(true).open(p),
            None => open.append(true).open(module_path()?.with_file_name("trace.txt")),
        };
        file.ok().map(std::sync::Mutex::new)
    });
    if let Some(f) = f {
        if let Ok(mut f) = f.lock() {
            let _ = f.write_all(format!("{} {what}\n", std::process::id()).as_bytes());
        }
    }
}
mod mode;
mod pipe;
mod tip;

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, Ordering};
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemServices::DLL_PROCESS_ATTACH;
use windows::Win32::UI::Input::KeyboardAndMouse::HKL;
use windows::Win32::UI::TextServices::*;

pub const CLSID: GUID = GUID::from_u128(ipc::CLSID);
pub const PROFILE: GUID = GUID::from_u128(ipc::PROFILE);

static MODULE: AtomicIsize = AtomicIsize::new(0);

pub(crate) fn module() -> HMODULE {
    HMODULE(MODULE.load(Ordering::Relaxed) as _)
}

fn module_path() -> Option<PathBuf> {
    let mut buf = [0u16; 1024];
    let n = unsafe { GetModuleFileNameW(module(), &mut buf) } as usize;
    (n > 0 && n < buf.len()).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..n])))
}

/// macime-server.exe sits next to the DLL.
pub(crate) fn server_path() -> Option<PathBuf> {
    Some(module_path()?.with_file_name("macime-server.exe"))
}

#[no_mangle]
extern "system" fn DllMain(module: HMODULE, reason: u32, _: *mut c_void) -> BOOL {
    if reason == DLL_PROCESS_ATTACH {
        MODULE.store(module.0 as isize, Ordering::Relaxed);
    }
    TRUE
}

#[implement(IClassFactory)]
struct Factory;

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, outer: Option<&IUnknown>, iid: *const GUID, out: *mut *mut c_void) -> Result<()> {
        if out.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe { *out = std::ptr::null_mut() };
        if outer.is_some() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let unknown: IUnknown = tip::Tip::new().into();
        unsafe { unknown.query(iid, out).ok() }
    }

    fn LockServer(&self, _: BOOL) -> Result<()> {
        Ok(())
    }
}

#[no_mangle]
unsafe extern "system" fn DllGetClassObject(clsid: *const GUID, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    *out = std::ptr::null_mut();
    if clsid.is_null() || *clsid != CLSID {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    let f: IClassFactory = Factory.into();
    f.query(iid, out)
}

/// Never unloaded: applications may hold on to our objects in ways that are hard to track.
#[no_mangle]
extern "system" fn DllCanUnloadNow() -> HRESULT {
    S_FALSE
}

fn clsid_key() -> String {
    format!("SOFTWARE\\Classes\\CLSID\\{{{CLSID:?}}}")
}

fn set_string(key: HKEY, name: PCWSTR, value: &str) -> Result<()> {
    let w: Vec<u16> = value.encode_utf16().chain([0]).collect();
    let bytes = unsafe { std::slice::from_raw_parts(w.as_ptr() as *const u8, w.len() * 2) };
    unsafe { RegSetValueExW(key, name, 0, REG_SZ, Some(bytes)).ok() }
}

fn register() -> Result<()> {
    let path = module_path().ok_or(Error::from(E_FAIL))?;
    let path_s = path.to_string_lossy().to_string();
    unsafe {
        // COM class, for every user of this machine.
        let mut key = HKEY::default();
        RegCreateKeyExW(HKEY_LOCAL_MACHINE, &HSTRING::from(clsid_key()), 0, None, REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut key, None).ok()?;
        set_string(key, PCWSTR::null(), ipc::NAME)?;
        let mut inproc = HKEY::default();
        RegCreateKeyExW(key, w!("InprocServer32"), 0, None, REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut inproc, None).ok()?;
        set_string(inproc, PCWSTR::null(), &path_s)?;
        set_string(inproc, w!("ThreadingModel"), "Apartment")?;
        let _ = RegCloseKey(inproc);
        let _ = RegCloseKey(key);

        // The input profile: Simplified Chinese, enabled by default once added by a user.
        let profiles: ITfInputProcessorProfileMgr = CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER)?;
        let name: Vec<u16> = ipc::NAME.encode_utf16().collect();
        let icon: Vec<u16> = path_s.encode_utf16().collect();
        profiles.RegisterProfile(&CLSID, ipc::LANGID, &PROFILE, &name, &icon, 0, HKL::default(), 0, TRUE, 0)?;

        let cats: ITfCategoryMgr = CoCreateInstance(&CLSID_TF_CategoryMgr, None, CLSCTX_INPROC_SERVER)?;
        // A keyboard text service, usable in Store apps and from the system tray switcher.
        for cat in [GUID_TFCAT_TIP_KEYBOARD, GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT, GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT] {
            cats.RegisterCategory(&CLSID, &cat, &CLSID)?;
        }
    }
    Ok(())
}

fn unregister() -> Result<()> {
    unsafe {
        if let Ok(cats) = CoCreateInstance::<_, ITfCategoryMgr>(&CLSID_TF_CategoryMgr, None, CLSCTX_INPROC_SERVER) {
            for cat in [GUID_TFCAT_TIP_KEYBOARD, GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT, GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT] {
                let _ = cats.UnregisterCategory(&CLSID, &cat, &CLSID);
            }
        }
        if let Ok(p) = CoCreateInstance::<_, ITfInputProcessorProfileMgr>(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER) {
            let _ = p.UnregisterProfile(&CLSID, ipc::LANGID, &PROFILE, 0);
        }
        let _ = RegDeleteTreeW(HKEY_LOCAL_MACHINE, &HSTRING::from(clsid_key()));
    }
    Ok(())
}

#[no_mangle]
extern "system" fn DllRegisterServer() -> HRESULT {
    match register() {
        Ok(()) => S_OK,
        Err(e) => {
            let _ = unregister();
            e.code()
        }
    }
}

#[no_mangle]
extern "system" fn DllUnregisterServer() -> HRESULT {
    match unregister() {
        Ok(()) => S_OK,
        Err(e) => e.code(),
    }
}
