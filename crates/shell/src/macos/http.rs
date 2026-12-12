use std::ffi::{CStr, CString, c_char, c_void};
use std::fs::File;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::os::unix::ffi::OsStrExt;
use std::ptr;

use glint_core::upload::http::{Part, Request, Response, parse_headers, split_url};
use glint_core::upload::proxy::Setting;

#[repr(C)]
struct Header {
    key: *const c_char,
    value: *const c_char,
}

#[repr(C)]
struct Options {
    method: *const c_char,
    url: *const c_char,
    headers: *const Header,
    header_count: usize,
    body: *const c_char,
    proxy_host: *const c_char,
    proxy_port: u16,
    direct: bool,
}

struct Transfer<'a> {
    progress: &'a mut dyn FnMut(u64, u64),
    size: u64,
    previous: Option<u64>,
    cancel: &'a AtomicBool,
    result: Option<Result<Response, String>>,
}

unsafe extern "C" {
    fn glint_mac_http(
        options: *const Options,
        progress: unsafe extern "C" fn(*mut c_void, u64) -> bool,
        done: unsafe extern "C" fn(*mut c_void, u32, *const c_char, *const c_char, *const u8, usize, *const c_char),
        context: *mut c_void,
    );
}

pub fn send(req: &Request, proxy: &Setting, progress: &mut dyn FnMut(u64, u64)) -> Result<Response, String> {
    send_cancelable(req, proxy, progress, &AtomicBool::new(false))
}

pub const CANCELLED: &str = "upload cancelled";

pub fn send_cancelable(
    req: &Request, proxy: &Setting, progress: &mut dyn FnMut(u64, u64), cancel: &AtomicBool,
) -> Result<Response, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err(CANCELLED.into());
    }
    split_url(&req.url)?;
    let method = c_string(req.method)?;
    let url = c_string(&req.url)?;
    let values: Vec<_> = req.headers.iter().map(|(key, value)| Ok((c_string(key)?, c_string(value)?))).collect::<Result<_, String>>()?;
    let headers: Vec<_> = values.iter().map(|(key, value)| Header { key: key.as_ptr(), value: value.as_ptr() }).collect();
    let mut body = if req.body.is_empty() { None } else {
        Some(tempfile::NamedTempFile::new().map_err(|error| error.to_string())?)
    };
    let (body_path, size) = match &mut body {
        Some(body) => {
            for part in &req.body {
                match part {
                    Part::Bytes(bytes) => {
                        for chunk in bytes.chunks(256 * 1024) {
                            if cancel.load(Ordering::Relaxed) {
                                return Err(CANCELLED.into());
                            }
                            body.write_all(chunk).map_err(|error| error.to_string())?;
                        }
                    }
                    Part::File(path) => {
                        let mut file = File::open(path).map_err(|error| format!("{}: {error}", path.display()))?;
                        loop {
                            if cancel.load(Ordering::Relaxed) {
                                return Err(CANCELLED.into());
                            }
                            let count = io::copy(&mut Read::by_ref(&mut file).take(256 * 1024), body)
                                .map_err(|error| format!("{}: {error}", path.display()))?;
                            if count < 256 * 1024 { break; }
                        }
                    }
                }
            }
            body.flush().map_err(|error| error.to_string())?;
            let size = body.as_file().metadata().map_err(|error| error.to_string())?.len();
            let path = CString::new(body.path().as_os_str().as_bytes()).map_err(|error| error.to_string())?;
            (Some(path), size)
        }
        None => (None, 0),
    };
    let (proxy_host, proxy_port) = match proxy {
        Setting::Custom(address) => {
            let (host, port) = address.rsplit_once(':').ok_or("include a port in the proxy address")?;
            (Some(c_string(host.trim_matches(['[', ']']))?), port.parse().map_err(|_| "invalid proxy port")?)
        }
        _ => (None, 0),
    };
    let options = Options {
        method: method.as_ptr(),
        url: url.as_ptr(),
        headers: headers.as_ptr(),
        header_count: headers.len(),
        body: body_path.as_ref().map_or(ptr::null(), |p| p.as_ptr()),
        proxy_host: proxy_host.as_ref().map_or(ptr::null(), |host| host.as_ptr()),
        proxy_port,
        direct: *proxy == Setting::None,
    };
    let mut transfer = Transfer { progress, size, previous: None, cancel, result: None };
    unsafe { glint_mac_http(&options, report, finish, (&mut transfer as *mut Transfer<'_>).cast()) };
    transfer.result.unwrap_or_else(|| Err("no http response".into()))
}

fn c_string(text: &str) -> Result<CString, String> {
    CString::new(text).map_err(|_| "invalid character in http request".into())
}

unsafe extern "C" fn report(context: *mut c_void, bytes: u64) -> bool {
    let transfer = unsafe { &mut *context.cast::<Transfer<'_>>() };
    if transfer.cancel.load(Ordering::Relaxed) {
        return false;
    }
    if transfer.previous != Some(bytes) {
        transfer.previous = Some(bytes);
        (transfer.progress)(bytes, transfer.size);
    }
    true
}

unsafe extern "C" fn finish(
    context: *mut c_void, status: u32, url: *const c_char, headers: *const c_char,
    body: *const u8, size: usize, error: *const c_char,
) {
    let transfer = unsafe { &mut *context.cast::<Transfer<'_>>() };
    let read = |s: *const c_char| {
        if s.is_null() { String::new() } else { unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned() }
    };
    transfer.result = Some(if !error.is_null() {
        Err(read(error))
    } else {
        let text = if body.is_null() {
            String::new()
        } else {
            String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(body, size) }).into_owned()
        };
        Ok(Response { status, text, headers: parse_headers(&read(headers)), url: read(url) })
    });
}
