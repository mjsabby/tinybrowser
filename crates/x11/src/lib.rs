//! Windows for the engine on systems with X11, which includes Wayland with Xwayland.
//!
//! It speaks the protocol of the X server itself, so that neither libraries nor unsafe code are
//! needed.
//!
//! ```no_run
//! let options = tb_x11::Options { title: "Report".into(), ..Default::default() };
//! let mut window = tb_x11::Window::new(options)?;
//! window.view().load_url("file:///home/me/report.html");
//! window.run(|_, event| Some(event));
//! # Ok::<(), std::io::Error>(())
//! ```

mod files;
mod keys;
mod keysyms;
mod window;
mod wire;

pub use window::{Options, Window};
