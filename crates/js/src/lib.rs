//! A small JavaScript engine for trusted, modern code.
//!
//! Source goes through [`syntax`] (parser and scope analysis) and [`compiler`]
//! (register bytecode) and runs on [`vm`]. Everything lives in a garbage
//! collected [`heap`] addressed by index, so the engine is entirely safe Rust.
//!
//! Only strict-mode semantics are implemented. See `docs/SUPPORTED.md` for the
//! exact language level and the deliberate deviations.

pub mod bigint;
mod builtins;
pub mod bytecode;
pub mod compiler;
mod hash;
pub mod heap;
pub mod names;
pub mod numconv;
pub mod object;
pub mod ordered;
pub mod regexp;
pub mod shape;
pub mod stack;
pub mod string;
pub mod syntax;
pub mod value;
pub mod vm;

pub use builtins::date::TimeZone;
pub use builtins::inspect::inspect;
pub use builtins::intl::{DateNames, date_names};
pub use builtins::{from_base64, parse_json, structured_clone, to_base64, to_json};
pub use heap::{Heap, Marker};
pub use object::{Args, ElemType, HostRef, Kind, NativeFn};
pub use shape::attr;
pub use value::{JsResult, NameKey, ObjId, PropKey, StrId, SymId, Throw, Value};
pub use vm::{ErrorType, Hint, Host, HostClass, ImportRequest, LogLevel, ModuleId, NoHost, PromiseState, Root, Vm};

/// Whether a regular expression is found in a text, or `None` if it is not valid.
pub fn regex_test(pattern: &str, flags: &str, text: &str) -> Option<bool> {
    let wide = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
    let flags = regexp::Flags::parse(string::StrView::Latin1(flags.as_bytes()))?;
    let program = regexp::compile(string::StrView::Wide(&wide(pattern)), flags).ok()?;
    program.exec(string::StrView::Wide(&wide(text)), 0, false, &mut regexp::Scratch::default()).ok()
}
