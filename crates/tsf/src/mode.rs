//! The 中/英 mark in the taskbar. Click: switch. Right click: open the settings window.
use crate::tip::Tip;
use ipc::Request;
use std::cell::RefCell;
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::System::Ole::CONNECT_E_ADVISELIMIT;
use windows::Win32::System::Ole::CONNECT_E_CANNOTCONNECT;
use windows::Win32::System::Ole::CONNECT_E_NOCONNECTION;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::TextServices::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[implement(ITfLangBarItemButton, ITfSource)]
pub struct ModeButton {
    /// Cleared when the text service is deactivated, which also breaks the reference cycle.
    pub tip: RefCell<Option<ComObject<Tip>>>,
    sink: RefCell<Option<ITfLangBarItemSink>>,
}

const COOKIE: u32 = 1;

impl ModeButton {
    pub fn new(tip: ComObject<Tip>) -> ModeButton {
        ModeButton { tip: RefCell::new(Some(tip)), sink: RefCell::new(None) }
    }

    /// The mode changed: have Windows ask for the icon again.
    pub fn changed(&self) {
        let sink = self.sink.borrow().clone();
        if let Some(s) = sink {
            unsafe {
                let _ = s.OnUpdate(TF_LBI_ICON | TF_LBI_TEXT);
            }
        }
    }

    fn tip(&self) -> Option<ComObject<Tip>> {
        self.tip.borrow().clone()
    }

    fn ascii(&self) -> bool {
        self.tip().is_some_and(|t| t.ascii())
    }
}

/// The taskbar has its own light/dark setting, apart from the one for applications.
fn light_taskbar() -> bool {
    let (mut v, mut n) = (0u32, 4u32);
    unsafe {
        let _ = RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut v as *mut u32 as *mut _),
            Some(&mut n),
        );
    }
    v != 0
}

impl ITfLangBarItem_Impl for ModeButton_Impl {
    fn GetInfo(&self, info: *mut TF_LANGBARITEMINFO) -> Result<()> {
        if info.is_null() {
            return Err(E_INVALIDARG.into());
        }
        let mut name = [0u16; 32];
        for (d, s) in name.iter_mut().zip("中/英".encode_utf16()) {
            *d = s;
        }
        unsafe {
            info.write(TF_LANGBARITEMINFO {
                clsidService: crate::CLSID,
                guidItem: GUID_LBI_INPUTMODE,
                dwStyle: TF_LBI_STYLE_BTN_BUTTON | TF_LBI_STYLE_SHOWNINTRAY,
                ulSort: 0,
                szDescription: name,
            });
        }
        Ok(())
    }

    fn GetStatus(&self) -> Result<u32> {
        Ok(0)
    }

    fn Show(&self, _: BOOL) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetTooltipString(&self) -> Result<BSTR> {
        Ok(BSTR::from(if self.ascii() { "英文：单击切换到中文，右键打开设置" } else { "中文：单击切换到英文，右键打开设置" }))
    }
}

impl ITfLangBarItemButton_Impl for ModeButton_Impl {
    fn OnClick(&self, click: TfLBIClick, _: &POINT, _: *const RECT) -> Result<()> {
        crate::tip::guard((), || {
            if let Some(t) = self.tip() {
                if click == TF_LBI_CLK_RIGHT {
                    unsafe {
                        // Let the settings window, started by the server, come to the front.
                        let _ = AllowSetForegroundWindow(ASFW_ANY);
                    }
                    t.call(Request::Settings);
                } else {
                    t.switch(None, Request::Toggle);
                }
            }
            Ok(())
        })
    }

    fn InitMenu(&self, _: Option<&ITfMenu>) -> Result<()> {
        Ok(())
    }

    fn OnMenuSelect(&self, _: u32) -> Result<()> {
        Ok(())
    }

    /// The caller destroys the icon.
    fn GetIcon(&self) -> Result<HICON> {
        // Numbers from assets/macime.rc.
        let id = match (self.ascii(), light_taskbar()) {
            (false, true) => 2,
            (true, true) => 3,
            (false, false) => 4,
            (true, false) => 5,
        };
        // A fixed size: the application's own idea of the screen scale may not be the taskbar's.
        let h = unsafe { LoadImageW(HINSTANCE(crate::module().0), PCWSTR(id as _), IMAGE_ICON, 32, 32, LR_DEFAULTCOLOR)? };
        Ok(HICON(h.0))
    }

    fn GetText(&self) -> Result<BSTR> {
        Ok(BSTR::from(if self.ascii() { "英" } else { "中" }))
    }
}

impl ITfSource_Impl for ModeButton_Impl {
    fn AdviseSink(&self, iid: *const GUID, sink: Option<&IUnknown>) -> Result<u32> {
        if iid.is_null() || unsafe { *iid } != ITfLangBarItemSink::IID {
            return Err(CONNECT_E_CANNOTCONNECT.into());
        }
        if self.sink.borrow().is_some() {
            return Err(CONNECT_E_ADVISELIMIT.into());
        }
        let s = sink.ok_or(Error::from(E_INVALIDARG))?.cast()?;
        *self.sink.borrow_mut() = Some(s);
        Ok(COOKIE)
    }

    fn UnadviseSink(&self, cookie: u32) -> Result<()> {
        // Taken out first: releasing it may call back.
        let old = if cookie == COOKIE { self.sink.borrow_mut().take() } else { None };
        old.map(|_| ()).ok_or(CONNECT_E_NOCONNECTION.into())
    }
}