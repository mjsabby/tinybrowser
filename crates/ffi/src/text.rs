//! Text that comes from and goes to C.

use std::borrow::Cow;
use std::ffi::{CStr, CString, c_char};

/// The length of text that ends with a zero.
const TERMINATED: usize = usize::MAX;

/// Text that ends with a zero, or nothing for a null pointer.
///
/// # Safety
/// `p` is null or points to text that ends with a zero and stays there for `'a`.
pub unsafe fn text<'a>(p: *const c_char) -> Option<Cow<'a, str>> {
    if p.is_null() {
        return None;
    }
    // SAFETY: Promised by the caller.
    Some(unsafe { CStr::from_ptr(p) }.to_string_lossy())
}

/// Text of a length, or up to its zero.
///
/// # Safety
/// `p` is null, or points to `length` bytes or to text that ends with a zero.
pub unsafe fn sized<'a>(p: *const c_char, length: usize) -> Cow<'a, str> {
    if length == TERMINATED {
        // SAFETY: Promised by the caller.
        return unsafe { text(p) }.unwrap_or_default();
    }
    // SAFETY: Promised by the caller.
    String::from_utf8_lossy(unsafe { items(p.cast::<u8>(), length) })
}

/// The items of an array; none for a null pointer.
///
/// # Safety
/// `p` is null or points to `count` items that stay there for `'a`.
pub unsafe fn items<'a, T>(p: *const T, count: usize) -> &'a [T] {
    if p.is_null() || count == 0 {
        return &[];
    }
    // SAFETY: Promised by the caller.
    unsafe { std::slice::from_raw_parts(p, count) }
}

/// Text for C. It ends at the first zero inside, if there is one.
pub fn terminated(s: impl Into<Vec<u8>>) -> CString {
    CString::new(s).unwrap_or_else(|e| {
        let end = e.nul_position();
        let mut bytes = e.into_vec();
        bytes.truncate(end);
        CString::new(bytes).unwrap_or_default()
    })
}

/// Hands text over to C, which gives it back with `tb_text_free`.
pub fn give(s: impl Into<Vec<u8>>) -> *mut c_char {
    terminated(s).into_raw()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_text_free(text: *mut c_char) {
    if !text.is_null() {
        // SAFETY: It comes from `give`.
        drop(unsafe { CString::from_raw(text) });
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn tb_version() -> *const c_char {
    const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), "\0");
    VERSION.as_ptr().cast()
}
