//! Windows that show a view.

use crate::guard;
use crate::loader::User;
use crate::view::{all_settings, tb_config, tb_event, tb_view};
use engine::Event;
use std::ffi::c_void;
use std::ptr::null_mut;
use tb_win32::{Options, Window};

type OnEvent = unsafe extern "C" fn(*mut c_void, *mut tb_view, *const tb_event) -> bool;

pub struct tb_window {
    window: Window,
    /// Comes from a box. Not one, because C has pointers to it.
    view: *mut tb_view,
}

impl Drop for tb_window {
    fn drop(&mut self) {
        self.window.close();
        // SAFETY: It has been made together with the window and goes only here.
        drop(unsafe { Box::from_raw(self.view) });
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_window_new(
    parent: *mut c_void,
    config: *const tb_config,
    on_event: Option<OnEvent>,
    user: *mut c_void,
) -> *mut tb_window {
    // SAFETY: As described in the header.
    let Some(config) = (unsafe { all_settings(config) }) else { return null_mut() };
    let options = Options {
        title: String::new(),
        width: config.width,
        height: config.height,
        parent: (!parent.is_null()).then_some(parent as isize),
        config,
        ..Options::default()
    };
    guard(null_mut(), || {
        let Ok(mut window) = Window::new(options) else { return null_mut() };
        let view = tb_view::new(window.shared_view(), Some(Box::new(window.waker())));
        let view = Box::into_raw(Box::new(view));
        let user = User(user);
        window.on_event(move |_, e: Event| {
            let Some(f) = on_event else { return Some(e) };
            // SAFETY: The view lives as long as the window, and without that there are no events.
            let told = unsafe { &*view }.show(e.clone())?;
            // SAFETY: As described in the header.
            unsafe { f(user.0, view, &told) }.then_some(e)
        });
        Box::into_raw(Box::new(tb_window { window, view }))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_window_free(window: *mut tb_window) {
    if !window.is_null() {
        // SAFETY: As described in the header.
        let w = unsafe { Box::from_raw(window) };
        guard((), || drop(w));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_window_handle(window: *const tb_window) -> *mut c_void {
    // SAFETY: As described in the header.
    unsafe { window.as_ref() }.map_or(null_mut(), |w| w.window.handle() as *mut c_void)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_window_view(window: *const tb_window) -> *mut tb_view {
    // SAFETY: As described in the header.
    unsafe { window.as_ref() }.map_or(null_mut(), |w| w.view)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_window_run(window: *mut tb_window) {
    // SAFETY: As described in the header.
    if let Some(w) = unsafe { window.as_mut() } {
        guard((), || w.window.run(|_, e| Some(e)));
    }
}
