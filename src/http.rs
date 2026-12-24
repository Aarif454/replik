//! Requests to the sharing service, with what Windows provides.

use std::ffi::c_void;
use std::io;

use windows::Win32::Networking::WinHttp::*;
use windows::core::{HSTRING, PCWSTR};

struct Handle(*mut c_void);

impl Handle {
    fn new(handle: *mut c_void) -> io::Result<Self> {
        if handle.is_null() { Err(offline(io::Error::last_os_error())) } else { Ok(Self(handle)) }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn offline(e: impl std::fmt::Display) -> io::Error {
    crate::log!("reseau : {e}");
    io::Error::new(io::ErrorKind::NotConnected, "le service ne répond pas, vérifie ta connexion")
}

/// The service, or another one for the tests: "http://127.0.0.1:8791".
fn server() -> (bool, String, u16) {
    let base = std::env::var("REPLIK_SERVEUR").unwrap_or_else(|_| crate::links::SERVER.into());
    let secure = !base.starts_with("http://");
    let host = base.trim_start_matches("https://").trim_start_matches("http://").trim_end_matches('/');
    match host.split_once(':') {
        Some((name, port)) => (secure, name.into(), port.parse().unwrap_or(80)),
        None => (secure, host.into(), if secure { 443 } else { 80 }),
    }
}

/// Sends a request and gives the status, then the answer piece by piece to
/// `receive`. `sent` is told how much of the body left. Both stop everything by
/// returning false.
pub fn request(
    method: &str,
    path: &str,
    code: Option<&str>,
    body: &[u8],
    sent: &mut dyn FnMut(usize) -> bool,
    receive: &mut dyn FnMut(u32, &[u8]) -> bool,
) -> io::Result<u32> {
    const PIECE: usize = 64 * 1024;
    let stopped = || io::Error::new(io::ErrorKind::Interrupted, "annulé");
    let (secure, host, port) = server();
    unsafe {
        let agent = HSTRING::from(concat!("Replik/", env!("CARGO_PKG_VERSION")));
        let session = WinHttpOpen(&agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0);
        let session = Handle::new(session)?;
        let _ = WinHttpSetTimeouts(session.0, 15_000, 15_000, 60_000, 60_000);
        let connection = Handle::new(WinHttpConnect(session.0, &HSTRING::from(host), port, 0))?;
        let flags = if secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let (method, path) = (HSTRING::from(method), HSTRING::from(path));
        let request =
            WinHttpOpenRequest(connection.0, &method, &path, PCWSTR::null(), PCWSTR::null(), std::ptr::null(), flags);
        let request = Handle::new(request)?;
        if let Some(code) = code {
            let header: Vec<u16> = format!("Authorization: Bearer {code}\r\n").encode_utf16().collect();
            WinHttpAddRequestHeaders(request.0, &header, WINHTTP_ADDREQ_FLAG_ADD).map_err(offline)?;
        }
        WinHttpSendRequest(request.0, None, None, 0, body.len() as u32, 0).map_err(offline)?;
        for piece in body.chunks(PIECE) {
            let mut written = 0;
            WinHttpWriteData(request.0, Some(piece.as_ptr() as _), piece.len() as u32, &mut written).map_err(offline)?;
            if !sent(piece.len()) {
                return Err(stopped());
            }
        }
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).map_err(offline)?;
        let (mut status, mut size) = (0u32, 4u32);
        let wanted = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
        let to = Some(&mut status as *mut u32 as *mut c_void);
        WinHttpQueryHeaders(request.0, wanted, PCWSTR::null(), to, &mut size, std::ptr::null_mut()).map_err(offline)?;
        let mut buffer = vec![0u8; PIECE];
        loop {
            let mut read = 0;
            WinHttpReadData(request.0, buffer.as_mut_ptr() as _, PIECE as u32, &mut read).map_err(offline)?;
            if read == 0 {
                return Ok(status);
            }
            if !receive(status, &buffer[..read as usize]) {
                return Err(stopped());
            }
        }
    }
}

/// A short exchange. An error of the service comes back with its own words.
pub fn call(method: &str, path: &str, code: Option<&str>, body: &[u8]) -> io::Result<serde_json::Value> {
    call_with_progress(method, path, code, body, &mut |_| true)
}

pub fn call_with_progress(
    method: &str,
    path: &str,
    code: Option<&str>,
    body: &[u8],
    sent: &mut dyn FnMut(usize) -> bool,
) -> io::Result<serde_json::Value> {
    let mut answer = Vec::new();
    let status = request(method, path, code, body, sent, &mut |_, piece| {
        answer.extend_from_slice(piece);
        answer.len() < 1_000_000
    })?;
    let answer: serde_json::Value = serde_json::from_slice(&answer).unwrap_or_default();
    if status == 200 {
        return Ok(answer);
    }
    let words = answer["erreur"].as_str().unwrap_or("le service a répondu n'importe quoi").to_string();
    let kind = match status {
        401 => io::ErrorKind::PermissionDenied,
        404 => io::ErrorKind::NotFound,
        500.. if status != 507 => io::ErrorKind::ConnectionReset,
        _ => io::ErrorKind::Other,
    };
    Err(io::Error::new(kind, words))
}
