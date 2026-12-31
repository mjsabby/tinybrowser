//! The engine for Java: the native methods of `org.tinybrowser.Engine`.
//!
//! There are only a few of them, since requests and their results travel as bytes
//! (`codec.rs`, `Codec.java`). Numbers that Java keeps as `long` are addresses of things that
//! were put into boxes here; `Engine.java` takes care that each is given back once.

mod codec;
mod commands;
mod java;

use commands::Functions;
use java::{Env, Object, Peer};
use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::null_mut;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{ThreadId, current};
use tinybrowser::{Answer, IRect, Loader, Network, Reply, Request, Response, Value, View};

/// What the number of an engine stands for.
struct Handle {
    owner: ThreadId,
    /// Functions in Java can be called while the view is busy; it cannot be used then.
    view: RefCell<View>,
    peer: Arc<Peer>,
    interrupt: Arc<AtomicBool>,
}

fn guard<T>(otherwise: T, f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(otherwise)
}

/// Turns something into a number for Java.
fn give<T>(v: T) -> i64 {
    Box::into_raw(Box::new(v)) as i64
}

/// Takes something back.
///
/// # Safety
/// `n` comes from [`give`] with the same type and is not used any more.
unsafe fn take<T>(n: i64) -> Option<Box<T>> {
    let p = n as *mut T;
    // SAFETY: Promised by the caller.
    (!p.is_null()).then(|| unsafe { Box::from_raw(p) })
}

/// Loads what Java does not want to load.
struct Loading {
    peer: Arc<Peer>,
    rest: Network,
}

/// A reply together with the address, for loaders that do not know where they ended up.
struct Reporter {
    reply: Reply,
    url: String,
}

impl Loader for Loading {
    fn load(&self, request: Request, reply: Reply) {
        let url = request.url.to_string();
        let headers = request.headers.iter().map(|(k, v)| (k.clone(), Value::from(&v[..]))).collect();
        let told = Value::List(vec![
            Value::from(&request.method[..]),
            Value::from(&url[..]),
            Value::Map(headers),
            Value::Bytes(request.body.clone()),
        ]);
        let handle = give(Reporter { reply, url });
        if !self.peer.load(&codec::write(&told), handle) {
            // SAFETY: Java does not want it.
            if let Some(r) = unsafe { take::<Reporter>(handle) } {
                self.rest.load(request, r.reply);
            }
        }
    }
}

struct InJava(Arc<Peer>);

