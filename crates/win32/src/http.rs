//! Loading with WinHTTP, which knows about encryption, certificates and proxies of the system.

use crate::sys::{self, Handle, from_wide, wide};
use std::io::{Error, Result};
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use tb_net::{ENCODINGS, Loader, MAX_REDIRECTS, Pool, Reply, Request, Response, Unpacker, is_redirect};

/// Loads `https:` and `http:` addresses.
pub struct WinHttp {
    pool: Pool,
}

impl Default for WinHttp {
    fn default() -> WinHttp {
        WinHttp { pool: Pool::new(12) }
    }
}

impl Loader for WinHttp {
    fn load(&self, request: Request, reply: Reply) {
        if !matches!(request.url.scheme(), "http" | "https") {
            return reply.fail(format!("\"{}:\" cannot be loaded", request.url.scheme()));
        }
        self.pool.add(request, reply, || {
            |request, mut reply| match run(request, &mut reply) {
                Ok(()) => reply.end(),
                Err(e) => reply.fail(e.to_string()),
            }
        });
    }
}

/// Something that has to be closed.
struct Open(Handle);

impl Open {
    fn new(h: Handle) -> Result<Open> {
        if h.is_null() { Err(last_error()) } else { Ok(Open(h)) }
    }

    fn set(&self, option: u32, value: u32) {
        // Old versions do not know all of them, which does not matter.
        // SAFETY: The value lives until this returns.
        unsafe { sys::WinHttpSetOption(self.0, option, (&raw const value).cast(), 4) };
    }

    /// A text of the answer.
    fn header(&self, what: u32) -> Option<String> {
        let mut size = 0;
        let read = |out: *mut std::ffi::c_void, size: &mut u32| {
            // SAFETY: There is room for as many bytes as `size` says.
            unsafe { sys::WinHttpQueryHeaders(self.0, what, null(), out, size, null_mut()) != 0 }
        };
        read(null_mut(), &mut size);
        let mut out = vec![0u16; size as usize / 2 + 1];
        read(out.as_mut_ptr().cast(), &mut size).then(|| from_wide(&out))
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: It is closed only once.
        unsafe { sys::WinHttpCloseHandle(self.0) };
    }
}

/// What all requests share. It can be used by several threads and lives as long as the program.
struct Session(Open);

// SAFETY: The documentation allows it to be used by several threads.
unsafe impl Send for Session {}
// SAFETY: As above.
unsafe impl Sync for Session {}

fn session() -> Result<&'static Open> {
    static SESSION: OnceLock<Option<Session>> = OnceLock::new();
    let open = || {
        const AUTOMATIC_PROXY: u32 = 4;
        const DEFAULT_PROXY: u32 = 0;
        let agent = wide("tinybrowser");
        // SAFETY: The text lives until this returns.
        let open = |access| unsafe { sys::WinHttpOpen(agent.as_ptr(), access, null(), null(), 0) };
        let s = Open::new(open(AUTOMATIC_PROXY)).or_else(|_| Open::new(open(DEFAULT_PROXY))).ok()?;
        const PROTOCOLS: u32 = 133;
        s.set(PROTOCOLS, 1);
        Some(Session(s))
    };
    SESSION.get_or_init(open).as_ref().map(|s| &s.0).ok_or_else(|| Error::other("WinHTTP is not available"))
}

fn run(mut request: Request, reply: &mut Reply) -> Result<()> {
    for _ in 0..=MAX_REDIRECTS {
        let Some((status, to)) = exchange(&request, reply)? else { return Ok(()) };
        request.redirect(status, &to).map_err(Error::other)?;
    }
    Err(Error::other("There are too many redirections"))
}

