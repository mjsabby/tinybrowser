//! What is used of the system, as in its documentation.
#![allow(non_snake_case)]

use std::ffi::c_void;

pub type Handle = *mut c_void;
pub type Proc = unsafe extern "system" fn(Handle, u32, usize, isize) -> isize;

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[repr(C)]
pub struct WindowClass {
    pub size: u32,
    pub style: u32,
    pub proc: Proc,
    pub class_extra: i32,
    pub window_extra: i32,
    pub instance: Handle,
    pub icon: Handle,
    pub cursor: Handle,
    pub background: Handle,
    pub menu_name: *const u16,
    pub class_name: *const u16,
    pub small_icon: Handle,
}

#[repr(C)]
pub struct Message {
    pub window: Handle,
    pub message: u32,
    pub w: usize,
    pub l: isize,
    pub time: u32,
    pub at: Point,
}

#[repr(C)]
pub struct Paint {
    pub dc: Handle,
    pub erase: i32,
    pub area: Rect,
    pub restore: i32,
    pub update: i32,
    pub reserved: [u8; 32],
}

#[repr(C)]
pub struct Bitmap {
    pub size: u32,
    pub width: i32,
    pub height: i32,
    pub planes: u16,
    pub bits: u16,
    pub compression: u32,
    pub image_size: u32,
    pub x_density: i32,
    pub y_density: i32,
    pub used: u32,
    pub important: u32,
}

#[repr(C)]
pub struct TrackMouse {
    pub size: u32,
    pub flags: u32,
    pub window: Handle,
    pub hover_time: u32,
}

