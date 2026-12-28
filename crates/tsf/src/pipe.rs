//! Client end of the server pipe. Every call has a deadline: a slow or missing server must never
//! freeze the application we live in; keys then simply go to the application as typed.
use ipc::{Reply, Request};
use std::time::{Duration, Instant};
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Pipes::*;
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::*;
use windows::Win32::System::IO::*;

const DEADLINE_MS: u32 = 400;
/// After a failure, how long to type straight through before trying again.
const BACKOFF: Duration = Duration::from_secs(3);

pub struct Pipe {
    handle: Option<HANDLE>,
    event: HANDLE,
    down_until: Option<Instant>,
    launched: Option<Instant>,
}

impl Pipe {
    pub fn new() -> Pipe {
        let event = unsafe { CreateEventW(None, TRUE, FALSE, None) }.unwrap_or_default();
        Pipe { handle: None, event, down_until: None, launched: None }
    }

    /// False while backing off after a failure: callers should leave keys alone.
    pub fn usable(&self) -> bool {
        self.down_until.map_or(true, |t| Instant::now() >= t)
    }

    fn fail(&mut self) {
        self.close();
        self.down_until = Some(Instant::now() + BACKOFF);
    }

    fn close(&mut self) {
        if let Some(h) = self.handle.take() {
            unsafe {
                let _ = CloseHandle(h);
            }
        }
    }

    fn connect(&mut self) -> bool {
        if self.handle.is_some() {
            return true;
        }
        let mut session = 0;
        unsafe {
            let _ = ProcessIdToSessionId(GetCurrentProcessId(), &mut session);
        }
        let name = HSTRING::from(ipc::pipe_name(session));
        let h = unsafe {
            CreateFileW(
                &name,
                (GENERIC_READ | GENERIC_WRITE).0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                None,
            )
        };
        match h {
            Ok(h) => {
                let mode = PIPE_READMODE_MESSAGE;
                unsafe {
                    let _ = SetNamedPipeHandleState(h, Some(&mode), None, None);
                }
                self.handle = Some(h);
                true
            }
            Err(_) => {
                self.launch();
                false
            }
        }
    }

    /// Start the server next to this DLL, at most every 10 s. Sandboxed apps cannot; that is fine.
    fn launch(&mut self) {
        if self.launched.is_some_and(|t| t.elapsed() < Duration::from_secs(10)) {
            return;
        }
        self.launched = Some(Instant::now());
        let Some(exe) = crate::server_path() else { return };
        let mut cmd: Vec<u16> = format!("\"{}\"", exe.display()).encode_utf16().chain([0]).collect();
        let si = STARTUPINFOW { cb: std::mem::size_of::<STARTUPINFOW>() as u32, ..Default::default() };
        let mut pi = PROCESS_INFORMATION::default();
        unsafe {
            if CreateProcessW(
                None,
                PWSTR(cmd.as_mut_ptr()),
                None,
                None,
                FALSE,
                CREATE_NO_WINDOW | DETACHED_PROCESS,
                None,
                None,
                &si,
                &mut pi,
            )
            .is_ok()
            {
                let _ = CloseHandle(pi.hThread);
                let _ = CloseHandle(pi.hProcess);
            }
        }
    }

    pub fn call(&mut self, req: &Request) -> Option<Reply> {
        if !self.usable() || !self.connect() {
            return None;
        }
        let h = self.handle?;
        let input = req.encode();
        let mut out = vec![0u8; ipc::MESSAGE];
        let mut n = 0u32;
        let mut ov = OVERLAPPED { hEvent: self.event, ..Default::default() };
        unsafe {
            let _ = ResetEvent(self.event);
            let started = TransactNamedPipe(h, Some(input.as_ptr() as _), input.len() as u32, Some(out.as_mut_ptr() as _), out.len() as u32, &mut n, Some(&mut ov));
            if let Err(e) = started {
                if e.code() != ERROR_IO_PENDING.to_hresult() {
                    self.fail();
                    return None;
                }
                if WaitForSingleObject(self.event, DEADLINE_MS) != WAIT_OBJECT_0 {
                    let _ = CancelIoEx(h, Some(&ov));
                    let _ = GetOverlappedResult(h, &ov, &mut n, TRUE);
                    self.fail();
                    return None;
                }
                if GetOverlappedResult(h, &ov, &mut n, FALSE).is_err() {
                    self.fail();
                    return None;
                }
            }
        }
        let reply = std::str::from_utf8(&out[..n as usize]).ok().and_then(Reply::decode);
        if reply.is_none() {
            self.fail();
        }
        reply
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        self.close();
        unsafe {
            let _ = CloseHandle(self.event);
        }
    }
}