/// Sends a request and reports the answer. Returns where to go instead, if anywhere.
fn exchange(request: &Request, reply: &mut Reply) -> Result<Option<(u16, String)>> {
    let session = session()?;
    let is_secure = request.url.scheme() == "https";
    let host = wide(request.url.hostname());
    let port = request.url.port_or_default().unwrap_or(if is_secure { 443 } else { 80 });
    // SAFETY: Here and below, all texts live until the functions return.
    let connection = Open::new(unsafe { sys::WinHttpConnect(session.0, host.as_ptr(), port, 0) })?;
    let path = match request.url.query() {
        Some(q) => format!("{}?{q}", request.url.path()),
        None => request.url.path().to_string(),
    };
    let (verb, path) = (wide(&request.method), wide(&path));
    // The address is taken as it is.
    const FLAGS: u32 = 0x40 | 0x80;
    const SECURE: u32 = 0x80_0000;
    let flags = if is_secure { FLAGS | SECURE } else { FLAGS };
    // SAFETY: As above.
    let r = Open::new(unsafe {
        sys::WinHttpOpenRequest(connection.0, verb.as_ptr(), path.as_ptr(), null(), null(), null(), flags)
    })?;
    // SAFETY: As above.
    unsafe { sys::WinHttpSetTimeouts(r.0, 20_000, 20_000, 120_000, 120_000) };
    const DISABLE: u32 = 63;
    const COOKIES_AND_REDIRECTS: u32 = 1 | 2;
    r.set(DISABLE, COOKIES_AND_REDIRECTS);
    let mut headers = String::new();
    for (name, value) in &request.headers {
        let is_valid = !name.contains(['\r', '\n', ':', ' ']) && !value.contains(['\r', '\n']);
        if is_valid && !name.eq_ignore_ascii_case("accept-encoding") {
            headers.push_str(&format!("{name}: {value}\r\n"));
        }
    }
    let has_accept = request.headers.iter().any(|h| h.0.eq_ignore_ascii_case("accept"));
    if !has_accept {
        headers.push_str("accept: */*\r\n");
    }
    // Not all versions of the system undo the compression.
    headers.push_str(&format!("accept-encoding: {ENCODINGS}\r\n"));
    let headers = wide(&headers);
    let length = u32::try_from(request.body.len()).map_err(|_| Error::other("The content is too large"))?;
    let body = if length == 0 { null() } else { request.body.as_ptr().cast() };
    let count = headers.len() as u32 - 1;
    // SAFETY: As above; the content lives longer than the request.
    let ok = unsafe {
        sys::WinHttpSendRequest(r.0, headers.as_ptr(), count, body, length, length, 0) != 0
            && sys::WinHttpReceiveResponse(r.0, null_mut()) != 0
    };
    if !ok {
        return Err(last_error());
    }
    let mut head = head(&r, request)?;
    if request.follow
        && is_redirect(head.status)
        && let Some(to) = head.header("location")
    {
        return Ok(Some((head.status, to.to_string())));
    }
    let is_empty = request.method == "HEAD" || matches!(head.status, 204 | 304);
    let mut left = head.header("content-length").filter(|_| !is_empty).and_then(|l| l.parse::<u64>().ok());
    let mut unpacker = Unpacker::new(&mut head.headers);
    reply.head(head);
    let mut buffer = vec![0u8; 1 << 16];
    loop {
        if reply.is_cancelled() {
            return Err(Error::other("The request was cancelled"));
        }
        let mut n = 0;
        // SAFETY: There is room for as many bytes as it is told.
        if unsafe { sys::WinHttpReadData(r.0, buffer.as_mut_ptr().cast(), buffer.len() as u32, &mut n) } == 0 {
            return Err(last_error());
        }
        left = left.map(|l| l.saturating_sub(n as u64));
        if n == 0 {
            if left.is_some_and(|l| l > 0) {
                return Err(Error::other("The connection was interrupted"));
            }
            return unpacker.end(reply).map(|()| None);
        }
        unpacker.data(buffer[..n as usize].to_vec(), reply);
    }
}

fn head(r: &Open, request: &Request) -> Result<Response> {
    const STATUS: u32 = 19;
    const REASON: u32 = 20;
    const ALL: u32 = 22;
    let status = r.header(STATUS).and_then(|s| s.parse().ok()).ok_or_else(|| Error::other("The answer is not HTTP"))?;
    let all = r.header(ALL).unwrap_or_default();
    let split = |l: &str| l.split_once(':').map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()));
    let headers = all.lines().skip(1).filter_map(split).collect();
    let reason = r.header(REASON).unwrap_or_default();
    Ok(Response { status, reason, headers, url: request.url.to_string() })
}

fn last_error() -> Error {
    let e = Error::last_os_error();
    let text = match e.raw_os_error() {
        Some(12002) => "It took too long",
        Some(12007) => "The host is not known",
        Some(12029) => "The connection was refused",
        Some(12030 | 12152) => "The connection was interrupted",
        Some(12175) => "The certificate of the server is not valid",
        _ => return e,
    };
    Error::other(text)
}
