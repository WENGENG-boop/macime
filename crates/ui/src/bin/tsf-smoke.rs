//! Load macime_tsf.dll without registering it and exercise its COM plumbing: class factory,
//! the text service interfaces, and activation on a real TSF thread manager in this process.
//!   tsf-smoke [path to macime_tsf.dll]
use std::ffi::c_void;
use windows::core::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::UI::TextServices::*;

type GetClassObject = unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;

fn main() -> Result<()> {
    let path = std::env::args().nth(1).unwrap_or_else(|| {
        std::env::current_exe().unwrap().with_file_name("macime_tsf.dll").to_string_lossy().into_owned()
    });
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let lib = LoadLibraryW(&HSTRING::from(path.as_str()))?;
        println!("loaded {path}");
        let get: GetClassObject = std::mem::transmute(GetProcAddress(lib, s!("DllGetClassObject")).expect("DllGetClassObject"));
        let clsid = GUID::from_u128(ipc::CLSID);

        let mut p = std::ptr::null_mut();
        let wrong = get(&GUID::zeroed(), &IClassFactory::IID, &mut p);
        println!("unknown class refused: {}", wrong == windows::Win32::Foundation::CLASS_E_CLASSNOTAVAILABLE);

        get(&clsid, &IClassFactory::IID, &mut p).ok()?;
        let factory = IClassFactory::from_raw(p);
        let tip: ITfTextInputProcessorEx = factory.CreateInstance(None)?;
        let _base: ITfTextInputProcessor = tip.cast()?;
        let _keys: ITfKeyEventSink = tip.cast()?;
        let _comp: ITfCompositionSink = tip.cast()?;
        let _events: ITfThreadMgrEventSink = tip.cast()?;
        let _edits: ITfTextEditSink = tip.cast()?;
        println!("created; all interfaces answer");

        let tm: ITfThreadMgr = CoCreateInstance(&CLSID_TF_ThreadMgr, None, CLSCTX_INPROC_SERVER)?;
        let client = tm.Activate()?;
        println!("thread manager active, client id {client}");
        if let Err(e) = tip.ActivateEx(&tm, client, 0) {
            // Expected when the DLL is not registered: TSF only lets a registered text service
            // (whose client id it handed out) advise a key sink.
            println!("activation refused: {e:?}");
            let keys: ITfKeyEventSink = tip.cast()?;
            let eaten = keys.OnTestKeyDown(None, windows::Win32::Foundation::WPARAM(0x41), windows::Win32::Foundation::LPARAM(0))?;
            println!("key with no document taken: {}", eaten.as_bool());
            tip.Deactivate()?;
            println!("deactivate after failed activation: ok");
            return Ok(());
        }
        println!("activated on a thread manager (client id {client})");

        // No document has focus here, so keys must be left alone.
        let keys: ITfKeyEventSink = tip.cast()?;
        let eaten = keys.OnTestKeyDown(None, windows::Win32::Foundation::WPARAM(0x41), windows::Win32::Foundation::LPARAM(0))?;
        println!("key 'A' with no document taken: {}", eaten.as_bool());

        tip.Deactivate()?;
        tm.Deactivate()?;
        println!("deactivated cleanly");
    }
    Ok(())
}
