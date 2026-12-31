//! Loading by functions of a C program.

use crate::guard;
use crate::text::{items, terminated, text};
use engine::{Loader, Network, Reply, Request, Response};
use std::ffi::{c_char, c_int, c_void};
use std::sync::Arc;

/// What C gets to know about a request.
#[repr(C)]
pub struct tb_request {
    method: *const c_char,
    url: *const c_char,
    headers: *const c_char,
    body: *const u8,
    body_length: usize,
}

/// The way back from a loader.
pub struct tb_reply {
    reply: Reply,
    url: String,
    has_head: bool,
}

/// Something of the C program that it wants to have back.
#[derive(Clone, Copy)]
pub struct User(pub *mut c_void);

// SAFETY: The engine only hands it back. The header says which functions are called on which
// thread, and the program has to be ready for that.
unsafe impl Send for User {}
// SAFETY: As above.
unsafe impl Sync for User {}

/// What the functions in the settings are called with. The program is told when nothing calls
/// them any more.
pub struct Owned {
    pub user: User,
    pub release: Option<unsafe extern "C" fn(*mut c_void)>,
}

impl Drop for Owned {
    fn drop(&mut self) {
        if let Some(f) = self.release {
            // SAFETY: The program has given both, and this happens only once.
            unsafe { f(self.user.0) };
        }
    }
}

pub type Load = unsafe extern "C" fn(*mut c_void, *const tb_request, *mut tb_reply) -> bool;

/// Asks a function of the program first.
pub struct Own {
    pub load: Option<Load>,
    pub user: Arc<Owned>,
    pub rest: Network,
}

impl Loader for Own {
    fn load(&self, request: Request, reply: Reply) {
        let Some(load) = self.load else { return self.rest.load(request, reply) };
        let url = request.url.to_string();
        let (method, address) = (terminated(request.method.clone()), terminated(url.clone()));
        let lines: String = request.headers.iter().map(|(k, v)| format!("{k}: {v}\n")).collect();
        let headers = terminated(lines);
        let told = tb_request {
            method: method.as_ptr(),
            url: address.as_ptr(),
            headers: headers.as_ptr(),
            body: request.body.as_ptr(),
            body_length: request.body.len(),
        };
        let handle = Box::into_raw(Box::new(tb_reply { reply, url, has_head: false }));
        // SAFETY: Everything in `told` lives until the end of this function, and the handle
        // belongs to the program if it returns true.
        let is_taken = unsafe { load(self.user.user.0, &told, handle) };
        if !is_taken {
            // SAFETY: The program does not want it.
            let handle = unsafe { Box::from_raw(handle) };
            self.rest.load(request, handle.reply);
        }
    }
}

/// Adds what loads `https:` where the system has something for that.
pub fn secure(n: Network) -> Network {
    #[cfg(all(unix, not(any(target_os = "android", target_os = "ios"))))]
    let n = n.or(engine::Curl::default());
    #[cfg(windows)]
    let n = n.or(tb_win32::WinHttp::default());
    n
}

fn head(r: &mut tb_reply, status: u16, headers: &str, url: Option<&str>) {
    let split = |l: &str| l.split_once(':').map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()));
    let headers = headers.lines().filter_map(split).collect();
    let url = url.map_or_else(|| r.url.clone(), |u| u.to_string());
    r.has_head = true;
    r.reply.head(Response { status, reason: String::new(), headers, url });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_reply_head(
    reply: *mut tb_reply,
    status: c_int,
    headers: *const c_char,
    url: *const c_char,
) {
    // SAFETY: As described in the header.
    let (reply, headers, url) = unsafe { (reply.as_mut(), text(headers).unwrap_or_default(), text(url)) };
    if let Some(r) = reply {
        guard((), || head(r, u16::try_from(status).unwrap_or(500), &headers, url.as_deref()));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_reply_data(reply: *mut tb_reply, data: *const u8, length: usize) {
    // SAFETY: As described in the header.
    let (reply, data) = unsafe { (reply.as_mut(), items(data, length)) };
    if let Some(r) = reply {
        guard((), || {
            if !r.has_head {
                head(r, 200, "", None);
            }
            r.reply.data(data.to_vec());
        });
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_reply_end(reply: *mut tb_reply) {
    if reply.is_null() {
        return;
    }
    // SAFETY: As described in the header.
    let mut r = unsafe { Box::from_raw(reply) };
    guard((), || {
        if !r.has_head {
            head(&mut r, 200, "", None);
        }
        r.reply.end();
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_reply_fail(reply: *mut tb_reply, why: *const c_char) {
    if reply.is_null() {
        return;
    }
    // SAFETY: As described in the header.
    let (r, why) = unsafe { (Box::from_raw(reply), text(why).unwrap_or_default().into_owned()) };
    guard((), || r.reply.fail(why));
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_reply_is_cancelled(reply: *const tb_reply) -> bool {
    // SAFETY: As described in the header.
    unsafe { reply.as_ref() }.is_none_or(|r| r.reply.is_cancelled())
}
