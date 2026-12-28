//! The only code in macime that uses the network: one HTTPS request at a time, to a service the
//! user set up (or OpenRouter's public list of models), or to GitHub for updates. Also keeps the services' keys encrypted
//! for this Windows user (DPAPI).
use windows::core::*;
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Security::Cryptography::*;

/// What a service that wants us to slow down is reported as.
pub const BUSY: &str = "额度不够，或请求太频繁";
/// The most that is read of a reply.
const MAX_REPLY: usize = 4 << 20;

/// Without line ends, which would break the settings file or the request.
pub fn one_line(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect::<String>().trim().to_string()
}

#[derive(Debug, PartialEq)]
pub struct Target {
    pub secure: bool,
    pub host: String,
    pub port: u16,
    pub path: String,
}

/// Where the `call` of a service is, such as chat/completions: people paste the bare host, the
/// base with /v1, or the whole address.
pub fn target(url: &str, call: &str) -> Option<Target> {
    let url = url.trim();
    let (secure, rest) = match url.split_once("://") {
        Some(("https", r)) => (true, r),
        Some(("http", r)) => (false, r),
        Some(_) => return None,
        None => (true, url),
    };
    let (place, path) = rest.split_once('/').map_or((rest, ""), |(a, b)| (a, b));
    let (host, port) = match place.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().ok()?),
        None => (place, if secure { 443 } else { 80 }),
    };
    if host.is_empty() || url.contains(|c: char| c.is_whitespace() || c == '@' || c == '?' || c == '#') {
        return None;
    }
    let path = path.trim_end_matches('/');
    let path = if path.ends_with(call) {
        format!("/{path}")
    } else if path.is_empty() {
        format!("/v1/{call}")
    } else {
        format!("/{path}/{call}")
    };
    Some(Target { secure, host: host.into(), port, path })
}

struct Handle(*mut core::ffi::c_void);

impl Handle {
    fn new(h: *mut core::ffi::c_void) -> std::result::Result<Handle, String> {
        if h.is_null() {
            Err("连不上服务".into())
        } else {
            Ok(Handle(h))
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

/// The reply to one request. `body`: its type and bytes, to POST; None is a GET. Blocks for up to
/// `wait` seconds after sending. Anything but success is an error to show to the user.
pub fn send(to: &Target, key: &str, body: Option<(&str, &[u8])>, wait: i32) -> std::result::Result<Vec<u8>, String> {
    let mut all = vec![];
    // Never follow a redirect: it would take the key and the text to another place.
    let status = request(to, key, body, wait, false, &mut |_, part| {
        all.extend_from_slice(part);
        all.len() <= MAX_REPLY
    })?;
    match status {
        Some(status) => refusal(status).map_or(Ok(all), Err),
        None => Err("服务的回答太长".into()),
    }
}

/// One request. `each` gets the status and the next part of the reply, and says whether to go on.
/// The status, or None if `each` ended it.
pub fn request(to: &Target, key: &str, body: Option<(&str, &[u8])>, wait: i32, follow: bool, each: &mut dyn FnMut(u32, &[u8]) -> bool) -> std::result::Result<Option<u32>, String> {
    let lost = |e: Error| -> String {
        match e.code().0 as u32 & 0xFFFF {
            12002 => "服务太久没有回答".into(),
            12007 => "找不到这个接口地址".into(),
            12175 => "和服务的安全连接失败".into(),
            _ => "连不上服务".into(),
        }
    };
    unsafe {
        // The proxy set in Windows is used, if any.
        let session = Handle::new(WinHttpOpen(w!("macime"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0))?;
        WinHttpSetTimeouts(session.0, 5_000, 8_000, 30_000, wait * 1000).map_err(lost)?;
        let server = Handle::new(WinHttpConnect(session.0, &HSTRING::from(&to.host), to.port, 0))?;
        let flags = if to.secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let req = Handle::new(WinHttpOpenRequest(server.0, if body.is_some() { w!("POST") } else { w!("GET") }, &HSTRING::from(&to.path), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), flags))?;
        // If at all, then never from https to http.
        let policy = if follow { WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP } else { WINHTTP_OPTION_REDIRECT_POLICY_NEVER };
        WinHttpSetOption(Some(req.0 as _), WINHTTP_OPTION_REDIRECT_POLICY, Some(&policy.to_ne_bytes())).map_err(lost)?;
        let mut head = String::from("Accept: application/json, */*\r\n");
        let (kind, bytes) = body.unwrap_or_default();
        if !kind.is_empty() {
            head += &format!("Content-Type: {kind}\r\n");
        }
        if !key.is_empty() {
            head += &format!("Authorization: Bearer {key}\r\n");
        }
        let head: Vec<u16> = head.encode_utf16().collect();
        WinHttpSendRequest(req.0, Some(&head), Some(bytes.as_ptr() as _), bytes.len() as u32, bytes.len() as u32, 0).map_err(lost)?;
        WinHttpReceiveResponse(req.0, std::ptr::null_mut()).map_err(lost)?;
        let (mut status, mut size) = (0u32, 4u32);
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as _),
            &mut size,
            std::ptr::null_mut(),
        )
        .map_err(lost)?;
        let mut buf = vec![0u8; 65536];
        loop {
            let mut n = 0;
            WinHttpReadData(req.0, buf.as_mut_ptr() as _, buf.len() as u32, &mut n).map_err(lost)?;
            if n == 0 {
                return Ok(Some(status));
            }
            if !each(status, &buf[..n as usize]) {
                return Ok(None);
            }
        }
    }
}
fn refusal(status: u32) -> Option<String> {
    Some(match status {
        200..=299 => return None,
        300..=399 => "接口地址不对（被转到了别处）".into(),
        400 | 422 => format!("服务不接受这个请求（{status}），看看模型名对不对"),
        401 | 403 => "密钥不对，或没有权限".into(),
        402 => "账户余额不够".into(),
        404 => "接口地址或模型名不对".into(),
        413 => "内容太长，服务不收".into(),
        429 => BUSY.into(),
        _ => format!("服务返回错误 {status}"),
    })
}

fn blob(b: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB { cbData: b.len() as u32, pbData: b.as_ptr() as *mut u8 }
}

unsafe fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
    let _ = LocalFree(HLOCAL(out.pbData as _));
    v
}