impl Functions for InJava {
    fn call(&self, function: i32, arguments: Value, answer: Option<Answer>) -> Result<Value, String> {
        let is_later = answer.is_some();
        let handle = answer.map_or(0, give);
        let result = self.0.call(function, &codec::write(&arguments), handle);
        match result.as_deref().and_then(codec::read) {
            Some(Value::List(mut l)) if l.len() == 2 && !is_later => {
                let v = l.pop().unwrap_or_default();
                if l[0] == Value::Bool(true) { Ok(v) } else { Err(v.as_str().unwrap_or("").to_string()) }
            }
            // Java has kept the answer and gives it later.
            _ if is_later => Ok(Value::Null),
            _ => Err("The function has failed".into()),
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_tinybrowser_Engine_create(
    env: Env,
    _class: Object,
    engine: Object,
    config: Object,
) -> i64 {
    // SAFETY: Java gives an `Engine` and a `byte[]`.
    let (peer, config) = unsafe { (Arc::new(Peer::new(env, engine)), env.bytes(config)) };
    guard(0, || {
        let config = codec::read(&config).unwrap_or_default();
        let is_file = config.get("readFiles").and_then(|v| v.as_bool()).unwrap_or(false);
        let rest = if is_file { Network::with_files() } else { Network::default() };
        let loader = Arc::new(Loading { peer: peer.clone(), rest });
        let wake = {
            let peer = peer.clone();
            Arc::new(move || peer.wake())
        };
        let view = View::new(commands::config(&config, loader, wake));
        let interrupt = view.interrupt_handle();
        give(Handle { owner: current().id(), view: RefCell::new(view), peer, interrupt })
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_tinybrowser_Engine_destroy(_env: Env, _class: Object, handle: i64) {
    // SAFETY: `Engine` forgets the number.
    let h = unsafe { take::<Handle>(handle) };
    guard((), || drop(h));
}

/// The result is `null` if the view cannot be used now.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_tinybrowser_Engine_command(
    env: Env,
    _class: Object,
    handle: i64,
    request: Object,
) -> Object {
    // SAFETY: `Engine` only uses numbers that stand for something, and gives a `byte[]`.
    let (handle, request) = unsafe { ((handle as *const Handle).as_ref(), env.bytes(request)) };
    let Some(h) = handle.filter(|h| h.owner == current().id()) else { return null_mut() };
    let result = guard(None, || {
        let mut view = h.view.try_borrow_mut().ok()?;
        let Some(Value::List(request)) = codec::read(&request) else { return None };
        Some(codec::write(&commands::run(&mut view, &request, InJava(h.peer.clone()))))
    });
    result.map_or(null_mut(), |r| env.array(&r))
}

/// Draws an area into a direct buffer with four bytes for each pixel: red, green, blue, alpha.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_tinybrowser_Engine_paint(
    env: Env,
    _class: Object,
    handle: i64,
    buffer: Object,
    stride: i32,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
) -> u8 {
    // SAFETY: `Engine` only uses numbers that stand for something.
    let (handle, memory) = unsafe { ((handle as *const Handle).as_ref(), env.buffer(buffer)) };
    let Some((h, (p, size))) = handle.filter(|h| h.owner == current().id()).zip(memory) else { return 0 };
    let done = guard(false, || {
        let Ok(mut view) = h.view.try_borrow_mut() else { return false };
        let (w, height) = view.size();
        let stride = stride.max(0) as usize;
        let needed = stride * height as usize;
        let p = p.cast::<u32>();
        if stride < w as usize || size / 4 < needed || !p.is_aligned() {
            return false;
        }
        // SAFETY: Direct buffers stay where they are, this one is large enough, and `Engine` does
        // not use it at the same time.
        let pixels = unsafe { std::slice::from_raw_parts_mut(p, needed) };
        let all = IRect::new(0, 0, w as i32, height as i32);
        view.paint(pixels, stride, IRect::new(x0, y0, x1, y1).intersect(&all));
        true
    });
    done as u8
}

/// Stops a script that runs for too long. The only one of these that any thread can use.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_tinybrowser_Engine_interrupt(_env: Env, _class: Object, handle: i64) {
    let h = handle as *const Handle;
    if !h.is_null() {
        // SAFETY: `Engine` takes care that the view is not destroyed at the same time. Only this
        // field is touched, which any thread may use.
        unsafe { (*std::ptr::addr_of!((*h).interrupt)).store(true, Ordering::Relaxed) };
    }
}

/// What a loader in Java has to say: 0 for the head, 1 for data, 2 for the end and 3 for a
/// failure. Returns whether anybody still wants to know.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_tinybrowser_Engine_reply(
    env: Env,
    _class: Object,
    handle: i64,
    what: i32,
    data: Object,
) -> u8 {
    // SAFETY: `Reply` in Java gives a `byte[]`.
    let data = unsafe { env.bytes(data) };
    let wanted = guard(false, || {
        if what >= 2 {
            // SAFETY: `Reply` in Java forgets the number.
            if let Some(r) = unsafe { take::<Reporter>(handle) } {
                if what == 2 { r.reply.end() } else { r.reply.fail(String::from_utf8_lossy(&data)) }
            }
            return false;
        }
        // SAFETY: `Reply` in Java is used by one thread at a time.
        let Some(r) = (unsafe { (handle as *mut Reporter).as_mut() }) else { return false };
        if what == 1 {
            r.reply.data(data);
        } else if let Some(Value::List(l)) = codec::read(&data) {
            let headers = match l.get(1) {
                Some(Value::Map(m)) => {
                    m.iter().map(|(k, v)| (k.to_ascii_lowercase(), v.as_str().unwrap_or("").to_string())).collect()
                }
                _ => Vec::new(),
            };
            let status = l.first().and_then(|v| v.as_f64()).unwrap_or(200.0) as u16;
            let url = l.get(2).and_then(|v| v.as_str()).unwrap_or(&r.url).to_string();
            r.reply.head(Response { status, reason: String::new(), headers, url });
        }
        !r.reply.is_cancelled()
    });
    wanted as u8
}

/// The result of a function that takes a while.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_tinybrowser_Engine_answer(
    env: Env,
    _class: Object,
    handle: i64,
    ok: u8,
    value: Object,
) {
    // SAFETY: `Answer` in Java gives a `byte[]` and forgets the number.
    let (value, answer) = unsafe { (env.bytes(value), take::<Answer>(handle)) };
    guard((), || {
        let value = codec::read(&value).unwrap_or_default();
        if let Some(a) = answer {
            a.give(if ok != 0 { Ok(value) } else { Err(value.as_str().unwrap_or("").to_string()) });
        }
    });
}
