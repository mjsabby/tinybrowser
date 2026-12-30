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
pub mod heap;
pub mod names;
pub mod numconv;
pub mod object;
pub mod ordered;
pub mod regexp;
pub mod shape;
pub mod string;
pub mod syntax;
pub mod value;
pub mod vm;

pub use builtins::date::TimeZone;
pub use builtins::inspect::inspect;
pub use builtins::{from_base64, parse_json, structured_clone, to_base64, to_json};
pub use heap::{Heap, Marker};
pub use object::{Args, ElemType, HostRef, Kind, NativeFn};
pub use shape::attr;
pub use value::{JsResult, NameKey, ObjId, PropKey, StrId, SymId, Throw, Value};
pub use vm::{ErrorType, Hint, Host, HostClass, ImportRequest, LogLevel, ModuleId, NoHost, Root, Vm};