pub fn lock(key: &str) -> Option<String> {
    let mut out = CRYPT_INTEGER_BLOB::default();
    let data = unsafe {
        CryptProtectData(&blob(key.as_bytes()), PCWSTR::null(), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
        take(out)
    };
    Some(data.iter().map(|b| format!("{b:02x}")).collect())
}

pub fn unlock(hex: &str) -> Option<String> {
    if hex.is_empty() || hex.len() % 2 != 0 || !hex.is_ascii() {
        return None;
    }
    let data = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok()).collect::<Option<Vec<u8>>>()?;
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptUnprotectData(&blob(&data), None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
        String::from_utf8(take(out)).ok()
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn addresses() {
        let at = |u: &str| target(u, "chat/completions").map(|t| format!("{} {}:{}{}", t.secure, t.host, t.port, t.path));
        for u in ["https://api.example.com/v1", "https://api.example.com/v1/", "https://api.example.com", "api.example.com", "https://api.example.com/v1/chat/completions"] {
            assert_eq!(at(u).as_deref(), Some("true api.example.com:443/v1/chat/completions"), "{u}");
        }
        assert_eq!(at("http://localhost:11434/v1").as_deref(), Some("false localhost:11434/v1/chat/completions"));
        assert_eq!(at("https://x.cn/compatible-mode/v1").as_deref(), Some("true x.cn:443/compatible-mode/v1/chat/completions"));
        for bad in ["", "ftp://x", "https://", "a b", "https://x:port/v1"] {
            assert_eq!(at(bad), None, "{bad}");
        }
    }

    /// A service of our own on this computer, for one request: returns the bytes it was sent.
    pub fn serve(status: &'static str, body: String) -> (String, std::thread::JoinHandle<Vec<u8>>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/v1", l.local_addr().unwrap().port());
        let t = std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            let (mut got, mut buf) = (vec![], [0u8; 4096]);
            loop {
                let n = c.read(&mut buf).unwrap();
                got.extend_from_slice(&buf[..n]);
                if let Some(i) = got.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&got[..i]).to_lowercase();
                    let len: usize = head.lines().find_map(|l| l.strip_prefix("content-length: ").and_then(|v| v.parse().ok())).unwrap_or(0);
                    if got.len() >= i + 4 + len || n == 0 {
                        break;
                    }
                }
            }
            write!(c, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nLocation: http://127.0.0.1:9/\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            got
        });
        (url, t)
    }

    #[test]
    fn refusals() {
        for (status, says) in [("401 Unauthorized", "密钥"), ("402 Pay", "余额"), ("404 Not Found", "模型"), ("429 Too Many", "额度"), ("500 Oops", "500"), ("302 Found", "转到")] {
            let (url, t) = serve(status, "{}".into());
            let e = send(&target(&url, "x").unwrap(), "", Some(("text/plain", b"hi")), 5).unwrap_err();
            t.join().unwrap();
            assert!(e.contains(says), "{status}: {e}");
        }
        assert!(send(&target("http://127.0.0.1:9/v1", "x").unwrap(), "", None, 5).is_err());
    }
}