#[repr(C)]
pub struct Monitor {
    pub size: u32,
    pub area: Rect,
    pub work: Rect,
    pub flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Placement {
    pub length: u32,
    pub flags: u32,
    pub show: u32,
    pub min: Point,
    pub max: Point,
    pub normal: Rect,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PointerInfo {
    pub kind: u32,
    pub id: u32,
    pub frame: u32,
    pub flags: u32,
    pub device: Handle,
    pub target: Handle,
    pub at: Point,
    pub at_himetric: Point,
    pub at_raw: Point,
    pub at_himetric_raw: Point,
    pub time: u32,
    pub history: u32,
    pub input_data: i32,
    pub key_states: u32,
    pub performance: u64,
    pub button_change: i32,
}

#[repr(C)]
pub struct CompositionForm {
    pub style: u32,
    pub at: Point,
    pub area: Rect,
}

#[repr(C)]
pub struct CandidateForm {
    pub index: u32,
    pub style: u32,
    pub at: Point,
    pub area: Rect,
}

#[repr(C)]
pub struct OpenFile {
    pub size: u32,
    pub owner: Handle,
    pub instance: Handle,
    pub filter: *const u16,
    pub custom_filter: *mut u16,
    pub max_custom_filter: u32,
    pub filter_index: u32,
    pub file: *mut u16,
    pub max_file: u32,
    pub file_title: *mut u16,
    pub max_file_title: u32,
    pub initial_folder: *const u16,
    pub title: *const u16,
    pub flags: u32,
    pub file_offset: u16,
    pub file_extension: u16,
    pub default_extension: *const u16,
    pub data: isize,
    pub hook: *mut c_void,
    pub template: *const u16,
    pub reserved: *mut c_void,
    pub reserved2: u32,
    pub flags_ex: u32,
}

#[repr(C)]
pub struct TimeZone {
    pub bias: i32,
    pub standard_name: [u16; 32],
    pub standard_date: [u16; 8],
    pub standard_bias: i32,
    pub daylight_name: [u16; 32],
    pub daylight_date: [u16; 8],
    pub daylight_bias: i32,
    pub key_name: [u16; 128],
    pub is_fixed: u8,
}

impl Default for TimeZone {
    fn default() -> TimeZone {
        TimeZone {
            bias: 0,
            standard_name: [0; 32],
            standard_date: [0; 8],
            standard_bias: 0,
            daylight_name: [0; 32],
            daylight_date: [0; 8],
            daylight_bias: 0,
            key_name: [0; 128],
            is_fixed: 0,
        }
    }
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<WindowClass>() == 80);
    assert!(size_of::<Message>() == 48);
    assert!(size_of::<Paint>() == 72);
    assert!(size_of::<Bitmap>() == 40);
    assert!(size_of::<TrackMouse>() == 24);
    assert!(size_of::<Monitor>() == 40);
    assert!(size_of::<Placement>() == 44);
    assert!(size_of::<PointerInfo>() == 96);
    assert!(size_of::<CompositionForm>() == 28);
    assert!(size_of::<CandidateForm>() == 32);
    assert!(size_of::<OpenFile>() == 152);
    assert!(size_of::<TimeZone>() == 432);
};

#[link(name = "user32")]
unsafe extern "system" {
    pub fn RegisterClassExW(class: *const WindowClass) -> u16;
    pub fn CreateWindowExW(
        extended: u32,
        class: *const u16,
        title: *const u16,
        style: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        parent: Handle,
        menu: Handle,
        instance: Handle,
        data: *mut c_void,
    ) -> Handle;
    pub fn DestroyWindow(window: Handle) -> i32;
    pub fn DefWindowProcW(window: Handle, message: u32, w: usize, l: isize) -> isize;
    pub fn ShowWindow(window: Handle, how: i32) -> i32;
    pub fn SetWindowTextW(window: Handle, text: *const u16) -> i32;
    #[cfg_attr(target_pointer_width = "32", link_name = "GetWindowLongW")]
    pub fn GetWindowLongPtrW(window: Handle, index: i32) -> isize;
    #[cfg_attr(target_pointer_width = "32", link_name = "SetWindowLongW")]
    pub fn SetWindowLongPtrW(window: Handle, index: i32, value: isize) -> isize;
    pub fn SetWindowPos(window: Handle, after: Handle, x: i32, y: i32, width: i32, height: i32, flags: u32) -> i32;
    pub fn GetWindowPlacement(window: Handle, placement: *mut Placement) -> i32;
    pub fn SetWindowPlacement(window: Handle, placement: *const Placement) -> i32;
    pub fn GetClientRect(window: Handle, area: *mut Rect) -> i32;
    pub fn AdjustWindowRectExForDpi(area: *mut Rect, style: u32, menu: i32, extended: u32, dpi: u32) -> i32;
    pub fn ScreenToClient(window: Handle, at: *mut Point) -> i32;
    pub fn GetDpiForWindow(window: Handle) -> u32;
    pub fn SetThreadDpiAwarenessContext(context: Handle) -> Handle;
    pub fn MonitorFromWindow(window: Handle, flags: u32) -> Handle;
    pub fn GetMonitorInfoW(monitor: Handle, info: *mut Monitor) -> i32;

    pub fn PeekMessageW(m: *mut Message, window: Handle, first: u32, last: u32, remove: u32) -> i32;
    pub fn TranslateMessage(m: *const Message) -> i32;
    pub fn DispatchMessageW(m: *const Message) -> isize;
    pub fn PostMessageW(window: Handle, message: u32, w: usize, l: isize) -> i32;
    pub fn PostQuitMessage(code: i32);
    pub fn MsgWaitForMultipleObjectsEx(count: u32, handles: *const Handle, ms: u32, mask: u32, flags: u32) -> u32;
    pub fn SetTimer(window: Handle, id: usize, ms: u32, f: *const c_void) -> usize;
    pub fn KillTimer(window: Handle, id: usize) -> i32;

    pub fn BeginPaint(window: Handle, paint: *mut Paint) -> Handle;
    pub fn EndPaint(window: Handle, paint: *const Paint) -> i32;
    pub fn InvalidateRect(window: Handle, area: *const Rect, erase: i32) -> i32;
    pub fn UpdateWindow(window: Handle) -> i32;

    pub fn LoadCursorW(instance: Handle, name: *const u16) -> Handle;
    pub fn SetCursor(cursor: Handle) -> Handle;
    pub fn SetCapture(window: Handle) -> Handle;
    pub fn ReleaseCapture() -> i32;
    pub fn TrackMouseEvent(track: *mut TrackMouse) -> i32;
    pub fn SetFocus(window: Handle) -> Handle;
    pub fn GetFocus() -> Handle;
    pub fn GetPointerInfo(id: u32, info: *mut PointerInfo) -> i32;
    pub fn GetKeyState(key: i32) -> i16;
    pub fn GetKeyboardState(state: *mut u8) -> i32;
    pub fn ToUnicode(key: u32, scan: u32, state: *const u8, out: *mut u16, length: i32, flags: u32) -> i32;

    pub fn OpenClipboard(window: Handle) -> i32;
    pub fn CloseClipboard() -> i32;
    pub fn EmptyClipboard() -> i32;
    pub fn GetClipboardData(format: u32) -> Handle;
    pub fn SetClipboardData(format: u32, data: Handle) -> Handle;
    pub fn MessageBoxW(window: Handle, text: *const u16, title: *const u16, kind: u32) -> i32;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    pub fn SetDIBitsToDevice(
        dc: Handle,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        from_x: i32,
        from_y: i32,
        start: u32,
        lines: u32,
        bits: *const c_void,
        info: *const Bitmap,
        colors: u32,
    ) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    pub fn GetModuleHandleW(name: *const u16) -> Handle;
    pub fn GlobalAlloc(flags: u32, size: usize) -> Handle;
    pub fn GlobalFree(memory: Handle) -> Handle;
    pub fn GlobalLock(memory: Handle) -> *mut c_void;
    pub fn GlobalUnlock(memory: Handle) -> i32;
    pub fn GlobalSize(memory: Handle) -> usize;
    pub fn GetDynamicTimeZoneInformation(zone: *mut TimeZone) -> u32;
}

#[link(name = "imm32")]
unsafe extern "system" {
    pub fn ImmGetContext(window: Handle) -> Handle;
    pub fn ImmReleaseContext(window: Handle, context: Handle) -> i32;
    pub fn ImmAssociateContextEx(window: Handle, context: Handle, flags: u32) -> i32;
    pub fn ImmGetCompositionStringW(context: Handle, what: u32, out: *mut c_void, length: u32) -> i32;
    pub fn ImmSetCompositionWindow(context: Handle, form: *const CompositionForm) -> i32;
    pub fn ImmSetCandidateWindow(context: Handle, form: *const CandidateForm) -> i32;
}

#[link(name = "comdlg32")]
unsafe extern "system" {
    pub fn GetOpenFileNameW(options: *mut OpenFile) -> i32;
}

#[link(name = "dwmapi")]
unsafe extern "system" {
    pub fn DwmFlush() -> i32;
}

#[link(name = "winhttp")]
unsafe extern "system" {
    pub fn WinHttpOpen(agent: *const u16, access: u32, proxy: *const u16, bypass: *const u16, flags: u32) -> Handle;
    pub fn WinHttpConnect(session: Handle, host: *const u16, port: u16, reserved: u32) -> Handle;
    pub fn WinHttpOpenRequest(
        connection: Handle,
        verb: *const u16,
        path: *const u16,
        version: *const u16,
        referrer: *const u16,
        accept: *const *const u16,
        flags: u32,
    ) -> Handle;
    pub fn WinHttpSetOption(handle: Handle, option: u32, data: *const c_void, length: u32) -> i32;
    pub fn WinHttpSetTimeouts(handle: Handle, resolve: i32, connect: i32, send: i32, receive: i32) -> i32;
    pub fn WinHttpSendRequest(
        request: Handle,
        headers: *const u16,
        headers_length: u32,
        body: *const c_void,
        body_length: u32,
        total: u32,
        context: usize,
    ) -> i32;
    pub fn WinHttpReceiveResponse(request: Handle, reserved: *mut c_void) -> i32;
    pub fn WinHttpQueryHeaders(
        request: Handle,
        what: u32,
        name: *const u16,
        out: *mut c_void,
        length: *mut u32,
        index: *mut u32,
    ) -> i32;
    pub fn WinHttpReadData(request: Handle, out: *mut c_void, length: u32, read: *mut u32) -> i32;
    pub fn WinHttpCloseHandle(handle: Handle) -> i32;
}

/// Text for the system, which ends with a zero.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().filter(|c| *c != 0).chain([0]).collect()
}

/// Text of the system, up to a zero if there is one.
pub fn from_wide(s: &[u16]) -> String {
    let end = s.iter().position(|c| *c == 0).unwrap_or(s.len());
    String::from_utf16_lossy(&s[..end])
}
