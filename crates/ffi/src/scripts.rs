//! Scripts and functions for them.

use crate::guard;
use crate::loader::User;
use crate::text::{give, sized, text};
use crate::value::{give_value, take_value, tb_value};
use crate::view::{tb_view, with};
use engine::{Answer, Value, View};
use std::ffi::{c_char, c_void};
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

type Function = unsafe extern "C" fn(*mut c_void, *const tb_value, *mut *const c_char) -> *mut tb_value;
type Later = unsafe extern "C" fn(*mut c_void, *const tb_value, *mut tb_answer);
type Release = unsafe extern "C" fn(*mut c_void);

pub struct tb_answer(Answer);
pub struct tb_interrupt(Arc<AtomicBool>);

/// What a function of the program needs. It is told when the function goes away.
struct Bound {
    user: User,
    release: Option<Release>,
}

impl Drop for Bound {
    fn drop(&mut self) {
        if let Some(f) = self.release {
            // SAFETY: The program has given both, and this happens only once.
            unsafe { f(self.user.0) };
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_eval(
    view: *mut tb_view,
    source: *const c_char,
    length: usize,
    error: *mut *mut c_char,
) -> *mut tb_value {
    // SAFETY: As described in the header.
    unsafe {
        let source = sized(source, length);
        give_result(with(view, Err("The view is not available".into()), |v| v.eval(&source)), error)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_eval_wait(
    view: *mut tb_view,
    source: *const c_char,
    length: usize,
    milliseconds: f64,
    error: *mut *mut c_char,
) -> *mut tb_value {
    let limit = Duration::try_from_secs_f64(milliseconds / 1000.0).unwrap_or_default();
    // SAFETY: As described in the header.
    unsafe {
        let source = sized(source, length);
        give_result(with(view, Err("The view is not available".into()), |v| v.eval_wait(&source, limit)), error)
    }
}

/// Hands over the result of a script. The place for the error has to be valid or null.
unsafe fn give_result(r: Result<Value, String>, error: *mut *mut c_char) -> *mut tb_value {
    let (value, why) = match r {
        Ok(v) => (give_value(v), null_mut()),
        Err(e) => (null_mut(), if error.is_null() { null_mut() } else { give(e) }),
    };
    if !error.is_null() {
        // SAFETY: As described in the header.
        unsafe { error.write(why) };
    }
    value
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_bind(
    view: *mut tb_view,
    name: *const c_char,
    function: Option<Function>,
    user: *mut c_void,
    release: Option<Release>,
) {
    // SAFETY: As described in the header.
    let name = unsafe { text(name) }.unwrap_or_default();
    let bound = Bound { user: User(user), release };
    let Some(f) = function else { return };
    let add = |v: &mut View| {
        v.bind(&name, move |args| {
            // The function takes all of it along, so that it is not released before.
            let bound = &bound;
            let args = tb_value::from(Value::List(args.to_vec()));
            let mut error: *const c_char = null();
            // SAFETY: The arguments live during the call; the result is taken.
            let (result, error) = unsafe {
                let r = f(bound.user.0, &args, &mut error);
                (take_value(r), text(error))
            };
            error.map_or(Ok(result), |e| Err(e.into_owned()))
        });
    };
    // SAFETY: As described in the header.
    unsafe { with(view, (), add) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_bind_async(
    view: *mut tb_view,
    name: *const c_char,
    function: Option<Later>,
    user: *mut c_void,
    release: Option<Release>,
) {
    // SAFETY: As described in the header.
    let name = unsafe { text(name) }.unwrap_or_default();
    let bound = Bound { user: User(user), release };
    let Some(f) = function else { return };
    let add = |v: &mut View| {
        v.bind_async(&name, move |args, answer| {
            let bound = &bound;
            let args = tb_value::from(Value::List(args));
            let answer = Box::into_raw(Box::new(tb_answer(answer)));
            // SAFETY: The arguments live during the call; the program takes the answer.
            unsafe { f(bound.user.0, &args, answer) };
        });
    };
    // SAFETY: As described in the header.
    unsafe { with(view, (), add) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_answer_give(answer: *mut tb_answer, value: *mut tb_value) {
    // SAFETY: As described in the header.
    let value = unsafe { take_value(value) };
    if !answer.is_null() {
        // SAFETY: As described in the header.
        let a = unsafe { Box::from_raw(answer) };
        guard((), || a.0.give(Ok(value)));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_answer_fail(answer: *mut tb_answer, why: *const c_char) {
    if !answer.is_null() {
        // SAFETY: As described in the header.
        let (a, why) = unsafe { (Box::from_raw(answer), text(why).unwrap_or_default().into_owned()) };
        guard((), || a.0.give(Err(why)));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_post_message(view: *mut tb_view, value: *const tb_value) {
    // SAFETY: As described in the header.
    unsafe {
        let value = value.as_ref().cloned().unwrap_or(tb_value::Null);
        with(view, (), |v| v.post_message(&value.into()));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_interrupt(view: *mut tb_view) -> *mut tb_interrupt {
    // SAFETY: As described in the header.
    let handle = unsafe { with(view, None, |v| Some(v.interrupt_handle())) };
    handle.map_or(null_mut(), |h| Box::into_raw(Box::new(tb_interrupt(h))))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_interrupt_stop(handle: *const tb_interrupt) {
    // SAFETY: As described in the header.
    if let Some(h) = unsafe { handle.as_ref() } {
        h.0.store(true, Ordering::Relaxed);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_interrupt_free(handle: *mut tb_interrupt) {
    if !handle.is_null() {
        // SAFETY: As described in the header.
        drop(unsafe { Box::from_raw(handle) });
    }
}
