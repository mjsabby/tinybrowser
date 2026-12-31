//! What an application decides about a view, and what it gets to know.

use crate::value::Value;
use std::path::PathBuf;
use std::sync::Arc;
use tb_gfx::Color;
use tb_net::{Loader, Network};

pub use tb_js::LogLevel;

/// The settings of a view.
#[derive(Clone)]
pub struct Config {
    /// The size in device pixels.
    pub width: u32,
    pub height: u32,
    /// Device pixels for each CSS pixel.
    pub scale: f32,
    /// The size of the screen in device pixels, if it matters to the page.
    pub screen: Option<(u32, u32)>,
    /// Gets hold of everything that the page refers to.
    pub loader: Arc<dyn Loader>,
    /// Prefer dark colours.
    pub dark: bool,
    pub reduced_motion: bool,
    /// The user has fingers rather than a mouse.
    pub touch: bool,
    /// Space at the edges that is covered by the device: top, right, bottom and left, in
    /// CSS pixels.
    pub safe_area: [f32; 4],
    /// A language tag such as `en-US`.
    pub language: String,
    /// A name such as `Europe/Berlin`; that of the system if there is none.
    pub timezone: Option<String>,
    /// What is behind a page without a background of its own. Can be transparent.
    pub background: Color,
    /// More fonts by the name of their family, as files in memory.
    pub fonts: Vec<(String, Vec<u8>)>,
    /// How many bytes scripts can use, approximately.
    pub memory_limit: Option<usize>,
    /// How many threads draw.
    pub threads: usize,
    /// Time stands still unless [`crate::View::advance`] is called. For tests.
    pub manual_time: bool,
    /// Is called from any thread when [`crate::View::run`] has something to do.
    pub wake: Option<Arc<dyn Fn() + Send + Sync>>,
    /// The file where `localStorage` is kept.
    pub storage: Option<PathBuf>,
    /// Whether clicking a link opens it in this view. Otherwise the application gets
    /// [`Event::Navigate`] and decides itself.
    pub follow_links: bool,
    /// Whether handles for scrolling are shown.
    pub scrollbars: bool,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            width: 800,
            height: 600,
            scale: 1.0,
            screen: None,
            loader: Arc::new(Network::default()),
            dark: false,
            reduced_motion: false,
            touch: false,
            safe_area: [0.0; 4],
            language: "en-US".into(),
            timezone: None,
            background: Color::WHITE,
            fonts: Vec::new(),
            memory_limit: None,
            threads: std::thread::available_parallelism().map_or(1, |n| n.get().min(4)),
            manual_time: false,
            wake: None,
            storage: None,
            follow_links: true,
            scrollbars: true,
        }
    }
}

/// What a page tells its application.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Title(String),
    /// The page wants this colour for what is around it.
    ThemeColor(String),
    /// A name such as `pointer`, as in CSS.
    Cursor(&'static str),
    Console {
        level: LogLevel,
        text: String,
    },
    /// The value given to `host.postMessage`.
    Message(Value),
    /// The page or a link wants to go somewhere. Not sent for what the view does itself.
    Navigate {
        url: String,
        new_window: bool,
    },
    /// Another page is loaded into the view now.
    Started {
        url: String,
    },
    /// All parts of the page have been loaded.
    Loaded,
    /// The page could not be loaded.
    Failed {
        url: String,
        why: String,
    },
    /// The address has changed without loading anything.
    Address(String),
    /// Text for the clipboard.
    Copy(String),
    /// The page wants to read the clipboard; answer with [`crate::View::paste`].
    Paste,
    /// A file for the user to keep.
    Download {
        name: String,
        kind: String,
        bytes: Vec<u8>,
    },
    /// The user wants to choose files; answer with [`crate::View::choose_files`].
    ChooseFiles {
        multiple: bool,
        accept: String,
    },
    /// Text can be entered now, near this area in CSS pixels, or no longer. For keyboards on
    /// the screen and for input methods.
    TextInput(Option<TextInput>),
    /// The page wants to fill the whole screen, or no longer.
    Fullscreen(bool),
    /// `alert()` and its like, which do not wait for an answer.
    Alert(String),
    Print,
    /// `window.close()`.
    Close,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextInput {
    /// Left, top, width and height of the place where text is entered.
    pub caret: [f32; 4],
    /// The type of the field, such as `text`, `number` or `email`.
    pub kind: String,
    pub multiline: bool,
}

impl Event {
    /// A name and a value for applications that are not written in Rust.
    pub fn to_value(self) -> (&'static str, Value) {
        let map = |m: Vec<(&str, Value)>| Value::Map(m.into_iter().map(|(k, v)| (k.to_string(), v)).collect());
        match self {
            Event::Title(s) => ("title", s.into()),
            Event::ThemeColor(s) => ("themecolor", s.into()),
            Event::Cursor(s) => ("cursor", s.into()),
            Event::Console { level, text } => {
                let level = match level {
                    LogLevel::Debug => "debug",
                    LogLevel::Log => "log",
                    LogLevel::Info => "info",
                    LogLevel::Warn => "warn",
                    LogLevel::Error => "error",
                };
                ("console", map(vec![("level", level.into()), ("text", text.into())]))
            }
            Event::Message(v) => ("message", v),
            Event::Navigate { url, new_window } => {
                ("navigate", map(vec![("url", url.into()), ("newWindow", new_window.into())]))
            }
            Event::Started { url } => ("started", url.into()),
            Event::Loaded => ("loaded", Value::Null),
            Event::Failed { url, why } => ("failed", map(vec![("url", url.into()), ("why", why.into())])),
            Event::Address(s) => ("address", s.into()),
            Event::Copy(s) => ("copy", s.into()),
            Event::Paste => ("paste", Value::Null),
            Event::Download { name, kind, bytes } => {
                ("download", map(vec![("name", name.into()), ("type", kind.into()), ("bytes", bytes.into())]))
            }
            Event::ChooseFiles { multiple, accept } => {
                ("choosefiles", map(vec![("multiple", multiple.into()), ("accept", accept.into())]))
            }
            Event::TextInput(None) => ("textinput", Value::Null),
            Event::TextInput(Some(t)) => {
                let caret = Value::List(t.caret.iter().map(|v| (*v).into()).collect());
                let all = vec![("caret", caret), ("type", t.kind.into()), ("multiline", t.multiline.into())];
                ("textinput", map(all))
            }
            Event::Fullscreen(on) => ("fullscreen", on.into()),
            Event::Alert(s) => ("alert", s.into()),
            Event::Print => ("print", Value::Null),
            Event::Close => ("close", Value::Null),
        }
    }
}
