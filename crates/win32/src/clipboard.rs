//! Copied text.

use crate::sys::{self, Handle};
use std::time::Duration;

const UNICODE_TEXT: u32 = 13;

struct Clipboard;

impl Clipboard {
    fn open(window: Handle) -> Option<Clipboard> {
        for _ in 0..10 {
            // SAFETY: The window belongs to this thread.
            if unsafe { sys::OpenClipboard(window) } != 0 {
                return Some(Clipboard);
            }
            // Another program has it for a moment.
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        // SAFETY: It has been opened.
        unsafe { sys::CloseClipboard() };
    }
}

pub fn write(window: Handle, text: &str) {
    let lines = text.replace("\r\n", "\n").replace('\n', "\r\n");
    let wide = sys::wide(&lines);
    let Some(_c) = Clipboard::open(window) else { return };
    const MOVEABLE: u32 = 2;
    // SAFETY: The memory is as large as what is written into it, and belongs to the clipboard
    // only if that has taken it.
    unsafe {
        sys::EmptyClipboard();
        let memory = sys::GlobalAlloc(MOVEABLE, wide.len() * 2);
        if memory.is_null() {
            return;
        }
        let to = sys::GlobalLock(memory);
        if !to.is_null() {
            std::ptr::copy_nonoverlapping(wide.as_ptr(), to.cast(), wide.len());
            sys::GlobalUnlock(memory);
        }
        if to.is_null() || sys::SetClipboardData(UNICODE_TEXT, memory).is_null() {
            sys::GlobalFree(memory);
        }
    }
}

pub fn read(window: Handle) -> Option<String> {
    let _c = Clipboard::open(window)?;
    // SAFETY: The memory stays valid while the clipboard is open, and is as large as it says.
    unsafe {
        let memory = sys::GetClipboardData(UNICODE_TEXT);
        if memory.is_null() {
            return None;
        }
        let from = sys::GlobalLock(memory);
        if from.is_null() {
            return None;
        }
        let text = sys::from_wide(std::slice::from_raw_parts(from.cast(), sys::GlobalSize(memory) / 2));
        sys::GlobalUnlock(memory);
        Some(text.replace("\r\n", "\n"))
    }
}
