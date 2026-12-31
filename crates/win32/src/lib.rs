//! The engine on Windows: windows that show a view, on their own or as a part of the window of
//! another program, and a loader that uses what the system brings along.
//!
//! ```no_run
//! # #[cfg(windows)]
//! # fn main() -> std::io::Result<()> {
//! let options = tb_win32::Options { title: "Report".into(), ..Default::default() };
//! let mut window = tb_win32::Window::new(options)?;
//! window.view().load_url("https://example.org/report.html");
//! window.run(|_, event| Some(event));
//! # Ok(())
//! # }
//! # #[cfg(not(windows))]
//! # fn main() {}
//! ```
#![cfg(windows)]

mod clipboard;
mod clock;
mod files;
mod http;
mod keys;
mod sys;
mod window;

pub use http::WinHttp;
pub use window::{Options, ViewRef, Window};

/// The name of the time zone that is set, such as `Europe/Berlin`.
pub fn time_zone() -> Option<String> {
    let mut z = sys::TimeZone::default();
    // SAFETY: The system fills in a struct that it knows.
    let r = unsafe { sys::GetDynamicTimeZoneInformation(&mut z) };
    if r == u32::MAX {
        return None;
    }
    tb_js::TimeZone::name_from_windows(&sys::from_wide(&z.key_name)).map(|n| n.to_string())
}
