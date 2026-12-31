//! A browser engine that applications can embed.
//!
//! A [`View`] is a page in a window or a part of one. The application gives it a size,
//! tells it what the user does, and gets pictures and events in return. It decides where
//! things are loaded from and when time passes, so a view runs in any loop and needs no
//! thread of its own.
//!
//! ```
//! use tinybrowser::{Config, View};
//! use std::time::Duration;
//!
//! let mut view = View::new(Config { width: 320, height: 200, ..Config::default() });
//! view.bind("add", |args| Ok((args[0].as_f64().unwrap_or(0.0) + args[1].as_f64().unwrap_or(0.0)).into()));
//! view.load_html("<!DOCTYPE html><p id=out></p><script>out.textContent = host.add(1, 2)</script>", "about:blank");
//! assert!(view.settle(Duration::from_secs(5)));
//! assert_eq!(view.eval("out.textContent").unwrap().as_str(), Some("3"));
//! let (width, height, pixels) = view.picture();
//! assert_eq!(pixels.len() as u32, width * height);
//! ```

mod config;
mod forms;
mod frame;
mod input;
mod js;
mod load;
mod page;
mod popup;
mod resources;
mod timers;
mod value;
mod view;

pub use config::{Config, Event, LogLevel, TextInput};
pub use forms::File;
pub use frame::swap_red_and_blue;
pub use input::{Button, Key, Modifiers, PointerEvent, PointerKind, PointerPhase, Shortcut};
pub use tb_gfx::{Color, IRect};
pub use tb_net::{Content, Curl, Loader, Network, Reply, Request, Response, Url, mime};
pub use value::Value;
pub use view::{Answer, View, Wait};

/// Makes sure that the examples in the documents work.
#[cfg(doctest)]
mod documents {
    #[doc = include_str!("../../../README.md")]
    struct Readme;
    #[doc = include_str!("../../../docs/EMBEDDING.md")]
    struct Embedding;
}
